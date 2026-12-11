//! `lpbot run`: every run of an experiment file as a backtest on the stored
//! history, with the result tables written at the end.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use alloy_primitives::{Address, U256};
use anyhow::{anyhow, bail, Context, Result};
use lpbot_core::config::{Mode, StrategyConfig};
use lpbot_core::experiment::ResolvedRun;
use lpbot_core::{Config, Tick};
use lpbot_data::day::Day;
use lpbot_data::gas::{BlockFees, GasStore};
use lpbot_data::lake::{read_events, stored_pools, swaps, TimedEvent};
use lpbot_data::snapshot::{SnapshotStore, StoredSnapshot};
use lpbot_data::store::EventStore;
use lpbot_risk::LossLimit;
use lpbot_sim::agent::{AgentAction, AgentDecision, AgentPlan};
use lpbot_sim::engine::{
    self, decision_scores, Dollar, Fill, FollowSpan, GasModel, MoveDirection, Output, Place,
    Policy, RandomEntry, Regime, RoutePool, Settings, Shape, Token, UsdReference,
    DEFAULT_SIGNAL_STEP,
};
use lpbot_sim::tables::{write_run, PoolRankRow, RunInfo};
use lpbot_strategy::adaptive::{AdaptiveParams, Conditioning};
use lpbot_strategy::FixedRule;
use lpbot_venues::uniswap_v3::pool::{Pool, Replay};
use serde_yaml::Value;

use crate::chain_cmd::{chain_addresses, checked_address, Tokens};
use crate::pool_stats_cmd::Quote;
use crate::rank_cmd::{floors, rank_readings, reading_from_events, token_of};

const DAY: u64 = 86_400;
const RANK_DAYS: u32 = 7;

/// Reads `90s`, `30m`, `1h` or `7d` as seconds, and units combined from
/// the largest down, each at most once: `4h30m`, `1d12h`, `2h0m15s`.
pub fn parse_duration(text: &str) -> Option<u64> {
    let mut rest = text.trim();
    if rest.is_empty() {
        return None;
    }
    // The units in the order they may follow one another.
    const UNITS: [(char, u64); 4] = [('d', DAY), ('h', 3_600), ('m', 60), ('s', 1)];
    let mut next_unit = 0;
    let mut total: u64 = 0;
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit())?;
        if digits == 0 {
            return None;
        }
        let number: u64 = rest[..digits].parse().ok()?;
        let unit = rest[digits..].chars().next()?;
        let offset = UNITS[next_unit..].iter().position(|(u, _)| *u == unit)?;
        let seconds = UNITS[next_unit + offset].1;
        total = total.checked_add(number.checked_mul(seconds)?)?;
        next_unit += offset + 1;
        rest = &rest[digits + unit.len_utf8()..];
    }
    Some(total)
}

/// Follows a path of keys into a settings map.
fn lookup<'a>(map: &'a BTreeMap<String, Value>, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let mut value = map.get(*first)?;
    for key in rest {
        value = value.get(*key)?;
    }
    Some(value)
}

fn number(map: &BTreeMap<String, Value>, path: &[&str]) -> Option<f64> {
    lookup(map, path).and_then(Value::as_f64)
}

fn text(map: &BTreeMap<String, Value>, path: &[&str]) -> Option<String> {
    lookup(map, path)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// A wait that may be left out or null (`None`), or 0 (at once), or a
/// duration.
fn optional_wait(map: &BTreeMap<String, Value>, path: &[&str]) -> Result<Option<u64>> {
    match lookup(map, path) {
        Some(value) if value.as_f64() == Some(0.0) => Ok(Some(0)),
        Some(value) if value.as_str().and_then(parse_duration) == Some(0) => Ok(Some(0)),
        _ => optional_duration(map, path),
    }
}

/// A duration that may be left out or null: `None` then.
fn optional_duration(map: &BTreeMap<String, Value>, path: &[&str]) -> Result<Option<u64>> {
    match lookup(map, path) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => duration(map, path, 0).map(Some),
    }
}

fn duration(map: &BTreeMap<String, Value>, path: &[&str], default: u64) -> Result<u64> {
    match lookup(map, path) {
        None => Ok(default),
        Some(value) => value
            .as_str()
            .and_then(parse_duration)
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| {
                anyhow!(
                    "`{}` must be a duration such as 30m, 1h, 1h30m or 7d",
                    path.join(".")
                )
            }),
    }
}

/// Ticks a price move of `pct` percent spans, rounded. A move of 0 or
/// less, or not a number, is 0 ticks, which the engine refuses with the
/// setting's name.
pub fn pct_to_ticks(pct: f64) -> Tick {
    let ticks = (1.0 + pct / 100.0).ln() / 1.0001f64.ln();
    if ticks.is_finite() && ticks > 0.0 {
        ticks.round() as Tick
    } else {
        0
    }
}

/// The positions a run follows: `strategy.follow.file`, a file written by
/// `lpbot lp-positions`, cut to the run's pool and, with
/// `strategy.follow.owner`, to one owner; sorted by when they opened.
/// `None` without a file.
pub fn follow_spans(strategy: &StrategyConfig, pool: Address) -> Result<Option<Vec<FollowSpan>>> {
    let Some(file) = text(&strategy.extra, &["follow", "file"]) else {
        return Ok(None);
    };
    let owner = text(&strategy.extra, &["follow", "owner"])
        .map(|o| owner_address(&o))
        .transpose()?;
    let content = std::fs::read_to_string(&file).with_context(|| {
        format!("reading strategy.follow.file {file}; write it with `lpbot lp-positions`")
    })?;
    let spans = parse_follow(&content, pool, owner)
        .with_context(|| format!("strategy.follow.file {file}"))?;
    if spans.is_empty() {
        bail!(
            "strategy.follow.file {file} has no positions{} on the run's pool {pool:#x}; pick \
             the pool the provider trades, or another provider",
            owner.map(|o| format!(" of {o:#x}")).unwrap_or_default()
        );
    }
    Ok(Some(spans))
}

/// A followed owner's address: all lowercase, as `lpbot lp-positions`
/// writes it, or checksummed. A mixed case that fails its checksum is a
/// typo and refused.
pub fn owner_address(text: &str) -> Result<Address> {
    if text == text.to_lowercase() {
        text.parse()
            .map_err(|e| anyhow!("strategy.follow.owner `{text}` is not an address: {e}"))
    } else {
        checked_address("strategy.follow.owner", text)
    }
}

/// The decisions file of an agent run (`strategy.agent.decisions`), if the
/// strategy has one.
pub fn agent_file(strategy: &StrategyConfig) -> Option<String> {
    text(&strategy.extra, &["agent", "decisions"])
}

/// The agent mode's decisions, read from `strategy.agent.decisions`: one
/// JSON object a line, as `lpbot agent decide` writes them. A file not yet
/// written is a run with no decisions, which stops at its first look.
pub fn agent_plan(strategy: &StrategyConfig) -> Result<Option<AgentPlan>> {
    let Some(file) = agent_file(strategy) else {
        return Ok(None);
    };
    let content = match std::fs::read_to_string(&file) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(e).with_context(|| format!("reading strategy.agent.decisions {file}"))
        }
    };
    let decisions =
        parse_decisions(&content).with_context(|| format!("strategy.agent.decisions {file}"))?;
    Ok(Some(AgentPlan { decisions }))
}

/// Decisions, one JSON object a line: `look` (the look's time), `at` (the
/// time of the block it was shown at; optional), `action` (`stay_out`,
/// `hold`, `exit` or `enter`), `lower_pct` and `upper_pct` for an entry,
/// `next` (a duration) and `note`. Other keys, such as `decided` (when it
/// was written, by the wall clock), are kept for the record and not read.
pub fn parse_decisions(content: &str) -> Result<Vec<AgentDecision>> {
    let mut decisions = Vec::new();
    for (i, line) in content
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let row: serde_json::Value =
            serde_json::from_str(line).with_context(|| format!("line {} is not JSON", i + 1))?;
        let field = |name: &str| row.get(name);
        let look = field("look")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| anyhow!("line {}: `look` must be the look's time", i + 1))?;
        let next = field("next")
            .and_then(serde_json::Value::as_str)
            .and_then(parse_duration)
            .ok_or_else(|| anyhow!("line {}: `next` must be a duration such as 4h", i + 1))?;
        let pct = |name: &str| {
            field(name)
                .and_then(serde_json::Value::as_f64)
                .ok_or_else(|| anyhow!("line {}: an entry needs `{name}`, in percent", i + 1))
        };
        let action = match field("action").and_then(serde_json::Value::as_str) {
            Some("stay_out") => AgentAction::StayOut,
            Some("hold") => AgentAction::Hold,
            Some("exit") => AgentAction::Exit,
            Some("enter") => AgentAction::Enter {
                lower_pct: pct("lower_pct")?,
                upper_pct: pct("upper_pct")?,
            },
            other => bail!(
                "line {}: `action` is {other:?}; it must be stay_out, hold, exit or enter",
                i + 1
            ),
        };
        let at = match field("at") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(value.as_u64().ok_or_else(|| {
                anyhow!(
                    "line {}: `at` must be the time of the block the look was shown at",
                    i + 1
                )
            })?),
        };
        decisions.push(AgentDecision {
            look,
            at,
            action,
            next_look: next,
            note: field("note")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    }
    Ok(decisions)
}

/// The canonical due time of the look after `decisions`: the last one's
/// look (the block it was shown at, when recorded) plus its `next`, or the
/// window's `start` before the first decision. The supervisor counts
/// lateness from it, and an agent's inbox wait ends at it.
pub fn next_look_due(decisions: &[AgentDecision], start: u64) -> u64 {
    decisions.last().map_or(start, |d| {
        d.at.unwrap_or(d.look).saturating_add(d.next_look)
    })
}

/// A run's history and settings, read once, to be replayed: what `lpbot
/// agent next` replays at every step, and what `lpbot agent evaluate` runs
/// every alternative on, each with a plan of its own. Once it exists
/// nothing more is read from the store: a replay works on what is in
/// memory, so the store's lock is needed only while it is made.
pub struct Prepared {
    pub run_id: String,
    pub pool_name: String,
    pub settings: Settings,
    /// Whether the window is open at the end: a forward run.
    pub open: bool,
    /// The newest stored event the history holds, as block and time.
    pub newest: Option<(u64, u64)>,
    history: Arc<History>,
}

/// What the runs of one command share while they are prepared: a panel's
/// agents trade the same pool over the same window, so its history and its
/// gas prices are read once for all of them.
#[derive(Default)]
pub struct PreparedCache {
    histories: HashMap<(Address, Day, Day, u32), Arc<History>>,
    fees: FeeCache,
    shared: Shared,
}

impl Prepared {
    /// The run with these settings (the prepared ones, or a copy with
    /// another agent plan) on the prepared history.
    pub fn replay(&self, settings: &Settings) -> Result<engine::Output> {
        engine::run(
            self.history.snapshot.state.clone(),
            &self.history.events,
            settings,
        )
        .with_context(|| format!("run {} failed", self.run_id))
    }

    /// The history's events, in chain order.
    pub fn events(&self) -> &[TimedEvent] {
        &self.history.events
    }

    /// The pool's stored state the history starts from.
    pub fn snapshot(&self) -> &StoredSnapshot {
        &self.history.snapshot
    }

    /// The time of a block of the history, if it has events in it.
    pub fn block_time(&self, block: u64) -> Option<u64> {
        let events = &self.history.events;
        let i = events.partition_point(|e| e.block < block);
        events.get(i).filter(|e| e.block == block).map(|e| e.time)
    }
}

/// Reads a run's history and works out its settings, without running it.
pub fn prepare_one(run: &ResolvedRun, root: &Path, chain: &str) -> Result<Prepared> {
    prepare_with(run, root, chain, &mut PreparedCache::default())
}

/// [`prepare_one`] for one of several runs: what `cache` already holds for
/// the same pool and window is not read again.
pub fn prepare_with(
    run: &ResolvedRun,
    root: &Path,
    chain: &str,
    cache: &mut PreparedCache,
) -> Result<Prepared> {
    let config = &run.config;
    let strategy = config
        .strategies
        .first()
        .ok_or_else(|| anyhow!("the run has no strategy"))?;
    let policy = policy(strategy)?;
    let (from, end) = run_window(config)?;
    let (_, tokens) = chain_addresses(config, chain)?;
    // A named pool needs no ranking, which reads every pool's last week.
    let pool = match named_pool(strategy)? {
        Some(pool) => checked_named_pool(root, chain, &tokens, strategy, pool, from)?,
        None => choose_pool(root, chain, &tokens, config, strategy, from)?.0,
    };
    let to = match end {
        Some(to) => to,
        None => stored_end(root, chain, pool)?,
    };
    let longest = history_days(strategy)?;
    let history = match cache.histories.entry((pool, from, to, longest)) {
        Entry::Occupied(entry) => Arc::clone(entry.get()),
        Entry::Vacant(entry) => {
            let loaded = load_history(root, chain, pool, from, to, longest)?;
            Arc::clone(entry.insert(Arc::new(loaded)))
        }
    };
    let (mut settings, pool_name, _) = run_settings(
        run,
        strategy,
        policy,
        &history,
        &tokens,
        (root, chain),
        (from, to, longest),
        "agent",
        &mut cache.shared,
    )?;
    settings.agent_forward = end.is_none();
    settings.block_fees = block_fees(
        config,
        root,
        chain,
        &history.events,
        &settings,
        from,
        &mut cache.fees,
    )?;
    let newest = history.events.last().map(|e| (e.block, e.time));
    Ok(Prepared {
        run_id: run.run_id.clone(),
        pool_name,
        settings,
        open: end.is_none(),
        newest,
        history,
    })
}

/// The pool a strategy names, once it is known to be stored and to hold
/// the value token.
fn checked_named_pool(
    root: &Path,
    chain: &str,
    tokens: &Tokens,
    strategy: &StrategyConfig,
    pool: Address,
    from: Day,
) -> Result<Address> {
    let value = tokens
        .get(&strategy.value_token)
        .map(|(address, _)| *address)
        .ok_or_else(|| anyhow!("value token {} has no address", strategy.value_token))?;
    let snapshot = SnapshotStore::new(root)
        .latest_on_or_before(chain, pool, from)?
        .ok_or_else(|| {
            anyhow!(
                "pool {pool:#x} has no snapshot stored on or before {from}; run `lpbot backfill \
                 --pool {pool:#x} --from <a day before {from}>` first"
            )
        })?;
    if snapshot.token0 != value && snapshot.token1 != value {
        bail!(
            "pool {pool:#x} does not hold the value token {}",
            strategy.value_token
        );
    }
    Ok(pool)
}

/// The last day a window open at the end reaches: the newest day stored
/// for its pool.
pub(crate) fn stored_end(root: &Path, chain: &str, pool: Address) -> Result<Day> {
    EventStore::new(root)
        .days(chain, pool)?
        .last()
        .map(|(day, _)| *day)
        .ok_or_else(|| {
            anyhow!(
                "pool {pool:#x} has no stored days; run `lpbot backfill --pool {pool:#x}` first"
            )
        })
}

/// The rows of an `lpbot lp-positions` file on `pool`, of `owner` if given.
pub fn parse_follow(
    content: &str,
    pool: Address,
    owner: Option<Address>,
) -> Result<Vec<FollowSpan>> {
    let mut lines = content.lines();
    if lines.next() != Some(crate::lp_positions_cmd::HEADER) {
        bail!("its first line is not the header `lpbot lp-positions` writes");
    }
    let mut spans = Vec::new();
    for (number, line) in lines.enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split(',').collect();
        let bad = || anyhow!("line {} is not a position row", number + 2);
        if fields.len() != crate::lp_positions_cmd::HEADER.split(',').count() {
            return Err(bad());
        }
        let row_owner: Address = fields[0].parse().map_err(|_| bad())?;
        let row_pool: Address = fields[2].parse().map_err(|_| bad())?;
        if row_pool != pool || owner.is_some_and(|o| o != row_owner) {
            continue;
        }
        let number = |i: usize| fields[i].parse::<i64>().map_err(|_| bad());
        spans.push(FollowSpan {
            open_time: number(7)? as u64,
            close_time: if fields[9].is_empty() {
                None
            } else {
                Some(number(9)? as u64)
            },
            lower: number(4)? as Tick,
            upper: number(5)? as Tick,
        });
    }
    spans.sort_by_key(|s| s.open_time);
    Ok(spans)
}

/// Which way price must have moved for the entry signal:
/// `entry.move_direction`, either way unless set.
pub fn move_direction(strategy: &StrategyConfig) -> Result<MoveDirection> {
    match text(&strategy.extra, &["entry", "move_direction"]).as_deref() {
        None | Some("any") => Ok(MoveDirection::Any),
        Some("up") => Ok(MoveDirection::Up),
        Some("down") => Ok(MoveDirection::Down),
        Some(other) => bail!("entry.move_direction `{other}` is not one of any, up or down"),
    }
}

/// How the run's campaigns go in: `entry.shape`, one-sided unless set.
pub fn entry_shape(strategy: &StrategyConfig) -> Result<Shape> {
    match text(&strategy.extra, &["entry", "shape"]).as_deref() {
        None | Some("one_sided") => Ok(Shape::OneSided),
        Some("around_price") => Ok(Shape::AroundPrice),
        Some(other) => {
            bail!("entry.shape `{other}` is not built; set it to one_sided or around_price")
        }
    }
}

/// The range width of a run, in ticks. A sweep sets one number; the base
/// config's search space counts as its smallest width.
pub fn width_ticks(strategy: &StrategyConfig) -> Result<Tick> {
    let value = lookup(&strategy.extra, &["entry", "width_ticks"])
        .ok_or_else(|| anyhow!("the strategy has no entry.width_ticks"))?;
    let width = value
        .as_i64()
        .or_else(|| value.get("min").and_then(Value::as_i64))
        .ok_or_else(|| anyhow!("entry.width_ticks must be a number of ticks, or have a `min`"))?;
    Tick::try_from(width)
        .ok()
        .filter(|w| *w > 0)
        .ok_or_else(|| anyhow!("entry.width_ticks must be greater than zero"))
}

/// The zone lookbacks of a strategy, in seconds.
pub fn lookbacks(strategy: &StrategyConfig) -> Result<Vec<u64>> {
    let Some(list) = lookup(&strategy.extra, &["zone", "lookbacks"]) else {
        return Ok(vec![7 * DAY, 30 * DAY, 90 * DAY]);
    };
    let seconds: Option<Vec<u64>> = list.as_sequence().and_then(|items| {
        items
            .iter()
            .map(|item| parse_duration(item.as_str()?).filter(|s| *s > 0))
            .collect()
    });
    seconds
        .filter(|d| !d.is_empty())
        .ok_or_else(|| anyhow!("zone.lookbacks must be a list of durations, such as [6h, 7d, 30d]"))
}

/// Whether a run charges each block's own gas price (`costs.gas: chain`,
/// the default) or `costs.gas_price_gwei` on every block (`fixed`).
pub fn gas_from_chain(config: &Config) -> Result<bool> {
    match text(&config.extra, &["costs", "gas"]).as_deref() {
        None | Some("chain") => Ok(true),
        Some("fixed") => Ok(false),
        Some(other) => bail!(
            "costs.gas is `{other}`; set it to `chain` (each block's price, stored by `lpbot \
             gas-history`) or `fixed` (costs.gas_price_gwei on every block)"
        ),
    }
}

/// The nearest a one-sided entry may sit to the price, in ticks
/// (`entry.min_gap_ticks`): left out, null or 0 for next to the price. A
/// distance that cannot be read is refused, since a run meant to wait for
/// price below would otherwise go in next to it.
pub fn min_gap_ticks(strategy: &StrategyConfig) -> Result<Tick> {
    let refused = || {
        anyhow!(
            "entry.min_gap_ticks must be a whole number of ticks from 0 to {MAX_MIN_GAP_TICKS}, \
             such as 300 (about 3% from the price), or left out for an entry next to the price"
        )
    };
    let ticks = match lookup(&strategy.extra, &["entry", "min_gap_ticks"]) {
        None | Some(Value::Null) => return Ok(0),
        Some(value) => value
            .as_i64()
            .filter(|ticks| (0..=i64::from(MAX_MIN_GAP_TICKS)).contains(ticks))
            .ok_or_else(refused)?,
    };
    if ticks > 0 && entry_shape(strategy)? == Shape::AroundPrice {
        bail!(
            "entry.min_gap_ticks places a one-sided range away from the price, and entry.shape \
             is around_price; leave one of them out"
        );
    }
    Ok(ticks as Tick)
}

/// The furthest `entry.min_gap_ticks` may place a range: a price about a
/// fifth or five times the current one. Beyond that it is a mistake in the
/// file, not a placement.
pub const MAX_MIN_GAP_TICKS: Tick = 16_000;

/// The gas cap on entries, in gwei (`entry.max_gas_gwei`): left out or
/// null for none. Anything that is not a number above 0 is refused, since a
/// cap read as no cap would let a run in where it was told to wait.
pub fn max_gas_gwei(strategy: &StrategyConfig) -> Result<Option<f64>> {
    match lookup(&strategy.extra, &["entry", "max_gas_gwei"]) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|gwei| gwei.is_finite() && *gwei > 0.0)
            .map(Some)
            .ok_or_else(|| {
                anyhow!(
                    "entry.max_gas_gwei must be a number of gwei above 0, such as 30 (the most \
                     the gas price, base fee and priority fee, may be for an entry), or left \
                     out for no cap"
                )
            }),
    }
}

/// The bound on what an exit pays in gas, in percent of what went into the
/// campaign (`exit.max_gas_pct`): left out or null for none. Anything that
/// is not a number above 0 is refused, since a bound read as no bound would
/// let an exit pay what it was told not to.
pub fn max_exit_gas_pct(strategy: &StrategyConfig) -> Result<Option<f64>> {
    match lookup(&strategy.extra, &["exit", "max_gas_pct"]) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|pct| pct.is_finite() && *pct > 0.0)
            .map(Some)
            .ok_or_else(|| {
                anyhow!(
                    "exit.max_gas_pct must be a number of percent above 0, such as 2 (the most \
                     the gas of ending a campaign may be, of what went into it, for one of its \
                     exit rules to be followed), or left out for no bound"
                )
            }),
    }
}

/// The cap on the gas price an exit's transaction pays, in gwei
/// (`exit.max_gas_gwei`): left out or null for none. It is the live trader's
/// own cap on exits, five times `risk.max_gas_gwei`, in a backtest and a
/// paper run. Anything that is not a number above 0 is refused, since a cap
/// read as no cap would let an exit pay what it was told to wait out.
pub fn max_exit_gas_gwei(strategy: &StrategyConfig) -> Result<Option<f64>> {
    match lookup(&strategy.extra, &["exit", "max_gas_gwei"]) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|gwei| gwei.is_finite() && *gwei > 0.0)
            .map(Some)
            .ok_or_else(|| {
                anyhow!(
                    "exit.max_gas_gwei must be a number of gwei above 0, such as 150 (the most \
                     the gas price, base fee and priority fee, may be in the block an exit \
                     lands in), or left out for no cap"
                )
            }),
    }
}

/// Which state of the pool an action is filled on in the block it lands in
/// (`sim.fill`): `block_start`, before that block's events (the default
/// when left out or null), or `block_end`, after them.
pub fn fill(config: &Config) -> Result<Fill> {
    match lookup(&config.extra, &["sim", "fill"]) {
        None | Some(Value::Null) => Ok(Fill::BlockStart),
        Some(value) => value.as_str().and_then(Fill::from_name).ok_or_else(|| {
            anyhow!(
                "sim.fill must be block_start (an action is filled before the events of the \
                 block it lands in, the default) or block_end (after them, at the price the \
                 block ended at)"
            )
        }),
    }
}

/// The priority fee a run pays on top of a block's base fee
/// (`costs.priority_fee_gwei`); `None`, or `median`, pays the median tip of
/// the last `TIP_BLOCKS` blocks, as a wallet sets it.
pub fn priority_fee(config: &Config) -> Result<Option<f64>> {
    match lookup(&config.extra, &["costs", "priority_fee_gwei"]) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s == "median" => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|gwei| gwei.is_finite() && *gwei >= 0.0)
            .map(Some)
            .ok_or_else(|| {
                anyhow!(
                    "costs.priority_fee_gwei must be a number of gwei of at least 0, or `median`"
                )
            }),
    }
}

/// Blocks over which the median priority fee is taken.
pub const TIP_BLOCKS: usize = 20;

/// Gas prices already read, by the first and last block they cover.
pub type FeeCache = HashMap<(u64, u64), Arc<BlockFees>>;

/// The gas price of every block a run trades, when it charges each block's
/// own (`costs.gas: chain`). Refuses with what to run when they are not
/// stored.
pub fn block_fees(
    config: &Config,
    root: &Path,
    chain: &str,
    events: &[TimedEvent],
    settings: &Settings,
    from: Day,
    cache: &mut FeeCache,
) -> Result<Option<Arc<BlockFees>>> {
    if !gas_from_chain(config)? {
        return Ok(None);
    }
    let mut traded = events
        .iter()
        .filter(|e| e.time >= settings.trade_from && e.time < settings.trade_to);
    let Some(first) = traded.next().map(|e| e.block) else {
        return Ok(None);
    };
    let last = traded.next_back().map_or(first, |e| e.block);
    if let Some(fees) = cache.get(&(first, last)) {
        return Ok(Some(Arc::clone(fees)));
    }
    // The priority fee a sender would set: the median of recent blocks'.
    let fees = GasStore::new(root)
        .read_with_recent_tips(chain, first, last, TIP_BLOCKS)?
        .ok_or_else(|| {
            anyhow!(
                "no gas prices are stored for blocks {first} to {last}, which the run trades; \
                 run `lpbot gas-history --from {from}` to read them from the node, or set \
                 costs.gas: fixed to charge costs.gas_price_gwei on every block"
            )
        })?;
    let fees = Arc::new(fees);
    cache.insert((first, last), Arc::clone(&fees));
    Ok(Some(fees))
}

/// Whole days of history a run needs before its window: its longest zone
/// lookback, or the longest window of a long-timeframe gate that is set,
/// rounded up.
pub fn history_days(strategy: &StrategyConfig) -> Result<u32> {
    let longest = lookbacks(strategy)?
        .into_iter()
        .chain([regime(strategy)?.longest_window()])
        .max()
        .unwrap_or(0);
    Ok(longest.div_ceil(DAY) as u32)
}

/// The long-timeframe gates of a run (`regime.*`) and its trend exit
/// (`exit.trend_min_pct`, `exit.trend_max_pct`). Percentages are changes
/// of the volatile token's dollar price and may be negative.
pub fn regime(strategy: &StrategyConfig) -> Result<Regime> {
    let off = Regime::off();
    let extra = &strategy.extra;
    // A change of -100 percent or worse is not a price.
    let ticks = |path: &[&str]| -> Result<Option<f64>> {
        match lookup(extra, path) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_f64()
                .filter(|pct| pct.is_finite() && *pct > -100.0)
                .map(|pct| Some(lpbot_sim::agent::pct_to_ticks(pct)))
                .ok_or_else(|| {
                    anyhow!(
                        "`{}` must be a change in percent above -100, such as -5 or 10",
                        path.join(".")
                    )
                }),
        }
    };
    Ok(Regime {
        trend_window: duration(extra, &["regime", "trend_window"], off.trend_window)?,
        trend_min_ticks: ticks(&["regime", "trend_min_pct"])?,
        trend_max_ticks: ticks(&["regime", "trend_max_pct"])?,
        chop_window: duration(extra, &["regime", "chop_window"], off.chop_window)?,
        min_efficiency: number(extra, &["regime", "min_efficiency"]),
        max_efficiency: number(extra, &["regime", "max_efficiency"]),
        band_window: duration(extra, &["regime", "band_window"], off.band_window)?,
        band_min: number(extra, &["regime", "band_min"]),
        band_max: number(extra, &["regime", "band_max"]),
        exit_trend_min_ticks: ticks(&["exit", "trend_min_pct"])?,
        exit_trend_max_ticks: ticks(&["exit", "trend_max_pct"])?,
    })
}

/// How a run decides when price has left a position behind: a fixed rule,
/// or the adaptive decision with its settings. Settings left at
/// `calibrated` take the defaults until a calibration pins them.
pub fn policy(strategy: &StrategyConfig) -> Result<Policy> {
    if let Some(rule) = FixedRule::from_mode(strategy.patience.mode) {
        return Ok(Policy::Fixed(rule));
    }
    let extra = &strategy.patience.extra;
    let defaults = AdaptiveParams::default();
    // A percentage of the position's value, or `calibrated`.
    let switch_margin = match extra.get("switch_margin") {
        None => defaults.switch_margin,
        Some(value) if value.as_str() == Some("calibrated") => defaults.switch_margin,
        Some(value) => {
            value
                .as_f64()
                .filter(|pct| (0.0..=100.0).contains(pct))
                .ok_or_else(|| {
                    anyhow!("patience.switch_margin must be a percentage, or `calibrated`")
                })?
                / 100.0
        }
    };
    let reinvest_credit = match number(extra, &["reinvest_credit"]) {
        None => defaults.reinvest_credit,
        Some(credit) if (0.0..=1.0).contains(&credit) => credit,
        Some(_) => bail!("patience.reinvest_credit must be between 0 and 1"),
    };
    let lookback = duration(
        extra,
        &["lookback"],
        u64::from(defaults.lookback_days) * DAY,
    )?;
    // What the odds of a return are counted on (`docs/DESIGN.md`, "The
    // patience decision"); `calibrated` runs as off until a calibration
    // pins it.
    let conditioning = pinned_conditioning(strategy)?.unwrap_or(defaults.conditioning);
    let min_samples = match lookup(extra, &["min_samples"]) {
        None | Some(Value::Null) => defaults.min_samples,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=u64::from(u32::MAX)).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| anyhow!("patience.min_samples must be a whole number of at least 1"))?,
    };
    Ok(Policy::Adaptive(AdaptiveParams {
        horizon: duration(extra, &["horizon"], defaults.horizon)?,
        switch_margin,
        reinvest_credit,
        lookback_days: (lookback / DAY).max(1) as u32,
        conditioning,
        min_samples,
    }))
}

/// The run's `patience.conditioning` when it sets one; `None` when it is
/// left out, null or `calibrated`, which the calibrator fits.
fn pinned_conditioning(strategy: &StrategyConfig) -> Result<Option<Conditioning>> {
    match lookup(&strategy.patience.extra, &["conditioning"]) {
        None | Some(Value::Null) => Ok(None),
        Some(value) if value.as_str() == Some("calibrated") => Ok(None),
        Some(value) => value
            .as_str()
            .and_then(Conditioning::from_name)
            .map(Some)
            .ok_or_else(|| {
                anyhow!(
                    "patience.conditioning must be off (every starting point), distance (those \
                     that had moved as far away over the time price has been away), \
                     distance_time (and had stayed away all that time) or calibrated"
                )
            }),
    }
}

/// Where a one-sided campaign goes in (`entry.place`): `zone`, the zone
/// choice (the default when left out or null), or `nearest`, the range next
/// to the price whether or not price has crossed it lately.
pub fn place(strategy: &StrategyConfig) -> Result<Place> {
    match lookup(&strategy.extra, &["entry", "place"]) {
        None | Some(Value::Null) => Ok(Place::Zone),
        Some(value) => match value.as_str() {
            Some("zone") => Ok(Place::Zone),
            Some("nearest") => Ok(Place::Nearest),
            _ => bail!(
                "entry.place must be zone (the range crossed most among those crossed lately, \
                 the default) or nearest (the range next to the price, crossed or not)"
            ),
        },
    }
}

/// The random-entry twin (`entry.random`): `{ seed: <whole number>, rate:
/// <chance a look opens the gate> }`, or left out or null for none.
pub fn random_entry(strategy: &StrategyConfig) -> Result<Option<RandomEntry>> {
    let shape = "entry.random must be { seed: <a whole number>, rate: <the chance a look lets a \
                 campaign start, above 0 and at most 1> }, such as { seed: 1, rate: 0.01 }, or \
                 left out";
    match lookup(&strategy.extra, &["entry", "random"]) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Mapping(map)) => {
            let seed = map
                .get("seed")
                .and_then(Value::as_u64)
                .ok_or_else(|| anyhow!("{shape}"))?;
            let rate = map
                .get("rate")
                .and_then(Value::as_f64)
                .filter(|rate| rate.is_finite() && *rate > 0.0 && *rate <= 1.0)
                .ok_or_else(|| anyhow!("{shape}"))?;
            if let Some(key) = map
                .keys()
                .filter_map(Value::as_str)
                .find(|key| !["seed", "rate"].contains(key))
            {
                bail!("entry.random has no setting `{key}`; {shape}");
            }
            Ok(Some(RandomEntry { seed, rate }))
        }
        Some(_) => bail!("{shape}"),
    }
}

/// How long each patience decision is scored against the options not
/// taken (`patience.score_horizon`): a duration, or left out, null or
/// `off`, which scores nothing.
fn score_horizon(strategy: &StrategyConfig) -> Result<Option<u64>> {
    let extra = &strategy.patience.extra;
    match lookup(extra, &["score_horizon"]) {
        Some(Value::String(text)) if text == "off" => Ok(None),
        _ => optional_duration(extra, &["score_horizon"]).map_err(|_| {
            anyhow!("patience.score_horizon must be a duration such as 1d or 12h, or off")
        }),
    }
}

fn policy_name(policy: &Policy) -> String {
    match policy {
        Policy::Fixed(rule) => format!("{rule:?}").to_lowercase(),
        Policy::Adaptive(_) => "adaptive".to_string(),
    }
}

/// A pool's stored history for a run, loaded once per sweep.
pub(crate) struct History {
    pub snapshot: StoredSnapshot,
    pub events: Vec<TimedEvent>,
}

/// The pool a strategy names with `pool`, if it names one.
pub(crate) fn named_pool(strategy: &StrategyConfig) -> Result<Option<Address>> {
    match strategy.extra.get("pool") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => checked_address("strategy pool", text).map(Some),
        Some(_) => bail!(
            "the strategy's `pool` must be a checksummed pool address; leave it out to trade \
             the pool that ranks highest"
        ),
    }
}

/// What the choice of a run's pool depends on. Runs with the same key
/// trade the same pool and share its ranking.
pub(crate) type PoolKey = (String, Day, Option<Address>);

/// The pool key of a run: its value token, the first day of its window and
/// the pool its strategy names, if any.
pub(crate) fn pool_key(strategy: &StrategyConfig, from: Day) -> Result<PoolKey> {
    Ok((strategy.value_token.clone(), from, named_pool(strategy)?))
}

/// Picks the pool a run trades and ranks the candidates as of `from`.
///
/// A `pool` address on the strategy decides it, even when the pool fails
/// the floors (with a warning). Otherwise it is the stored pool holding
/// the value token that ranks highest by implied volatility over the week
/// before the window; when none clears the floors, the run is refused.
/// Each pool's daily volume is averaged over the days of that week that
/// are stored.
pub(crate) fn choose_pool(
    root: &Path,
    chain: &str,
    tokens: &Tokens,
    config: &Config,
    strategy: &StrategyConfig,
    from: Day,
) -> Result<(Address, Vec<PoolRankRow>)> {
    let value_address = tokens
        .get(&strategy.value_token)
        .map(|(address, _)| *address)
        .ok_or_else(|| anyhow!("value token {} has no address", strategy.value_token))?;
    let named = named_pool(strategy)?;
    let snapshots = SnapshotStore::new(root);
    let store = EventStore::new(root);
    let week_start = from.minus(RANK_DAYS);

    let mut candidates = Vec::new();
    let mut readings = Vec::new();
    for pool in stored_pools(root, chain)? {
        let Some(snapshot) = snapshots.latest_on_or_before(chain, pool, from)? else {
            continue;
        };
        if snapshot.token0 != value_address && snapshot.token1 != value_address {
            continue;
        }
        // The week before the window, as far as it is stored. Read day by
        // day, so a day missing in between only shortens what is averaged.
        let before: Vec<Day> = store
            .days(chain, pool)?
            .into_iter()
            .map(|(day, _)| day)
            .filter(|day| *day < from && *day >= week_start)
            .collect();
        let mut events = Vec::new();
        for day in &before {
            events.extend(read_events(root, chain, pool, *day, *day)?);
        }
        let token0 = token_of(tokens, snapshot.token0)?;
        let token1 = token_of(tokens, snapshot.token1)?;
        let id = format!(
            "{}/{} {}",
            token0.0,
            token1.0,
            snapshot.state.fee_pips as f64 / 10_000.0
        );
        if before.len() < RANK_DAYS as usize {
            println!(
                "warning: {id} ({pool:#x}) has {} of the {RANK_DAYS} days before {from} stored; \
                 its daily volume is the average over {}. `lpbot backfill --from {week_start}` \
                 stores the rest",
                before.len(),
                match before.len() {
                    0 => "no day, so it is not ranked".to_string(),
                    1 => "that one day".to_string(),
                    n => format!("those {n} days"),
                }
            );
        }
        readings.push(reading_from_events(
            id,
            (token0, token1),
            &snapshot,
            &events,
            (from.start(), u64::from(RANK_DAYS)),
            before.len() as f64,
        ));
        candidates.push(pool);
    }
    if candidates.is_empty() {
        bail!(
            "no pool holding {} is stored under {} with a snapshot on or before {from}; \
             run `lpbot backfill --from <an earlier date>` first",
            strategy.value_token,
            root.display()
        );
    }

    let floors_config = floors(config)?;
    let (_, ranked) = rank_readings(&readings, &config.universe.usd_stables, &floors_config);
    let rows: Vec<PoolRankRow> = ranked
        .iter()
        .map(|r| PoolRankRow {
            time: from.start(),
            pool: r.stats.id.clone(),
            fee: r.stats.fee,
            volume_24h_usd: r.stats.volume_24h,
            volume_per_day_usd: r.stats.volume_per_day_long,
            depth_1pct_usd: r.stats.depth_1pct(),
            implied_vol_24h: r.iv_24h,
            implied_vol: r.iv_long,
            excluded: r.excluded.clone(),
        })
        .collect();

    if let Some(address) = named {
        let Some(position) = candidates.iter().position(|pool| *pool == address) else {
            bail!("pool {address:#x} is not stored, or does not hold the value token");
        };
        let id = &readings[position].id;
        if let Some(reason) = ranked
            .iter()
            .find(|r| &r.stats.id == id)
            .and_then(|r| r.excluded.as_ref())
        {
            println!(
                "warning: {id} ({address:#x}) fails universe.floors as of {from}: {reason}. \
                 It is traded because the strategy names it"
            );
        }
        return Ok((address, rows));
    }
    let top = &ranked[0];
    if top.excluded.is_some() {
        let reasons: Vec<String> = ranked
            .iter()
            .map(|r| format!("  {}: {}", r.stats.id, r.excluded.as_deref().unwrap_or("")))
            .collect();
        bail!(
            "no stored pool holding {} clears universe.floors (volume_usd_per_day {}, \
             in_range_liquidity_usd {}) over the {RANK_DAYS} days before {from}:\n{}\n\
             Backfill from an earlier date so the week before the window is stored \
             (`lpbot backfill --from {week_start}`), lower universe.floors in the base config, \
             or name a pool with `pool:` in the strategy",
            strategy.value_token,
            floors_config.volume_per_day,
            floors_config.depth_1pct,
            reasons.join("\n")
        );
    }
    let position = readings
        .iter()
        .position(|r| r.id == top.stats.id)
        .expect("ranked pools come from the readings");
    Ok((candidates[position], rows))
}

fn load_history(
    root: &Path,
    chain: &str,
    pool: Address,
    from: Day,
    to: Day,
    longest_lookback: u32,
) -> Result<History> {
    let snapshots = SnapshotStore::new(root);
    let days = snapshots.days(chain, pool)?;
    // The newest snapshot that still leaves the whole lookback as history,
    // or failing that the oldest one before the window.
    let wanted = from.minus(longest_lookback);
    let day = days
        .iter()
        .rfind(|day| **day <= wanted)
        .or_else(|| days.iter().find(|day| **day <= from))
        .ok_or_else(|| {
            anyhow!(
                "pool {pool:#x} has no snapshot on or before {from}; \
                 run `lpbot backfill --pool {pool:#x} --from {wanted}` first"
            )
        })?;
    let snapshot = snapshots.read(chain, pool, *day)?;
    let events = read_events(root, chain, pool, snapshot.day, to)?;
    Ok(History { snapshot, events })
}

/// A run's engine settings on its loaded history, with its pool's name and
/// the dollars one whole value token is worth as trading starts (NaN when
/// nothing prices it): the dollar price of the value token from another
/// pool when the run's pool has no dollar stable, and the pools of the pair
/// its swaps may go through (`costs.swap_route: best`, backtests only).
#[allow(clippy::too_many_arguments)]
fn run_settings(
    run: &ResolvedRun,
    strategy: &StrategyConfig,
    policy: Policy,
    history: &History,
    tokens: &Tokens,
    (root, chain): (&Path, &str),
    (from, to, longest): (Day, Day, u32),
    mode: &str,
    shared: &mut Shared,
) -> Result<(Settings, String, f64)> {
    let config = &run.config;
    let Shared {
        catalog: stored,
        routes: route_cache,
        references,
    } = shared;
    // A pool without a dollar stable is counted in its value token; its
    // dollar figures, beside the result, come from another pool.
    let symbol = |address: Address| token_of(tokens, address).map(|(symbol, _)| symbol);
    let (symbol0, symbol1) = (
        symbol(history.snapshot.token0)?,
        symbol(history.snapshot.token1)?,
    );
    let stables = &config.universe.usd_stables;
    let neither = !stables.contains(&symbol0) && !stables.contains(&symbol1);
    let route = best_route(config)?;
    if (neither || route) && stored.is_none() {
        *stored = Some(catalog(root, chain)?);
    }
    let reference = if neither {
        let key = (strategy.value_token.clone(), from, to);
        if !references.contains_key(&key) {
            let loaded = usd_reference(
                root,
                chain,
                config,
                stored.as_deref().unwrap_or_default(),
                &strategy.value_token,
                from,
                to,
            )?;
            references.insert(key.clone(), loaded.map(Arc::new));
        }
        references[&key].clone()
    } else {
        None
    };

    let (mut settings, pool_name, usd_at_start) =
        settings(run, strategy, policy, history, tokens, reference, from, to)?;
    if route {
        if mode != "backtest" {
            bail!(
                "costs.swap_route: best is built for backtests only: a {mode} run swaps through its \
                 own pool. Remove costs.swap_route, or set it to own"
            );
        }
        let snapshot = &history.snapshot;
        let pair = stored
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|(pool, token0, token1, _)| {
                *pool != snapshot.pool && (*token0, *token1) == (snapshot.token0, snapshot.token1)
            })
            .map(|(pool, _, _, fee)| (*pool, *fee))
            .collect::<Vec<_>>();
        for (pool, fee) in pair {
            let cached = match route_cache.entry((pool, from, to, longest)) {
                Entry::Occupied(entry) => entry.get().clone(),
                Entry::Vacant(entry) => {
                    // A pool of the pair created after the window starts is
                    // left out.
                    let loaded = match load_history(root, chain, pool, from, to, longest) {
                        Ok(loaded) => Some(Arc::new(RoutePool {
                            name: pool_label(&symbol0, &symbol1, fee),
                            snapshot: loaded.snapshot.state,
                            events: loaded.events,
                        })),
                        Err(error)
                            if error.to_string().contains("has no snapshot on or before") =>
                        {
                            None
                        }
                        Err(error) => return Err(error),
                    };
                    entry.insert(loaded).clone()
                }
            };
            settings.routes.extend(cached);
        }
    }
    Ok((settings, pool_name, usd_at_start))
}

/// Turns a resolved run into engine settings for a loaded pool, with its
/// name and the dollars one whole value token is worth as trading starts
/// (NaN when nothing prices it). `reference` prices the value token in
/// dollars on a pool without a dollar stable.
#[allow(clippy::too_many_arguments)]
fn settings(
    run: &ResolvedRun,
    strategy: &StrategyConfig,
    policy: Policy,
    history: &History,
    tokens: &Tokens,
    reference: Option<Arc<UsdReference>>,
    from: Day,
    to: Day,
) -> Result<(Settings, String, f64)> {
    let config = &run.config;
    let (symbol0, decimals0) = token_of(tokens, history.snapshot.token0)?;
    let (symbol1, decimals1) = token_of(tokens, history.snapshot.token1)?;
    let value = if strategy.value_token == symbol0 {
        Token::Zero
    } else {
        Token::One
    };
    let (value_symbol, value_decimals, other_symbol) = match value {
        Token::Zero => (&symbol0, decimals0, &symbol1),
        Token::One => (&symbol1, decimals1, &symbol0),
    };

    // The pool price as trading starts: the last swap before the window.
    let trade_from = from.start();
    let sqrt_price = swaps(&history.events)
        .take_while(|(time, _)| *time < trade_from)
        .last()
        .map_or(history.snapshot.state.sqrt_price_x96, |(_, swap)| {
            swap.sqrt_price_x96
        });
    let sqrt = sqrt_price.to_string().parse::<f64>().unwrap_or(f64::NAN) / 2f64.powi(96);
    let token1_per_token0 = sqrt * sqrt * 10f64.powi(i32::from(decimals0) - i32::from(decimals1));
    // Whole other tokens one whole value token is worth.
    let other_per_value = match value {
        Token::Zero => token1_per_token0,
        Token::One => 1.0 / token1_per_token0,
    };

    // The run is counted in its value token, whichever of the pool's two
    // tokens it is; dollars only size a capital given in dollars and sit
    // beside the result.
    let stables = &config.universe.usd_stables;
    let dollar = if stables.contains(value_symbol) {
        Dollar::Value
    } else if stables.contains(other_symbol) {
        Dollar::Other
    } else {
        Dollar::Neither
    };
    let usd_per_value = match dollar {
        Dollar::Value => Some(1.0),
        Dollar::Other => Some(other_per_value),
        Dollar::Neither => reference.as_ref().and_then(|r| r.at(trade_from)),
    };
    let whole = match (config.run.capital, config.run.capital_usd) {
        (Some(capital), _) => capital,
        (None, Some(capital_usd)) => {
            capital_usd
                / usd_per_value.ok_or_else(|| {
                    anyhow!(
                        "capital is given in dollars, but the pool {symbol0}/{symbol1} has no \
                         dollar stable and no stored pool pairs {value_symbol} with one; give \
                         run.capital in whole {value_symbol}, or store such a pool"
                    )
                })?
        }
        (None, None) => bail!("no capital"),
    };
    let unit = 10f64.powi(i32::from(value_decimals));
    let capital = U256::from((whole * unit) as u128);

    let costs = |key: &str| number(&config.extra, &["costs", key]);
    let units = |key: &str, default: u64| {
        number(&config.extra, &["costs", "gas_units", key]).map_or(default, |v| v as u64)
    };
    let value_per_eth = if value_symbol == "WETH" {
        1.0
    } else if other_symbol == "WETH" {
        other_per_value.recip()
    } else {
        costs("eth_price_usd")
            .zip(usd_per_value)
            .map(|(eth_usd, usd)| eth_usd / usd)
            .ok_or_else(|| {
                anyhow!(
                    "the pool holds no WETH; set costs.eth_price_usd so gas can be priced \
                     (and store a dollar pool of {value_symbol} when the pool has no dollar stable)"
                )
            })?
    };
    let gas = GasModel {
        open_units: units("open", 450_000),
        close_units: units("close", 300_000),
        swap_units: units("swap", 180_000),
        gas_price_gwei: costs("gas_price_gwei").unwrap_or(1.0),
        tip_gwei: priority_fee(config)?,
        weth: if symbol0 == "WETH" {
            Some(Token::Zero)
        } else if symbol1 == "WETH" {
            Some(Token::One)
        } else {
            None
        },
        value_raw_per_eth: value_per_eth * unit,
    };

    let spacing = history.snapshot.state.tick_spacing;
    // A width between two tick steps is widened to the next one.
    let width = (width_ticks(strategy)? + spacing - 1).div_euclid(spacing) * spacing;
    let loss_limit = config
        .run
        .loss_limit_pct
        .and_then(LossLimit::new)
        .ok_or_else(|| anyhow!("run.loss_limit_pct must be between 0 and 100"))?;

    let settings = Settings {
        value,
        shape: entry_shape(strategy)?,
        dollar,
        usd_reference: reference,
        decimals0,
        decimals1,
        width,
        max_gap: number(&strategy.extra, &["entry", "max_gap_ticks"]).map_or(width, |v| v as Tick),
        min_gap: min_gap_ticks(strategy)?,
        capital,
        capital_share: number(&strategy.extra, &["capital_share"]).unwrap_or(1.0),
        max_share_of_in_range_liquidity: number(
            &config.universe.extra,
            &["max_share_of_in_range_liquidity"],
        ),
        loss_limit,
        policy,
        decide_every: duration(&strategy.patience.extra, &["decide_every"], 3_600)?,
        check_every: duration(&strategy.extra, &["entry", "check_every"], 3_600)?,
        latency_blocks: number(&config.extra, &["sim", "latency_blocks"]).map_or(1, |v| v as u64),
        fill: fill(config)?,
        lookbacks: lookbacks(strategy)?,
        signal_step: duration(&strategy.extra, &["signal_step"], DEFAULT_SIGNAL_STEP)?,
        vol_window: duration(&strategy.extra, &["entry", "vol_window"], DAY)?,
        move_margin: number(&strategy.extra, &["entry", "move_margin"]).unwrap_or(1.5),
        min_passes_per_day: number(&strategy.extra, &["entry", "min_passes_per_day"])
            .unwrap_or(0.0),
        max_vol_to_width: number(&strategy.extra, &["entry", "max_vol_to_width"]),
        max_daily_vol_ticks: number(&strategy.extra, &["entry", "max_daily_vol_pct"])
            .map(|pct| (1.0 + pct / 100.0).ln() / 1.0001f64.ln()),
        min_gas_multiple: number(&strategy.extra, &["entry", "min_gas_multiple"]),
        max_gas_gwei: max_gas_gwei(strategy)?,
        max_seconds_beyond: optional_duration(&strategy.patience.extra, &["max_wait"])?,
        exit_vol_to_width: number(&strategy.extra, &["exit", "max_vol_to_width"]),
        recenter_after: optional_wait(&strategy.extra, &["exit", "recenter_after"])?,
        max_hold: optional_duration(&strategy.extra, &["exit", "max_hold"])?,
        max_loss_pct: number(&strategy.extra, &["exit", "max_loss_pct"]),
        max_drawdown_pct: number(&strategy.extra, &["exit", "max_drawdown_pct"]),
        max_exit_gas_pct: max_exit_gas_pct(strategy)?,
        max_exit_gas_gwei: max_exit_gas_gwei(strategy)?,
        max_exit_gas_wait: optional_duration(&strategy.extra, &["exit", "max_gas_wait"])?,
        exit_on_return_ticks: number(&strategy.extra, &["exit", "exit_on_return_pct"])
            .map(pct_to_ticks),
        after_round_trips: number(&strategy.extra, &["exit", "after_round_trips"])
            .map(|n| n.max(0.0) as u32),
        cooldown: optional_duration(&strategy.extra, &["entry", "cooldown"])?,
        reposition: lookup(&strategy.extra, &["entry", "reposition"])
            .and_then(Value::as_bool)
            .unwrap_or(true),
        place: place(strategy)?,
        after_move_ticks: number(&strategy.extra, &["entry", "after_move_pct"]).map(pct_to_ticks),
        move_window: duration(&strategy.extra, &["entry", "move_window"], 4 * 3_600)?,
        move_direction: move_direction(strategy)?,
        regime: regime(strategy)?,
        random_entry: random_entry(strategy)?,
        width_vol_multiple: number(&strategy.extra, &["entry", "width_vol_multiple"]),
        follow: follow_spans(strategy, history.snapshot.pool)?,
        follow_join_within: duration(&strategy.extra, &["follow", "join_within"], 3_600)?,
        agent: agent_plan(strategy)?,
        agent_forward: false,
        gas,
        routes: Vec::new(),
        block_fees: None,
        series_every: duration(&config.extra, &["sim", "series_every"], 3_600)?,
        score_horizon: score_horizon(strategy)?,
        trade_from,
        trade_to: to.end(),
    };
    let pool_name = pool_label(&symbol0, &symbol1, history.snapshot.state.fee_pips);
    Ok((settings, pool_name, usd_per_value.unwrap_or(f64::NAN)))
}

/// A duration in its largest whole unit: 1d, 12h, 90m or 45s.
fn duration_label(seconds: u64) -> String {
    match seconds {
        s if s > 0 && s % DAY == 0 => format!("{}d", s / DAY),
        s if s > 0 && s % 3_600 == 0 => format!("{}h", s / 3_600),
        s if s > 0 && s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// The line `lpbot run` prints for a run that scores its patience
/// decisions: how often the option taken was the best of those scored, and
/// what the run gave up against the best each time. `None` for a run that
/// does not score.
pub fn scores_line(out: &Output, value_token: &str, horizon: Option<u64>) -> Option<String> {
    let horizon = horizon?;
    let scores = decision_scores(&out.decisions);
    let decisions = out
        .decisions
        .iter()
        .filter(|d| d.score_horizon.is_some())
        .count();
    Some(format!(
        "  scored over {}: {} of {decisions} decision(s) with every option scored; the option \
         taken was the best in {} ({:.0}%), {:.6} {value_token} given up against the best \
         (summed over decisions whose horizons overlap)",
        duration_label(horizon),
        scores.scored,
        scores.best_taken,
        if scores.scored > 0 {
            scores.best_taken as f64 / scores.scored as f64 * 100.0
        } else {
            0.0
        },
        scores.given_up
    ))
}

/// A run's window: its first day, and its last unless it is open at the
/// end (`to: open`).
pub(crate) fn run_window(config: &Config) -> Result<(Day, Option<Day>)> {
    let window = config
        .window
        .as_ref()
        .ok_or_else(|| anyhow!("a backtest needs a window"))?;
    let from: Day = window.from.parse().map_err(anyhow::Error::msg)?;
    if window.is_open() {
        return Ok((from, None));
    }
    let to: Day = window.to.parse().map_err(anyhow::Error::msg)?;
    Ok((from, Some(to)))
}

/// A window with a last day, for what cannot run on one open at the end.
pub(crate) fn window(config: &Config) -> Result<(Day, Day)> {
    match run_window(config)? {
        (from, Some(to)) => Ok((from, to)),
        (from, None) => bail!(
            "the window from {from} is open at the end (`to: open`), which only `lpbot agent` \
             and `lpbot run` take; give `to` a date"
        ),
    }
}

/// Runs every run of an experiment and writes its tables under `results`.
pub fn run(runs: &[ResolvedRun], root: &Path, results: &Path, chain: &str) -> Result<()> {
    run_with(runs, root, results, chain, || {})
}

/// [`run`], telling the caller when the store has been read. Every run's
/// history and settings are read first; then `read` is called, and from
/// there on nothing is read from the store: the replays and the tables work
/// on what is in memory. `lpbot run` releases the store's lock in `read`, so
/// a paper run or an agent's look waits for the reading only, not for the
/// replays.
pub fn run_with(
    runs: &[ResolvedRun],
    root: &Path,
    results: &Path,
    chain: &str,
    read: impl FnOnce(),
) -> Result<()> {
    // A history depends on the pool, the window and how far back the run
    // looks; a pool on what `pool_key` holds. Runs share what they agree on.
    let mut caches = Caches::default();
    let mut setups = Vec::with_capacity(runs.len());
    for run in runs {
        if run.config.mode != Mode::Backtest {
            bail!("only `mode: backtest` runs so far; paper and live runs are not built yet");
        }
        setups.push(setup(run, root, chain, &mut caches, "backtest")?);
    }
    drop(caches);
    read();
    let mut done = 0;

    println!(
        "{:<44} {:<16} {:>8} {:>9} {:>8} {:>10} {:>9} {:>9} {:>6} {:>6} {:>7} {:>7}",
        "run",
        "pool",
        "rule",
        "result %",
        "USD %",
        "hold USD %",
        "fees",
        "gas",
        "gwei",
        "camps",
        "passes",
        "max dd"
    );
    for (run, ready) in runs.iter().zip(setups) {
        // Each run's settings go as soon as it is written; its history
        // once the last run on it is.
        let RunSetup {
            history,
            settings,
            info,
            rank_rows,
            pool_name,
            strategy,
            ..
        } = ready;
        let policy_text = info.patience.clone();
        let out = engine::run(history.snapshot.state.clone(), &history.events, &settings)
            .with_context(|| format!("run {} failed", run.run_id))?;
        write_run(results, &info, &out, &rank_rows)?;
        // An agent run writes its looks and scores too, for the viewer.
        if let Some(who) = crate::agent_log::identity(&strategy)? {
            let (looks, scores) = crate::agent_rows::rows(&who)?;
            lpbot_sim::agent_tables::write_agent(results, &run.run_id, &looks, &scores)?;
            println!(
                "  agent {} ({}): {} look(s) and {} score(s) in the agent tables{}",
                who.name,
                who.model,
                looks.len(),
                scores.len(),
                if scores.is_empty() {
                    "; `lpbot agent evaluate` scores the decisions, then run again"
                } else {
                    ""
                }
            );
        }
        if let Some(pending) = &out.pending {
            println!(
                "  {} stopped at look {} for want of a decision; `lpbot agent next` shows it",
                run.run_id, pending.look
            );
        }
        let s = &out.summary;
        println!(
            "{:<44} {:<16} {:>8} {:>9.3} {:>8.3} {:>10.3} {:>9.5} {:>9.5} {:>6.3} {:>6} {:>7} {:>6.2}%{}",
            run.run_id,
            pool_name,
            policy_text,
            s.result_pct,
            s.result_pct_usd,
            s.hold_value_pct_usd,
            s.fees,
            s.gas,
            s.gas_gwei,
            s.campaigns,
            s.passes,
            s.max_drawdown_pct,
            if s.halted_by_loss_limit {
                "  stopped by the loss limit"
            } else {
                ""
            }
        );
        // Below its run's row: the scores of its patience decisions.
        if let Some(line) = scores_line(&out, &info.value_token, settings.score_horizon) {
            println!("{line}");
        }
        done += 1;
    }

    println!();
    println!(
        "{done} run(s) written to {} ({} tables each). Results, fees and gas are in the value token, \
         one of the pool's two tokens; USD % is the result in dollars, the capital valued at the \
         start and at the end at the pool price, or through a dollar pool of the value token for \
         a pool without a dollar stable (NaN without one); hold USD % is what simply holding the \
         value token did in dollars",
        results.display(),
        lpbot_sim::RESULT_TABLES.len()
    );
    if done == 0 {
        bail!("the experiment has no runs");
    }
    Ok(())
}

/// What runs share while they are set up: histories, chosen pools and gas.
#[derive(Default)]
pub(crate) struct Caches {
    histories: HashMap<(Address, Day, Day, u32), Rc<History>>,
    pools: HashMap<PoolKey, (Address, Vec<PoolRankRow>)>,
    fee_cache: FeeCache,
    shared: Shared,
}

/// What runs share besides their histories: the stored pools, the pools
/// swaps may be routed through and the dollar prices of value tokens.
#[derive(Default)]
pub(crate) struct Shared {
    /// Every stored pool: (pool, token0, token1, fee in pips).
    catalog: Option<Vec<(Address, Address, Address, u32)>>,
    routes: HashMap<(Address, Day, Day, u32), Option<Arc<RoutePool>>>,
    references: HashMap<(String, Day, Day), Option<Arc<UsdReference>>>,
}

/// Every stored pool with its tokens and fee tier, from its first snapshot.
fn catalog(root: &Path, chain: &str) -> Result<Vec<(Address, Address, Address, u32)>> {
    let snapshots = SnapshotStore::new(root);
    let mut list = Vec::new();
    for pool in stored_pools(root, chain)? {
        let Some(day) = snapshots.days(chain, pool)?.first().copied() else {
            continue;
        };
        let snapshot = snapshots.read(chain, pool, day)?;
        list.push((
            pool,
            snapshot.token0,
            snapshot.token1,
            snapshot.state.fee_pips,
        ));
    }
    Ok(list)
}

/// A pool's name as the tables show it: `USDC/WETH 0.05`.
fn pool_label(symbol0: &str, symbol1: &str, fee_pips: u32) -> String {
    format!("{symbol0}/{symbol1} {}", f64::from(fee_pips) / 10_000.0)
}

/// How a run's swaps are routed (`costs.swap_route`): through its own pool
/// only (`own`, the default), or through whichever stored pool of its pair
/// quotes best at each swap (`best`).
pub(crate) fn best_route(config: &Config) -> Result<bool> {
    match config
        .extra
        .get("costs")
        .and_then(|costs| costs.get("swap_route"))
    {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(route)) if route == "own" => Ok(false),
        Some(Value::String(route)) if route == "best" => Ok(true),
        Some(other) => bail!(
            "costs.swap_route is {other:?}; set it to own (swaps through the run's pool) or best \
             (each swap through whichever stored pool of the pair gives most)"
        ),
    }
}

/// Dollars per whole token of `token0` (or of token1 when `!value_is0`),
/// minute by minute, from a pool's swaps: the last price of each minute.
pub(crate) fn usd_points(
    events: &[TimedEvent],
    value_is0: bool,
    decimals0: u8,
    decimals1: u8,
    points: &mut Vec<(u64, f64)>,
) {
    let scale = 10f64.powi(i32::from(decimals0) - i32::from(decimals1));
    for (time, swap) in swaps(events) {
        let sqrt = swap
            .sqrt_price_x96
            .to_string()
            .parse::<f64>()
            .unwrap_or(f64::NAN)
            / 2f64.powi(96);
        let one_per_zero = sqrt * sqrt * scale;
        let usd = if value_is0 {
            one_per_zero
        } else {
            1.0 / one_per_zero
        };
        if !(usd.is_finite() && usd > 0.0) {
            continue;
        }
        match points.last_mut() {
            Some(last) if last.0 / 60 == time / 60 => *last = (time, usd),
            _ => points.push((time, usd)),
        }
    }
}

/// The value token's dollar price over a run on a pool without a dollar
/// stable, from the preferred stored pool pairing it with one (the busiest
/// fee tiers first, as `lpbot pool-stats` prices WBTC/WETH): minute by
/// minute from the day before `from` to the end of `to`. `None` when no
/// such pool is stored.
fn usd_reference(
    root: &Path,
    chain: &str,
    config: &Config,
    catalog: &[(Address, Address, Address, u32)],
    symbol: &str,
    from: Day,
    to: Day,
) -> Result<Option<UsdReference>> {
    let stables = &config.universe.usd_stables;
    let mut best: Option<((usize, usize), Address, Quote, u32)> = None;
    for (pool, token0, token1, fee) in catalog {
        let Ok(quote) = crate::pool_stats_cmd::quote_for(config, chain, *token0, *token1) else {
            continue;
        };
        let stable_pair = stables.contains(&quote.symbol0) && stables.contains(&quote.symbol1);
        if quote.volatile_symbol() != Some(symbol) || stable_pair {
            continue;
        }
        let rank = crate::pool_stats_cmd::preference(&quote, *fee, stables);
        if best.as_ref().is_none_or(|(r, ..)| rank < *r) {
            best = Some((rank, *pool, quote, *fee));
        }
    }
    let Some((_, pool, quote, fee)) = best else {
        return Ok(None);
    };
    let value_is0 = quote.symbol0 == symbol;
    let mut points = Vec::new();
    let mut day = from.minus(1);
    while day <= to {
        let last = Day::of_time(day.start() + 29 * DAY).min(to);
        let events = read_events(root, chain, pool, day, last)?;
        usd_points(
            &events,
            value_is0,
            quote.decimals0,
            quote.decimals1,
            &mut points,
        );
        day = last.next();
    }
    Ok(Some(UsdReference {
        from: pool_label(&quote.symbol0, &quote.symbol1, fee),
        points,
    }))
}

/// A run made ready: its history as stored now, its engine settings and
/// the row the `runs` table gets.
pub(crate) struct RunSetup {
    pub history: Rc<History>,
    pub settings: Settings,
    pub info: RunInfo,
    pub rank_rows: Vec<PoolRankRow>,
    pub pool: Address,
    pub pool_name: String,
    pub strategy: StrategyConfig,
    pub config: Config,
    /// Whether the window is open at the end.
    pub open: bool,
}

/// Reads a run's history as far as it is stored and works out its settings:
/// what `lpbot run` replays and what `lpbot paper` follows from. `mode` is
/// what the `runs` table records.
pub(crate) fn setup(
    run: &ResolvedRun,
    root: &Path,
    chain: &str,
    caches: &mut Caches,
    mode: &str,
) -> Result<RunSetup> {
    let config = &run.config;
    let Caches {
        histories,
        pools,
        fee_cache,
        shared,
    } = caches;
    let strategy = config
        .strategies
        .first()
        .ok_or_else(|| anyhow!("the run has no strategy"))?;
    if strategy.kind != "zone_round_trip" {
        bail!("strategy kind `{}` is not built yet", strategy.kind);
    }
    let policy = policy(strategy)?;
    let (from, end) = run_window(config)?;
    let (_, tokens) = chain_addresses(config, chain)?;

    let key = pool_key(strategy, from)?;
    if !pools.contains_key(&key) {
        let chosen = choose_pool(root, chain, &tokens, config, strategy, from)?;
        pools.insert(key.clone(), chosen);
    }
    let (pool, rank_rows) = &pools[&key];
    // A window open at the end runs as far as the pool is stored.
    let to = match end {
        Some(to) => to,
        None => stored_end(root, chain, *pool)?,
    };

    let longest = history_days(strategy)?;
    let history_key = (*pool, from, to, longest);
    let history = match histories.get(&history_key) {
        Some(history) => Rc::clone(history),
        None => {
            let loaded = Rc::new(load_history(root, chain, *pool, from, to, longest)?);
            histories.insert(history_key, Rc::clone(&loaded));
            loaded
        }
    };

    let (mut settings, pool_name, usd_at_start) = run_settings(
        run,
        strategy,
        policy,
        &history,
        &tokens,
        (root, chain),
        (from, to, longest),
        mode,
        shared,
    )?;
    settings.agent_forward = end.is_none();
    settings.block_fees = block_fees(
        config,
        root,
        chain,
        &history.events,
        &settings,
        from,
        fee_cache,
    )?;
    let info = RunInfo {
        run_id: run.run_id.clone(),
        experiment: run.experiment.clone(),
        index: run.index,
        config_hash: run.config_hash.clone(),
        code_version: env!("CARGO_PKG_VERSION").to_string(),
        mode: mode.to_string(),
        window_from: from.to_string(),
        window_to: to.to_string(),
        capital_usd: config
            .run
            .capital_usd
            .unwrap_or_else(|| config.run.capital.unwrap_or_default() * usd_at_start),
        loss_limit_pct: config.run.loss_limit_pct.unwrap_or_default(),
        autonomy: format!("{:?}", config.run.autonomy).to_lowercase(),
        strategy: strategy.id.clone(),
        patience: policy_name(&policy),
        pool: pool_name.clone(),
        value_token: strategy.value_token.clone(),
        fee_pips: history.snapshot.state.fee_pips,
        width_ticks: settings.width,
        entry_shape: if settings.follow.is_some() {
            "followed".to_string()
        } else {
            settings.shape.name().to_string()
        },
        // What the config asks for, not whether prices were read here: a
        // forward run whose pool has not traded in its window yet has
        // none so far, and is fed each block's as the blocks come.
        gas_prices: if gas_from_chain(config)? {
            "chain".to_string()
        } else {
            "fixed".to_string()
        },
        sweep: run
            .sweep_point
            .iter()
            .map(|(path, value)| format!("{path}={value}"))
            .collect::<Vec<_>>()
            .join("; "),
        config_yaml: run.config_yaml.clone(),
    };
    Ok(RunSetup {
        history,
        settings,
        info,
        rank_rows: rank_rows.clone(),
        pool: *pool,
        pool_name,
        strategy: strategy.clone(),
        config: config.clone(),
        open: end.is_none(),
    })
}

/// The settings the calibrator tries for the adaptive decision: horizon,
/// margin, reinvest credit and what the odds are counted on (`pinned`, when
/// the run sets it, else all three), with the run's own lookback and least
/// number of matching starting points.
pub fn calibration_grid(
    base: &AdaptiveParams,
    pinned: Option<Conditioning>,
) -> Vec<AdaptiveParams> {
    let conditionings = match pinned {
        Some(conditioning) => vec![conditioning],
        None => Conditioning::ALL.to_vec(),
    };
    let mut grid = Vec::new();
    for horizon in [6 * 3_600, 24 * 3_600, 72 * 3_600] {
        for switch_margin in [0.001, 0.003, 0.01] {
            for reinvest_credit in [0.0, 0.25] {
                for &conditioning in &conditionings {
                    grid.push(AdaptiveParams {
                        horizon,
                        switch_margin,
                        reinvest_credit,
                        lookback_days: base.lookback_days,
                        conditioning,
                        min_samples: base.min_samples,
                    });
                }
            }
        }
    }
    grid
}

/// One step of a walk-forward calibration.
#[derive(Debug, Clone, PartialEq)]
pub struct Fold {
    pub fit_from: Day,
    pub score_from: Day,
    pub score_to: Day,
    /// The settings that did best on the fit window.
    pub chosen: AdaptiveParams,
    /// Result on the fit window with those settings, in percent.
    pub fit_result: f64,
    /// Results on the score window, in percent: the adaptive decision
    /// with the chosen settings, then always wait, flip and close.
    pub adaptive: f64,
    pub fixed: [f64; 3],
}

const FIXED: [(FixedRule, &str); 3] = [
    (FixedRule::Wait, "wait"),
    (FixedRule::Flip, "flip"),
    (FixedRule::Close, "close"),
];

/// The windows of a walk-forward calibration: fit on `fit_days`, score on
/// the `score_days` that follow, then move both on by `score_days`.
pub fn fold_windows(from: Day, to: Day, fit_days: u32, score_days: u32) -> Vec<(Day, Day, Day)> {
    let mut windows = Vec::new();
    if fit_days == 0 || score_days == 0 {
        return windows;
    }
    let mut fit_from = from;
    loop {
        let score_from = Day(fit_from.0 + fit_days);
        let score_to = Day(score_from.0 + score_days - 1);
        if score_to > to {
            return windows;
        }
        windows.push((fit_from, score_from, score_to));
        fit_from = Day(fit_from.0 + score_days);
    }
}

/// What a calibration concluded.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    /// Sum of the score-window results, in percent.
    pub adaptive_total: f64,
    pub fixed_totals: [f64; 3],
    /// `adaptive`, or the fixed rule that ships instead.
    pub ships: &'static str,
    /// The settings fitted on the newest window.
    pub latest: Option<AdaptiveParams>,
}

/// The adaptive decision ships only if it beat every fixed rule out of
/// sample, summed over the folds. Otherwise the best fixed rule ships.
pub fn verdict(folds: &[Fold]) -> Verdict {
    let adaptive_total: f64 = folds.iter().map(|f| f.adaptive).sum();
    let mut fixed_totals = [0.0; 3];
    for fold in folds {
        for (total, result) in fixed_totals.iter_mut().zip(fold.fixed) {
            *total += result;
        }
    }
    let (best, best_total) = FIXED.iter().zip(fixed_totals).fold(
        ("wait", f64::NEG_INFINITY),
        |best, ((_, name), total)| {
            if total > best.1 {
                (name, total)
            } else {
                best
            }
        },
    );
    Verdict {
        adaptive_total,
        fixed_totals,
        ships: if !folds.is_empty() && adaptive_total > best_total {
            "adaptive"
        } else {
            best
        },
        latest: folds.last().map(|f| f.chosen),
    }
}

/// Days of history every calibration window replays before it starts, on
/// top of the run's own (`history_days`): the same fixed warm-up for every
/// window, so a fold's result depends on its own days and not on where the
/// experiment's window begins. It covers the longest stretch the engine
/// reads back from a block: the zone lookbacks and regime windows, the
/// volatility and move windows, and the patience odds' lookback with the
/// half lookback before it that their conditioning compares against. One
/// day more lets each of those find the price standing as it opens.
pub fn warmup_days(strategy: &StrategyConfig) -> Result<u32> {
    let mut longest = (u64::from(history_days(strategy)?) * DAY)
        .max(duration(&strategy.extra, &["entry", "vol_window"], DAY)?)
        .max(duration(
            &strategy.extra,
            &["entry", "move_window"],
            4 * 3_600,
        )?);
    if let Policy::Adaptive(params) = policy(strategy)? {
        let lookback = u64::from(params.lookback_days) * DAY;
        longest = longest.max(lookback + lookback / 2);
    }
    Ok((longest.div_ceil(DAY) + WARMUP_MARGIN_DAYS) as u32)
}

/// The day of margin [`warmup_days`] adds.
const WARMUP_MARGIN_DAYS: u64 = 1;

/// The pool rolled forward through a loaded history, to hand each
/// calibration window the history it replays: from the pool as it stood
/// when the window's warm-up begins. Windows are asked for in order; the
/// history is replayed once over all of them.
struct FoldCursor<'h> {
    history: &'h History,
    pool: Pool,
    /// The first event not applied yet, and the block of the last applied.
    next: usize,
    block: u64,
}

impl<'h> FoldCursor<'h> {
    fn new(history: &'h History) -> Self {
        Self {
            history,
            pool: Pool::from_snapshot(history.snapshot.state.clone()),
            next: 0,
            block: history.snapshot.block,
        }
    }

    /// The history from the start of `start` (or the history's own start,
    /// when that is later) to the end of `last`: the pool as it stood before
    /// the first block of the day, and the events after it.
    fn fold(&mut self, start: Day, last: Day) -> Result<History> {
        let events = &self.history.events;
        let begins = start.start();
        while let Some(event) = events.get(self.next).filter(|e| e.time < begins) {
            self.pool
                .apply_event(&event.event, Replay::Strict, &mut ())
                .map_err(|e| {
                    anyhow!(
                        "the replay to the warm-up failed at block {}, log {}: {e}",
                        event.block,
                        event.log_index
                    )
                })?;
            self.block = event.block;
            self.next += 1;
        }
        let end = events.partition_point(|e| e.time < last.end());
        let snapshot = StoredSnapshot {
            block: self.block,
            day: start.max(self.history.snapshot.day),
            state: self.pool.snapshot(),
            ..self.history.snapshot.clone()
        };
        Ok(History {
            snapshot,
            events: events[self.next..end.max(self.next)].to_vec(),
        })
    }
}

/// A walk-forward calibration of one run: its pool, width and folds.
#[derive(Debug, Clone, PartialEq)]
pub struct Calibration {
    pub pool_name: String,
    pub width: Tick,
    pub folds: Vec<Fold>,
}

/// Fits and scores every fold of one adaptive run, printing each as it
/// goes. Each window of a fold, fit and score, is a run of its own: it
/// replays from a fixed warm-up before its first day ([`warmup_days`]),
/// from the pool as it stood then, with a fresh capital at that day's
/// price.
pub fn calibrate_run(
    run: &ResolvedRun,
    root: &Path,
    chain: &str,
    fit_days: u32,
    score_days: u32,
) -> Result<Option<Calibration>> {
    let config = &run.config;
    let strategy = config
        .strategies
        .first()
        .ok_or_else(|| anyhow!("the run has no strategy"))?;
    let Policy::Adaptive(base) = policy(strategy)? else {
        return Ok(None);
    };
    let pinned = pinned_conditioning(strategy)?;

    let (from, to) = window(config)?;
    let windows = fold_windows(from, to, fit_days, score_days);
    if windows.is_empty() {
        bail!(
            "the window {from} to {to} is shorter than one fit window of {fit_days} days plus \
             one score window of {score_days} days; widen it or pass --fit and --score"
        );
    }
    let (_, tokens) = chain_addresses(config, chain)?;
    let (pool, _) = choose_pool(root, chain, &tokens, config, strategy, from)?;
    let warmup = warmup_days(strategy)?;
    let history = load_history(root, chain, pool, from, to, warmup)?;
    // Fit windows and score windows each move forward fold by fold.
    let (mut fits, mut scores) = (FoldCursor::new(&history), FoldCursor::new(&history));
    let (whole, pool_name, _) = run_settings(
        run,
        strategy,
        Policy::Adaptive(base),
        &history,
        &tokens,
        (root, chain),
        (from, to, warmup),
        "calibration",
        &mut Shared::default(),
    )?;
    // Each block's gas price does not depend on where a window starts:
    // read once for the whole window.
    let fees = block_fees(
        config,
        root,
        chain,
        &history.events,
        &whole,
        from,
        &mut FeeCache::new(),
    )?;

    println!(
        "{}: {pool_name}, width {} ticks, fit {fit_days} days, score {score_days} days, \
         {warmup} days of warm-up",
        run.run_id, whole.width
    );
    println!(
        "  {:<24} {:>8} {:>8} {:>7} {:>13} {:>9} {:>9} {:>8} {:>8} {:>8}",
        "score window",
        "horizon",
        "margin",
        "credit",
        "odds on",
        "fit %",
        "adaptive",
        "wait",
        "flip",
        "close"
    );
    let mut folds = Vec::new();
    for (fit_from, score_from, score_to) in windows {
        let fit_to = Day(score_from.0 - 1);
        let window = |cursor: &mut FoldCursor, first: Day, last: Day| -> Result<_> {
            let history = cursor.fold(first.minus(warmup), last)?;
            let (mut settings, ..) = settings(
                run,
                strategy,
                Policy::Adaptive(base),
                &history,
                &tokens,
                whole.usd_reference.clone(),
                first,
                last,
            )?;
            settings.block_fees = fees.clone();
            Ok((history, settings))
        };
        let fit_window = window(&mut fits, fit_from, fit_to)?;
        let score_window = window(&mut scores, score_from, score_to)?;
        let result = |(history, window): &(History, Settings), policy: Policy| -> Result<f64> {
            let settings = Settings {
                policy,
                ..window.clone()
            };
            Ok(
                engine::run(history.snapshot.state.clone(), &history.events, &settings)?
                    .summary
                    .result_pct,
            )
        };

        let mut best: Option<(AdaptiveParams, f64)> = None;
        for params in calibration_grid(&base, pinned) {
            let fitted = result(&fit_window, Policy::Adaptive(params))?;
            if best.is_none_or(|(_, top)| fitted > top) {
                best = Some((params, fitted));
            }
        }
        let (chosen, fit_result) = best.expect("the grid is not empty");
        let mut fixed = [0.0; 3];
        for (slot, (rule, _)) in fixed.iter_mut().zip(FIXED) {
            *slot = result(&score_window, Policy::Fixed(rule))?;
        }
        let fold = Fold {
            fit_from,
            score_from,
            score_to,
            chosen,
            fit_result,
            adaptive: result(&score_window, Policy::Adaptive(chosen))?,
            fixed,
        };
        println!(
            "  {:<24} {:>7}h {:>7.1}% {:>7.2} {:>13} {:>9.3} {:>9.3} {:>8.3} {:>8.3} {:>8.3}",
            format!("{score_from} to {score_to}"),
            chosen.horizon / 3_600,
            chosen.switch_margin * 100.0,
            chosen.reinvest_credit,
            chosen.conditioning.name(),
            fold.fit_result,
            fold.adaptive,
            fold.fixed[0],
            fold.fixed[1],
            fold.fixed[2]
        );
        folds.push(fold);
    }
    Ok(Some(Calibration {
        pool_name,
        width: whole.width,
        folds,
    }))
}

/// Walk-forward calibration of the adaptive decision for every adaptive
/// run of an experiment: fit its settings on one window, score them on
/// the next against the three fixed rules, and say which one ships.
/// Returns what ships for each calibrated run: `adaptive` or a fixed rule.
pub fn calibrate(
    runs: &[ResolvedRun],
    root: &Path,
    results: &Path,
    chain: &str,
    fit_days: Option<u32>,
    score_days: Option<u32>,
) -> Result<Vec<(String, &'static str)>> {
    let mut calibrated = Vec::new();
    for run in runs {
        let config = &run.config;
        let window_days = |key: &str, default: u64| -> Result<u32> {
            Ok(
                (duration(&config.extra, &["calibration", key], default * DAY)? / DAY).max(1)
                    as u32,
            )
        };
        let fit_days = match fit_days {
            Some(days) => days,
            None => window_days("fit_window", 90)?,
        };
        let score_days = match score_days {
            Some(days) => days,
            None => window_days("score_window", 14)?,
        };
        let Some(Calibration {
            pool_name,
            width,
            folds,
        }) = calibrate_run(run, root, chain, fit_days, score_days)?
        else {
            continue;
        };

        let verdict = verdict(&folds);
        println!(
            "  {:<24} {:>8} {:>8} {:>7} {:>13} {:>9} {:>9.3} {:>8.3} {:>8.3} {:>8.3}",
            "out of sample, summed",
            "",
            "",
            "",
            "",
            "",
            verdict.adaptive_total,
            verdict.fixed_totals[0],
            verdict.fixed_totals[1],
            verdict.fixed_totals[2]
        );
        let path = results
            .join("calibration")
            .join(format!("{}.yml", run.run_id));
        let mut report = format!(
            "# Walk-forward calibration of the adaptive patience decision.\nrun: {}\npool: {pool_name}\nwidth_ticks: {}\nfit_days: {fit_days}\nscore_days: {score_days}\nships: {}\nout_of_sample_pct: {{ adaptive: {:.4}, wait: {:.4}, flip: {:.4}, close: {:.4} }}\n",
            run.run_id,
            width,
            verdict.ships,
            verdict.adaptive_total,
            verdict.fixed_totals[0],
            verdict.fixed_totals[1],
            verdict.fixed_totals[2]
        );
        if verdict.ships == "adaptive" {
            let p = verdict.latest.expect("a verdict for adaptive has folds");
            println!(
                "  the adaptive decision beat all three fixed rules out of sample: it ships, with \
                 the settings fitted on the newest window"
            );
            report.push_str(&format!(
                "patience: {{ mode: adaptive, horizon: {}h, switch_margin: {}, reinvest_credit: {}, lookback: {}d, conditioning: {}, min_samples: {} }}\n",
                p.horizon / 3_600,
                p.switch_margin * 100.0,
                p.reinvest_credit,
                p.lookback_days,
                p.conditioning.name(),
                p.min_samples
            ));
        } else {
            println!(
                "  the adaptive decision did not beat always-{} out of sample: the fixed rule ships",
                verdict.ships
            );
            report.push_str(&format!("patience: {{ mode: {} }}\n", verdict.ships));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        std::fs::write(&path, report)
            .with_context(|| format!("cannot write {}", path.display()))?;
        println!("  written to {}", path.display());
        println!();
        calibrated.push((run.run_id.clone(), verdict.ships));
    }
    if calibrated.is_empty() {
        bail!("the experiment has no run with `patience.mode: adaptive` to calibrate");
    }
    Ok(calibrated)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::chain_cmd::Tokens;
    use crate::demo_cmd::DEMO_POOL;
    use alloy_primitives::address;
    use lpbot_core::config::FloorsConfig;
    use lpbot_core::experiment::{resolve_experiment, RunOverrides};
    use lpbot_sim::tables::table_path;
    use std::path::PathBuf;

    fn strategy(yaml: &str) -> StrategyConfig {
        serde_yaml::from_str(yaml).unwrap()
    }

    const BASE: &str = "id: s\nkind: zone_round_trip\nvalue_token: WETH\n";

    /// Where a second simulated pool is stored, next to the demo pool.
    pub(crate) const OTHER_POOL: Address = address!("5157000000000000000000000000000000000002");

    /// A second simulated USDC/WETH pool, from another seed, stored under
    /// `OTHER_POOL` beside the demo pool in `lake`.
    pub(crate) fn store_other_pool(lake: &Path, tokens: &Tokens, days: u32) {
        let elsewhere = lake.with_extension("other");
        let _ = std::fs::remove_dir_all(&elsewhere);
        crate::demo_cmd::run(&elsewhere, "ethereum", tokens, days, 2).unwrap();
        for kind in ["events", "snapshots"] {
            let folder = |root: &Path, pool: Address| {
                root.join(kind)
                    .join("chain=ethereum")
                    .join(format!("pool={pool:#x}"))
            };
            std::fs::rename(folder(&elsewhere, DEMO_POOL), folder(lake, OTHER_POOL)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    /// The demo history over `days` days in a fresh folder, and the demo
    /// experiment's runs on a window of three days so the test stays quick.
    pub(crate) fn demo(label: &str, days: u32) -> (PathBuf, Vec<ResolvedRun>, Tokens) {
        let root = std::env::temp_dir().join(format!("lpbot-run-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut runs = resolve_experiment(
            &repo.join("experiments/demo-patience.yml"),
            &RunOverrides::default(),
        )
        .unwrap();
        for run in &mut runs {
            run.config.window.as_mut().unwrap().to = "2026-01-10".into();
        }
        let (_, tokens) = chain_addresses(&runs[0].config, "ethereum").unwrap();
        crate::demo_cmd::run(&root.join("lake"), "ethereum", &tokens, days, 1).unwrap();
        (root, runs, tokens)
    }

    /// The six tables of a run, as written.
    fn tables(results: &Path, run_id: &str) -> Vec<Vec<u8>> {
        lpbot_sim::RESULT_TABLES
            .iter()
            .map(|table| std::fs::read(table_path(results, table, run_id)).unwrap())
            .collect()
    }

    fn day(text: &str) -> Day {
        text.parse().unwrap()
    }

    #[test]
    fn an_entry_is_placed_by_the_zone_choice_unless_told_nearest() {
        assert_eq!(place(&strategy(BASE)).unwrap(), Place::Zone);
        for (yaml, want) in [
            ("entry: { place: null }", Place::Zone),
            ("entry: { place: zone }", Place::Zone),
            ("entry: { place: nearest }", Place::Nearest),
        ] {
            assert_eq!(
                place(&strategy(&format!("{BASE}{yaml}\n"))).unwrap(),
                want,
                "{yaml}"
            );
        }
        let err = place(&strategy(&format!("{BASE}entry: {{ place: wing }}\n")))
            .unwrap_err()
            .to_string();
        assert!(err.contains("zone") && err.contains("nearest"), "{err}");
    }

    #[test]
    fn the_random_entry_twin_is_read_as_a_seed_and_a_rate() {
        assert_eq!(random_entry(&strategy(BASE)).unwrap(), None);
        assert_eq!(
            random_entry(&strategy(&format!("{BASE}entry: {{ random: null }}\n"))).unwrap(),
            None
        );
        assert_eq!(
            random_entry(&strategy(&format!(
                "{BASE}entry: {{ random: {{ seed: 4, rate: 0.02 }} }}\n"
            )))
            .unwrap(),
            Some(RandomEntry {
                seed: 4,
                rate: 0.02
            })
        );
        for bad in [
            "{ rate: 0.02 }",
            "{ seed: 4 }",
            "{ seed: -1, rate: 0.02 }",
            "{ seed: 4, rate: 0 }",
            "{ seed: 4, rate: 1.5 }",
            "{ seed: 4, rate: 0.02, every: 2 }",
            "0.02",
        ] {
            let err = random_entry(&strategy(&format!("{BASE}entry: {{ random: {bad} }}\n")))
                .unwrap_err()
                .to_string();
            assert!(err.contains("entry.random"), "{bad}: {err}");
        }
    }

    #[test]
    fn a_named_pool_is_part_of_what_picks_the_pool() {
        let checksummed = DEMO_POOL.to_checksum(None);
        let named = strategy(&format!("{BASE}pool: \"{checksummed}\"\n"));
        assert_eq!(named_pool(&named).unwrap(), Some(DEMO_POOL));
        assert_eq!(named_pool(&strategy(BASE)).unwrap(), None);
        assert_eq!(
            named_pool(&strategy(&format!("{BASE}pool: null\n"))).unwrap(),
            None
        );
        for bad in ["pool: 5", "pool: [a, b]", "pool: \"0x51\""] {
            assert!(
                named_pool(&strategy(&format!("{BASE}{bad}\n"))).is_err(),
                "{bad}"
            );
        }
        let from = day("2026-01-08");
        let other = strategy(&format!(
            "{BASE}pool: \"{}\"\n",
            OTHER_POOL.to_checksum(None)
        ));
        assert_ne!(
            pool_key(&named, from).unwrap(),
            pool_key(&other, from).unwrap()
        );
        assert_ne!(
            pool_key(&named, from).unwrap(),
            pool_key(&strategy(BASE), from).unwrap()
        );
    }

    #[test]
    fn a_sweep_over_pools_trades_each_run_on_its_own_pool() {
        let (root, runs, tokens) = demo("pools", 11);
        let lake = root.join("lake");
        store_other_pool(&lake, &tokens, 11);

        let named = |run: &ResolvedRun, pool: Address, suffix: &str| {
            let mut run = run.clone();
            run.run_id = format!("{}-{suffix}", run.run_id);
            run.config.strategies[0]
                .extra
                .insert("pool".into(), Value::String(pool.to_checksum(None)));
            run
        };
        let first = named(&runs[1], DEMO_POOL, "demo");
        let second = named(&runs[1], OTHER_POOL, "other");
        run(
            &[first.clone(), second.clone()],
            &lake,
            &root.join("both"),
            "ethereum",
        )
        .unwrap();
        run(
            std::slice::from_ref(&second),
            &lake,
            &root.join("alone"),
            "ethereum",
        )
        .unwrap();

        // The second run traded its own pool, as it does on its own.
        assert_eq!(
            tables(&root.join("both"), &second.run_id),
            tables(&root.join("alone"), &second.run_id)
        );
        // And the two pools do give different results.
        let summary = |run_id: &str| {
            let table =
                lpbot_sim::tables::read_table(&table_path(&root.join("both"), "runs", run_id))
                    .unwrap();
            table.column("end_capital").cloned()
        };
        assert_ne!(summary(&first.run_id), summary(&second.run_id));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The demo experiment's second run with `costs.swap_route` set.
    fn with_route(run: &ResolvedRun, route: &str) -> ResolvedRun {
        let mut run = run.clone();
        let costs = run
            .config
            .extra
            .get_mut("costs")
            .and_then(Value::as_mapping_mut)
            .unwrap();
        costs.insert("swap_route".into(), Value::String(route.into()));
        run
    }

    #[test]
    fn swaps_take_the_best_quote_among_the_stored_pools_of_the_pair_in_backtests() {
        let (root, runs, tokens) = demo("route", 11);
        let lake = root.join("lake");
        store_other_pool(&lake, &tokens, 11);
        let mut caches = Caches::default();
        let own = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert!(own.settings.routes.is_empty());

        // The other pool of the pair is a route; the run's own pool is not.
        let best = with_route(&runs[1], "best");
        let ready = setup(&best, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.routes.len(), 1);
        assert_eq!(ready.settings.routes[0].name, "USDC/WETH 0.05");
        assert_ne!(ready.pool, OTHER_POOL);
        let out = engine::run(
            ready.history.snapshot.state.clone(),
            &ready.history.events,
            &ready.settings,
        )
        .unwrap();
        assert!(out.summary.end_capital > 0.0);
        // `own` is the default spelt out.
        let spelt = setup(
            &with_route(&runs[1], "own"),
            &lake,
            "ethereum",
            &mut caches,
            "backtest",
        )
        .unwrap();
        assert!(spelt.settings.routes.is_empty());

        // A paper run swaps through its own pool: the setting is refused.
        let error = setup(&best, &lake, "ethereum", &mut caches, "paper")
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("costs.swap_route"), "{error}");
        let error = setup(
            &with_route(&runs[1], "cheapest"),
            &lake,
            "ethereum",
            &mut caches,
            "backtest",
        )
        .err()
        .unwrap()
        .to_string();
        assert!(error.contains("own") && error.contains("best"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_run_takes_its_capital_in_dollars_or_in_whole_value_tokens() {
        let (root, runs, _) = demo("capital", 11);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let dollars = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(dollars.info.capital_usd, 10_000.0);
        let mut tokens = runs[1].clone();
        tokens.config.run.capital_usd = None;
        tokens.config.run.capital = Some(2.0);
        let ready = setup(&tokens, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.capital, U256::from(2u128 * 10u128.pow(18)));
        // Its dollars, beside it: two WETH at the price trading starts at,
        // which the dollar capital was converted at.
        let per_weth = 10_000.0 / (to_whole(dollars.settings.capital) / 1e18);
        assert!((ready.info.capital_usd / (2.0 * per_weth) - 1.0).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn to_whole(raw: U256) -> f64 {
        raw.to_string().parse().unwrap()
    }

    #[test]
    fn a_pool_without_a_dollar_stable_is_counted_in_its_value_token() {
        let (root, runs, _) = demo("neither", 11);
        let lake = root.join("lake");
        // USDC does not count as a dollar: USDC/WETH is then a pool like
        // WBTC/WETH, and no stored pool prices WETH in dollars (USDT).
        let mut run = runs[1].clone();
        run.config.universe.usd_stables = vec!["USDT".into()];
        // Ranking counts in dollars: the pool is named instead.
        run.config.strategies[0]
            .extra
            .insert("pool".into(), Value::String(DEMO_POOL.to_checksum(None)));
        let mut caches = Caches::default();
        let error = setup(&run, &lake, "ethereum", &mut caches, "backtest")
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("run.capital in whole WETH"), "{error}");
        run.config.run.capital_usd = None;
        run.config.run.capital = Some(2.0);
        let ready = setup(&run, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.dollar, Dollar::Neither);
        assert!(ready.settings.usd_reference.is_none());
        assert!(ready.info.capital_usd.is_nan());
        let out = engine::run(
            ready.history.snapshot.state.clone(),
            &ready.history.events,
            &ready.settings,
        )
        .unwrap();
        assert!(out.summary.result_pct.is_finite());
        assert!(out.summary.result_pct_usd.is_nan());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_value_token_is_priced_in_dollars_through_its_preferred_pool() {
        let (root, runs, tokens) = demo("reference", 11);
        let lake = root.join("lake");
        store_other_pool(&lake, &tokens, 11);
        let config = &runs[1].config;
        let stored = catalog(&lake, "ethereum").unwrap();
        assert_eq!(stored.len(), 2);
        let from: Day = "2026-01-08".parse().unwrap();
        let to: Day = "2026-01-10".parse().unwrap();
        let reference = usd_reference(&lake, "ethereum", config, &stored, "WETH", from, to)
            .unwrap()
            .unwrap();
        assert_eq!(reference.from, "USDC/WETH 0.05");
        // Minute by minute, from the day before the window to its end.
        let points = &reference.points;
        assert!(points.len() > 100);
        assert!(points.windows(2).all(|w| w[0].0 / 60 < w[1].0 / 60));
        assert!(points[0].0 >= from.minus(1).start() && points[0].0 < from.start());
        assert!(points.last().unwrap().0 < to.end());
        assert!(points
            .iter()
            .all(|(_, usd)| *usd > 100.0 && *usd < 100_000.0));
        // No stored pool pairs WBTC with a dollar.
        assert!(
            usd_reference(&lake, "ethereum", config, &stored, "WBTC", from, to)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dollar_prices_keep_the_last_swap_of_each_minute() {
        use lpbot_venues::uniswap_v3::events::PoolEvent;
        use lpbot_venues::uniswap_v3::pool::SwapEvent;
        use lpbot_venues::uniswap_v3::tick_math::get_sqrt_ratio_at_tick;
        let swap = |time: u64, tick: i32| TimedEvent {
            block: time,
            time,
            log_index: 0,
            event: PoolEvent::Swap(SwapEvent {
                amount0: Default::default(),
                amount1: Default::default(),
                sqrt_price_x96: get_sqrt_ratio_at_tick(tick).unwrap(),
                liquidity: 1,
                tick,
            }),
        };
        // Token1 per token0 at tick t is 1.0001^t for equal decimals.
        let events = [swap(60, 0), swap(90, 100), swap(120, 200), swap(185, 300)];
        let mut points = Vec::new();
        usd_points(&events, true, 18, 18, &mut points);
        let price = |tick: i32| 1.0001f64.powi(tick);
        assert_eq!(points.len(), 3);
        assert_eq!(points[0].0, 90);
        assert!((points[0].1 / price(100) - 1.0).abs() < 1e-9);
        assert!((points[2].1 / price(300) - 1.0).abs() < 1e-9);
        // The value token as token1: the inverse price, scaled by decimals
        // (a whole token1 of 18 decimals at tick 0 against token0 of 6).
        let mut inverse = Vec::new();
        usd_points(&events[..1], false, 6, 18, &mut inverse);
        assert!((inverse[0].1 / 1e12 - 1.0).abs() < 1e-9, "{inverse:?}");
    }

    #[test]
    fn runs_that_look_back_differently_load_their_own_history() {
        use lpbot_data::lake::replay_from_snapshot;

        let (root, runs, _) = demo("lookback", 11);
        let lake = root.join("lake");
        // A second snapshot, on 5 January: the state after the first four days.
        let snapshots = SnapshotStore::new(&lake);
        let first = snapshots
            .read("ethereum", DEMO_POOL, day("2026-01-01"))
            .unwrap();
        let (pool, _) =
            replay_from_snapshot(&lake, "ethereum", first.clone(), day("2026-01-04")).unwrap();
        snapshots
            .write(
                "ethereum",
                &StoredSnapshot {
                    block: first.block + 4 * 7_200,
                    day: day("2026-01-05"),
                    state: pool.snapshot(),
                    ..first
                },
            )
            .unwrap();

        let looking_back = |days: &str, suffix: &str| {
            let mut run = runs[1].clone();
            run.run_id = format!("{}-{suffix}", run.run_id);
            let zone = run.config.strategies[0].extra.get_mut("zone").unwrap();
            zone["lookbacks"] = serde_yaml::from_str(days).unwrap();
            run
        };
        // One day back starts from the snapshot of 5 January, seven days
        // back from the one of 1 January.
        let short = looking_back("[1d]", "short");
        let long = looking_back("[7d]", "long");
        run(
            &[short, long.clone()],
            &lake,
            &root.join("both"),
            "ethereum",
        )
        .unwrap();
        run(
            std::slice::from_ref(&long),
            &lake,
            &root.join("alone"),
            "ethereum",
        )
        .unwrap();
        assert_eq!(
            tables(&root.join("both"), &long.run_id),
            tables(&root.join("alone"), &long.run_id)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_run_refuses_a_pool_below_the_floors_unless_the_strategy_names_it() {
        let (root, runs, _) = demo("floors", 11);
        let lake = root.join("lake");
        let mut thin = runs[1].clone();
        thin.config.universe.floors = Some(FloorsConfig {
            volume_usd_per_day: 1e15,
            in_range_liquidity_usd: 1.0,
        });
        let error = format!(
            "{:#}",
            run(
                std::slice::from_ref(&thin),
                &lake,
                &root.join("runs"),
                "ethereum"
            )
            .unwrap_err()
        );
        for wanted in [
            "USDC/WETH 0.05",
            "daily volume",
            "universe.floors",
            "lpbot backfill --from 2026-01-01",
        ] {
            assert!(error.contains(wanted), "{wanted}: {error}");
        }

        // Named in the strategy, the pool is traded all the same.
        thin.config.strategies[0]
            .extra
            .insert("pool".into(), Value::String(DEMO_POOL.to_checksum(None)));
        run(&[thin], &lake, &root.join("runs"), "ethereum").unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_daily_volume_is_averaged_over_the_days_actually_stored() {
        let (root, runs, tokens) = demo("days", 11);
        let lake = root.join("lake");
        let config = &runs[1].config;
        let strategy = &config.strategies[0];

        // On 2 January only 1 January is stored before the window: its
        // average day is that one day, not a seventh of it.
        let (_, rows) = choose_pool(
            &lake,
            "ethereum",
            &tokens,
            config,
            strategy,
            day("2026-01-02"),
        )
        .unwrap();
        let ratio = rows[0].volume_per_day_usd / rows[0].volume_24h_usd;
        assert!((ratio - 1.0).abs() < 0.01, "{ratio}");
        assert!(rows[0].excluded.is_none(), "{:?}", rows[0].excluded);

        // A full week averages over seven days.
        let (_, week) = choose_pool(
            &lake,
            "ethereum",
            &tokens,
            config,
            strategy,
            day("2026-01-08"),
        )
        .unwrap();
        let ratio = week[0].volume_per_day_usd / week[0].volume_24h_usd;
        assert!((0.5..2.0).contains(&ratio), "{ratio}");

        // With nothing stored before the window the pool is not ranked,
        // and the run is refused with what to do.
        let error = format!(
            "{:#}",
            choose_pool(
                &lake,
                "ethereum",
                &tokens,
                config,
                strategy,
                day("2026-01-01")
            )
            .unwrap_err()
        );
        assert!(
            error.contains("no history stored")
                && error.contains("lpbot backfill --from 2025-12-25"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn runs_prepared_together_share_the_history_and_the_gas_they_agree_on() {
        let (root, runs, _) = demo("prepared-together", 10);
        let lake = root.join("lake");
        let mut cache = PreparedCache::default();
        let a = prepare_with(&runs[0], &lake, "ethereum", &mut cache).unwrap();
        let b = prepare_with(&runs[1], &lake, "ethereum", &mut cache).unwrap();
        assert_ne!(a.run_id, b.run_id);
        assert!(Arc::ptr_eq(&a.history, &b.history), "read once for both");
        let fees = |p: &Prepared| p.settings.block_fees.clone().expect("the demo stores gas");
        assert!(Arc::ptr_eq(&fees(&a), &fees(&b)));

        // Prepared alone, a run reads its own, and it is the same run.
        let alone = prepare_one(&runs[1], &lake, "ethereum").unwrap();
        assert!(!Arc::ptr_eq(&alone.history, &b.history));
        assert_eq!(alone.settings, b.settings);
        assert_eq!(alone.snapshot(), b.snapshot());
        assert_eq!(alone.events(), b.events());
        assert_eq!(
            alone.replay(&alone.settings).unwrap().summary,
            b.replay(&b.settings).unwrap().summary
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_history_is_read_before_the_first_run_is_replayed_and_nothing_after() {
        let (root, runs, _) = demo("read-first", 12);
        let runs = &runs[..3];
        let lake = root.join("lake");
        let (plain, early) = (root.join("plain"), root.join("early"));
        run(runs, &lake, &plain, "ethereum").unwrap();

        // What `lpbot run` releases the store's lock in: no run is written
        // yet, and the store can go without the runs noticing.
        let mut told = 0;
        run_with(runs, &lake, &early, "ethereum", || {
            told += 1;
            assert!(
                !early.exists(),
                "a run was written before the store was read"
            );
            std::fs::remove_dir_all(&lake).unwrap();
        })
        .unwrap();
        assert_eq!(told, 1);
        for resolved in runs {
            assert_eq!(
                tables(&early, &resolved.run_id),
                tables(&plain, &resolved.run_id),
                "{}",
                resolved.run_id
            );
        }

        // A run that cannot be read stops the command before any replay,
        // and the caller is not told the store was read.
        let gone = run_with(runs, &lake, &root.join("none"), "ethereum", || {
            panic!("told the store was read when it could not be")
        });
        assert!(gone.is_err());
        assert!(!root.join("none").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_demo_experiment_runs_end_to_end_and_writes_all_six_tables() {
        use lpbot_core::experiment::{resolve_experiment, RunOverrides};
        use lpbot_sim::tables::{read_table, table_path, Column};

        let root = std::env::temp_dir().join(format!("lpbot-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (lake, results) = (root.join("demo"), root.join("runs"));
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");

        let runs = resolve_experiment(
            &repo.join("experiments/demo-patience.yml"),
            &RunOverrides::default(),
        )
        .unwrap();
        assert_eq!(runs.len(), 12);
        let (_, tokens) = chain_addresses(&runs[0].config, "ethereum").unwrap();
        crate::demo_cmd::run(&lake, "ethereum", &tokens, 30, 1).unwrap();

        run(&runs, &lake, &results, "ethereum").unwrap();

        for resolved in &runs {
            for table in lpbot_sim::RESULT_TABLES {
                let path = table_path(&results, table, &resolved.run_id);
                assert!(path.is_file(), "{}", path.display());
            }
            let summary = read_table(&table_path(&results, "runs", &resolved.run_id)).unwrap();
            assert_eq!(summary.rows(), 1);
            assert_eq!(
                summary.column("config_hash"),
                Some(&Column::Text(vec![Some(resolved.config_hash.clone())]))
            );
            // 10,000 dollars at about 2,000 dollars per ETH.
            let Some(Column::Float(start)) = summary.column("start_capital") else {
                panic!("no start capital");
            };
            assert!((start[0].unwrap() - 5.0).abs() < 0.2, "{:?}", start);
            let series = read_table(&table_path(&results, "series", &resolved.run_id)).unwrap();
            assert!(series.rows() > 100);
            let rank = read_table(&table_path(&results, "pool_rank", &resolved.run_id)).unwrap();
            assert_eq!(rank.rows(), 1);
            let zones = read_table(&table_path(&results, "zone_map", &resolved.run_id)).unwrap();
            assert!(zones.rows() > 0);
        }

        // The same file, data and code give the same result.
        let first = table_path(&results, "campaigns", &runs[0].run_id);
        let before = std::fs::read(&first).unwrap();
        run(&runs[..1], &lake, &results, "ethereum").unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), before);

        // A window the stored history does not cover is refused with the remedy.
        let mut late = runs[0].clone();
        late.config.window.as_mut().unwrap().to = "2026-03-01".into();
        let error = run(&[late], &lake, &results, "ethereum").unwrap_err();
        assert!(format!("{error:#}").contains("lpbot backfill"), "{error:#}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The demo experiment's twelve runs, each as it is, with the odds'
    /// conditioning set to `off`, and scored over a day: `off` gives the
    /// same six tables, and scoring changes nothing but its own columns.
    /// The run as it is takes the code path of every run before
    /// conditioning existed (`TickBuckets::move_odds`, unchanged).
    #[test]
    fn unconditioned_odds_reproduce_the_demo_runs_and_scoring_adds_only_its_columns() {
        let (root, runs, _) = demo("conditioning", 11);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let mut replay = |run: &ResolvedRun| {
            let ready = setup(run, &lake, "ethereum", &mut caches, "backtest").unwrap();
            let out = engine::run(
                ready.history.snapshot.state.clone(),
                &ready.history.events,
                &ready.settings,
            )
            .unwrap();
            (ready, out)
        };
        let with = |run: &ResolvedRun, key: &str, value: &str| {
            let mut run = run.clone();
            run.config.strategies[0]
                .patience
                .extra
                .insert(key.into(), Value::from(value));
            run
        };
        let (mut decided, mut scored_rows) = (0, 0);
        for run in &runs {
            let (ready, plain) = replay(run);
            let tables = lpbot_sim::tables::result_tables(&ready.info, &plain, &ready.rank_rows);
            decided += plain
                .decisions
                .iter()
                .filter(|d| d.odds_basis.as_deref() == Some("unconditional"))
                .count();

            let (_, off) = replay(&with(run, "conditioning", "off"));
            assert_eq!(
                lpbot_sim::tables::result_tables(&ready.info, &off, &ready.rank_rows),
                tables,
                "{}",
                run.run_id
            );

            let (scoring, mut scored) = replay(&with(run, "score_horizon", "1d"));
            assert_eq!(scoring.settings.score_horizon, Some(DAY));
            let line = scores_line(&scored, "WETH", scoring.settings.score_horizon).unwrap();
            assert!(line.contains("scored over 1d"), "{line}");
            scored_rows += scored
                .decisions
                .iter()
                .filter(|d| d.result_wait.is_some())
                .count();
            for row in &mut scored.decisions {
                row.score_horizon = None;
                row.result_wait = None;
                row.result_flip = None;
                row.result_close = None;
            }
            assert_eq!(
                lpbot_sim::tables::result_tables(&ready.info, &scored, &ready.rank_rows),
                tables,
                "{}",
                run.run_id
            );
            assert_eq!(scores_line(&plain, "WETH", None), None);
        }
        assert!(decided > 0, "the adaptive demo runs decide");
        assert!(scored_rows > 0, "and some decisions are scored");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_score_horizon_is_a_duration_or_off() {
        let read = |yaml: &str| score_horizon(&strategy(&format!("{BASE}patience: {yaml}\n")));
        assert_eq!(read("{ mode: wait }").unwrap(), None);
        assert_eq!(read("{ mode: wait, score_horizon: null }").unwrap(), None);
        assert_eq!(read("{ mode: wait, score_horizon: off }").unwrap(), None);
        assert_eq!(
            read("{ mode: adaptive, score_horizon: 12h }").unwrap(),
            Some(12 * 3_600)
        );
        let refused = read("{ mode: wait, score_horizon: soon }").unwrap_err();
        assert!(
            refused.to_string().contains("patience.score_horizon"),
            "{refused}"
        );
        assert_eq!(duration_label(DAY), "1d");
        assert_eq!(duration_label(90 * 60), "90m");
        assert_eq!(duration_label(12 * 3_600), "12h");
        assert_eq!(duration_label(45), "45s");
    }

    #[test]
    fn a_window_open_at_the_end_is_read_and_refused_where_it_cannot_run() {
        let (root, mut runs, _) = demo("open-window", 3);
        let config = &mut runs[0].config;
        assert_eq!(
            run_window(config).unwrap(),
            (day("2026-01-08"), Some(day("2026-01-10")))
        );
        config.window.as_mut().unwrap().to = lpbot_core::config::OPEN_END.into();
        assert_eq!(run_window(config).unwrap(), (day("2026-01-08"), None));
        // A calibration or the gates need a last day, and say so.
        let refused = window(config).unwrap_err().to_string();
        assert!(refused.contains("open at the end"), "{refused}");
        assert!(refused.contains("give `to` a date"), "{refused}");
        // The open end is the newest day stored for the pool.
        assert_eq!(
            stored_end(&root.join("lake"), "ethereum", DEMO_POOL).unwrap(),
            day("2026-01-03")
        );
        assert!(stored_end(&root.join("lake"), "ethereum", OTHER_POOL).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One adaptive run of the demo pool with short lookbacks, its window
    /// from `from` to 17 January 2026, written as an experiment file in
    /// `root`.
    fn short_lookback_run(root: &Path, from: &str) -> ResolvedRun {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let base = repo.join("config/mainnet.yml").canonicalize().unwrap();
        let path = root.join(format!("calibrate-{from}.yml"));
        std::fs::write(
            &path,
            format!(
                "experiment: calibrate-{from}\nbase: {}\nmode: backtest\n\
                 window: {{ from: {from}, to: 2026-01-17 }}\n\
                 run: {{ capital_usd: 10000, loss_limit_pct: 10, autonomy: auto }}\n\
                 strategy: eth-zone-roundtrip\nsweep:\n  \
                 entry.width_ticks: [40]\n  patience.mode: [adaptive]\n  \
                 patience.conditioning: [off]\n  \
                 zone.lookbacks: [[1d, 2d]]\n",
                base.display()
            ),
        )
        .unwrap();
        let mut runs = resolve_experiment(&path, &RunOverrides::default()).unwrap();
        assert_eq!(runs.len(), 1);
        let mut run = runs.remove(0);
        // The odds over a day, which the base config leaves at its default.
        run.config.strategies[0]
            .patience
            .extra
            .insert("lookback".into(), Value::from("1d"));
        run
    }

    #[test]
    fn a_fold_replays_from_its_own_warm_up_whatever_the_window_starts_on() {
        let root = std::env::temp_dir().join(format!("lpbot-calibrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let early = short_lookback_run(&root, "2026-01-07");
        let late = short_lookback_run(&root, "2026-01-09");
        let lake = root.join("lake");
        let (_, tokens) = chain_addresses(&early.config, "ethereum").unwrap();
        crate::demo_cmd::run(&lake, "ethereum", &tokens, 30, 1).unwrap();

        // Two days of lookback, a day and a half for the odds, one of margin.
        let strategy = early.config.strategies.first().unwrap();
        assert_eq!(warmup_days(strategy).unwrap(), 3);

        // A fold starts from the pool as the stored history replays it to
        // the first block of its warm-up, with the events after it up to
        // the end of its score window.
        let history = load_history(
            &lake,
            "ethereum",
            DEMO_POOL,
            day("2026-01-07"),
            day("2026-01-17"),
            3,
        )
        .unwrap();
        assert_eq!(
            history.snapshot.day,
            day("2026-01-01"),
            "the demo's only one"
        );
        let mut cursor = FoldCursor::new(&history);
        let first = cursor.fold(day("2025-12-30"), day("2026-01-10")).unwrap();
        let fold = cursor.fold(day("2026-01-08"), day("2026-01-16")).unwrap();
        let (replayed, _) = lpbot_data::lake::replay_from_snapshot(
            &lake,
            "ethereum",
            history.snapshot.clone(),
            day("2026-01-07"),
        )
        .unwrap();
        assert_eq!(fold.snapshot.state, replayed.snapshot());
        assert_eq!(fold.snapshot.day, day("2026-01-08"));
        let stored = read_events(
            &lake,
            "ethereum",
            DEMO_POOL,
            day("2026-01-08"),
            day("2026-01-16"),
        )
        .unwrap();
        assert_eq!(fold.events, stored);
        assert!(fold.snapshot.block < stored[0].block);
        assert_eq!(
            first.snapshot.state, history.snapshot.state,
            "nothing before 2 January"
        );
        assert!(first.snapshot.block < fold.snapshot.block);

        // The folds both windows share come out the same, to the last bit:
        // the prices, the capital and the settings fitted.
        let calibrated = |run: &ResolvedRun| {
            calibrate_run(run, &lake, "ethereum", 3, 2)
                .unwrap()
                .unwrap()
                .folds
        };
        let (from_early, from_late) = (calibrated(&early), calibrated(&late));
        assert_eq!(from_early.len(), 4);
        assert_eq!(from_late.len(), 3);
        assert_eq!(from_early[1..], from_late[..]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn walk_forward_windows_never_score_on_what_they_fitted() {
        let day = |text: &str| text.parse::<Day>().unwrap();
        let windows = fold_windows(day("2026-01-08"), day("2026-01-30"), 8, 5);
        let text: Vec<String> = windows
            .iter()
            .map(|(a, b, c)| format!("{a} {b} {c}"))
            .collect();
        assert_eq!(
            text,
            vec![
                "2026-01-08 2026-01-16 2026-01-20",
                "2026-01-13 2026-01-21 2026-01-25",
                "2026-01-18 2026-01-26 2026-01-30",
            ]
        );
        for (fit_from, score_from, score_to) in &windows {
            assert!(fit_from < score_from && score_from <= score_to);
        }
        // Too short for a single fold, and windows of no length.
        assert!(fold_windows(day("2026-01-08"), day("2026-01-19"), 8, 5).is_empty());
        assert!(fold_windows(day("2026-01-08"), day("2026-01-30"), 0, 5).is_empty());
        assert!(fold_windows(day("2026-01-08"), day("2026-01-30"), 8, 0).is_empty());
    }

    #[test]
    fn the_next_look_is_due_its_next_after_the_block_the_last_was_shown_at() {
        // Before the first decision, the window's start.
        assert_eq!(next_look_due(&[], 500), 500);
        let decisions = parse_decisions(
            "{\"look\": 1000, \"action\": \"stay_out\", \"next\": \"1h\"}\n\
             {\"look\": 4600, \"at\": 4700, \"action\": \"hold\", \"next\": \"30m\"}\n",
        )
        .unwrap();
        // The block it was shown at, when recorded, not the look's time.
        assert_eq!(next_look_due(&decisions, 500), 4_700 + 1_800);
        assert_eq!(next_look_due(&decisions[..1], 500), 1_000 + 3_600);
    }

    #[test]
    fn the_adaptive_decision_ships_only_if_it_beats_every_fixed_rule() {
        let fold = |adaptive: f64, fixed: [f64; 3]| Fold {
            fit_from: Day(0),
            score_from: Day(8),
            score_to: Day(12),
            chosen: AdaptiveParams::default(),
            fit_result: 0.0,
            adaptive,
            fixed,
        };
        // Ahead in total, even though it lost one fold.
        let won = verdict(&[fold(1.0, [0.5, -1.0, -2.0]), fold(0.2, [0.4, 0.0, 0.1])]);
        assert_eq!(won.ships, "adaptive");
        assert!((won.adaptive_total - 1.2).abs() < 1e-12);
        assert_eq!(won.latest, Some(AdaptiveParams::default()));
        // Behind always-close in total: that rule ships.
        let lost = verdict(&[fold(1.0, [0.5, -1.0, 0.9]), fold(0.2, [0.4, 0.0, 0.5])]);
        assert_eq!(lost.ships, "close");
        // A tie is not a win, and no folds prove nothing.
        assert_eq!(verdict(&[fold(1.0, [1.0, 0.0, 0.0])]).ships, "wait");
        assert_eq!(verdict(&[]).ships, "wait");
        let grid = calibration_grid(&AdaptiveParams::default(), None);
        assert_eq!(grid.len(), 54);
        // A run that sets its conditioning keeps it.
        let pinned = calibration_grid(&AdaptiveParams::default(), Some(Conditioning::Distance));
        assert_eq!(pinned.len(), 18);
        assert!(pinned
            .iter()
            .all(|p| p.conditioning == Conditioning::Distance));
        for conditioning in Conditioning::ALL {
            assert_eq!(
                grid.iter()
                    .filter(|p| p.conditioning == conditioning)
                    .count(),
                18
            );
        }
        assert!(grid
            .iter()
            .all(|p| p.lookback_days == 30 && p.min_samples == 30));
    }

    #[test]
    fn the_patience_policy_is_a_fixed_rule_or_the_adaptive_settings() {
        let fixed = strategy(&format!("{BASE}patience: {{ mode: flip }}\n"));
        assert_eq!(policy(&fixed).unwrap(), Policy::Fixed(FixedRule::Flip));

        // The base config's `calibrated` margin means the default for now.
        let base = strategy(&format!(
            "{BASE}patience: {{ mode: adaptive, decide_every: 1h, switch_margin: calibrated }}\n"
        ));
        assert_eq!(
            policy(&base).unwrap(),
            Policy::Adaptive(AdaptiveParams::default())
        );
        let set = strategy(&format!(
            "{BASE}patience: {{ mode: adaptive, switch_margin: 0.5, horizon: 6h, reinvest_credit: 0, lookback: 14d }}\n"
        ));
        assert_eq!(
            policy(&set).unwrap(),
            Policy::Adaptive(AdaptiveParams {
                horizon: 6 * 3_600,
                switch_margin: 0.005,
                reinvest_credit: 0.0,
                lookback_days: 14,
                ..AdaptiveParams::default()
            })
        );
        let conditioned = strategy(&format!(
            "{BASE}patience: {{ mode: adaptive, conditioning: distance_time, min_samples: 12 }}\n"
        ));
        assert_eq!(
            policy(&conditioned).unwrap(),
            Policy::Adaptive(AdaptiveParams {
                conditioning: Conditioning::DistanceAndTime,
                min_samples: 12,
                ..AdaptiveParams::default()
            })
        );
        // `calibrated` runs as off, and is left for the calibrator to fit.
        let calibrated = strategy(&format!(
            "{BASE}patience: {{ mode: adaptive, conditioning: calibrated }}\n"
        ));
        assert_eq!(
            policy(&calibrated).unwrap(),
            Policy::Adaptive(AdaptiveParams::default())
        );
        assert_eq!(pinned_conditioning(&calibrated).unwrap(), None);
        assert_eq!(
            pinned_conditioning(&conditioned).unwrap(),
            Some(Conditioning::DistanceAndTime)
        );
        for bad in [
            "switch_margin: tight",
            "switch_margin: -1",
            "reinvest_credit: 2",
            "horizon: soon",
            "conditioning: on",
            "conditioning: 1",
            "min_samples: 0",
            "min_samples: 2.5",
        ] {
            let s = strategy(&format!("{BASE}patience: {{ mode: adaptive, {bad} }}\n"));
            assert!(policy(&s).is_err(), "{bad}");
        }
        assert_eq!(policy_name(&policy(&base).unwrap()), "adaptive");
        assert_eq!(policy_name(&policy(&fixed).unwrap()), "flip");
    }

    #[test]
    fn durations_are_read_with_their_unit() {
        assert_eq!(parse_duration("90s"), Some(90));
        assert_eq!(parse_duration("30m"), Some(1_800));
        assert_eq!(parse_duration("1h"), Some(3_600));
        assert_eq!(parse_duration("7d"), Some(604_800));
        assert_eq!(parse_duration(" 0m "), Some(0));
        for bad in ["", "h", "1", "1w", "-1h", "1.5h", "one hour"] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
    }

    #[test]
    fn units_combine_from_the_largest_down_each_once() {
        assert_eq!(parse_duration("4h10m"), Some(4 * 3_600 + 600));
        assert_eq!(parse_duration("1d12h"), Some(86_400 + 12 * 3_600));
        assert_eq!(parse_duration("2h0m15s"), Some(7_215));
        assert_eq!(parse_duration("1d1s"), Some(86_401));
        assert_eq!(parse_duration("90m"), Some(5_400));
        assert_eq!(parse_duration("213503982334601d7h0m15s"), Some(u64::MAX));
        for bad in [
            "10m4h",
            "1h1h",
            "4h 10m",
            "4h10",
            "h10m",
            "4h-10m",
            "4h10mm",
            "4h10x",
            "4h½m",
            "99999999999999999999s",
            "213503982334602d",
            "213503982334601d7h0m16s",
        ] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_entry_shape_is_one_sided_unless_set() {
        assert_eq!(entry_shape(&strategy(BASE)).unwrap(), Shape::OneSided);
        let around = strategy(&format!("{BASE}entry: {{ shape: around_price }}\n"));
        assert_eq!(entry_shape(&around).unwrap(), Shape::AroundPrice);
        let one = strategy(&format!("{BASE}entry: {{ shape: one_sided }}\n"));
        assert_eq!(entry_shape(&one).unwrap(), Shape::OneSided);
        let ladder = strategy(&format!("{BASE}entry: {{ shape: ladder }}\n"));
        let error = entry_shape(&ladder).unwrap_err().to_string();
        assert!(error.contains("one_sided or around_price"), "{error}");
    }

    #[test]
    fn a_move_in_percent_becomes_ticks_and_a_direction_is_named() {
        assert_eq!(pct_to_ticks(1.0), 100);
        assert_eq!(pct_to_ticks(5.0), 488);
        assert_eq!(pct_to_ticks(0.0), 0);
        assert_eq!(pct_to_ticks(-3.0), 0);
        assert_eq!(pct_to_ticks(f64::NAN), 0);
        assert_eq!(move_direction(&strategy(BASE)).unwrap(), MoveDirection::Any);
        let up = strategy(&format!("{BASE}entry: {{ move_direction: up }}\n"));
        assert_eq!(move_direction(&up).unwrap(), MoveDirection::Up);
        let down = strategy(&format!("{BASE}entry: {{ move_direction: down }}\n"));
        assert_eq!(move_direction(&down).unwrap(), MoveDirection::Down);
        let odd = strategy(&format!("{BASE}entry: {{ move_direction: sideways }}\n"));
        assert!(move_direction(&odd)
            .unwrap_err()
            .to_string()
            .contains("any, up or down"));
    }

    #[test]
    fn a_follow_file_is_cut_to_the_pool_and_owner() {
        let header = crate::lp_positions_cmd::HEADER;
        let pool = "0x88e6a0c2ddd26feeb64f039a2c41296fcb3f5640";
        let other_pool = "0x8ad599c3a0ff1de082011efddc58f1908eb6e6d8";
        let a = "0x00000000000000000000000000000000000000aa";
        let b = "0x00000000000000000000000000000000000000bb";
        let content = format!(
            "{header}\n\
             {a},7,{pool},USDC/WETH 0.05,-10,10,100,2000,120,3000,1,1,1,1,1,1\n\
             {a},8,{other_pool},USDC/WETH 0.3,-60,60,100,1500,,,1,1,0,0,0,0\n\
             {b},9,{pool},USDC/WETH 0.05,-20,20,90,1000,,,1,1,0,0,0,0\n"
        );
        let pool: Address = pool.parse().unwrap();
        let all = parse_follow(&content, pool, None).unwrap();
        // Both owners on the pool, by when they opened.
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].open_time, all[0].close_time), (1_000, None));
        assert_eq!(
            (all[1].lower, all[1].upper, all[1].close_time),
            (-10, 10, Some(3_000))
        );
        let only_a = parse_follow(&content, pool, Some(a.parse().unwrap())).unwrap();
        assert_eq!(only_a.len(), 1);
        assert!(parse_follow("owner,pool\n", pool, None).is_err());
        assert!(parse_follow(&format!("{header}\nnot,a,row\n"), pool, None).is_err());
    }

    #[test]
    fn a_wait_is_left_out_null_zero_or_a_duration() {
        let wait = |yaml: &str| {
            let map: BTreeMap<String, Value> = serde_yaml::from_str(yaml).unwrap();
            optional_wait(&map, &["exit", "recenter_after"])
        };
        assert_eq!(wait("exit: {}").unwrap(), None);
        assert_eq!(wait("exit: { recenter_after: null }").unwrap(), None);
        assert_eq!(wait("exit: { recenter_after: 0 }").unwrap(), Some(0));
        assert_eq!(wait("exit: { recenter_after: 0m }").unwrap(), Some(0));
        assert_eq!(wait("exit: { recenter_after: 6h }").unwrap(), Some(21_600));
        assert!(wait("exit: { recenter_after: soon }").is_err());
    }

    #[test]
    fn the_width_is_a_number_or_the_low_end_of_the_search_space() {
        let swept = strategy(&format!("{BASE}entry: {{ width_ticks: 40 }}\n"));
        assert_eq!(width_ticks(&swept).unwrap(), 40);
        let space = strategy(&format!(
            "{BASE}entry: {{ width_ticks: {{ min: 10, max: 80 }} }}\n"
        ));
        assert_eq!(width_ticks(&space).unwrap(), 10);
        for bad in [
            "entry: { width_ticks: 0 }",
            "entry: { width_ticks: wide }",
            "entry: {}",
            "",
        ] {
            assert!(
                width_ticks(&strategy(&format!("{BASE}{bad}\n"))).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_followed_owner_may_be_lowercase_or_checksummed() {
        let lower = "0x88e6a0c2ddd26feeb64f039a2c41296fcb3f5640";
        let checksummed = "0x88e6A0c2dDD26FEEb64F039a2c41296FcB3f5640";
        assert_eq!(
            owner_address(lower).unwrap(),
            owner_address(checksummed).unwrap()
        );
        assert!(owner_address("0x88E6a0c2ddd26feeb64f039a2c41296fcb3f5640").is_err());
        assert!(owner_address("0x88e6").is_err());
    }

    #[test]
    fn gas_is_priced_from_the_chain_unless_fixed() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/mainnet.yml");
        let mut config = crate::chain_cmd::load_base_config(&path).unwrap();
        assert!(gas_from_chain(&config).unwrap());
        assert_eq!(priority_fee(&config).unwrap(), None, "the block's median");
        let costs = |yaml: &str| serde_yaml::from_str::<Value>(yaml).unwrap();
        config.extra.insert(
            "costs".into(),
            costs("{ gas: fixed, priority_fee_gwei: 0.05 }"),
        );
        assert!(!gas_from_chain(&config).unwrap());
        assert_eq!(priority_fee(&config).unwrap(), Some(0.05));
        config.extra.insert(
            "costs".into(),
            costs("{ gas: blocks, priority_fee_gwei: -1 }"),
        );
        assert!(gas_from_chain(&config).is_err());
        assert!(priority_fee(&config).is_err());
    }

    #[test]
    fn a_run_says_which_gas_its_config_asks_for() {
        let (root, runs, _) = demo("gas-label", 10);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let plain = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert!(plain.settings.block_fees.is_some(), "the demo stores gas");
        assert_eq!(plain.info.gas_prices, "chain");

        let mut fixed = runs[1].clone();
        fixed
            .config
            .extra
            .get_mut("costs")
            .and_then(Value::as_mapping_mut)
            .unwrap()
            .insert("gas".into(), Value::from("fixed"));
        let ready = setup(&fixed, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert!(ready.settings.block_fees.is_none());
        assert_eq!(ready.info.gas_prices, "fixed");

        // A window the pool has not traded in yet, as a forward run's on
        // its first day: the day is stored and holds no event, so there
        // are no prices to read so far, and the gas is still the chain's.
        EventStore::new(&lake)
            .write_day("ethereum", plain.pool, day("2026-01-11"), &[], false)
            .unwrap();
        let mut ahead = runs[1].clone();
        let window = ahead.config.window.as_mut().unwrap();
        window.from = "2026-01-11".into();
        window.to = "open".into();
        let ready = setup(&ahead, &lake, "ethereum", &mut caches, "paper").unwrap();
        assert!(ready.settings.block_fees.is_none());
        assert_eq!(ready.info.gas_prices, "chain");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_distance_of_an_entry_from_the_price_is_whole_ticks_or_left_out() {
        assert_eq!(min_gap_ticks(&strategy(BASE)).unwrap(), 0);
        let with = |entry: &str| strategy(&format!("{BASE}entry: {entry}\n"));
        assert_eq!(min_gap_ticks(&with("{ min_gap_ticks: null }")).unwrap(), 0);
        assert_eq!(min_gap_ticks(&with("{ min_gap_ticks: 0 }")).unwrap(), 0);
        assert_eq!(min_gap_ticks(&with("{ min_gap_ticks: 300 }")).unwrap(), 300);
        // One that cannot be read is refused, never taken for none.
        for bad in ["3%", "-60", "1.5", "true", "[300]", "20000"] {
            let refused = min_gap_ticks(&with(&format!("{{ min_gap_ticks: {bad} }}")))
                .unwrap_err()
                .to_string();
            assert!(refused.contains("entry.min_gap_ticks"), "{bad}: {refused}");
        }
        // Around the price there is no side to place it on.
        let around = min_gap_ticks(&with("{ shape: around_price, min_gap_ticks: 300 }"))
            .unwrap_err()
            .to_string();
        assert!(around.contains("around_price"), "{around}");
        assert_eq!(
            min_gap_ticks(&with("{ shape: around_price, min_gap_ticks: 0 }")).unwrap(),
            0
        );

        // Set in an experiment, it reaches the engine; left out, entries
        // are next to the price, as in every run before it existed.
        let (root, runs, _) = demo("min-gap", 11);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let plain = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(plain.settings.min_gap, 0);
        let mut ahead = runs[1].clone();
        let entry = ahead.config.strategies[0]
            .extra
            .get_mut("entry")
            .and_then(Value::as_mapping_mut)
            .unwrap();
        entry.insert("min_gap_ticks".into(), Value::from(300));
        let ready = setup(&ahead, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.min_gap, 300);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_bound_on_an_exits_gas_is_a_percentage_or_left_out() {
        assert_eq!(max_exit_gas_pct(&strategy(BASE)).unwrap(), None);
        let with = |exit: &str| strategy(&format!("{BASE}exit: {exit}\n"));
        assert_eq!(
            max_exit_gas_pct(&with("{ max_gas_pct: null }")).unwrap(),
            None
        );
        assert_eq!(
            max_exit_gas_pct(&with("{ max_gas_pct: 2 }")).unwrap(),
            Some(2.0)
        );
        assert_eq!(
            max_exit_gas_pct(&with("{ max_gas_pct: 0.5 }")).unwrap(),
            Some(0.5)
        );
        // A bound that cannot be read is refused, never taken for no bound.
        for bad in ["2%", "0", "-1", "true", "[2]"] {
            let refused = max_exit_gas_pct(&with(&format!("{{ max_gas_pct: {bad} }}")))
                .unwrap_err()
                .to_string();
            assert!(refused.contains("exit.max_gas_pct"), "{bad}: {refused}");
        }

        // Set in an experiment, it reaches the engine; left out, it is off,
        // as in every run before it existed.
        let (root, runs, _) = demo("exit-gas", 11);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let plain = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(plain.settings.max_exit_gas_pct, None);
        let mut bounded = runs[1].clone();
        let exit = bounded.config.strategies[0]
            .extra
            .entry("exit".into())
            .or_insert_with(|| Value::Mapping(Default::default()))
            .as_mapping_mut()
            .unwrap();
        exit.insert("max_gas_pct".into(), Value::from(2));
        let ready = setup(&bounded, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.max_exit_gas_pct, Some(2.0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_cap_on_an_exits_gas_price_and_its_longest_wait_are_read_or_left_out() {
        let with = |exit: &str| strategy(&format!("{BASE}exit: {exit}\n"));
        let wait = |s: &StrategyConfig| optional_duration(&s.extra, &["exit", "max_gas_wait"]);
        assert_eq!(max_exit_gas_gwei(&strategy(BASE)).unwrap(), None);
        assert_eq!(wait(&strategy(BASE)).unwrap(), None);
        let none = with("{ max_gas_gwei: null, max_gas_wait: null }");
        assert_eq!(max_exit_gas_gwei(&none).unwrap(), None);
        assert_eq!(wait(&none).unwrap(), None);
        let set = with("{ max_gas_gwei: 150, max_gas_wait: 1h }");
        assert_eq!(max_exit_gas_gwei(&set).unwrap(), Some(150.0));
        assert_eq!(wait(&set).unwrap(), Some(3_600));
        assert_eq!(wait(&with("{ max_gas_wait: 30m }")).unwrap(), Some(1_800));
        // Neither is taken for nothing when it cannot be read.
        for bad in ["150 gwei", "0", "-1", "true", "[150]"] {
            let refused = max_exit_gas_gwei(&with(&format!("{{ max_gas_gwei: {bad} }}")))
                .unwrap_err()
                .to_string();
            assert!(refused.contains("exit.max_gas_gwei"), "{bad}: {refused}");
        }
        for bad in ["60", "0s", "soon", "true"] {
            let refused = wait(&with(&format!("{{ max_gas_wait: {bad} }}")))
                .unwrap_err()
                .to_string();
            assert!(refused.contains("max_gas_wait"), "{bad}: {refused}");
        }

        // Set in an experiment, they reach the engine; left out, they are
        // off, as in every run before they existed.
        let (root, runs, _) = demo("exit-gas-wait", 11);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let plain = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(plain.settings.max_exit_gas_gwei, None);
        assert_eq!(plain.settings.max_exit_gas_wait, None);
        let mut waiting = runs[1].clone();
        let exit = waiting.config.strategies[0]
            .extra
            .entry("exit".into())
            .or_insert_with(|| Value::Mapping(Default::default()))
            .as_mapping_mut()
            .unwrap();
        exit.insert("max_gas_gwei".into(), Value::from(150));
        exit.insert("max_gas_wait".into(), Value::from("1h"));
        let ready = setup(&waiting, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.max_exit_gas_gwei, Some(150.0));
        assert_eq!(ready.settings.max_exit_gas_wait, Some(3_600));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_gas_cap_on_entries_is_a_number_of_gwei_or_left_out() {
        assert_eq!(max_gas_gwei(&strategy(BASE)).unwrap(), None);
        let with = |entry: &str| strategy(&format!("{BASE}entry: {entry}\n"));
        assert_eq!(max_gas_gwei(&with("{ max_gas_gwei: null }")).unwrap(), None);
        assert_eq!(
            max_gas_gwei(&with("{ max_gas_gwei: 30 }")).unwrap(),
            Some(30.0)
        );
        assert_eq!(
            max_gas_gwei(&with("{ max_gas_gwei: 0.5 }")).unwrap(),
            Some(0.5)
        );
        // A cap that cannot be read is refused, never taken for no cap.
        for bad in ["30 gwei", "0", "-1", "true", "[30]"] {
            let refused = max_gas_gwei(&with(&format!("{{ max_gas_gwei: {bad} }}")))
                .unwrap_err()
                .to_string();
            assert!(refused.contains("entry.max_gas_gwei"), "{bad}: {refused}");
        }

        // Swept in an experiment, it reaches the engine; left out, it is
        // off, as in every run before it existed.
        let (root, runs, _) = demo("gas-cap", 11);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let plain = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(plain.settings.max_gas_gwei, None);
        let mut capped = runs[1].clone();
        let entry = capped.config.strategies[0]
            .extra
            .get_mut("entry")
            .and_then(Value::as_mapping_mut)
            .unwrap();
        entry.insert("max_gas_gwei".into(), Value::from(30));
        let ready = setup(&capped, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.max_gas_gwei, Some(30.0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A run of the demo experiment with one `sim` setting set, as an
    /// experiment's `set` block sets it.
    pub(crate) fn with_sim(run: &ResolvedRun, key: &str, value: Value) -> ResolvedRun {
        let mut run = run.clone();
        let sim = run
            .config
            .extra
            .get_mut("sim")
            .and_then(Value::as_mapping_mut)
            .unwrap();
        sim.insert(key.into(), value);
        run
    }

    #[test]
    fn an_action_is_filled_before_its_blocks_events_unless_the_run_says_after() {
        // The base config leaves the setting out: every run that does not
        // set it is filled as runs always were.
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/mainnet.yml");
        let mut config = crate::chain_cmd::load_base_config(&path).unwrap();
        assert!(lookup(&config.extra, &["sim", "fill"]).is_none());
        assert_eq!(fill(&config).unwrap(), Fill::BlockStart);
        let sim = |yaml: &str| serde_yaml::from_str::<Value>(yaml).unwrap();
        for (yaml, wanted) in [
            ("{ fill: block_start }", Fill::BlockStart),
            ("{ fill: block_end }", Fill::BlockEnd),
            ("{ fill: null }", Fill::BlockStart),
        ] {
            config.extra.insert("sim".into(), sim(yaml));
            assert_eq!(fill(&config).unwrap(), wanted, "{yaml}");
        }
        for yaml in ["{ fill: end }", "{ fill: 1 }", "{ fill: true }"] {
            config.extra.insert("sim".into(), sim(yaml));
            let refused = fill(&config).unwrap_err().to_string();
            assert!(
                refused.contains("block_start") && refused.contains("block_end"),
                "{refused}"
            );
        }

        // An experiment sets it with `set`, and it reaches the engine: the
        // demo run trades the same blocks to another result.
        let (root, runs, _) = demo("fill", 11);
        let lake = root.join("lake");
        let mut caches = Caches::default();
        let plain = setup(&runs[1], &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(plain.settings.fill, Fill::BlockStart);
        let after = with_sim(&runs[1], "fill", Value::String("block_end".into()));
        let ready = setup(&after, &lake, "ethereum", &mut caches, "backtest").unwrap();
        assert_eq!(ready.settings.fill, Fill::BlockEnd);
        let result = |ready: &RunSetup| {
            engine::run(
                ready.history.snapshot.state.clone(),
                &ready.history.events,
                &ready.settings,
            )
            .unwrap()
        };
        let (before, behind) = (result(&plain), result(&ready));
        assert!(!before.steps.is_empty() && !behind.steps.is_empty());
        assert_ne!(before.steps, behind.steps);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lookbacks_are_durations_with_a_default() {
        assert_eq!(
            lookbacks(&strategy(BASE)).unwrap(),
            vec![7 * DAY, 30 * DAY, 90 * DAY]
        );
        let two = strategy(&format!("{BASE}zone: {{ lookbacks: [6h, 14d] }}\n"));
        assert_eq!(lookbacks(&two).unwrap(), vec![6 * 3_600, 14 * DAY]);
        assert_eq!(history_days(&two).unwrap(), 14);
        let short = strategy(&format!("{BASE}zone: {{ lookbacks: [1h, 30h] }}\n"));
        assert_eq!(history_days(&short).unwrap(), 2, "rounded up to whole days");
        for bad in ["[0s]", "[]", "[7]", "weekly"] {
            let s = strategy(&format!("{BASE}zone: {{ lookbacks: {bad} }}\n"));
            assert!(lookbacks(&s).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_regime_is_read_in_percent_and_asks_for_its_history() {
        let off = regime(&strategy(BASE)).unwrap();
        assert_eq!(off, Regime::off());
        assert_eq!(history_days(&strategy(BASE)).unwrap(), 90);

        let set = strategy(&format!(
            "{BASE}zone: {{ lookbacks: [1d, 7d] }}\nregime: {{ trend_window: 60d, trend_min_pct: -5, \
             trend_max_pct: 10, chop_window: 3d, max_efficiency: 0.3, band_window: 14d, band_min: \
             0.2, band_max: 0.8 }}\nexit: {{ trend_min_pct: -15 }}\n"
        ));
        let read = regime(&set).unwrap();
        assert_eq!(read.trend_window, 60 * DAY);
        // About 100 ticks a percent, a little more on the way down.
        let near = |ticks: Option<f64>, wanted: f64| (ticks.unwrap() - wanted).abs() < 0.5;
        assert!(near(read.trend_min_ticks, -513.0), "{read:?}");
        assert!(near(read.trend_max_ticks, 953.0), "{read:?}");
        assert!(near(read.exit_trend_min_ticks, -1625.0), "{read:?}");
        assert_eq!(read.exit_trend_max_ticks, None);
        assert_eq!(
            (read.chop_window, read.max_efficiency),
            (3 * DAY, Some(0.3))
        );
        assert_eq!(read.min_efficiency, None);
        assert_eq!(
            (read.band_window, read.band_min, read.band_max),
            (14 * DAY, Some(0.2), Some(0.8))
        );
        // The trend window is the longest thing the run looks back on.
        assert_eq!(history_days(&set).unwrap(), 60);

        // A gate that is off does not ask for its window's history.
        let unused = strategy(&format!(
            "{BASE}zone: {{ lookbacks: [1d, 7d] }}\nregime: {{ trend_window: 60d }}\n"
        ));
        assert_eq!(history_days(&unused).unwrap(), 7);
        // null is off, as a sweep writes it.
        let null = strategy(&format!("{BASE}regime: {{ trend_min_pct: null }}\n"));
        assert_eq!(regime(&null).unwrap(), Regime::off());

        for bad in [
            "regime: { trend_min_pct: -100 }",
            "regime: { trend_max_pct: up }",
            "exit: { trend_max_pct: -250 }",
            "regime: { band_window: 0d, band_min: 0.2 }",
            "regime: { trend_window: monthly }",
        ] {
            let s = strategy(&format!("{BASE}{bad}\n"));
            assert!(regime(&s).is_err(), "{bad}");
        }
    }

    #[test]
    fn settings_paths_are_followed_into_nested_maps() {
        let s = strategy(&format!(
            "{BASE}capital_share: 0.25\nentry: {{ check_every: 30m, move_margin: 2 }}\n"
        ));
        assert_eq!(number(&s.extra, &["capital_share"]), Some(0.25));
        assert_eq!(number(&s.extra, &["entry", "move_margin"]), Some(2.0));
        assert_eq!(number(&s.extra, &["entry", "absent"]), None);
        assert_eq!(
            duration(&s.extra, &["entry", "check_every"], 5).unwrap(),
            1_800
        );
        assert_eq!(duration(&s.extra, &["entry", "absent"], 5).unwrap(), 5);
        let bad = strategy(&format!("{BASE}entry: {{ check_every: soon }}\n"));
        let error = duration(&bad.extra, &["entry", "check_every"], 5).unwrap_err();
        assert!(error.to_string().contains("entry.check_every"), "{error}");
    }
}
