//! `lpbot paper`: a forward experiment followed at the chain's head with
//! virtual positions (`docs/PLAN.md`, piece 1 and M2).
//!
//! Each run is the engine as a [`Stream`]: a base copy fed only blocks at
//! or behind the finalized block, and at every step a copy of it fed the
//! blocks past it, which may still be replaced. The tables written are the
//! head copy's, with whatever is open closed on the newest state, as a
//! forward replay shows them. At every step the stored history is brought
//! to the head first (the forward catch-up, under the store's lock), so a
//! replaced block is simply read again.
//!
//! A step whose catch-up fails because of the node (it cannot be reached,
//! it refuses a request, or its answers do not fit together, as Reth's do
//! while it catches up after an outage or restarts) does not end a paper
//! run: it gives the lock back, says so and tries again every `--every`
//! until the node can be followed. A paper result is a replay and does not
//! depend on when a block was seen. The first catch-up of a start does not
//! wait, so a wrong endpoint is said at once; a failure of the store or of
//! the replay ends the run as before; and `lpbot live` never waits.
//!
//! The same code decides as in a backtest, so a paper run must equal the
//! forward replay of the same file over the same blocks; every
//! `check_every` steps it replays the whole history and says whether they
//! are equal, which is M2's gate. The changes the run makes to its
//! position on final blocks are appended to `<journal>/<run>.steps.jsonl`:
//! what a live run would have sent.
//!
//! An agent's run is set up again whenever its decisions file changes. The
//! pause flag is reported but does not change a paper run: holding entries
//! is the executor's (`docs/PLAN.md`, piece 4), and paper stays equal to
//! the replay.

use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use lpbot_chain::uniswap_v3::ChainError;
use lpbot_chain::RpcError;
use lpbot_core::experiment::ResolvedRun;
use lpbot_data::backfill::BackfillError;
use lpbot_data::day::Day;
use lpbot_data::gas::BlockFees;
use lpbot_data::lake::{read_events, TimedEvent};
use lpbot_risk::pause::{PauseFlag, State};
use lpbot_sim::engine::{self, Output, Stream};
use lpbot_sim::tables::write_run;

use crate::agent_cmd::{span, sync};
use crate::agent_lock;
use crate::run_cmd::{self, setup, Caches, RunSetup};

/// What `lpbot paper` is asked to do.
pub struct PaperArgs<'a> {
    pub runs: &'a [ResolvedRun],
    pub root: &'a Path,
    pub results: &'a Path,
    pub journal: &'a Path,
    pub chain: &'a str,
    pub rpc: Option<&'a str>,
    pub every: Duration,
    /// Steps between replays of the whole history against the paper run.
    pub check_every: u32,
    /// Stop after this many steps; `None` runs until stopped.
    pub steps: Option<u32>,
    pub pause: &'a PauseFlag,
    /// Whether a catch-up that fails because of the node is waited out
    /// instead of ending the run (`wait_out`): a paper run does, a live
    /// run does not.
    pub wait_for_node: bool,
    /// Called with each run and its head at every step, before the head is
    /// finished: what `lpbot live` carries out.
    pub on_head: Option<&'a mut OnHead<'a>>,
}

/// What `lpbot live` does with each run's head: the run's setup and the
/// engine at the head, whose steps it carries out.
pub type OnHead<'a> = dyn FnMut(&RunSetup, &Stream<'_>) -> Result<()> + 'a;

/// A run followed at the head.
struct Paper<'a> {
    setup: &'a RunSetup,
    /// Fed only events of final blocks.
    base: Stream<'a>,
    /// The newest event the base was fed, as (block, log index).
    base_at: (u64, u32),
    /// The time of that event's block; `None` before the base was fed any.
    base_time: Option<u64>,
    /// Where the base stood when it was set up: the stored history up to
    /// here is what it started from.
    start_at: (u64, u32),
    /// Events of final blocks fed after the stored history was read, for
    /// the replay check.
    after: Vec<TimedEvent>,
    /// Events past the finalized block, read again at every step.
    tail: Vec<TimedEvent>,
    /// Steps of the base already in the journal.
    journaled: usize,
    /// Whether the journal written before (by this run before a restart,
    /// or before its agent decided) has been read.
    journal_read: bool,
    /// The gas of every block the replay check covers, read under the
    /// store's lock together with the events (`None` until then). A history
    /// job may rewrite the gas of the blocks past the finalized one between
    /// two steps, so it is never read on its own.
    check_fees: Option<Option<Arc<BlockFees>>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn position(event: &TimedEvent) -> (u64, u32) {
    (event.block, event.log_index)
}

/// Feeds `events` (in chain order) to `stream`, ending each block once the
/// next event is of another block, and the last one too: every block given
/// is complete.
fn feed(stream: &mut Stream<'_>, events: &[TimedEvent]) -> Result<()> {
    for (i, event) in events.iter().enumerate() {
        if stream.stopped() {
            break;
        }
        stream.push(event)?;
        if events
            .get(i + 1)
            .is_none_or(|next| next.block != event.block)
        {
            stream.end_block()?;
        }
    }
    Ok(())
}

impl<'a> Paper<'a> {
    /// The base fed the stored history up to `final_block`; the rest is the
    /// tail.
    fn start(setup: &'a RunSetup, final_block: u64) -> Result<Self> {
        let events = &setup.history.events;
        let split = events.partition_point(|e| e.block <= final_block);
        let mut base = Stream::start(setup.history.snapshot.state.clone(), &setup.settings)
            .with_context(|| format!("run {}", setup.info.run_id))?;
        feed(&mut base, &events[..split])?;
        let base_at = events[..split].last().map_or((0, 0), position);
        Ok(Self {
            setup,
            base,
            base_at,
            base_time: events[..split].last().map(|e| e.time),
            start_at: base_at,
            after: Vec::new(),
            tail: events[split..].to_vec(),
            journaled: 0,
            journal_read: false,
            check_fees: None,
        })
    }

    /// What the store holds from the day of the base's newest block to the
    /// newest day stored. Not to today's date: just after midnight the day
    /// that has begun is not stored until its first final block is.
    fn read_stored(&self, root: &Path, chain: &str) -> Result<Vec<TimedEvent>> {
        let from = self.read_from();
        let to = run_cmd::stored_end(root, chain, self.setup.pool)?.max(from);
        Ok(read_events(root, chain, self.setup.pool, from, to)?)
    }

    /// The first day a step reads: that of the newest event the base was
    /// fed, whose day may hold events past it, or the snapshot's before it
    /// was fed any. Not the window's first day: for a run whose window
    /// opens after the base's newest event, that skipped the rest of the
    /// event's day (the band runs at 00:12 UTC on 2 December 2026, whose
    /// replica then refused the new day's first swap) or asked for a day
    /// not stored yet (the same runs queued the evening before).
    fn read_from(&self) -> Day {
        self.base_time
            .map_or(self.setup.history.snapshot.day, Day::of_time)
    }

    /// The last day of the window the tables show, with the head's newest
    /// event at `time`: its day, or the window's first day while the
    /// window has not opened.
    fn window_to(&self, time: u64) -> String {
        Day::of_time(time.max(self.setup.settings.trade_from)).to_string()
    }

    /// Takes in what the store holds now: events after the base up to
    /// `final_block` go to the base, the rest replace the tail.
    fn advance(&mut self, stored: Vec<TimedEvent>, final_block: u64) -> Result<()> {
        let fresh: Vec<TimedEvent> = stored
            .into_iter()
            .filter(|e| position(e) > self.base_at)
            .collect();
        let split = fresh.partition_point(|e| e.block <= final_block);
        let (now_final, tail) = fresh.split_at(split);
        feed(&mut self.base, now_final)?;
        if let Some(last) = now_final.last() {
            self.base_at = position(last);
            self.base_time = Some(last.time);
        }
        self.after.extend_from_slice(now_final);
        self.tail = tail.to_vec();
        self.check_fees = None;
        Ok(())
    }

    /// The run as it stands at the head: a copy of the base fed the tail.
    fn head(&self) -> Result<Stream<'a>> {
        let mut head = self.base.clone();
        feed(&mut head, &self.tail)?;
        Ok(head)
    }

    /// Every event the run has seen, stored history first.
    fn all_events(&self) -> Vec<TimedEvent> {
        let mut all = self.setup.history.events.clone();
        let stored_final = all.partition_point(|e| position(e) <= self.start_at);
        all.truncate(stored_final);
        all.extend(self.after.iter().cloned());
        all.extend(self.tail.iter().cloned());
        all
    }

    /// Reads the gas of every block the run has seen, for the next check.
    /// The caller holds the store's lock and has just read the events.
    fn read_check_fees(&mut self, root: &Path, chain: &str) -> Result<()> {
        let all = self.all_events();
        let settings = &self.setup.settings;
        self.check_fees = Some(run_cmd::block_fees(
            &self.setup.config,
            root,
            chain,
            &all,
            settings,
            Day::of_time(settings.trade_from),
            &mut run_cmd::FeeCache::new(),
        )?);
        Ok(())
    }

    /// Whether the run equals a replay of everything it has seen, with the
    /// gas prices read with those events.
    fn check(&self, head: &Output) -> Result<bool> {
        let fees = self.check_fees.clone().ok_or_else(|| {
            anyhow!("the replay check's gas prices were not read with its events")
        })?;
        let all = self.all_events();
        let mut settings = self.setup.settings.clone();
        settings.block_fees = fees;
        let replay = engine::run(self.setup.history.snapshot.state.clone(), &all, &settings)?;
        Ok(&replay == head)
    }

    /// Appends the base's new steps to the journal: those it does not hold
    /// yet, so a run set up again writes nothing twice.
    fn journal(&mut self, folder: &Path) -> Result<usize> {
        let path = folder.join(format!("{}.steps.jsonl", self.setup.info.run_id));
        let steps = self.base.steps();
        if !self.journal_read {
            self.journaled = already_journaled(&path, steps)?;
            self.journal_read = true;
        }
        let new = &steps[self.journaled.min(steps.len())..];
        if new.is_empty() {
            return Ok(0);
        }
        std::fs::create_dir_all(folder)
            .with_context(|| format!("creating {}", folder.display()))?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        for record in new {
            writeln!(file, "{}", serde_json::to_string(record)?)?;
        }
        file.sync_all()?;
        self.journaled = steps.len();
        Ok(new.len())
    }
}

/// How many of `steps`, from the first, a journal written before holds.
/// Before 29 November 2026 a run set up again wrote its steps a second
/// time, so a step may be in it twice.
fn already_journaled(path: &Path, steps: &[lpbot_core::StepRecord]) -> Result<usize> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut held = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let record: lpbot_core::StepRecord = serde_json::from_str(line).with_context(|| {
            format!(
                "{} line {} is not a step record; move the file aside and the run journals \
                 its steps again from the first",
                path.display(),
                n + 1
            )
        })?;
        held.push(record);
    }
    Ok(steps.iter().take_while(|step| held.contains(step)).count())
}

/// When each agent's decisions file last changed, to set its run up again.
fn decisions_stamp(setups: &[RunSetup]) -> Vec<Option<(SystemTime, u64)>> {
    setups
        .iter()
        .map(|s| {
            let who = crate::agent_log::identity(&s.strategy).ok().flatten()?;
            let meta = std::fs::metadata(&who.decisions).ok()?;
            Some((meta.modified().ok()?, meta.len()))
        })
        .collect()
}

/// One run for each pool the runs trade, in order: what has to be caught
/// up. Runs that name no pool are each their own.
fn one_per_pool(runs: &[ResolvedRun]) -> Result<Vec<&ResolvedRun>> {
    let mut seen = Vec::new();
    let mut chosen = Vec::new();
    for run in runs {
        let pool = match run.config.strategies.first() {
            Some(strategy) => run_cmd::named_pool(strategy)?,
            None => None,
        };
        if pool.is_none() || !seen.contains(&pool) {
            seen.push(pool);
            chosen.push(run);
        }
    }
    Ok(chosen)
}

/// Brings every pool the runs trade to the head, once each, and returns
/// the finalized block. The caller holds the store's lock (shared with the
/// agents' catch-up and the history jobs) from here until it has read what
/// it needs: a history job run in between may store less past the
/// finalized block than this did.
fn catch_up(args: &PaperArgs<'_>) -> Result<u64> {
    let mut final_block = u64::MAX;
    for run in one_per_pool(args.runs)? {
        let synced = sync(run, args.root, args.chain, args.rpc)
            .with_context(|| format!("catching up {}", run.run_id))?;
        final_block = final_block.min(synced.final_block);
    }
    Ok(final_block)
}

/// What brings the runs' pools to the head and returns the finalized
/// block: `catch_up`, or a test's stand-in for the node.
type CatchUp<'f> = dyn Fn(&PaperArgs<'_>) -> Result<u64> + 'f;

/// How often a run that waits for the node says so again.
const REMIND: u64 = 600;

/// Whether `error` is the node's doing: it could not be reached, it
/// refused a request, or its answers did not fit together. Reth does all
/// three while it catches up after an outage or restarts, and they pass by
/// themselves. On 17 December 2026 every paper run on the node ended on a
/// refusal, minutes after the internet came back (`the node refused
/// eth_getLogs: block meta not found for block #26649600`). A failure of
/// the store, the experiment or the replay is not the node's, and neither
/// is an answer that cannot be decoded.
fn from_the_node(error: &anyhow::Error) -> bool {
    fn asked(error: &ChainError) -> bool {
        matches!(error, ChainError::Rpc(_) | ChainError::ShortReturn { .. })
    }
    // The node's errors are wrapped transparently on their way up, so they
    // are looked for inside the wrappers, not only as causes.
    error.chain().any(|cause| {
        if cause.downcast_ref::<RpcError>().is_some() {
            return true;
        }
        if let Some(error) = cause.downcast_ref::<ChainError>() {
            return asked(error);
        }
        match cause.downcast_ref::<BackfillError>() {
            Some(BackfillError::Chain(error) | BackfillError::Snapshot { source: error, .. }) => {
                asked(error)
            }
            Some(BackfillError::Inconsistent(_)) => true,
            Some(BackfillError::Store(_) | BackfillError::BeforeChain { .. }) | None => false,
        }
    })
}

/// Runs `attempt` until it works. A failure that is the node's
/// (`from_the_node`) is waited out: `pause` is called with `every` and the
/// attempt made again; any other failure is returned at once. `say` gets a
/// line when the waiting starts, one every `REMIND` seconds of `clock`
/// while it lasts, and one when the node can be followed again.
fn wait_out<T>(
    every: Duration,
    mut attempt: impl FnMut() -> Result<T>,
    mut pause: impl FnMut(Duration),
    clock: impl Fn() -> u64,
    mut say: impl FnMut(String),
) -> Result<T> {
    // Since when it waits, and when it last said so.
    let mut waiting: Option<(u64, u64)> = None;
    loop {
        match attempt() {
            Ok(value) => {
                if let Some((since, _)) = waiting {
                    say(format!(
                        "the node can be followed again after {}; carrying on",
                        span(clock().saturating_sub(since))
                    ));
                }
                return Ok(value);
            }
            Err(error) if from_the_node(&error) => {
                let now = clock();
                match &mut waiting {
                    None => {
                        say(format!(
                            "the node cannot be followed: {error:#}. The runs see no new block \
                             until it can; trying again every {}",
                            span(every.as_secs())
                        ));
                        waiting = Some((now, now));
                    }
                    Some((since, said)) if now.saturating_sub(*said) >= REMIND => {
                        say(format!(
                            "still waiting for the node, {} now: {error:#}",
                            span(now.saturating_sub(*since))
                        ));
                        *said = now;
                    }
                    Some(_) => {}
                }
                pause(every);
            }
            Err(error) => return Err(error),
        }
    }
}

/// A catch-up under the store's lock, which comes back held for the reads
/// that follow it. With `wait`, a failure that is the node's is waited out
/// (`wait_out`), the lock given back meanwhile: other jobs go on, and a
/// node that is down does not end the run. The lines it prints start with
/// `note:`, not with the time, so the longest gap between a log's stamped
/// lines still says how long the run saw no new block.
fn caught_up(args: &PaperArgs<'_>, catch_up: &CatchUp<'_>, wait: bool) -> Result<(File, u64)> {
    let attempt = || {
        let operations = agent_lock::lake(args.root)?;
        let final_block = catch_up(args)?;
        Ok((operations, final_block))
    };
    if !wait {
        return attempt();
    }
    wait_out(args.every, attempt, std::thread::sleep, now, |line| {
        println!("note: {} {line}", stamp_text())
    })
}

/// Follows the runs at the head until stopped, or for `args.steps` steps.
pub fn follow(args: &mut PaperArgs<'_>) -> Result<()> {
    follow_with(args, &catch_up)
}

fn follow_with(args: &mut PaperArgs<'_>, catch_up: &CatchUp<'_>) -> Result<()> {
    let mut steps_done = 0u32;
    // The first catch-up of a start never waits: a wrong endpoint, or a
    // node that is not there, is said at once.
    let mut started = false;
    loop {
        // Set up: the stored history as it is, every run from its start.
        let (operations, final_block) = caught_up(args, catch_up, started && args.wait_for_node)?;
        started = true;
        let mut setups = Vec::new();
        {
            let mut caches = Caches::default();
            for run in args.runs {
                let mut ready = setup(run, args.root, args.chain, &mut caches, "paper")?;
                if !ready.open {
                    return Err(anyhow!(
                        "run {} has a window with a last day; paper follows forward runs, \
                         whose window is `to: open`",
                        run.run_id
                    ));
                }
                // A paper run trades on past its first day's end.
                ready.settings.trade_to = u64::MAX;
                setups.push(ready);
            }
        }
        let stamp = decisions_stamp(&setups);
        let mut papers = setups
            .iter()
            .map(|s| Paper::start(s, final_block))
            .collect::<Result<Vec<_>>>()?;
        let check_every = args.check_every.max(1);
        if check_every == 1 {
            for paper in &mut papers {
                paper.read_check_fees(args.root, args.chain)?;
            }
        }
        drop(operations);
        println!(
            "{} following {} run(s) from block {final_block} (finalized)",
            stamp_text(),
            papers.len()
        );
        let mut since_check = 0u32;
        loop {
            since_check += 1;
            let checking = since_check >= check_every;
            if checking {
                since_check = 0;
            }
            for paper in &mut papers {
                let head = paper.head()?;
                if let Some(hook) = args.on_head.as_mut() {
                    hook(paper.setup, &head)?;
                }
                let (time, block) = head.last();
                let out = head.finish()?;
                let mut info = paper.setup.info.clone();
                info.window_to = paper.window_to(time);
                write_run(args.results, &info, &out, &paper.setup.rank_rows)?;
                let journaled = paper.journal(args.journal)?;
                let check = if checking {
                    if paper.check(&out)? {
                        "; equals the replay".to_string()
                    } else {
                        "; DIFFERS from the replay of the same blocks".to_string()
                    }
                } else {
                    String::new()
                };
                println!(
                    "{} {} block {block}: {:+.3}% in {}, {} campaign(s){}{}{}",
                    stamp_text(),
                    info.run_id,
                    out.summary.result_pct,
                    info.value_token,
                    out.summary.campaigns,
                    if journaled > 0 {
                        format!(", {journaled} new step(s) in the journal")
                    } else {
                        String::new()
                    },
                    if paper.base.stopped() {
                        ", waiting for the agent's decision"
                    } else {
                        ""
                    },
                    check
                );
            }
            match args.pause.state() {
                State::Running => {}
                State::Paused(why) | State::Exiting(why) => println!(
                    "{} the pause flag is set ({why}); a paper run is not changed by it",
                    stamp_text()
                ),
            }
            steps_done += 1;
            if args.steps.is_some_and(|steps| steps_done >= steps) {
                return Ok(());
            }
            std::thread::sleep(args.every);
            if decisions_stamp(&setups) != stamp {
                println!(
                    "{} an agent decided: setting the runs up again",
                    stamp_text()
                );
                break;
            }
            // One hold of the lock from the catch-up to the last read.
            let (operations, final_block) = caught_up(args, catch_up, args.wait_for_node)?;
            let next_checks = since_check + 1 >= check_every;
            for paper in &mut papers {
                let stored = paper.read_stored(args.root, args.chain)?;
                // The gas of the blocks just stored, before they are fed.
                let from = paper.read_from();
                if let Some(fees) = run_cmd::block_fees(
                    &paper.setup.config,
                    args.root,
                    args.chain,
                    &stored,
                    &paper.setup.settings,
                    from,
                    &mut run_cmd::FeeCache::new(),
                )? {
                    paper.base.set_block_fees(fees);
                }
                paper.advance(stored, final_block)?;
                if next_checks {
                    paper.read_check_fees(args.root, args.chain)?;
                }
            }
            drop(operations);
        }
    }
}

fn stamp_text() -> String {
    let t = now();
    let day = Day::of_time(t);
    let s = t % 86_400;
    format!("{day}T{:02}:{:02}:{:02}Z", s / 3_600, s / 60 % 60, s % 60)
}

/// Where a paper experiment's journal of steps is kept.
pub fn journal_dir(root_data: &Path, experiment: &str) -> PathBuf {
    root_data.join("paper").join(experiment)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_cmd::tests::demo;

    #[test]
    fn a_paper_run_fed_its_blocks_as_they_become_final_equals_the_replay() {
        let (root, mut runs, _) = demo("paper", 12);
        let lake = root.join("lake");
        let run = &mut runs[0];
        run.config.window.as_mut().unwrap().to = "open".into();
        let mut ready = setup(run, &lake, "ethereum", &mut Caches::default(), "paper").unwrap();
        assert!(ready.open);
        ready.settings.trade_to = u64::MAX;
        let events = ready.history.events.clone();
        let replay = engine::run(
            ready.history.snapshot.state.clone(),
            &events,
            &ready.settings,
        )
        .unwrap();
        assert!(!replay.steps.is_empty(), "the demo run trades");

        // Half the blocks are final at the start; the rest is the tail.
        let middle = events[events.len() / 2].block;
        let mut paper = Paper::start(&ready, middle).unwrap();
        assert!(paper.tail.iter().all(|e| e.block > middle));
        assert_eq!(paper.head().unwrap().finish().unwrap(), replay);
        paper.read_check_fees(&lake, "ethereum").unwrap();
        assert!(paper.check(&replay).unwrap());

        // A step later a few more blocks are final, the rest still tail;
        // then all of them. The store is read whole each time.
        let later = events[events.len() * 3 / 4].block;
        paper.advance(events.clone(), later).unwrap();
        assert!(paper
            .after
            .iter()
            .all(|e| e.block > middle && e.block <= later));
        assert_eq!(paper.head().unwrap().finish().unwrap(), replay);
        paper.advance(events.clone(), u64::MAX).unwrap();
        assert!(paper.tail.is_empty());
        assert_eq!(paper.all_events(), events);
        assert_eq!(paper.base.clone().finish().unwrap(), replay);
        paper.read_check_fees(&lake, "ethereum").unwrap();
        assert!(paper.check(&replay).unwrap());

        // The journal holds the final steps once, however often it is
        // written.
        let journal = root.join("journal");
        let written = paper.journal(&journal).unwrap();
        assert_eq!(written, paper.base.steps().len());
        assert_eq!(paper.journal(&journal).unwrap(), 0);
        let path = journal.join(format!("{}.steps.jsonl", ready.info.run_id));
        let lines = std::fs::read_to_string(path).unwrap();
        assert_eq!(lines.lines().count(), written);
        let first: lpbot_core::StepRecord =
            serde_json::from_str(lines.lines().next().unwrap()).unwrap();
        assert_eq!(first, replay.steps[0]);

        // Set up again (a restart, or the agent decided): nothing is
        // written twice, nor after a journal that holds a step twice, as the
        // node's did on 29 November 2026.
        let mut again = Paper::start(&ready, u64::MAX).unwrap();
        assert_eq!(again.journal(&journal).unwrap(), 0);
        let path = journal.join(format!("{}.steps.jsonl", ready.info.run_id));
        let doubled = format!("{lines}{lines}");
        std::fs::write(&path, &doubled).unwrap();
        let mut third = Paper::start(&ready, u64::MAX).unwrap();
        assert_eq!(third.journal(&journal).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), doubled);
        // A journal that holds only the first step gets the rest.
        let one = format!("{}\n", lines.lines().next().unwrap());
        std::fs::write(&path, &one).unwrap();
        let mut fourth = Paper::start(&ready, u64::MAX).unwrap();
        assert_eq!(fourth.journal(&journal).unwrap(), written - 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), lines);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// With `sim.fill: block_end` an action is carried out when its block
    /// ends, which a stream learns from the follower and a replay from the
    /// next block's first event: a paper run still equals the replay,
    /// wherever the final block and the head fall.
    #[test]
    fn a_paper_run_filled_after_each_blocks_events_equals_the_replay() {
        let (root, mut runs, _) = demo("paper-fill", 12);
        let lake = root.join("lake");
        let run = &mut runs[0];
        run.config.window.as_mut().unwrap().to = "open".into();
        let setup_of = |run: &ResolvedRun| {
            let mut ready = setup(run, &lake, "ethereum", &mut Caches::default(), "paper").unwrap();
            ready.settings.trade_to = u64::MAX;
            ready
        };
        let before = setup_of(run);
        let after = crate::run_cmd::tests::with_sim(run, "fill", "block_end".into());
        let ready = setup_of(&after);
        assert_eq!(ready.settings.fill, engine::Fill::BlockEnd);
        let events = ready.history.events.clone();
        let replay_of = |ready: &RunSetup| {
            engine::run(
                ready.history.snapshot.state.clone(),
                &events,
                &ready.settings,
            )
            .unwrap()
        };
        let replay = replay_of(&ready);
        assert!(!replay.steps.is_empty(), "the demo run trades");
        assert_ne!(replay.steps, replay_of(&before).steps, "the fills differ");

        // The final block and the head at several places: on a block an
        // action lands in, the one before it and the one after it.
        let landed: Vec<u64> = replay.steps.iter().map(|step| step.block).collect();
        let mut cuts = vec![events[events.len() / 2].block];
        for block in landed.iter().take(3) {
            cuts.extend([block - 1, *block, block + 1]);
        }
        for cut in cuts {
            let mut paper = Paper::start(&ready, cut).unwrap();
            assert!(paper.tail.iter().all(|e| e.block > cut));
            assert_eq!(paper.head().unwrap().finish().unwrap(), replay, "{cut}");
            paper.read_check_fees(&lake, "ethereum").unwrap();
            assert!(paper.check(&replay).unwrap(), "{cut}");
            // The steps the base journals are the replay's, in order.
            let base = paper.base.steps();
            assert_eq!(base, &replay.steps[..base.len()], "{cut}");
            assert!(base.iter().all(|step| step.block <= cut), "{cut}");

            paper.advance(events.clone(), u64::MAX).unwrap();
            assert_eq!(paper.all_events(), events);
            assert_eq!(paper.base.clone().finish().unwrap(), replay, "{cut}");
            paper.read_check_fees(&lake, "ethereum").unwrap();
            assert!(paper.check(&replay).unwrap(), "{cut}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    /// On the node a paper run stopped at 04:43 UTC on 29 November 2026:
    /// the weekly history job rewrote the gas of the blocks past the
    /// finalized one between the step that read the events and the check
    /// that read their gas. The check now uses the gas read with them.
    #[test]
    fn the_check_uses_the_gas_read_with_its_events_whatever_the_store_holds_later() {
        let (root, mut runs, _) = demo("paper-gas", 12);
        let lake = root.join("lake");
        let run = &mut runs[0];
        run.config.window.as_mut().unwrap().to = "open".into();
        let mut ready = setup(run, &lake, "ethereum", &mut Caches::default(), "paper").unwrap();
        ready.settings.trade_to = u64::MAX;
        assert!(run_cmd::gas_from_chain(&ready.config).unwrap());
        let events = ready.history.events.clone();
        let middle = events[events.len() / 2].block;
        let mut paper = Paper::start(&ready, middle).unwrap();
        let head = paper.head().unwrap().finish().unwrap();

        // Not read with the events: refused, not read on its own.
        assert!(paper.check(&head).is_err());
        paper.read_check_fees(&lake, "ethereum").unwrap();
        // The gas store loses blocks, as when the partial chunk is
        // rewritten to end at the finalized block.
        std::fs::remove_dir_all(lake.join("gas")).unwrap();
        assert!(paper.check(&head).unwrap());

        // New events make the gas read stale: it must be read again.
        paper.advance(events.clone(), u64::MAX).unwrap();
        assert!(paper.check(&head).is_err());
        assert!(paper.read_check_fees(&lake, "ethereum").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The other paper run stopped at 23:59:57 UTC on 28 November 2026: it
    /// read the stored days up to today's date, a second after midnight,
    /// before the new day had a stored block. A step reads up to the newest
    /// stored day, which is the demo's, ten months before today.
    #[test]
    fn a_step_reads_to_the_newest_stored_day_not_to_todays_date() {
        let (root, mut runs, _) = demo("paper-day", 12);
        let lake = root.join("lake");
        let run = &mut runs[0];
        run.config.window.as_mut().unwrap().to = "open".into();
        let mut ready = setup(run, &lake, "ethereum", &mut Caches::default(), "paper").unwrap();
        ready.settings.trade_to = u64::MAX;
        let events = ready.history.events.clone();
        let last_day = run_cmd::stored_end(&lake, "ethereum", ready.pool).unwrap();
        assert!(
            last_day < Day::of_time(now()),
            "the demo's days are in the past"
        );

        let middle = events[events.len() / 2].block;
        let paper = Paper::start(&ready, middle).unwrap();
        let stored = paper.read_stored(&lake, "ethereum").unwrap();
        assert!(!stored.is_empty());
        assert_eq!(stored.last(), events.last());
        let from = paper.read_from();
        assert!(read_events(&lake, "ethereum", ready.pool, from, Day::of_time(now())).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The band runs stopped at 00:12 UTC on 2 December 2026, set up ten
    /// minutes after midnight with a window from that day: the finalized
    /// block was still on 1 December, and the step read only from the
    /// window's first day, so the rest of 1 December never reached the
    /// base and the replica refused the new day's first swap. A step reads
    /// from the day of the base's newest event.
    #[test]
    fn a_run_whose_window_opens_after_its_final_block_reads_the_rest_of_that_day() {
        let (root, mut runs, _) = demo("paper-boundary", 12);
        let lake = root.join("lake");
        let run = &mut runs[0];
        let window = run.config.window.as_mut().unwrap();
        window.from = "2026-01-08".into();
        window.to = "open".into();
        let mut ready = setup(run, &lake, "ethereum", &mut Caches::default(), "paper").unwrap();
        ready.settings.trade_to = u64::MAX;
        let events = ready.history.events.clone();
        let replay = engine::run(
            ready.history.snapshot.state.clone(),
            &events,
            &ready.settings,
        )
        .unwrap();
        assert!(!replay.steps.is_empty(), "the demo run trades");

        // Final up to the middle of the day before the window.
        let eve: Vec<&TimedEvent> = events
            .iter()
            .filter(|e| Day::of_time(e.time) == day("2026-01-07"))
            .collect();
        let final_block = eve[eve.len() / 2].block;
        assert!(eve.last().unwrap().block > final_block);
        let mut paper = Paper::start(&ready, final_block).unwrap();
        assert_eq!(paper.read_from(), day("2026-01-07"));
        let stored = paper.read_stored(&lake, "ethereum").unwrap();
        assert!(stored
            .iter()
            .any(|e| e.block > final_block && Day::of_time(e.time) == day("2026-01-07")));
        paper.advance(stored, u64::MAX).unwrap();
        assert_eq!(paper.all_events(), events);
        assert_eq!(paper.base.clone().finish().unwrap(), replay);
        paper.read_check_fees(&lake, "ethereum").unwrap();
        assert!(paper.check(&replay).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The band runs, queued on 1 December 2026 for a window from 2
    /// December, stopped at their first step: it asked the store for 2
    /// December, not stored yet. A run whose window opens after the newest
    /// stored day follows the pool until it opens, and its tables show the
    /// window from its first day, not ending before it.
    #[test]
    fn a_run_whose_window_opens_after_the_newest_stored_day_follows_until_it_opens() {
        let (root, mut runs, _) = demo("paper-early", 12);
        let lake = root.join("lake");
        let run = &mut runs[0];
        let window = run.config.window.as_mut().unwrap();
        window.from = "2026-01-13".into();
        window.to = "open".into();
        let mut ready = setup(run, &lake, "ethereum", &mut Caches::default(), "paper").unwrap();
        assert_eq!(
            run_cmd::stored_end(&lake, "ethereum", ready.pool).unwrap(),
            day("2026-01-12")
        );
        ready.settings.trade_to = u64::MAX;
        let events = ready.history.events.clone();
        let replay = engine::run(
            ready.history.snapshot.state.clone(),
            &events,
            &ready.settings,
        )
        .unwrap();

        let middle = events[events.len() / 2].block;
        let mut paper = Paper::start(&ready, middle).unwrap();
        let stored = paper.read_stored(&lake, "ethereum").unwrap();
        paper.advance(stored, u64::MAX).unwrap();
        let head = paper.head().unwrap();
        let (time, _) = head.last();
        assert!(Day::of_time(time) < day("2026-01-13"));
        assert_eq!(paper.window_to(time), "2026-01-13");
        let out = head.finish().unwrap();
        assert_eq!(out, replay);
        assert!(out.steps.is_empty(), "nothing is traded before the window");
        paper.read_check_fees(&lake, "ethereum").unwrap();
        assert!(paper.check(&out).unwrap());
        // Once trading has begun, the window ends on the newest block's day.
        assert_eq!(
            paper.window_to(ready.settings.trade_from + 3 * 86_400),
            "2026-01-16"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    fn day(text: &str) -> Day {
        text.parse().unwrap()
    }

    #[test]
    fn each_pool_is_caught_up_once_however_many_runs_trade_it() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let runs = lpbot_core::resolve_experiment(
            &repo.join("experiments/forward-regime-usdc.yml"),
            &lpbot_core::RunOverrides::default(),
        )
        .unwrap();
        assert_eq!(runs.len(), 14);
        let chosen = one_per_pool(&runs).unwrap();
        assert_eq!(chosen.len(), 2, "two pools, seven regimes each");
        let pools: Vec<_> = chosen
            .iter()
            .map(|r| run_cmd::named_pool(&r.config.strategies[0]).unwrap())
            .collect();
        assert_ne!(pools[0], pools[1]);
    }

    /// What ended every paper run on the node on 17 December 2026, as the
    /// catch-up returned it.
    fn refused() -> anyhow::Error {
        anyhow::Error::from(BackfillError::Chain(ChainError::Rpc(RpcError::Rpc {
            method: "eth_getLogs".into(),
            code: -32603,
            message: "block meta not found for block #26649600".into(),
        })))
        .context("catching up forward-dip-usdc-000")
    }

    fn unreachable() -> RpcError {
        RpcError::Transport {
            url: "http://127.0.0.1:8545".into(),
            reason: "connection refused".into(),
        }
    }

    #[test]
    fn a_failure_is_the_nodes_when_it_did_not_answer_refused_or_answered_out_of_step() {
        let short = || ChainError::ShortReturn {
            what: "slot0",
            expected: 224,
            got: 0,
        };
        let nodes: Vec<anyhow::Error> = vec![
            refused(),
            unreachable().into(),
            anyhow::Error::from(unreachable()).context("is the node running? Try `make status`"),
            ChainError::Rpc(RpcError::BadResponse {
                method: "eth_feeHistory".into(),
                reason: "no result".into(),
            })
            .into(),
            short().into(),
            BackfillError::Chain(short()).into(),
            BackfillError::Snapshot {
                block: 26_649_058,
                source: ChainError::Rpc(unreachable()),
            }
            .into(),
            BackfillError::Inconsistent("asked the time of 3 blocks, got 2".into()).into(),
        ];
        for error in &nodes {
            assert!(from_the_node(error), "{error:#}");
        }
        let replay = || ChainError::Replay {
            block: 26_538_708,
            log_index: 3,
            reason: "replay mismatch".into(),
        };
        let others: Vec<anyhow::Error> = vec![
            anyhow!("pool 0x88e6 has no snapshot stored on or before 2026-12-01"),
            anyhow!("no events stored").context("catching up forward-dip-usdc-000"),
            replay().into(),
            ChainError::ValueOutOfRange { what: "tick" }.into(),
            ChainError::BadLog {
                block: 1,
                log_index: 0,
                reason: "three topics".into(),
            }
            .into(),
            BackfillError::Chain(replay()).into(),
            BackfillError::Snapshot {
                block: 1,
                source: replay(),
            }
            .into(),
            BackfillError::BeforeChain {
                day: day("2015-01-01"),
            }
            .into(),
            BackfillError::Store(lpbot_data::store::StoreError::BadFile {
                path: "events.parquet".into(),
                reason: "no block column".into(),
            })
            .into(),
        ];
        for error in &others {
            assert!(!from_the_node(error), "{error:#}");
        }
    }

    #[test]
    fn a_node_that_fails_is_waited_out_and_said_at_the_start_now_and_then_and_at_the_end() {
        use std::cell::{Cell, RefCell};
        let every = Duration::from_secs(60);
        let time = Cell::new(1_000u64);
        let tries = Cell::new(0u32);
        let pauses = Cell::new(0u32);
        let lines = RefCell::new(Vec::new());
        // Twenty-five minutes of a node that refuses, then one that answers.
        let got = wait_out(
            every,
            || {
                tries.set(tries.get() + 1);
                if tries.get() <= 25 {
                    Err(refused())
                } else {
                    Ok(26_650_559u64)
                }
            },
            |pause| {
                assert_eq!(pause, every);
                pauses.set(pauses.get() + 1);
                time.set(time.get() + pause.as_secs());
            },
            || time.get(),
            |line| lines.borrow_mut().push(line),
        )
        .unwrap();
        assert_eq!(got, 26_650_559);
        assert_eq!((tries.get(), pauses.get()), (26, 25));
        let lines = lines.into_inner();
        assert_eq!(lines.len(), 4, "{lines:#?}");
        assert!(
            lines[0].starts_with("the node cannot be followed: catching up forward-dip-usdc-000")
                && lines[0].contains("block meta not found for block #26649600")
                && lines[0].ends_with("trying again every 60 s"),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].starts_with("still waiting for the node, 10 min now: "),
            "{}",
            lines[1]
        );
        assert!(
            lines[2].starts_with("still waiting for the node, 20 min now: "),
            "{}",
            lines[2]
        );
        assert_eq!(
            lines[3],
            "the node can be followed again after 25 min; carrying on"
        );

        // A node that answers is not mentioned, and what is not the node's
        // is returned at once.
        let said = Cell::new(0u32);
        let quiet = wait_out(
            every,
            || Ok(7u64),
            |_| panic!("nothing to wait for"),
            || 0,
            |_| said.set(said.get() + 1),
        );
        assert_eq!((quiet.unwrap(), said.get()), (7, 0));
        let failed = wait_out(
            every,
            || -> Result<u64> { Err(anyhow!("no events stored for pool 0x88e6 on 2026-12-18")) },
            |_| panic!("a store's failure is not waited for"),
            || 0,
            |_| said.set(said.get() + 1),
        );
        assert!(failed.unwrap_err().to_string().contains("no events stored"));
        assert_eq!(said.get(), 0);
        // A node that fails, then a store that does: the wait ends there.
        let tries = Cell::new(0u32);
        let failed = wait_out(
            every,
            || -> Result<u64> {
                tries.set(tries.get() + 1);
                if tries.get() == 1 {
                    Err(refused())
                } else {
                    Err(anyhow!("no gas prices are stored for blocks 5 to 9"))
                }
            },
            |_| {},
            || 0,
            |_| {},
        );
        assert!(failed.unwrap_err().to_string().contains("no gas prices"));
        assert_eq!(tries.get(), 2);
    }

    /// The loop itself for three steps on the demo history, with a
    /// stand-in for the node: its catch-ups answer with the block that is
    /// final by then, or fail. Returns how the run ended and how many
    /// steps its journal holds: those of the final blocks it took in.
    fn followed(label: &str, wait_for_node: bool, catch_up: &CatchUp<'_>) -> (Result<()>, usize) {
        let (root, mut runs, _) = demo(label, 12);
        runs.truncate(1);
        runs[0].config.window.as_mut().unwrap().to = "open".into();
        let lake = root.join("lake");
        let results = root.join("results");
        let journal = root.join("journal");
        let pause = PauseFlag::new(root.join("pause.json"));
        let outcome = follow_with(
            &mut PaperArgs {
                runs: &runs,
                root: &lake,
                results: &results,
                journal: &journal,
                chain: "ethereum",
                rpc: None,
                every: Duration::from_millis(1),
                check_every: 1,
                steps: Some(3),
                pause: &pause,
                wait_for_node,
                on_head: None,
            },
            catch_up,
        );
        let path = journal.join(format!("{}.steps.jsonl", runs[0].run_id));
        let journaled = std::fs::read_to_string(path).map_or(0, |text| text.lines().count());
        std::fs::remove_dir_all(root).unwrap();
        (outcome, journaled)
    }

    /// A node with no block final at the set-up, that refuses the first
    /// step's catch-up as Reth did on 17 December 2026, and then has every
    /// block final.
    fn refuses_once(calls: &std::cell::Cell<u32>) -> Result<u64> {
        calls.set(calls.get() + 1);
        match calls.get() {
            1 => Ok(0),
            2 => Err(refused()),
            _ => Ok(u64::MAX),
        }
    }

    #[test]
    fn a_step_waits_for_a_node_that_refuses_and_the_run_carries_on() {
        let calls = std::cell::Cell::new(0u32);
        let (outcome, journaled) = followed("paper-node-waits", true, &|_| refuses_once(&calls));
        outcome.unwrap();
        // One catch-up for the set-up and one after each of the first two
        // steps, and the one that failed tried again.
        assert_eq!(calls.get(), 4);
        // The blocks that became final while it waited were taken in.
        assert!(journaled > 0);
    }

    #[test]
    fn a_node_error_still_ends_a_run_at_its_start_and_one_that_does_not_wait() {
        use std::cell::Cell;
        // At the start, a node that is not there is said at once.
        let calls = Cell::new(0u32);
        let (outcome, journaled) = followed("paper-node-start", true, &|_| {
            calls.set(calls.get() + 1);
            Err(anyhow::Error::from(unreachable()))
        });
        let error = format!("{:#}", outcome.unwrap_err());
        assert!(
            error.contains("cannot reach http://127.0.0.1:8545"),
            "{error}"
        );
        assert_eq!((calls.get(), journaled), (1, 0));

        // A run that does not wait (`lpbot live`) ends at the step, before
        // it took in a block.
        let calls = Cell::new(0u32);
        let (outcome, journaled) = followed("paper-node-live", false, &|_| refuses_once(&calls));
        let error = format!("{:#}", outcome.unwrap_err());
        assert!(error.contains("block meta not found"), "{error}");
        assert_eq!((calls.get(), journaled), (2, 0));

        // What is not the node's ends a run that waits, too.
        let calls = Cell::new(0u32);
        let (outcome, _) = followed("paper-node-store", true, &|_| {
            calls.set(calls.get() + 1);
            match calls.get() {
                2 => Err(anyhow!(
                    "pool 0x88e6 has no snapshot stored on or before 2026-01-02"
                )),
                _ => Ok(u64::MAX),
            }
        });
        let error = format!("{:#}", outcome.unwrap_err());
        assert!(error.contains("has no snapshot stored"), "{error}");
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn the_journal_folder_is_under_data_and_named_by_experiment() {
        assert_eq!(
            journal_dir(Path::new("data"), "forward-regime-usdc"),
            PathBuf::from("data/paper/forward-regime-usdc")
        );
    }
}
