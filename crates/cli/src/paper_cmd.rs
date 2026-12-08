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

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use lpbot_core::experiment::ResolvedRun;
use lpbot_data::day::Day;
use lpbot_data::gas::BlockFees;
use lpbot_data::lake::{read_events, TimedEvent};
use lpbot_risk::pause::{PauseFlag, State};
use lpbot_sim::engine::{self, Output, Stream};
use lpbot_sim::tables::write_run;

use crate::agent_cmd::sync;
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

/// Follows the runs at the head until stopped, or for `args.steps` steps.
pub fn follow(args: &mut PaperArgs<'_>) -> Result<()> {
    let mut steps_done = 0u32;
    loop {
        // Set up: the stored history as it is, every run from its start.
        let operations = agent_lock::lake(args.root)?;
        let final_block = catch_up(args)?;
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
            let operations = agent_lock::lake(args.root)?;
            let final_block = catch_up(args)?;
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

    #[test]
    fn the_journal_folder_is_under_data_and_named_by_experiment() {
        assert_eq!(
            journal_dir(Path::new("data"), "forward-regime-usdc"),
            PathBuf::from("data/paper/forward-regime-usdc")
        );
    }
}
