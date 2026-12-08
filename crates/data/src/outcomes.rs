//! What became of every position in the stored history.
//!
//! The [`PositionBook`](crate::positions::PositionBook) says what each
//! position put in, took out, collected and earned. A [`Recorder`] follows
//! it block by block and adds what the book does not keep:
//!
//! - what each deposit and each payout was worth at the pool's price after
//!   the block it happened in, counted as token0, as token1 and in
//!   dollars, so a result can be read in either token;
//! - how long the position held liquidity, and for how much of that time
//!   the price was inside its range;
//! - where the price was when the position opened and when it closed, and
//!   where it had been a day, a week and thirty days before the opening.
//!
//! One [`Outcome`] is written when a position is emptied: no liquidity and
//! nothing owed. A position used again afterwards starts a new one. What
//! is still in the pool at the end of the history is written then, with
//! what it holds counted at the last price.
//!
//! A position is followed `whole` when the book saw it start from nothing:
//! minted inside the history, or read from the chain as empty before its
//! first event. Without a node to read from, a position first met in a
//! range others already hold cannot be told from an older one, and what
//! an older one holds is not known, so it can look emptied when it is
//! not: neither is counted as whole then, however often it is used again.
//!
//! Floating point throughout: these are figures for a study, not amounts
//! anything acts on.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Bound::{Excluded, Included};
use std::path::Path;

use alloy_primitives::{Address, U256};
use lpbot_chain::uniswap_v3::ChainError;

use crate::day::Day;
use crate::live::{raw_price, LiveError, LiveState};
use crate::manager::read_merged_day;
use crate::pool_stats::amounts;
use crate::positions::{ChainLog, PositionId, PositionView, Range, Seed, Stamp, Wanted};
use crate::snapshot::StoredSnapshot;

/// Dollars per smallest unit of a pool's token0 and token1 at the state
/// given, when they can be priced.
pub type Dollars<'a> = &'a dyn Fn(&LiveState, Address) -> Option<(f64, f64)>;

/// Reads from the chain what the positions wanted held, in the order
/// asked.
pub type SeedReader<'a> = &'a dyn Fn(&[Wanted]) -> Result<Vec<Seed>, ChainError>;

const HOUR: u64 = 3_600;
const DAY: u64 = 86_400;

/// How far back the price is noted at a position's opening, in seconds.
pub const LOOKBACKS: [u64; 3] = [DAY, 7 * DAY, 30 * DAY];

/// Hourly readings needed before a swing is given: two days' worth.
const SWING_MIN_HOURS: usize = 48;

fn f(value: U256) -> f64 {
    value.to_string().parse().unwrap_or(f64::INFINITY)
}

fn pair(value: (U256, U256)) -> (f64, f64) {
    (f(value.0), f(value.1))
}

/// What `now` has more than `before`, per token.
fn grown(now: (U256, U256), before: (U256, U256)) -> (f64, f64) {
    (
        f(now.0.saturating_sub(before.0)),
        f(now.1.saturating_sub(before.1)),
    )
}

fn moved(amounts: (f64, f64)) -> bool {
    amounts.0 > 0.0 || amounts.1 > 0.0
}

/// Amounts of both tokens counted three ways: all as token0, all as token1
/// (in each token's smallest unit, at the pool's price when each part
/// moved) and in dollars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Worth {
    pub token0: f64,
    pub token1: f64,
    /// `None` once a part of it had no dollar price.
    pub usd: Option<f64>,
}

impl Default for Worth {
    fn default() -> Self {
        Self {
            token0: 0.0,
            token1: 0.0,
            usd: Some(0.0),
        }
    }
}

impl Worth {
    /// Amounts at a raw price (token1 per token0, smallest units).
    pub fn of(amounts: (f64, f64), price: f64, dollars: Option<(f64, f64)>) -> Self {
        Self {
            token0: amounts.0 + if price > 0.0 { amounts.1 / price } else { 0.0 },
            token1: amounts.0 * price + amounts.1,
            usd: dollars.map(|(d0, d1)| amounts.0 * d0 + amounts.1 * d1),
        }
    }

    fn add(&mut self, other: Worth) {
        self.token0 += other.token0;
        self.token1 += other.token1;
        self.usd = match (self.usd, other.usd) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        };
    }
}

/// A block, with a pool's tick and raw price after it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub at: Stamp,
    pub tick: i32,
    pub price: f64,
}

/// How a position stood when its outcome was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Emptied: no liquidity and nothing owed.
    Closed,
    /// No liquidity, with tokens still owed at the end of the history.
    Uncollected,
    /// Holding liquidity at the end of the history.
    Open,
}

impl End {
    pub fn name(self) -> &'static str {
        match self {
            End::Closed => "closed",
            End::Uncollected => "uncollected",
            End::Open => "open",
        }
    }
}

/// One life of a position, from its first liquidity until it was emptied
/// or the history ended. Amounts are in each token's smallest unit.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub id: PositionId,
    pub range: Range,
    /// The pool position's owner, or the NFT's last holder.
    pub owner: Address,
    pub end: End,
    /// Whether the book saw it start from nothing.
    pub whole: bool,
    /// The first block that put liquidity in. `None` for a position from
    /// before the history that only took out.
    pub first: Option<Mark>,
    /// The block its liquidity last went to none; for an open position,
    /// the end of the history.
    pub last: Option<Mark>,
    /// Its last event.
    pub changed: Stamp,
    pub deposited: (f64, f64),
    /// Principal taken out by burns.
    pub withdrawn: (f64, f64),
    /// Paid out: principal and fees.
    pub collected: (f64, f64),
    /// Fees earned while followed; for one not closed, up to the end.
    pub fees: (f64, f64),
    /// Still in the pool at the end of the history: what the liquidity
    /// holds at the price then, and what is owed.
    pub left: (f64, f64),
    /// The deposits, each at the price of its block.
    pub put_in: Worth,
    /// The payouts, each at the price of its block, and what is left at
    /// the last price.
    pub taken_out: Worth,
    /// Blocks with a deposit, with a burn and with a payout.
    pub deposits: u32,
    pub withdrawals: u32,
    pub collects: u32,
    /// Seconds with liquidity in place.
    pub seconds_held: u64,
    /// Of those, seconds with the pool's tick inside the range, counted
    /// from block to block.
    pub seconds_in_range: u64,
    /// The pool's tick a day, a week and thirty days before the opening
    /// ([`LOOKBACKS`]); `None` where the history does not reach.
    pub tick_before: [Option<i32>; 3],
    /// The standard deviation of the pool's hourly tick changes over the
    /// week before the opening.
    pub hourly_swing: Option<f64>,
}

impl Outcome {
    /// What it took out, and still has, against holding what it put in,
    /// both counted at the last price: 0.02 is 2% more than holding. The
    /// same in either token. `None` without a last price or a deposit.
    pub fn against_holding(&self) -> Option<f64> {
        let price = self.last?.price;
        let out = (self.collected.0 + self.left.0) * price + self.collected.1 + self.left.1;
        let held = self.deposited.0 * price + self.deposited.1;
        (held > 0.0).then(|| out / held - 1.0)
    }

    /// What came out over what went in, less one, counted as token0 and
    /// as token1, each movement at the price of its block.
    pub fn returns(&self) -> Option<(f64, f64)> {
        (self.put_in.token0 > 0.0 && self.put_in.token1 > 0.0).then(|| {
            (
                self.taken_out.token0 / self.put_in.token0 - 1.0,
                self.taken_out.token1 / self.put_in.token1 - 1.0,
            )
        })
    }
}

/// A position being followed.
#[derive(Debug, Clone)]
struct Track {
    range: Range,
    owner: Address,
    liquidity: u128,
    deposited: (U256, U256),
    withdrawn: (U256, U256),
    collected: (U256, U256),
    fees: (U256, U256),
    first: Option<Mark>,
    last: Option<Mark>,
    changed: Stamp,
    put_in: Worth,
    taken_out: Worth,
    deposits: u32,
    withdrawals: u32,
    collects: u32,
    held_since: Option<u64>,
    seconds_held: u64,
    in_since: Option<u64>,
    seconds_in: u64,
    tick_before: [Option<i32>; 3],
    hourly_swing: Option<f64>,
}

impl Track {
    fn new(range: Range) -> Self {
        Self {
            range,
            owner: Address::ZERO,
            liquidity: 0,
            deposited: Default::default(),
            withdrawn: Default::default(),
            collected: Default::default(),
            fees: Default::default(),
            first: None,
            last: None,
            changed: Stamp::default(),
            put_in: Worth::default(),
            taken_out: Worth::default(),
            deposits: 0,
            withdrawals: 0,
            collects: 0,
            held_since: None,
            seconds_held: 0,
            in_since: None,
            seconds_in: 0,
            tick_before: [None; 3],
            hourly_swing: None,
        }
    }

    /// Opens or closes the stretches being timed, for the liquidity it
    /// has now and the pool's tick at `time`.
    fn clock(&mut self, tick: i32, time: u64) {
        let held = self.liquidity > 0;
        match (held, self.held_since) {
            (true, None) => self.held_since = Some(time),
            (false, Some(since)) => {
                self.seconds_held += time.saturating_sub(since);
                self.held_since = None;
            }
            _ => {}
        }
        let inside = held && self.range.tick_lower <= tick && tick < self.range.tick_upper;
        match (inside, self.in_since) {
            (true, None) => self.in_since = Some(time),
            (false, Some(since)) => {
                self.seconds_in += time.saturating_sub(since);
                self.in_since = None;
            }
            _ => {}
        }
    }

    /// The times counted up to `time`, stretches still running included.
    fn seconds(&self, time: u64) -> (u64, u64) {
        let running = |since: Option<u64>| since.map_or(0, |s| time.saturating_sub(s));
        (
            self.seconds_held + running(self.held_since),
            self.seconds_in + running(self.in_since),
        )
    }
}

/// Follows the book of a [`LiveState`] and writes each position's outcome.
#[derive(Debug, Clone, Default)]
pub struct Recorder {
    tracks: HashMap<PositionId, Track>,
    /// Positions met with something already in them, or whose start could
    /// not be read.
    partial: HashSet<PositionId>,
    /// Per pool, the range ends of positions holding liquidity, each with
    /// the positions it bounds: the ones to look at when the price passes.
    edges: BTreeMap<Address, BTreeMap<i32, BTreeSet<PositionId>>>,
    /// Each pool's tick after the last block seen.
    ticks: BTreeMap<Address, i32>,
    /// Each pool's tick at the first block of every hour, from its start.
    hours: BTreeMap<Address, Vec<(u64, i32)>>,
    /// When each pool's history starts.
    starts: BTreeMap<Address, u64>,
    /// Whether positions first met are read from the chain. Only then
    /// does the book know what such a position holds, and so when it is
    /// really emptied.
    exact: bool,
    hour: u64,
    done: Vec<Outcome>,
}

impl Recorder {
    /// A recorder for the pools of `snapshots`, each followed from its
    /// snapshot's day. `exact` says that positions first met are read
    /// from the chain ([`Recorder::meet`] is given their readings).
    pub fn new(snapshots: &[StoredSnapshot], exact: bool) -> Self {
        Self {
            exact,
            ticks: snapshots.iter().map(|s| (s.pool, s.state.tick)).collect(),
            starts: snapshots.iter().map(|s| (s.pool, s.day.start())).collect(),
            ..Self::default()
        }
    }

    /// Notes which of the positions about to be met do not start from
    /// nothing. `seeds` are the chain's answers for `wanted`, in order;
    /// without them none is known to.
    pub fn meet(&mut self, wanted: &[Wanted], seeds: Option<&[Seed]>) {
        for (index, want) in wanted.iter().enumerate() {
            let id = match want {
                Wanted::Pool { key, .. } => PositionId::Pool(*key),
                Wanted::Nft { token, .. } => PositionId::Nft(*token),
            };
            let empty = match seeds.and_then(|s| s.get(index)) {
                Some(Seed::Pool {
                    liquidity, owed, ..
                }) => *liquidity == 0 && *owed == (0, 0),
                // The token did not exist the block before.
                Some(Seed::Nft { state: None, .. }) => true,
                Some(Seed::Nft {
                    state: Some(seed), ..
                }) => seed.liquidity == 0 && seed.owed == (0, 0),
                None => false,
            };
            if !empty {
                self.partial.insert(id);
            }
        }
    }

    /// Takes in what block `at` changed. Call after every block applied,
    /// with the state as it is after that block.
    pub fn after_block(&mut self, state: &mut LiveState, at: Stamp, dollars: Dollars<'_>) {
        self.sample(state, at);
        self.cross(state, at);
        let (changed, finished) = state.book.take_changes();
        // A position emptied and used again within the block shows up in
        // both: its finished life first.
        for view in &finished {
            self.see(state, view, at, dollars);
            self.emit(view.id, End::Closed, (0.0, 0.0), at.time);
        }
        for view in &changed {
            self.see(state, view, at, dollars);
        }
    }

    /// Keeps each pool's tick at the first block of every hour.
    fn sample(&mut self, state: &LiveState, at: Stamp) {
        let hour = at.time / HOUR;
        if hour <= self.hour {
            return;
        }
        self.hour = hour;
        for (address, lp) in &state.pools {
            if self.starts.get(address).is_some_and(|s| *s <= at.time) {
                self.hours
                    .entry(*address)
                    .or_default()
                    .push((at.time, lp.pool.tick()));
            }
        }
    }

    /// Where a pool's tick moved, looks again at the positions whose range
    /// ends it passed.
    fn cross(&mut self, state: &LiveState, at: Stamp) {
        for (address, lp) in &state.pools {
            let tick = lp.pool.tick();
            let before = self.ticks.insert(*address, tick).unwrap_or(tick);
            if before == tick {
                continue;
            }
            let Some(edges) = self.edges.get(address) else {
                continue;
            };
            let (low, high) = (before.min(tick), before.max(tick));
            for ids in edges.range((Excluded(low), Included(high))).map(|e| e.1) {
                for id in ids {
                    if let Some(track) = self.tracks.get_mut(id) {
                        track.clock(tick, at.time);
                    }
                }
            }
        }
    }

    /// A pool's tick `ago` seconds before `time`, if its history reaches.
    fn tick_ago(&self, pool: Address, time: u64, ago: u64) -> Option<i32> {
        let hours = self.hours.get(&pool)?;
        let then = time.checked_sub(ago)?;
        let after = hours.partition_point(|(t, _)| *t <= then);
        after.checked_sub(1).map(|i| hours[i].1)
    }

    /// The standard deviation of a pool's hourly tick changes over the
    /// week before `time`.
    fn swing(&self, pool: Address, time: u64) -> Option<f64> {
        let hours = self.hours.get(&pool)?;
        let end = hours.partition_point(|(t, _)| *t <= time);
        let start = hours.partition_point(|(t, _)| *t + 7 * DAY <= time);
        let window = &hours[start..end];
        if window.len() < SWING_MIN_HOURS {
            return None;
        }
        let changes: Vec<f64> = window
            .windows(2)
            .map(|w| f64::from(w[1].1 - w[0].1))
            .collect();
        let n = changes.len() as f64;
        let mean = changes.iter().sum::<f64>() / n;
        let variance = changes.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / n;
        Some(variance.sqrt())
    }

    /// Takes in a position as the book shows it after block `at`.
    fn see(&mut self, state: &LiveState, view: &PositionView, at: Stamp, dollars: Dollars<'_>) {
        let pool = view.range.pool;
        let Some(lp) = state.pools.get(&pool) else {
            return;
        };
        let now = Mark {
            at,
            tick: lp.pool.tick(),
            price: raw_price(&lp.pool),
        };
        let ledger = &view.ledger;
        let known = self.tracks.get(&view.id);
        let opening = known.is_none_or(|t| t.first.is_none())
            && (ledger.liquidity > 0
                || !ledger.deposited.0.is_zero()
                || !ledger.deposited.1.is_zero());
        let before = opening.then(|| {
            (
                LOOKBACKS.map(|ago| self.tick_ago(pool, at.time, ago)),
                self.swing(pool, at.time),
            )
        });

        let track = self
            .tracks
            .entry(view.id)
            .or_insert_with(|| Track::new(view.range));
        let put = grown(ledger.deposited, track.deposited);
        let took = grown(ledger.withdrawn, track.withdrawn);
        let paid = grown(ledger.collected, track.collected);
        let usd = if moved(put) || moved(paid) {
            dollars(state, pool)
        } else {
            None
        };
        if moved(put) {
            track.put_in.add(Worth::of(put, now.price, usd));
            track.deposits += 1;
        }
        if moved(took) {
            track.withdrawals += 1;
        }
        if moved(paid) {
            track.taken_out.add(Worth::of(paid, now.price, usd));
            track.collects += 1;
        }
        if let Some((ticks, swing)) = before {
            track.first = Some(now);
            track.tick_before = ticks;
            track.hourly_swing = swing;
        }

        let had = track.liquidity;
        track.liquidity = ledger.liquidity;
        if ledger.liquidity > 0 {
            track.last = None;
        } else if had > 0 || moved(put) {
            // Its liquidity went to none in this block; in and out within
            // one block counts too.
            track.last = Some(now);
        }
        track.clock(now.tick, at.time);
        track.deposited = ledger.deposited;
        track.withdrawn = ledger.withdrawn;
        track.collected = ledger.collected;
        track.fees = ledger.fees;
        track.owner = view.owner;
        track.changed = ledger.changed;

        let ends = [view.range.tick_lower, view.range.tick_upper];
        if had == 0 && ledger.liquidity > 0 {
            let edges = self.edges.entry(pool).or_default();
            for end in ends {
                edges.entry(end).or_default().insert(view.id);
            }
        } else if had > 0 && ledger.liquidity == 0 {
            self.unbound(pool, ends, view.id);
        }
    }

    fn unbound(&mut self, pool: Address, ends: [i32; 2], id: PositionId) {
        let Some(edges) = self.edges.get_mut(&pool) else {
            return;
        };
        for end in ends {
            if let Some(ids) = edges.get_mut(&end) {
                ids.remove(&id);
                if ids.is_empty() {
                    edges.remove(&end);
                }
            }
        }
    }

    /// Writes a position's outcome and lets it go.
    fn emit(&mut self, id: PositionId, end: End, left: (f64, f64), time: u64) {
        let Some(track) = self.tracks.remove(&id) else {
            return;
        };
        self.unbound(
            track.range.pool,
            [track.range.tick_lower, track.range.tick_upper],
            id,
        );
        // Emptied, it starts from nothing when used again. Not so where
        // the book never knew what it held: it may only look emptied.
        let whole = !match end {
            End::Closed if self.exact => self.partial.remove(&id),
            _ => self.partial.contains(&id),
        };
        let (seconds_held, seconds_in_range) = track.seconds(time);
        self.done.push(Outcome {
            id,
            range: track.range,
            owner: track.owner,
            end,
            whole,
            first: track.first,
            last: track.last,
            changed: track.changed,
            deposited: pair(track.deposited),
            withdrawn: pair(track.withdrawn),
            collected: pair(track.collected),
            fees: pair(track.fees),
            left,
            put_in: track.put_in,
            taken_out: track.taken_out,
            deposits: track.deposits,
            withdrawals: track.withdrawals,
            collects: track.collects,
            seconds_held,
            seconds_in_range,
            tick_before: track.tick_before,
            hourly_swing: track.hourly_swing,
        });
    }

    /// The outcomes written since the last call, in the order positions
    /// were emptied.
    pub fn take_done(&mut self) -> Vec<Outcome> {
        std::mem::take(&mut self.done)
    }

    /// How many positions are being followed.
    pub fn following(&self) -> usize {
        self.tracks.len()
    }

    /// Writes what is still in the pools at the state given, the end of
    /// the history: each position with what it holds counted at the price
    /// there, ordered by position.
    pub fn finish(mut self, state: &LiveState, dollars: Dollars<'_>) -> Vec<Outcome> {
        let mut ids: Vec<PositionId> = self.tracks.keys().copied().collect();
        ids.sort();
        for id in ids {
            let Some(view) = state.book.view(&id) else {
                self.tracks.remove(&id);
                continue;
            };
            let Some(lp) = state.pools.get(&view.range.pool) else {
                continue;
            };
            let (lower, upper) = (view.range.tick_lower, view.range.tick_upper);
            let ledger = &view.ledger;
            let price = raw_price(&lp.pool);
            // Both ticks of a range that holds liquidity are initialized;
            // where they are not, the book missed an event.
            let readable = lp.pool.tick_info(lower).is_some() && lp.pool.tick_info(upper).is_some();
            let (pending_owed, pending_fees) = if ledger.liquidity > 0 && readable {
                ledger.pending(lp.pool.fee_growth_inside(lower, upper))
            } else {
                Default::default()
            };
            let held = amounts(ledger.liquidity as f64, lower, upper, price.sqrt());
            let owed = pair((
                ledger.owed.0.saturating_add(pending_owed.0),
                ledger.owed.1.saturating_add(pending_owed.1),
            ));
            let left = (held.0 + owed.0, held.1 + owed.1);
            let end = if ledger.liquidity > 0 {
                End::Open
            } else {
                End::Uncollected
            };
            if let Some(track) = self.tracks.get_mut(&id) {
                track.fees = (
                    track.fees.0.saturating_add(pending_fees.0),
                    track.fees.1.saturating_add(pending_fees.1),
                );
                track
                    .taken_out
                    .add(Worth::of(left, price, dollars(state, view.range.pool)));
                if end == End::Open {
                    track.last = Some(Mark {
                        at: state.at,
                        tick: lp.pool.tick(),
                        price,
                    });
                }
            }
            self.emit(id, end, left, state.at.time);
        }
        self.done
    }
}

/// Applies the logs of whole blocks, in chain order, block by block, and
/// lets the recorder take in each block. `seeds` reads the positions met
/// for the first time from the chain.
pub fn follow_logs(
    state: &mut LiveState,
    recorder: &mut Recorder,
    logs: &[ChainLog],
    seeds: Option<SeedReader<'_>>,
    dollars: Dollars<'_>,
) -> Result<(), LiveError> {
    let wanted = state.wanted(logs);
    let read = match seeds {
        Some(read) if !wanted.is_empty() => Some(read(&wanted)?),
        _ => None,
    };
    recorder.meet(&wanted, read.as_deref());
    // Each position's reading goes in with the block of its first event:
    // the block after the one it was read at.
    let mut staged: BTreeMap<u64, Vec<Seed>> = BTreeMap::new();
    for (want, seed) in wanted.iter().zip(read.unwrap_or_default()) {
        let (Wanted::Pool { block, .. } | Wanted::Nft { block, .. }) = want;
        staged.entry(block + 1).or_default().push(seed);
    }
    for block in logs.chunk_by(|a, b| a.block == b.block) {
        let at = block[0].stamp();
        state.apply(block, at, staged.remove(&at.block).unwrap_or_default())?;
        recorder.after_block(state, at, dollars);
    }
    Ok(())
}

/// Replays the stored history from the pools' snapshots through day `to`
/// and writes every position's outcome. `seeds` reads positions met for
/// the first time from the chain; without it they are not counted as
/// followed whole. `after_day` is handed the outcomes of positions
/// emptied that day. Returns the state at the end and the outcomes of
/// what was still in the pools then.
pub fn replay_outcomes(
    lake: &Path,
    chain: &str,
    snapshots: &[StoredSnapshot],
    to: Day,
    seeds: Option<SeedReader<'_>>,
    dollars: Dollars<'_>,
    mut after_day: impl FnMut(Day, &LiveState, Vec<Outcome>) -> Result<(), LiveError>,
) -> Result<(LiveState, Vec<Outcome>), LiveError> {
    let mut state = LiveState::from_snapshots(snapshots, 0);
    // The book's changes are wanted; minute bars and swaps are not.
    state.record_from = u64::MAX;
    state.set_record(true);
    let mut recorder = Recorder::new(snapshots, seeds.is_some());
    let Some(first) = snapshots.iter().map(|s| s.day).min() else {
        return Ok((state, Vec::new()));
    };
    let mut day = first;
    while day <= to {
        let pools: Vec<Address> = snapshots
            .iter()
            .filter(|s| s.day <= day)
            .map(|s| s.pool)
            .collect();
        let logs = read_merged_day(lake, chain, &pools, day, true)?;
        follow_logs(&mut state, &mut recorder, &logs, seeds, dollars)?;
        state.take_swept();
        after_day(day, &state, recorder.take_done())?;
        day = day.next();
    }
    let rest = recorder.finish(&state, dollars);
    Ok((state, rest))
}

#[cfg(test)]
#[path = "outcomes_tests.rs"]
mod tests;
