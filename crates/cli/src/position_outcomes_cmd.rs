//! `lpbot position-outcomes`: what became of every position on the stored
//! pools, from the stored history.
//!
//! It replays every pool from its snapshot with the position manager's
//! logs beside it, block by block, and writes one row per position
//! emptied and one per position still in a pool at the end: what it put
//! in, took out and collected, each movement counted at the price of its
//! block in either token and in dollars, against holding the deposit,
//! with its range, how long it held and how long the price was inside,
//! and where the price had been before it opened
//! (`lpbot_data::outcomes`).
//!
//! The rows go to `<out>/position_outcomes/<YYYY-MM>.parquet`, by the
//! month a position was emptied, and `open.parquet` for what was left at
//! the end. This is a file for study: it is not one of the result tables
//! and nothing loads it into the database.
//!
//! With a node, positions first met are read from it as they were the
//! block before, so each is known to start from nothing or not, and the
//! position manager's days are fetched where they are not stored. Offline
//! the manager's days must be stored already, and a position first met in
//! a range others hold is not counted as whole.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use alloy_primitives::Address;
use anyhow::{anyhow, bail, Context, Result};
use lpbot_core::Config;
use lpbot_data::day::Day;
use lpbot_data::live::{HeadSource, LiveError, LiveState, NodeHead};
use lpbot_data::manager::first_missing_day;
use lpbot_data::outcomes::{replay_outcomes, Outcome, SeedReader};
use lpbot_data::positions::{PositionId, Wanted};
use lpbot_sim::live_tables::PoolLabel;
use lpbot_sim::tables::{write_table, Column, Table};

use crate::chain_cmd::Chain;
use crate::pool_stats_cmd::{DollarSide, Quote};
use crate::watch_cmd::{last_common_day, plan, store_manager, Pricing};

/// The folder under `--out` the files go to, and the table's name.
pub const TABLE: &str = "position_outcomes";

/// The file of what was still in the pools at the end.
pub const OPEN_FILE: &str = "open";

/// What `position-outcomes` was asked to do.
pub struct OutcomesArgs<'a> {
    pub lake: &'a Path,
    pub out: &'a Path,
    /// Pools to follow; empty means every stored pool.
    pub pools: &'a [Address],
    /// Start at the newest snapshot on or before this day; the earliest
    /// when `None`.
    pub from: Option<Day>,
    /// The last day to replay; the last day every pool has stored when
    /// `None`.
    pub to: Option<Day>,
    pub threads: usize,
}

/// One position's outcome as the file holds it: whole tokens, prices as
/// token1 per token0.
#[derive(Debug, Clone, PartialEq)]
pub struct OutcomeRow {
    pub pool: String,
    pub pool_name: String,
    pub symbol0: String,
    pub symbol1: String,
    pub fee_pips: u32,
    /// Which token is the dollar stable: 0, 1 or neither.
    pub dollar_token: Option<i64>,
    /// `nft` or `pool`.
    pub kind: &'static str,
    pub token_id: Option<u64>,
    pub owner: String,
    /// `closed`, `uncollected` or `open`.
    pub ended: &'static str,
    pub whole: bool,
    pub tick_lower: i32,
    pub tick_upper: i32,
    pub opened_block: Option<u64>,
    pub opened_time: Option<u64>,
    pub opened_tick: Option<i32>,
    pub opened_price: Option<f64>,
    pub closed_block: Option<u64>,
    pub closed_time: Option<u64>,
    pub closed_tick: Option<i32>,
    pub closed_price: Option<f64>,
    pub changed_block: u64,
    pub changed_time: u64,
    pub deposited: (f64, f64),
    pub withdrawn: (f64, f64),
    pub collected: (f64, f64),
    pub fees: (f64, f64),
    pub left: (f64, f64),
    /// The deposits counted as token0, as token1 and in dollars.
    pub put_in: (f64, f64, Option<f64>),
    /// The payouts and what is left, counted the same ways.
    pub taken_out: (f64, f64, Option<f64>),
    pub against_holding: Option<f64>,
    pub return_token0: Option<f64>,
    pub return_token1: Option<f64>,
    pub deposits: u32,
    pub withdrawals: u32,
    pub collects: u32,
    pub seconds_held: u64,
    pub seconds_in_range: u64,
    pub tick_before: [Option<i32>; 3],
    pub hourly_swing: Option<f64>,
}

/// An outcome in whole tokens, with the pool's names.
pub fn outcome_row(label: &PoolLabel, quote: &Quote, fee_pips: u32, o: &Outcome) -> OutcomeRow {
    let whole = |a: (f64, f64)| (quote.whole0(a.0), quote.whole1(a.1));
    let price = |raw: f64| quote.one_per_zero(raw);
    let returns = o.returns();
    OutcomeRow {
        pool: label.pool.clone(),
        pool_name: label.name.clone(),
        symbol0: quote.symbol0.clone(),
        symbol1: quote.symbol1.clone(),
        fee_pips,
        dollar_token: quote.dollar.map(|side| match side {
            DollarSide::Zero => 0,
            DollarSide::One => 1,
        }),
        kind: match o.id {
            PositionId::Nft(_) => "nft",
            PositionId::Pool(_) => "pool",
        },
        token_id: match o.id {
            PositionId::Nft(token) => Some(token),
            PositionId::Pool(_) => None,
        },
        owner: format!("{:#x}", o.owner),
        ended: o.end.name(),
        whole: o.whole,
        tick_lower: o.range.tick_lower,
        tick_upper: o.range.tick_upper,
        opened_block: o.first.map(|m| m.at.block),
        opened_time: o.first.map(|m| m.at.time),
        opened_tick: o.first.map(|m| m.tick),
        opened_price: o.first.map(|m| price(m.price)),
        closed_block: o.last.map(|m| m.at.block),
        closed_time: o.last.map(|m| m.at.time),
        closed_tick: o.last.map(|m| m.tick),
        closed_price: o.last.map(|m| price(m.price)),
        changed_block: o.changed.block,
        changed_time: o.changed.time,
        deposited: whole(o.deposited),
        withdrawn: whole(o.withdrawn),
        collected: whole(o.collected),
        fees: whole(o.fees),
        left: whole(o.left),
        put_in: (
            quote.whole0(o.put_in.token0),
            quote.whole1(o.put_in.token1),
            o.put_in.usd,
        ),
        taken_out: (
            quote.whole0(o.taken_out.token0),
            quote.whole1(o.taken_out.token1),
            o.taken_out.usd,
        ),
        against_holding: o.against_holding(),
        return_token0: returns.map(|r| r.0),
        return_token1: returns.map(|r| r.1),
        deposits: o.deposits,
        withdrawals: o.withdrawals,
        collects: o.collects,
        seconds_held: o.seconds_held,
        seconds_in_range: o.seconds_in_range,
        tick_before: o.tick_before,
        hourly_swing: o.hourly_swing,
    }
}

/// The rows as a table, one column a field.
pub fn outcomes_table(rows: &[OutcomeRow]) -> Table {
    let text =
        |f: &dyn Fn(&OutcomeRow) -> String| Column::Text(rows.iter().map(|r| Some(f(r))).collect());
    let float = |f: &dyn Fn(&OutcomeRow) -> Option<f64>| {
        Column::Float(
            rows.iter()
                .map(|r| f(r).filter(|x| x.is_finite()))
                .collect(),
        )
    };
    let int = |f: &dyn Fn(&OutcomeRow) -> Option<i64>| Column::Int(rows.iter().map(f).collect());
    let count = |x: u64| i64::try_from(x).ok();
    let columns: Vec<(&str, Column)> = vec![
        ("pool", text(&|r| r.pool.clone())),
        ("pool_name", text(&|r| r.pool_name.clone())),
        ("symbol0", text(&|r| r.symbol0.clone())),
        ("symbol1", text(&|r| r.symbol1.clone())),
        ("fee_pips", int(&|r| Some(i64::from(r.fee_pips)))),
        ("dollar_token", int(&|r| r.dollar_token)),
        ("kind", text(&|r| r.kind.to_string())),
        ("token_id", int(&|r| r.token_id.and_then(count))),
        ("owner", text(&|r| r.owner.clone())),
        ("ended", text(&|r| r.ended.to_string())),
        (
            "whole",
            Column::Flag(rows.iter().map(|r| Some(r.whole)).collect()),
        ),
        ("tick_lower", int(&|r| Some(i64::from(r.tick_lower)))),
        ("tick_upper", int(&|r| Some(i64::from(r.tick_upper)))),
        ("opened_block", int(&|r| r.opened_block.and_then(count))),
        ("opened_time", int(&|r| r.opened_time.and_then(count))),
        ("opened_tick", int(&|r| r.opened_tick.map(i64::from))),
        ("opened_price", float(&|r| r.opened_price)),
        ("closed_block", int(&|r| r.closed_block.and_then(count))),
        ("closed_time", int(&|r| r.closed_time.and_then(count))),
        ("closed_tick", int(&|r| r.closed_tick.map(i64::from))),
        ("closed_price", float(&|r| r.closed_price)),
        ("changed_block", int(&|r| count(r.changed_block))),
        ("changed_time", int(&|r| count(r.changed_time))),
        ("deposited0", float(&|r| Some(r.deposited.0))),
        ("deposited1", float(&|r| Some(r.deposited.1))),
        ("withdrawn0", float(&|r| Some(r.withdrawn.0))),
        ("withdrawn1", float(&|r| Some(r.withdrawn.1))),
        ("collected0", float(&|r| Some(r.collected.0))),
        ("collected1", float(&|r| Some(r.collected.1))),
        ("fees0", float(&|r| Some(r.fees.0))),
        ("fees1", float(&|r| Some(r.fees.1))),
        ("left0", float(&|r| Some(r.left.0))),
        ("left1", float(&|r| Some(r.left.1))),
        ("in_token0", float(&|r| Some(r.put_in.0))),
        ("in_token1", float(&|r| Some(r.put_in.1))),
        ("in_usd", float(&|r| r.put_in.2)),
        ("out_token0", float(&|r| Some(r.taken_out.0))),
        ("out_token1", float(&|r| Some(r.taken_out.1))),
        ("out_usd", float(&|r| r.taken_out.2)),
        ("against_holding", float(&|r| r.against_holding)),
        ("return_token0", float(&|r| r.return_token0)),
        ("return_token1", float(&|r| r.return_token1)),
        ("deposits", int(&|r| Some(i64::from(r.deposits)))),
        ("withdrawals", int(&|r| Some(i64::from(r.withdrawals)))),
        ("collects", int(&|r| Some(i64::from(r.collects)))),
        ("seconds_held", int(&|r| count(r.seconds_held))),
        ("seconds_in_range", int(&|r| count(r.seconds_in_range))),
        ("tick_1d_before", int(&|r| r.tick_before[0].map(i64::from))),
        ("tick_7d_before", int(&|r| r.tick_before[1].map(i64::from))),
        ("tick_30d_before", int(&|r| r.tick_before[2].map(i64::from))),
        ("hourly_swing_ticks", float(&|r| r.hourly_swing)),
    ];
    Table {
        name: TABLE.to_string(),
        columns: columns
            .into_iter()
            .map(|(name, column)| (name.to_string(), column))
            .collect(),
    }
}

/// How many positions ended how, for one pool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Emptied, followed from nothing.
    pub closed_whole: usize,
    /// Emptied, with something in them before the history or unread.
    pub closed_partial: usize,
    pub uncollected: usize,
    pub open: usize,
}

/// What the command did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub first: Option<Day>,
    pub last: Option<Day>,
    /// By pool name.
    pub pools: BTreeMap<String, Counts>,
    pub files: Vec<PathBuf>,
    /// Position events that did not add up.
    pub anomalies: u64,
}

impl Summary {
    fn count(&mut self, row: &OutcomeRow) {
        let counts = self.pools.entry(row.pool_name.clone()).or_default();
        match (row.ended, row.whole) {
            ("closed", true) => counts.closed_whole += 1,
            ("closed", false) => counts.closed_partial += 1,
            ("uncollected", _) => counts.uncollected += 1,
            _ => counts.open += 1,
        }
    }

    pub fn total(&self) -> Counts {
        self.pools.values().fold(Counts::default(), |mut all, c| {
            all.closed_whole += c.closed_whole;
            all.closed_partial += c.closed_partial;
            all.uncollected += c.uncollected;
            all.open += c.open;
            all
        })
    }
}

/// Removes the files a run before left in the table's folder, so months
/// this run does not write do not stay behind.
fn clear(out: &Path) -> Result<usize> {
    let dir = out.join(TABLE);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(0);
    };
    let mut removed = 0;
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "parquet") {
            std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// Replays the stored history and writes the outcome files. `node` reads
/// positions first met and fetches the position manager's missing days;
/// without it the run is offline.
pub fn run(
    config: &Config,
    chain_name: &str,
    node: Option<&Chain>,
    args: &OutcomesArgs,
) -> Result<Summary> {
    let snapshots = plan(args.lake, chain_name, args.pools, args.from)?;
    let stored_to = last_common_day(args.lake, chain_name, &snapshots)?;
    let to = args.to.map_or(stored_to, |day| day.min(stored_to));
    let first = snapshots.iter().map(|s| s.day).min().expect("pools");
    if to < first {
        bail!("the history starts on {first}, after the last day asked for, {to}");
    }
    println!(
        "positions of {} pool(s) from {first} to {to}{}",
        snapshots.len(),
        if node.is_some() {
            ""
        } else {
            ", offline: positions first met in a range others hold are not counted as whole"
        }
    );
    if let Some(missing) = first_missing_day(args.lake, chain_name, first, to) {
        let Some(chain) = node else {
            bail!(
                "the position manager's logs are not stored from {missing} on under {}; \
                 run without --offline where the node is, which fetches them, \
                 or copy that folder from there",
                lpbot_data::manager::manager_root(args.lake).display()
            );
        };
        store_manager(chain, args.lake, missing, to, args.threads)?;
    }

    let replaced = clear(args.out)?;
    if replaced > 0 {
        println!("replacing {replaced} file(s) of an earlier run");
    }
    let pricing = Pricing::new(
        config,
        chain_name,
        &LiveState::from_snapshots(&snapshots, 0),
    )?;
    let fees: BTreeMap<Address, u32> = snapshots
        .iter()
        .map(|s| (s.pool, s.state.fee_pips))
        .collect();
    let row = |o: &Outcome| {
        let pool = o.range.pool;
        outcome_row(pricing.label(pool), pricing.quote(pool), fees[&pool], o)
    };
    // Dollars per smallest unit of each token, at the state's prices.
    let dollars = |state: &LiveState, pool: Address| {
        let quote = pricing.quote(pool);
        pricing
            .usd(state, pool)
            .map(|(usd0, usd1)| (quote.whole0(usd0), quote.whole1(usd1)))
    };
    let head = node.map(|chain| NodeHead {
        client: &chain.client,
        threads: args.threads,
    });
    let read = |wanted: &[Wanted]| match &head {
        Some(head) => head.seeds(wanted),
        None => Ok(Vec::new()),
    };
    let reader: SeedReader<'_> = &read;
    let seeds = head.is_some().then_some(reader);

    let mut summary = Summary {
        first: Some(first),
        last: Some(to),
        ..Summary::default()
    };
    let mut rows: Vec<OutcomeRow> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    let started = Instant::now();
    let (state, rest) = replay_outcomes(
        args.lake,
        chain_name,
        &snapshots,
        to,
        seeds,
        &dollars,
        |day, state, closed| {
            for outcome in &closed {
                let row = row(outcome);
                summary.count(&row);
                rows.push(row);
            }
            // A month's file is written after its last day.
            let (year, month, _) = day.ymd();
            let (next_year, next_month, _) = day.next().ymd();
            if day < to && (next_year, next_month) == (year, month) {
                return Ok(());
            }
            let name = format!("{year:04}-{month:02}");
            if !rows.is_empty() {
                let path = write_table(args.out, &name, &outcomes_table(&rows))
                    .map_err(|e| LiveError::Other(e.to_string()))?;
                files.push(path);
            }
            let (direct, nfts) = state.book.len();
            println!(
                "  {name}: block {}, {} position(s) emptied, {direct} pool positions and \
                 {nfts} NFTs held ({:.0?})",
                state.at.block,
                rows.len(),
                started.elapsed()
            );
            rows.clear();
            Ok(())
        },
    )
    .map_err(|e| anyhow!("{e}"))?;
    let left: Vec<OutcomeRow> = rest.iter().map(row).collect();
    for row in &left {
        summary.count(row);
    }
    if !left.is_empty() {
        files.push(write_table(args.out, OPEN_FILE, &outcomes_table(&left))?);
    }
    summary.files = files;
    let mut state = state;
    summary.anomalies = state.book.take_anomalies().1;
    Ok(summary)
}

/// The summary as the command prints it.
pub fn render(summary: &Summary, out: &Path) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "{:<22} {:>12} {:>12} {:>12} {:>8}",
        "pool", "emptied", "not whole", "uncollected", "open"
    );
    let line = |name: &str, c: &Counts| {
        format!(
            "{name:<22} {:>12} {:>12} {:>12} {:>8}\n",
            c.closed_whole, c.closed_partial, c.uncollected, c.open
        )
    };
    for (name, counts) in &summary.pools {
        text.push_str(&line(name, counts));
    }
    text.push_str(&line("all", &summary.total()));
    let _ = writeln!(
        text,
        "emptied: followed from nothing until no liquidity and nothing owed. \
         not whole: emptied, but there before the history or not readable."
    );
    if summary.anomalies > 0 {
        let _ = writeln!(
            text,
            "{} position event(s) did not add up: positions from before the history \
             that could not be read.",
            summary.anomalies
        );
    }
    let _ = writeln!(
        text,
        "{} file(s) under {}",
        summary.files.len(),
        out.join(TABLE).display()
    );
    text
}

#[cfg(test)]
#[path = "position_outcomes_cmd_tests.rs"]
mod tests;
