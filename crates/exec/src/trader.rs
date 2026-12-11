//! The live trader's executing half (`docs/PLAN.md`, pieces 1, 4 and 5):
//! what the engine did to its position, carried out on the chain.
//!
//! The engine decides as in a backtest and records each action as steps
//! (`lpbot_core::StepRecord`). The trader does not send those amounts as
//! they are: it carries the action out on what the chain holds now
//! ([`anchor`]). A mint puts in what the Safe has of the token, at most what
//! the engine put in. A burn takes out the position's real liquidity at the
//! pool's price now. A swap sells what the Safe holds of the token. Then
//! the risk checks, the pause flag, the planner's bounds, the journal before
//! every step, and reading the position back. The engine's simulated
//! position is not changed by any of this: the gap between the live run and
//! its simulated twin is measured, not hidden (`docs/PLAN.md`, piece 3, the
//! tracking gate).
//!
//! Entries and exits are held to different things ([`kind_of`]).
//!
//! An entry, an action that mints, is bounded by what the engine decided
//! on: its swap by the engine's own exchange rate less the tolerance, so an
//! entry the market has moved away from is refused. Refused or failed, it
//! is given up and the engine's next decision is waited for.
//!
//! An exit, an action that mints nothing (a close, a withdrawal, a flip or
//! a recentre whose new range could not open, `exit-all` and the automatic
//! exit), is bounded by the pool as it is when it is sent
//! ([`SwapBound::Pool`]): the liquidity is taken out first, the chain is
//! read again, and the swap of what the holder then has must give at least
//! the amount at the pool's price just read, less the pool's fee, less the
//! exit tolerance. A floor stays under it
//! ([`checks::check_exit_price`]): the swap is not sent while the pool is
//! further than the limit from the pair's other pool, or else from its own
//! time-weighted price. An exit that is refused, would fail, reverts or
//! stays pending is not given up: it is journaled as put off, stays the
//! journal's open action, and [`Trader::resume`] tries it again at every
//! step from what the chain holds, so a step that landed is never sent
//! twice. After enough tries in a row the pause flag goes to exit
//! ([`escalate`]).
//!
//! Supported: a one-sided entry, a close, a withdrawal and a flip. An entry
//! that holds both tokens (around the price) is refused with a message,
//! for now.
//!
//! A restart settles the action a crash left open before anything else
//! ([`Trader::resume`]): what was sent is waited for or found dropped, and
//! what the action still has to do is worked out from the chain, never from
//! the journal alone, so a mint that landed is adopted and not sent again,
//! and a position half taken out is finished.

use alloy_primitives::{Address, Bytes, B256, U256};
use lpbot_core::{Step, StepRecord};
use lpbot_risk::checks::{self, ActionLog, Kind, NodeMode, PoolState, Verdict};
use lpbot_risk::pause::{PauseFlag, State};
use lpbot_risk::{LossCheck, LossLimit};
use lpbot_signer::{Eip1559Tx, SignedTx};
use lpbot_venues::uniswap_v3::full_math::mul_div;
use lpbot_venues::uniswap_v3::liquidity_amounts::{
    get_amounts_for_liquidity, get_liquidity_for_amount0, get_liquidity_for_amount1,
};
use lpbot_venues::uniswap_v3::sqrt_price_math::{get_amount0_delta, get_amount1_delta};
use lpbot_venues::uniswap_v3::tick_math::{get_sqrt_ratio_at_tick, MAX_TICK, MIN_TICK};

use crate::abi::selector;
use crate::calls::{self as call_data_of, exec_transaction_with_role, Call, CollectParams};
use crate::journal::{
    failures, gas_since, gas_since_superseded, open_entries, unconfirmed, Entry, Journal,
    SUPERSEDED_BY,
};
use crate::planner::{less_slippage, plan, Allowances, OpenPosition, PlanContext, Planned, PPM};
use crate::reconcile::{self, Expected, Outcome};
use crate::submit::{over_cap, submit, FeePolicy, Landed, Node, NotIn, Order};

/// How the trader's transactions reach the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Custody {
    /// The Safe, through the Roles modifier: each call on its own, as a
    /// plain call, sent by the keeper.
    Roles {
        safe: Address,
        roles: Address,
        role_key: B256,
        keeper: Address,
    },
    /// A plain account standing in for the Safe, on a local fork only
    /// (chain id 31337): what the fork tests use.
    TestAccount { account: Address },
}

/// The chain id of a local Anvil fork: the only chain a test account is
/// accepted on.
pub const LOCAL_CHAIN_ID: u64 = 31_337;

impl Custody {
    /// The address that holds the funds and receives every token.
    pub fn holder(&self) -> Address {
        match self {
            Custody::Roles { safe, .. } => *safe,
            Custody::TestAccount { account } => *account,
        }
    }

    /// The address that sends the transactions.
    pub fn sender(&self) -> Address {
        match self {
            Custody::Roles { keeper, .. } => *keeper,
            Custody::TestAccount { account } => *account,
        }
    }
}

/// The pool a run trades.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolInfo {
    pub address: Address,
    pub token0: Address,
    pub token1: Address,
    pub fee: u32,
    pub tick_spacing: i32,
    /// Tokens whose allowance must go to zero before a new one (USDT).
    pub zero_first: Vec<Address>,
}

/// The contracts the calls go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contracts {
    pub position_manager: Address,
    pub router: Address,
    pub multisend: Address,
}

/// The limits the trader holds every action to (the risk engine's
/// pre-trade checks, `lpbot_risk::checks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub min_width_ticks: i32,
    /// The planner's tolerance on every amount, in parts per million.
    pub slippage_ppm: u32,
    /// The most that tolerance may be.
    pub max_slippage_ppm: u32,
    /// How far a swap may move the price, for its price limit.
    pub price_limit_ppm: u32,
    pub max_swap_impact_ppm: u32,
    /// The most an exit's swap may give up against the pool's price when
    /// it is planned, the pool's fee included.
    pub exit_max_swap_impact_ppm: u32,
    pub max_actions_per_day: usize,
    /// The tolerance on an exit, in parts per million: how far its swap
    /// may fall short of the amount at the pool's price when it is planned,
    /// beyond the pool's fee, and its burn of the amounts that price gives.
    pub exit_slippage_ppm: u32,
    /// How far the pool's price may be from its own time-weighted price
    /// and from the pair's other pool for an entry, in parts per million.
    pub max_price_gap_ppm: u32,
    /// The floor under an exit's swap: how far the pool's price may be
    /// from its reference, in parts per million.
    pub exit_max_deviation_ppm: u32,
}

/// What the pool's price is held against, read from the chain with it.
/// Each `None` leaves its comparison out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PriceWatch {
    /// The seconds the pool's own average price is taken over, from its
    /// oracle (`observe`).
    pub average_seconds: Option<u32>,
    /// Another pool of the same pair, whose price is compared with this
    /// pool's.
    pub twin_pool: Option<Address>,
}

/// What the price checks compare the pool's tick with, as read now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct References {
    /// The pool's time-weighted tick.
    pub average_tick: Option<i32>,
    /// Why the average could not be read though it is asked for (a pool
    /// whose oracle keeps too little history).
    pub average_missing: Option<String>,
    /// The pair's other pool's tick now.
    pub twin_tick: Option<i32>,
}

/// The local node's head against the public one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heads {
    pub local: u64,
    /// `None` when the public endpoint did not answer: nothing to compare.
    pub public: Option<u64>,
    pub max_lag_blocks: u64,
}

/// What the checks are told from outside the trader's own node, by the
/// loop that drives it. Each `None` leaves its check out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outside {
    /// The local node's head and the public head: behind, entries wait.
    pub heads: Option<Heads>,
    /// The pool as the replica holds it and as the chain answers at the
    /// same block: different, entries are refused.
    pub replica: Option<(PoolState, PoolState)>,
    /// Why the heads or the replica could not be read this time, though
    /// they are asked for: an entry waits, since it cannot be checked.
    pub unread: Option<String>,
}

impl Limits {
    /// What is wrong with the exits' limits on a pool with this fee, if
    /// anything. Said when a run starts: an exit these limits refuse could
    /// never be carried out, however often it was tried.
    pub fn exit_problem(&self, fee_pips: u32) -> Option<String> {
        if self.exit_slippage_ppm == 0 || self.exit_slippage_ppm > self.max_slippage_ppm {
            return Some(format!(
                "the exit tolerance is {} ppm, outside 1 to {} (--exit-slippage-ppm within \
                 --max-slippage-ppm); every exit would be refused",
                self.exit_slippage_ppm, self.max_slippage_ppm
            ));
        }
        let gives_up = exit_bound_ppm(fee_pips, self.exit_slippage_ppm);
        if gives_up > self.exit_max_swap_impact_ppm {
            return Some(format!(
                "on this pool an exit's swap may give up {gives_up} ppm against the pool's \
                 price (its fee of {fee_pips} and the exit tolerance of {}), over the {} \
                 exits are allowed (--exit-max-swap-impact-ppm); every exit that sells would \
                 be refused. Lower --exit-slippage-ppm or raise --exit-max-swap-impact-ppm",
                self.exit_slippage_ppm, self.exit_max_swap_impact_ppm
            ));
        }
        None
    }
}

/// The pool's price now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Market {
    pub sqrt_price_x96: U256,
    pub tick: i32,
}

/// What the holder has now: both tokens, and its open position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Book {
    pub balance0: U256,
    pub balance1: U256,
    pub position: Option<OpenPosition>,
}

/// Why an action is not carried out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("{0}")]
    Check(String),
    #[error(
        "the engine's action `{action}` holds both tokens in [{lower}, {upper}); entries around \
         the price are not carried out live yet. The run's entries stay held"
    )]
    Mixed {
        action: String,
        lower: i32,
        upper: i32,
    },
    #[error(
        "the price moved into [{lower}, {upper}) since the engine decided; a one-sided entry \
         would now need both tokens. Not sent; the engine's next decision is waited for"
    )]
    PriceInRange { lower: i32, upper: i32 },
    #[error(
        "the engine takes out [{lower}, {upper}) but the holder's position is {held}; read the \
         chain back (`reconcile`) before anything else is sent"
    )]
    NoSuchPosition {
        lower: i32,
        upper: i32,
        held: String,
    },
    #[error("nothing to do: {0}")]
    Nothing(String),
    #[error("the pool maths failed: {0}")]
    Math(String),
    /// An exit that was not carried out this time. It is in the journal as
    /// the open action and is tried again at the next step.
    #[error(
        "the exit is put off and stays open, to be tried again at the next step (try {attempt} \
         in a row that failed): {reason}"
    )]
    PutOff { attempt: u32, reason: String },
}

fn math<E: std::fmt::Debug>(e: E) -> Refusal {
    Refusal::Math(format!("{e:?}"))
}

/// What an anchored swap is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwapBound {
    /// The engine's own exchange rate, which its replica had at the block
    /// it decided on: an entry. The market having moved away from it, the
    /// swap fails its minimum and the entry is refused.
    Recorded,
    /// The pool's price now, less its fee: an exit. The planner takes the
    /// tolerance off that for the minimum. A swap too small for its
    /// minimum to be above zero is left out: nothing is ever sold with no
    /// minimum.
    Pool { fee_pips: u32, tolerance_ppm: u32 },
}

/// What `amount_in` gives at `sqrt_price_x96` after the pool's fee, rounded
/// down: the amount an exit's swap is held to, less the exit tolerance. It
/// leaves out what the swap itself moves the price, which the tolerance
/// has to cover.
pub fn exit_quote(
    amount_in: U256,
    zero_for_one: bool,
    sqrt_price_x96: U256,
    fee_pips: u32,
) -> Result<U256, Refusal> {
    let at_price = convert(amount_in, zero_for_one, sqrt_price_x96)
        .map_err(|e| Refusal::Math(format!("{e:#}")))?;
    less_slippage(at_price, fee_pips)
        .ok_or_else(|| Refusal::Math(format!("a pool fee of {fee_pips} pips is over 100%")))
}

/// The most an exit's swap may fall short of the amount at the pool's
/// price when it is planned, the fee included, in parts per million,
/// rounded up: 1 - (1 - fee)(1 - tolerance).
pub fn exit_bound_ppm(fee_pips: u32, tolerance_ppm: u32) -> u32 {
    let keep =
        u64::from(PPM.saturating_sub(fee_pips)) * u64::from(PPM.saturating_sub(tolerance_ppm));
    PPM - (keep / u64::from(PPM)) as u32
}

/// The engine's action carried out on what the chain holds: the same
/// changes, with amounts from the holder's balances, the position's real
/// liquidity and the price now. Pure: everything it needs is passed in.
pub fn anchor(
    action: &str,
    sim: &[StepRecord],
    market: &Market,
    book: &Book,
    bound: SwapBound,
) -> Result<Vec<StepRecord>, Refusal> {
    let mut holdings = [book.balance0, book.balance1];
    let mut position = book.position;
    let mut live = Vec::new();
    for record in sim {
        let step = match &record.step {
            Step::Mint {
                tick_lower,
                tick_upper,
                amount0,
                amount1,
                ..
            } => {
                if !amount0.is_zero() && !amount1.is_zero() {
                    return Err(Refusal::Mixed {
                        action: action.to_string(),
                        lower: *tick_lower,
                        upper: *tick_upper,
                    });
                }
                let sqrt_a = get_sqrt_ratio_at_tick(*tick_lower).map_err(math)?;
                let sqrt_b = get_sqrt_ratio_at_tick(*tick_upper).map_err(math)?;
                let price = market.sqrt_price_x96;
                // Below the range it takes token0 only, above it token1.
                let token = if price <= sqrt_a {
                    0
                } else if price >= sqrt_b {
                    1
                } else {
                    return Err(Refusal::PriceInRange {
                        lower: *tick_lower,
                        upper: *tick_upper,
                    });
                };
                let wanted = if token == 0 { *amount0 } else { *amount1 };
                let amount = wanted.min(holdings[token]);
                let liquidity = if token == 0 {
                    get_liquidity_for_amount0(sqrt_a, sqrt_b, amount).map_err(math)?
                } else {
                    get_liquidity_for_amount1(sqrt_a, sqrt_b, amount).map_err(math)?
                };
                if liquidity == 0 {
                    return Err(Refusal::Nothing(format!(
                        "the holder has none of the token [{tick_lower}, {tick_upper}) takes"
                    )));
                }
                let used = if token == 0 {
                    get_amount0_delta(sqrt_a, sqrt_b, liquidity, true).map_err(math)?
                } else {
                    get_amount1_delta(sqrt_a, sqrt_b, liquidity, true).map_err(math)?
                };
                holdings[token] -= used.min(holdings[token]);
                position = Some(OpenPosition {
                    token_id: U256::ZERO,
                    tick_lower: *tick_lower,
                    tick_upper: *tick_upper,
                    liquidity,
                });
                let (amount0, amount1) = if token == 0 {
                    (used, U256::ZERO)
                } else {
                    (U256::ZERO, used)
                };
                Step::Mint {
                    tick_lower: *tick_lower,
                    tick_upper: *tick_upper,
                    liquidity,
                    amount0,
                    amount1,
                }
            }
            Step::Burn {
                tick_lower,
                tick_upper,
                ..
            } => {
                let held = match position {
                    Some(p) if (p.tick_lower, p.tick_upper) == (*tick_lower, *tick_upper) => p,
                    other => {
                        return Err(Refusal::NoSuchPosition {
                            lower: *tick_lower,
                            upper: *tick_upper,
                            held: other.map_or("none".into(), |p| {
                                format!("[{}, {})", p.tick_lower, p.tick_upper)
                            }),
                        })
                    }
                };
                let sqrt_a = get_sqrt_ratio_at_tick(*tick_lower).map_err(math)?;
                let sqrt_b = get_sqrt_ratio_at_tick(*tick_upper).map_err(math)?;
                let (amount0, amount1) = get_amounts_for_liquidity(
                    market.sqrt_price_x96,
                    sqrt_a,
                    sqrt_b,
                    held.liquidity,
                )
                .map_err(math)?;
                holdings[0] += amount0;
                holdings[1] += amount1;
                position = None;
                Step::Burn {
                    tick_lower: *tick_lower,
                    tick_upper: *tick_upper,
                    liquidity: held.liquidity,
                    amount0,
                    amount1,
                    fees0: U256::ZERO,
                    fees1: U256::ZERO,
                }
            }
            Step::Swap {
                zero_for_one,
                amount_in,
                amount_out,
            } => {
                let (from, to) = if *zero_for_one { (0, 1) } else { (1, 0) };
                let sell = holdings[from];
                if sell.is_zero() {
                    continue;
                }
                let out = match bound {
                    // The engine's own rate, which its replica had at the
                    // block.
                    SwapBound::Recorded => {
                        if amount_in.is_zero() {
                            continue;
                        }
                        sell * *amount_out / *amount_in
                    }
                    // The pool's price now, less its fee.
                    SwapBound::Pool {
                        fee_pips,
                        tolerance_ppm,
                    } => {
                        let out = exit_quote(sell, *zero_for_one, market.sqrt_price_x96, fee_pips)?;
                        if less_slippage(out, tolerance_ppm).is_none_or(|least| least.is_zero()) {
                            continue;
                        }
                        out
                    }
                };
                holdings[from] = U256::ZERO;
                holdings[to] += out;
                Step::Swap {
                    zero_for_one: *zero_for_one,
                    amount_in: sell,
                    amount_out: out,
                }
            }
        };
        live.push(StepRecord {
            sqrt_price_x96: market.sqrt_price_x96,
            step,
            ..record.clone()
        });
    }
    if live.is_empty() {
        return Err(Refusal::Nothing(format!(
            "`{action}` changes nothing the holder has"
        )));
    }
    Ok(live)
}

/// Whether an action adds exposure (an entry) or takes it away (an exit).
/// An exit is an action whose steps mint nothing: a close and a withdrawal
/// as the engine records them, `exit-all` and the automatic exit, and a
/// flip or a recentre whose new range could not open, which the engine
/// ends as a close (the liquidity out, the other token sold back). Anything
/// that mints is an entry, whatever its name. With no steps to go by, the
/// name decides.
pub fn kind_of(action: &str, steps: &[StepRecord]) -> Kind {
    let mints = steps.iter().any(|r| matches!(r.step, Step::Mint { .. }));
    if mints {
        Kind::Entry
    } else if steps.is_empty() {
        match action {
            "close" | "withdraw" => Kind::Exit,
            _ => Kind::Entry,
        }
    } else {
        Kind::Exit
    }
}

/// What an anchored action is checked against. `base_fee` and `gas_cap`
/// in wei a gas, `fee_pips` the pool's fee.
#[derive(Debug, Clone, Copy)]
pub struct Checked<'a> {
    pub limits: &'a Limits,
    pub pause: &'a State,
    pub base_fee: u128,
    pub gas_cap: u128,
    pub pool: &'a str,
    pub fee_pips: u32,
    pub now: u64,
    pub references: &'a References,
    pub outside: &'a Outside,
}

/// The local node against the public head: behind it, exit-only, so an
/// entry waits.
fn node_verdict(heads: Option<&Heads>) -> Verdict {
    let Some(heads) = heads else {
        return Verdict::Allow;
    };
    match checks::node_mode(heads.local, heads.public, heads.max_lag_blocks) {
        NodeMode::Normal => Verdict::Allow,
        NodeMode::ExitOnly => Verdict::Defer(format!(
            "the local node is at block {} and the public head at {}, more than the {} block(s) \
             allowed behind (--max-head-lag-blocks): exit-only until the node has caught up, so \
             entries wait",
            heads.local,
            heads.public.unwrap_or_default(),
            heads.max_lag_blocks
        )),
    }
}

/// An entry's pool against its own average and its twin: pushed away from
/// either, the entry waits. With neither to compare with, nothing is
/// checked.
fn entry_price(tick: i32, references: &References, max_ticks: i32) -> Verdict {
    if let Some(why) = &references.average_missing {
        return Verdict::Defer(format!(
            "the pool's time-weighted price could not be read ({why}), so the pool cannot be \
             held against it and an entry waits. If the pool's oracle keeps too little history, \
             raise its observation cardinality, or start with --price-average-window 0s to \
             compare with the pair's other pool only"
        ));
    }
    if references.average_tick.is_none() && references.twin_tick.is_none() {
        return Verdict::Allow;
    }
    checks::check_price(
        tick,
        references.average_tick.unwrap_or(tick),
        references.twin_tick,
        max_ticks,
    )
}

/// The pre-trade checks on an anchored action of `kind`.
///
/// On an entry: the pause flag, the tolerance within its limit, the gas
/// cap, the actions a day, the local node against the public head
/// (`checks::node_mode`), the replica against the chain
/// (`checks::check_replica`), the pool against its average and its twin
/// (`checks::check_price`), the range's width and the swap's impact.
///
/// On an exit: the exit tolerance within its limit, the most its swap may
/// give up (fee and tolerance together) within the exits' limit, and, when
/// it sells, the floor (`checks::check_exit_price`). Nothing else holds an
/// exit: not the pause flag, gas, the count, a node behind the public head
/// nor a replica that differs, since it is carried out on what the chain
/// itself shows.
pub fn check(
    kind: Kind,
    live: &[StepRecord],
    market: &Market,
    with: &Checked<'_>,
    log: &mut ActionLog,
) -> Verdict {
    let limits = with.limits;
    let paused = match (with.pause, kind) {
        (State::Running, _) | (_, Kind::Exit) => Verdict::Allow,
        (State::Paused(why) | State::Exiting(why), Kind::Entry) => {
            Verdict::Defer(format!("the pause flag holds entries: {why}"))
        }
    };
    let tolerance = match kind {
        Kind::Entry => limits.slippage_ppm,
        Kind::Exit => limits.exit_slippage_ppm,
    };
    let mut verdicts = vec![
        paused,
        checks::check_slippage(tolerance, limits.max_slippage_ppm),
        checks::check_gas(with.base_fee.saturating_mul(2), with.gas_cap, kind),
        log.check(with.pool, with.now, limits.max_actions_per_day, kind),
    ];
    let sells = live.iter().any(|r| matches!(r.step, Step::Swap { .. }));
    match kind {
        Kind::Entry => {
            if let Some(why) = &with.outside.unread {
                verdicts.push(Verdict::Defer(format!(
                    "the node's head or the pool's replica could not be held against the chain \
                     ({why}); an entry waits for a step at which they can"
                )));
            }
            verdicts.push(node_verdict(with.outside.heads.as_ref()));
            if let Some((replica, chain)) = &with.outside.replica {
                verdicts.push(checks::check_replica(replica, chain));
            }
            verdicts.push(entry_price(
                market.tick,
                with.references,
                checks::ticks_of_ppm(limits.max_price_gap_ppm),
            ));
        }
        Kind::Exit if sells => verdicts.push(checks::check_exit_price(
            market.tick,
            with.references.average_tick,
            with.references.twin_tick,
            checks::ticks_of_ppm(limits.exit_max_deviation_ppm),
        )),
        Kind::Exit => {}
    }
    let price = {
        let p = f64::from(market.sqrt_price_x96) / 2f64.powi(96);
        p * p
    };
    for record in live {
        match &record.step {
            Step::Mint {
                tick_lower,
                tick_upper,
                ..
            } => verdicts.push(checks::check_width(
                *tick_lower,
                *tick_upper,
                limits.min_width_ticks,
            )),
            Step::Swap {
                zero_for_one,
                amount_in,
                amount_out,
            } => {
                let impact = match kind {
                    // The engine's rate against the pool's price now.
                    Kind::Entry => checks::swap_impact_ppm(
                        *zero_for_one,
                        f64::from(*amount_in),
                        f64::from(*amount_out),
                        price,
                    ),
                    // An exit's amount is the pool's price less its fee:
                    // what counts is how far under it the minimum is.
                    Kind::Exit => {
                        f64::from(exit_bound_ppm(with.fee_pips, limits.exit_slippage_ppm))
                    }
                };
                verdicts.push(checks::check_swap(
                    impact,
                    kind,
                    limits.max_swap_impact_ppm,
                    limits.exit_max_swap_impact_ppm,
                ));
            }
            Step::Burn { .. } => {}
        }
    }
    Verdict::all(verdicts)
}

/// The calls a custody sends for a plan, in order.
pub fn transactions(planned: &Planned, custody: &Custody) -> Vec<Call> {
    match custody {
        Custody::Roles { .. } => planned.separate.clone(),
        Custody::TestAccount { .. } => planned.inner.clone(),
    }
}

/// An amount of one of the pool's tokens in the other, at `sqrt_price_x96`
/// (token1 per token0), rounded down.
pub fn convert(amount: U256, from_token0: bool, sqrt_price_x96: U256) -> anyhow::Result<U256> {
    let q96 = U256::from(1u8) << 96;
    let e = |e| anyhow::anyhow!("converting at the pool price: {e:?}");
    if from_token0 {
        mul_div(
            mul_div(amount, sqrt_price_x96, q96).map_err(e)?,
            sqrt_price_x96,
            q96,
        )
        .map_err(e)
    } else {
        mul_div(
            mul_div(amount, q96, sqrt_price_x96).map_err(e)?,
            q96,
            sqrt_price_x96,
        )
        .map_err(e)
    }
}

/// The automatic exit path (`docs/DESIGN.md`, "Risk"): whether the
/// holder's value in the value token has fallen through the run's loss
/// limit since `start`. `Some` says why, and then every position is taken
/// out and the pause flag set. The comparison is a signal, in floating
/// point; the exit's amounts are worked out in integers as any other.
pub fn automatic_exit(limit: &LossLimit, start: U256, now: U256) -> Option<String> {
    match limit.check(f64::from(start), f64::from(now)) {
        LossCheck::Within { .. } => None,
        LossCheck::Breached { loss_pct } => Some(format!(
            "the loss limit: the holder's value fell {loss_pct:.2}% since live mode started, \
             through the run's limit of {:.2}%",
            limit.limit_pct()
        )),
    }
}

/// What a carried-out action came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acted {
    pub live: Vec<StepRecord>,
    pub landed: Vec<Landed>,
    pub outcome: Outcome,
}

/// What a restart did with the action a crash left open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resumed {
    /// The journal had no action open.
    Nothing,
    /// The chain already held what the action set out to do: read back and
    /// closed, nothing sent.
    ReadBack(Outcome),
    /// What remained of it was carried out.
    Finished(Acted),
    /// An entry given up, with why: a transaction of it reverted, or what
    /// remained was refused. Nothing more is sent for it.
    Abandoned(String),
    /// An exit that could not be finished this time, with why. It stays
    /// the journal's open action and is tried again at the next step.
    PutOff { attempt: u32, reason: String },
}

/// A transaction of an action that reverted on the chain.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "transaction {index} of `{action}` reverted ({hash}); the rest was not sent. Read the chain \
     back before the next action"
)]
pub struct Reverted {
    pub index: usize,
    pub action: String,
    pub hash: B256,
}

/// Why a transaction of an exit is not in, when that is a reason to try
/// the exit again and not a fault: it would fail on the latest state, gas
/// is over the exits' ceiling, it is still pending, or it reverted. Any
/// other error (the journal, the node, the signer) stops the executor,
/// and the exit, open in the journal, is settled on its next start.
pub fn retryable(error: &anyhow::Error) -> Option<String> {
    if let Some(not_in) = error.downcast_ref::<NotIn>() {
        return Some(not_in.to_string());
    }
    error.downcast_ref::<Reverted>().map(Reverted::to_string)
}

fn put_off_or_fail<T>(error: anyhow::Error) -> anyhow::Result<Result<T, String>> {
    match retryable(&error) {
        Some(reason) => Ok(Err(reason)),
        None => Err(error),
    }
}

/// The id of an exit-all: `<run>/exit-all/<time>`.
pub fn exit_all_id(run: &str, now: u64) -> String {
    format!("{run}/exit-all/{now}")
}

/// Whether an action is an exit-all, by its id.
pub fn is_exit_all(id: &str) -> bool {
    id.rsplit('/').nth(1) == Some("exit-all")
}

/// Who the pause flag says set it, when an exit that keeps failing did.
pub const AUTOMATIC: &str = "lpbot live (automatic)";

/// What [`Trader::settle`] did at one step, before any new action.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settled {
    /// An exit is still to do, or another run's action is open: nothing
    /// new of this run is sent at this step.
    pub waiting: bool,
    /// The exit-all the pause flag asks for has been carried out. `false`
    /// whenever the flag does not say exit.
    pub exited: bool,
    /// What happened, to be printed.
    pub said: Vec<String>,
    /// The pause flag was set to exit at this step: the error to print,
    /// which says what to do.
    pub raised: Option<String>,
}

/// The pause flag set to exit once an exit has failed `max_failures` times
/// in a row: nothing new is entered, and the exit goes on being tried at
/// every step. A flag that already says exit is left as it is, with the
/// reason it was given. `Some` is the error to print, which says what to
/// do: when the flag is set here, and again at every `max_failures`-th
/// try after, whoever set the flag, so that an exit that still fails is
/// not only a line among the others.
pub fn escalate(
    pause: &PauseFlag,
    id: &str,
    attempt: u32,
    max_failures: u32,
    reason: &str,
    by: &str,
    now: u64,
) -> std::io::Result<Option<String>> {
    let every = max_failures.max(1);
    if attempt < every {
        return Ok(None);
    }
    if matches!(pause.state(), State::Exiting(_)) {
        if !attempt.is_multiple_of(every) {
            return Ok(None);
        }
    } else {
        pause.set(
            true,
            &format!("exit {id} failed {attempt} time(s) in a row: {reason}"),
            by,
            now,
        )?;
    }
    Ok(Some(format!(
        "exit {id} has failed {attempt} time(s) in a row: {reason}. The pause flag {} is set \
         to exit: nothing new is entered, and the exit is tried again at every step until it is \
         done. What to do: read the end of the journal for each try. A pool far from its \
         reference goes through by itself once they agree. A swap that keeps failing its \
         minimum needs a wider --exit-slippage-ppm (within --max-slippage-ppm), given at the \
         next start. If it has to go now, take the position out and sell from the Safe by hand; \
         the next step then finds nothing left to do. `lpbot resume` clears the flag once the \
         exit is done",
        pause.path().display()
    )))
}

/// What to read the holder back against when the chain already holds the
/// whole action: its mint, with the liquidity the chain shows, or nothing.
fn steps_made(steps: &[StepRecord], book: &Book) -> Vec<StepRecord> {
    match (steps.last(), book.position) {
        (Some(record), Some(p)) if matches!(record.step, Step::Mint { .. }) => vec![StepRecord {
            step: Step::Mint {
                tick_lower: p.tick_lower,
                tick_upper: p.tick_upper,
                liquidity: p.liquidity,
                amount0: U256::ZERO,
                amount1: U256::ZERO,
            },
            ..record.clone()
        }],
        _ => Vec::new(),
    }
}

/// The steps of `steps` the chain does not hold yet: a burn of a range the
/// holder no longer has liquidity in is done, as is a mint of a range it
/// has liquidity in; swaps stay, and sell what the holder has (nothing,
/// once done). Pure.
pub fn remaining_steps(steps: &[StepRecord], position: Option<&OpenPosition>) -> Vec<StepRecord> {
    let holds = |lower: i32, upper: i32| {
        position.is_some_and(|p| (p.tick_lower, p.tick_upper) == (lower, upper) && p.liquidity > 0)
    };
    steps
        .iter()
        .filter(|record| match &record.step {
            Step::Burn {
                tick_lower,
                tick_upper,
                ..
            } => holds(*tick_lower, *tick_upper),
            Step::Mint {
                tick_lower,
                tick_upper,
                ..
            } => !holds(*tick_lower, *tick_upper),
            Step::Swap { .. } => true,
        })
        .cloned()
        .collect()
}

/// The trader: one run's pool, one custody, one journal.
pub struct Trader<'a> {
    pub node: &'a dyn Node,
    pub chain_id: u64,
    pub custody: Custody,
    pub contracts: Contracts,
    pub pool: PoolInfo,
    pub limits: Limits,
    pub fees: FeePolicy,
    /// The highest fee a gas an entry pays.
    pub gas_cap: u128,
    pub journal: Journal,
    pub actions: ActionLog,
    /// What the pool's price is compared with, read from the trader's own
    /// node when an action is checked.
    pub watch: PriceWatch,
    /// What the loop that drives the trader tells the checks.
    pub outside: Outside,
}

fn word(data: &[u8], i: usize) -> anyhow::Result<U256> {
    data.get(i * 32..(i + 1) * 32)
        .map(U256::from_be_slice)
        .ok_or_else(|| anyhow::anyhow!("the answer is too short for word {i}"))
}

/// One of `observe`'s tick cumulatives: an int56, sign-extended to a word.
fn cumulative(answer: &[u8], i: usize) -> anyhow::Result<i64> {
    let w = answer
        .get(i * 32..(i + 1) * 32)
        .ok_or_else(|| anyhow::anyhow!("observe answered too few bytes for word {i}"))?;
    let value = i64::from_be_bytes(w[24..32].try_into().expect("eight bytes"));
    let sign = if value < 0 { 0xff } else { 0 };
    if w[..24].iter().any(|b| *b != sign) || !(-(1i64 << 55)..(1i64 << 55)).contains(&value) {
        anyhow::bail!("word {i} of observe's answer is not an int56");
    }
    Ok(value)
}

/// The pool's time-weighted tick over the last `seconds`, from what its
/// `observe([seconds, 0])` answers: the change of the tick cumulative over
/// the time, rounded down, as Uniswap's `OracleLibrary.consult` does. Pure.
pub fn mean_tick(answer: &[u8], seconds: u32) -> anyhow::Result<i32> {
    if seconds == 0 {
        anyhow::bail!("an average over no time is not an average; give the seconds");
    }
    let at = usize::try_from(word(answer, 0)?)
        .map_err(|_| anyhow::anyhow!("observe's answer does not start with an offset"))?
        / 32;
    if word(answer, at)? != U256::from(2u8) {
        anyhow::bail!("observe answered other than the two cumulatives asked for");
    }
    let (then, now) = (cumulative(answer, at + 1)?, cumulative(answer, at + 2)?);
    let mean = (now - then).div_euclid(i64::from(seconds));
    i32::try_from(mean)
        .ok()
        .filter(|tick| (MIN_TICK..=MAX_TICK).contains(tick))
        .ok_or_else(|| {
            anyhow::anyhow!("observe's cumulatives give a tick of {mean}, which no pool has")
        })
}

fn call_data(sig: &str, args: &[U256]) -> Vec<u8> {
    let mut data = selector(sig).to_vec();
    for a in args {
        data.extend_from_slice(&a.to_be_bytes::<32>());
    }
    data
}

fn address_arg(a: Address) -> U256 {
    U256::from_be_slice(a.as_slice())
}

impl Trader<'_> {
    /// Refuses a custody the chain does not allow: a test account anywhere
    /// but a local fork.
    pub fn check_custody(&self) -> anyhow::Result<()> {
        if matches!(self.custody, Custody::TestAccount { .. }) && self.chain_id != LOCAL_CHAIN_ID {
            anyhow::bail!(
                "a test account stands in for the Safe only on a local fork (chain id \
                 {LOCAL_CHAIN_ID}); this node answers chain id {}",
                self.chain_id
            );
        }
        Ok(())
    }

    /// A pool's price now, from its `slot0`.
    fn slot0(&self, pool: Address) -> anyhow::Result<Market> {
        let data = self
            .node
            .call(self.custody.sender(), pool, &selector("slot0()"))?;
        let sqrt_price_x96 = word(&data, 0)?;
        let tick_word = data
            .get(32..64)
            .ok_or_else(|| anyhow::anyhow!("slot0 answered too few bytes"))?;
        let tick = i32::from_be_bytes(tick_word[28..32].try_into().expect("four bytes"));
        Ok(Market {
            sqrt_price_x96,
            tick,
        })
    }

    /// The pool's price now.
    pub fn market(&self) -> anyhow::Result<Market> {
        self.slot0(self.pool.address)
    }

    /// The pool's time-weighted tick over the last `seconds`, from its own
    /// oracle. An error when the pool keeps too little history for it.
    pub fn average_tick(&self, seconds: u32) -> anyhow::Result<i32> {
        let mut data = selector("observe(uint32[])").to_vec();
        for w in [
            U256::from(32u8),
            U256::from(2u8),
            U256::from(seconds),
            U256::ZERO,
        ] {
            data.extend_from_slice(&w.to_be_bytes::<32>());
        }
        let answer = self
            .node
            .call(self.custody.sender(), self.pool.address, &data)?;
        mean_tick(&answer, seconds)
    }

    /// What the price checks compare the pool's tick with, read now from
    /// the trader's own node, as the pool's price is: the pool's average
    /// over `watch.average_seconds` and the twin pool's tick. An average
    /// that cannot be read is said, not an error: an entry then waits, and
    /// an exit goes by the twin pool. A twin that does not answer is an
    /// error.
    pub fn references(&self) -> anyhow::Result<References> {
        let mut references = References::default();
        if let Some(seconds) = self.watch.average_seconds {
            match self.average_tick(seconds) {
                Ok(tick) => references.average_tick = Some(tick),
                Err(e) => references.average_missing = Some(format!("{e:#}")),
            }
        }
        if let Some(twin) = self.watch.twin_pool {
            let market = self.slot0(twin)?;
            if market.sqrt_price_x96.is_zero() {
                anyhow::bail!(
                    "the twin pool {twin:#x} has no price (it is not initialized); start with \
                     another --twin-fees, or without it"
                );
            }
            references.twin_tick = Some(market.tick);
        }
        Ok(references)
    }

    /// What an exit's swap is held to: the pool's price when it is planned,
    /// less the pool's fee, less the exit tolerance.
    fn exit_bound(&self) -> SwapBound {
        SwapBound::Pool {
            fee_pips: self.pool.fee,
            tolerance_ppm: self.limits.exit_slippage_ppm,
        }
    }

    /// The pre-trade checks on an anchored action, with what they need read
    /// from the node. The references are read only when a check uses them:
    /// an entry, or an exit that sells.
    fn checked(
        &mut self,
        kind: Kind,
        live: &[StepRecord],
        market: &Market,
        pause: &State,
        now: u64,
    ) -> anyhow::Result<Verdict> {
        let sells = live.iter().any(|r| matches!(r.step, Step::Swap { .. }));
        let references = if kind == Kind::Entry || sells {
            self.references()?
        } else {
            References::default()
        };
        let pool = format!("{:#x}", self.pool.address);
        let base_fee = self.node.base_fee()?;
        Ok(check(
            kind,
            live,
            market,
            &Checked {
                limits: &self.limits,
                pause,
                base_fee,
                gas_cap: self.gas_cap,
                pool: &pool,
                fee_pips: self.pool.fee,
                now,
                references: &references,
                outside: &self.outside,
            },
            &mut self.actions,
        ))
    }

    /// What the holder has now: both tokens and its newest position in this
    /// pool, if it holds liquidity.
    pub fn book(&self) -> anyhow::Result<Book> {
        let holder = self.custody.holder();
        let balance0 = reconcile::balance(self.node, self.pool.token0, holder)?;
        let balance1 = reconcile::balance(self.node, self.pool.token1, holder)?;
        let manager = self.contracts.position_manager;
        let position = match reconcile::newest_token(self.node, manager, holder)? {
            None => None,
            Some(token_id) => {
                let p = reconcile::read_position(self.node, manager, holder, token_id)?;
                (p.liquidity > 0
                    && (p.token0, p.token1, p.fee)
                        == (self.pool.token0, self.pool.token1, self.pool.fee))
                    .then_some(OpenPosition {
                        token_id,
                        tick_lower: p.tick_lower,
                        tick_upper: p.tick_upper,
                        liquidity: p.liquidity,
                    })
            }
        };
        Ok(Book {
            balance0,
            balance1,
            position,
        })
    }

    fn allowance(&self, token: Address, spender: Address) -> anyhow::Result<U256> {
        let data = self.node.call(
            self.custody.sender(),
            token,
            &call_data(
                "allowance(address,address)",
                &[address_arg(self.custody.holder()), address_arg(spender)],
            ),
        )?;
        word(&data, 0)
    }

    /// What the planner needs, with the tolerance its minimums take off:
    /// the entries' or the exits'.
    fn context(
        &self,
        position: Option<OpenPosition>,
        slippage_ppm: u32,
        now: u64,
    ) -> anyhow::Result<PlanContext> {
        let (roles, role_key) = match &self.custody {
            Custody::Roles {
                roles, role_key, ..
            } => (*roles, *role_key),
            // The planner always builds the roles transactions too; a test
            // account sends the inner calls and never these.
            Custody::TestAccount { .. } => (Address::repeat_byte(0x01), B256::repeat_byte(0x01)),
        };
        let manager = self.contracts.position_manager;
        let router = self.contracts.router;
        Ok(PlanContext {
            chain_id: self.chain_id,
            safe: self.custody.holder(),
            position_manager: manager,
            router,
            multisend: self.contracts.multisend,
            roles,
            role_key,
            token0: self.pool.token0,
            token1: self.pool.token1,
            fee: self.pool.fee,
            tick_spacing: self.pool.tick_spacing,
            position,
            allowances: Allowances {
                manager0: self.allowance(self.pool.token0, manager)?,
                manager1: self.allowance(self.pool.token1, manager)?,
                router0: self.allowance(self.pool.token0, router)?,
                router1: self.allowance(self.pool.token1, router)?,
            },
            zero_first: self.pool.zero_first.clone(),
            slippage_ppm,
            price_limit_ppm: self.limits.price_limit_ppm,
            deadline: now + 600,
        })
    }

    /// The call as the custody sends it: through the roles modifier, as a
    /// plain call, or as it is from a test account.
    fn wrap(&self, call: Call) -> Call {
        match &self.custody {
            Custody::Roles {
                roles, role_key, ..
            } => exec_transaction_with_role(*roles, &call, *role_key, true),
            Custody::TestAccount { .. } => call,
        }
    }

    /// Sends `calls` in order, each journaled as `<id>/<first + index>`.
    /// Stops at the first that reverts ([`Reverted`]): an entry is then
    /// journaled as given up; an exit is not, since what is left of it is
    /// read from the chain and tried again.
    #[allow(clippy::too_many_arguments)]
    fn send_all(
        &mut self,
        id: &str,
        action: &str,
        calls: &[Call],
        first: usize,
        exit: bool,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Vec<Landed>> {
        let mut landed = Vec::new();
        for (offset, call) in calls.iter().enumerate() {
            let index = first + offset;
            self.journal.append(&Entry::Planned {
                id: format!("{id}/{index}"),
                to: format!("{:#x}", call.to),
                calldata_sha256: hex::encode(alloy_primitives::keccak256(&call.data)),
            })?;
            let order = Order {
                id: format!("{id}/{index}"),
                chain_id: self.chain_id,
                from: self.custody.sender(),
                to: call.to,
                data: Bytes::from(call.data.clone()),
                exit,
            };
            let done = submit(self.node, sign, &order, &self.fees, &self.journal, wait, 60)?;
            if !done.success {
                if !exit {
                    self.journal.append(&Entry::Abandoned {
                        id: id.into(),
                        reason: format!("transaction {index} reverted ({})", done.hash),
                    })?;
                }
                return Err(Reverted {
                    index,
                    action: action.into(),
                    hash: done.hash,
                }
                .into());
            }
            landed.push(done);
        }
        Ok(landed)
    }

    /// Journals an exit as put off: it stays the journal's open action and
    /// is tried again at the next step. Returns which try in a row this
    /// was. Once gas over the exits' cap has put the exit off, every line
    /// says since when: what the exit's earlier lines say; on the first try
    /// of an exit that took the place of one gas had put off (the
    /// exit-all), what that one's lines say; otherwise `now`, when gas is
    /// the reason. Another reason does not start that count anew.
    fn put_off(&self, id: &str, reason: &str, now: u64) -> anyhow::Result<u32> {
        let entries = self.journal.read()?;
        let open = open_entries(&entries).filter(|open| open[0].id() == id);
        let attempt = open.as_ref().map_or(0, |open| failures(open)) + 1;
        let before = match &open {
            Some(_) if attempt == 1 => gas_since_superseded(&entries),
            Some(open) => gas_since(open),
            None => None,
        };
        let gas_since = before.or_else(|| over_cap(reason).then_some(now));
        self.journal.append(&Entry::PutOff {
            id: id.into(),
            attempt,
            reason: reason.into(),
            gas_since,
        })?;
        Ok(attempt)
    }

    /// How many seconds ago gas first put the journal's open exit off, when
    /// that is the longest an exit waits for gas (`FeePolicy::exit_wait`)
    /// or more: its tries from here on are sent whatever gas costs. `None`
    /// without a longest wait, with no open action, or with one that gas
    /// has not put off.
    pub fn exit_gas_waited(&self, now: u64) -> anyhow::Result<Option<u64>> {
        let Some(longest) = self.fees.exit_wait else {
            return Ok(None);
        };
        let entries = self.journal.read()?;
        Ok(open_entries(&entries)
            .and_then(|open| gas_since(&open))
            .map(|since| now.saturating_sub(since))
            .filter(|waited| *waited >= longest))
    }

    /// A position whose liquidity is out but whose NFT is left, which an
    /// action stopped between its decrease and its burn leaves: collects
    /// what it is owed and burns it. Only the newest NFT, in this pool, on
    /// a range the action burns.
    #[allow(clippy::too_many_arguments)]
    fn finish_drained(
        &mut self,
        id: &str,
        action: &str,
        steps: &[StepRecord],
        first: usize,
        exit: bool,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Vec<Landed>> {
        let manager = self.contracts.position_manager;
        let holder = self.custody.holder();
        let Some(token_id) = reconcile::newest_token(self.node, manager, holder)? else {
            return Ok(Vec::new());
        };
        let p = reconcile::read_position(self.node, manager, holder, token_id)?;
        let burned = steps.iter().any(|r| {
            matches!(r.step, Step::Burn { tick_lower, tick_upper, .. }
                if (tick_lower, tick_upper) == (p.tick_lower, p.tick_upper))
        });
        if p.liquidity != 0
            || (p.token0, p.token1, p.fee) != (self.pool.token0, self.pool.token1, self.pool.fee)
            || !burned
        {
            return Ok(Vec::new());
        }
        let mut calls = Vec::new();
        if p.owed0 > 0 || p.owed1 > 0 {
            calls.push(self.wrap(call_data_of::collect(
                manager,
                &CollectParams {
                    token_id,
                    recipient: holder,
                    amount0_max: u128::MAX,
                    amount1_max: u128::MAX,
                },
            )));
        }
        calls.push(self.wrap(call_data_of::burn(manager, token_id)));
        self.send_all(id, action, &calls, first, exit, sign, wait)
    }

    /// Reads the holder back against what the action's last step made, and
    /// journals it, closing the action. An action that made no position
    /// (an exit) is read back against none: a position still holding
    /// liquidity in the pool is said.
    fn read_back(&self, id: &str, live: &[StepRecord]) -> anyhow::Result<Outcome> {
        let expected = match live.last().map(|r| &r.step) {
            Some(Step::Mint {
                tick_lower,
                tick_upper,
                liquidity,
                ..
            }) => Expected::Position {
                tick_lower: *tick_lower,
                tick_upper: *tick_upper,
                min_liquidity: less_slippage(U256::from(*liquidity), self.limits.slippage_ppm)
                    .map_or(0, |l| l.to::<u128>()),
            },
            _ => Expected::None,
        };
        let after = self.book()?;
        let found = match after.position {
            Some(p) => Some(reconcile::read_position(
                self.node,
                self.contracts.position_manager,
                self.custody.holder(),
                p.token_id,
            )?),
            None => None,
        };
        let outcome = reconcile::compare(found, &expected);
        let (token_id, liquidity) = match &outcome {
            Outcome::Adopt(Some(p)) => (Some(p.token_id), p.liquidity),
            _ => (None, 0),
        };
        self.journal.append(&Entry::Reconciled {
            id: id.into(),
            token_id,
            liquidity,
            note: match &outcome {
                Outcome::Adopt(_) => "as planned".into(),
                Outcome::Differs(why) => why.clone(),
            },
        })?;
        Ok(outcome)
    }

    /// Carries out one action of the engine: anchors it on the chain,
    /// checks it, plans it, sends each transaction in order, and reads the
    /// position back. Every step is journaled under `id` before it is
    /// taken.
    ///
    /// An entry that is refused sends nothing and says why; the caller
    /// gives it up. An exit that could not be carried out comes back as
    /// [`Refusal::PutOff`]: it is in the journal as the open action, and
    /// [`Trader::resume`] tries it again. Any other refusal of an exit
    /// means there was nothing of it to do.
    #[allow(clippy::too_many_arguments)]
    pub fn act(
        &mut self,
        id: &str,
        run: &str,
        action: &str,
        sim: &[StepRecord],
        pause: &State,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Result<Acted, Refusal>> {
        self.check_custody()?;
        match kind_of(action, sim) {
            Kind::Entry => self.enter(id, run, action, sim, pause, now, sign, wait),
            Kind::Exit => self.exit(id, run, action, sim, pause, now, sign, wait),
        }
    }

    /// An entry: anchored, checked, journaled, planned on the engine's own
    /// amounts and rate, sent and read back. Refused, nothing is sent.
    #[allow(clippy::too_many_arguments)]
    fn enter(
        &mut self,
        id: &str,
        run: &str,
        action: &str,
        sim: &[StepRecord],
        pause: &State,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Result<Acted, Refusal>> {
        let market = self.market()?;
        let book = self.book()?;
        let live = match anchor(action, sim, &market, &book, SwapBound::Recorded) {
            Ok(live) => live,
            Err(refusal) => return Ok(Err(refusal)),
        };
        match self.checked(Kind::Entry, &live, &market, pause, now)? {
            Verdict::Allow => {}
            Verdict::Defer(why) | Verdict::Veto(why) => return Ok(Err(Refusal::Check(why))),
        }
        self.journal.append(&Entry::Intent {
            id: id.into(),
            run: run.into(),
            campaign: live.first().map_or(0, |r| r.campaign),
            action: action.into(),
            steps: live.clone(),
        })?;
        let planned = plan(
            &live,
            &self.context(book.position, self.limits.slippage_ppm, now)?,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        let calls = transactions(&planned, &self.custody);
        let landed = self.send_all(id, action, &calls, 0, false, sign, wait)?;
        self.actions
            .record(&format!("{:#x}", self.pool.address), now);
        let outcome = self.read_back(id, &live)?;
        Ok(Ok(Acted {
            live,
            landed,
            outcome,
        }))
    }

    /// An exit, for the first time. It is anchored whole, as an entry is:
    /// one of a position the holder does not have, or with nothing to take
    /// out and nothing to sell, is refused and never opened. Otherwise it
    /// is journaled, before any check, as the open action, and carried out
    /// ([`Trader::carry_out`]); what stops it then leaves it open, put off.
    #[allow(clippy::too_many_arguments)]
    fn exit(
        &mut self,
        id: &str,
        run: &str,
        action: &str,
        sim: &[StepRecord],
        pause: &State,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Result<Acted, Refusal>> {
        let market = self.market()?;
        let book = self.book()?;
        let mut steps = match anchor(action, sim, &market, &book, self.exit_bound()) {
            Ok(live) => live,
            Err(refusal) => return Ok(Err(refusal)),
        };
        // Every swap of the action stays in what is journaled, though there
        // is nothing to sell yet: what the burn gives is known only once
        // it has landed, and it is then sold.
        for record in sim {
            if let Step::Swap { zero_for_one, .. } = record.step {
                let anchored = steps.iter().any(
                    |s| matches!(s.step, Step::Swap { zero_for_one: z, .. } if z == zero_for_one),
                );
                if !anchored {
                    steps.push(StepRecord {
                        sqrt_price_x96: market.sqrt_price_x96,
                        step: Step::Swap {
                            zero_for_one,
                            amount_in: U256::ZERO,
                            amount_out: U256::ZERO,
                        },
                        ..record.clone()
                    });
                }
            }
        }
        self.journal.append(&Entry::Intent {
            id: id.into(),
            run: run.into(),
            campaign: steps.first().map_or(0, |r| r.campaign),
            action: action.into(),
            steps: steps.clone(),
        })?;
        match self.carry_out(id, action, &steps, 0, pause, now, sign, wait)? {
            Ok(acted) => Ok(Ok(acted)),
            Err(reason) => Ok(Err(Refusal::PutOff {
                attempt: self.put_off(id, &reason, now)?,
                reason,
            })),
        }
    }

    /// Carries out what an exit still has to do, as the chain shows it, on
    /// the first try and on every one after: a position drained but not
    /// burned is finished; the liquidity is taken out; then, with the
    /// chain read again, what the holder has of the other token is sold,
    /// held to the pool's price just read less its fee and the exit
    /// tolerance. A step the chain already holds is never sent again: a
    /// range the holder has no liquidity in is taken out, and a token it
    /// has none of is sold.
    ///
    /// `Ok(Err(reason))` is an exit not carried out this time: refused by
    /// a check, not plannable, or a transaction of it that would fail,
    /// reverted or is still pending. The caller journals it as put off.
    /// What landed before stays landed. Any other error is a fault.
    #[allow(clippy::too_many_arguments)]
    fn carry_out(
        &mut self,
        id: &str,
        action: &str,
        steps: &[StepRecord],
        first_index: usize,
        pause: &State,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Result<Acted, String>> {
        let mut index = first_index;
        let mut landed = Vec::new();
        let mut live = Vec::new();
        match self.finish_drained(id, action, steps, index, true, sign, wait) {
            Ok(done) => {
                index += done.len();
                landed.extend(done);
            }
            Err(e) => return put_off_or_fail(e),
        }
        let is_burn = |r: &StepRecord| matches!(r.step, Step::Burn { .. });
        let mut taken_out = false;
        loop {
            let book = self.book()?;
            let market = self.market()?;
            let rest = remaining_steps(steps, book.position.as_ref());
            // The liquidity out first, on its own; then, with the chain
            // read again, the rest.
            let burning = rest.iter().any(is_burn);
            if burning && taken_out {
                return Ok(Err(
                    "the position still holds liquidity after it was taken out; the chain is \
                     read again at the next step"
                        .into(),
                ));
            }
            let phase: Vec<StepRecord> =
                rest.into_iter().filter(|r| is_burn(r) == burning).collect();
            let anchored = if phase.is_empty() {
                Vec::new()
            } else {
                match anchor(action, &phase, &market, &book, self.exit_bound()) {
                    Ok(anchored) => anchored,
                    Err(Refusal::Nothing(_)) => Vec::new(),
                    Err(refusal) => return Ok(Err(refusal.to_string())),
                }
            };
            if anchored.is_empty() {
                break;
            }
            match self.checked(Kind::Exit, &anchored, &market, pause, now)? {
                Verdict::Allow => {}
                Verdict::Defer(why) | Verdict::Veto(why) => return Ok(Err(why)),
            }
            let context = self.context(book.position, self.limits.exit_slippage_ppm, now)?;
            let planned = match plan(&anchored, &context) {
                Ok(planned) => planned,
                Err(e) => return Ok(Err(e.to_string())),
            };
            let calls = transactions(&planned, &self.custody);
            match self.send_all(id, action, &calls, index, true, sign, wait) {
                Ok(done) => landed.extend(done),
                Err(e) => return put_off_or_fail(e),
            }
            index += calls.len();
            live.extend(anchored);
            if !burning {
                break;
            }
            taken_out = true;
        }
        if !landed.is_empty() {
            self.actions
                .record(&format!("{:#x}", self.pool.address), now);
        }
        let outcome = self.read_back(id, &live)?;
        Ok(Ok(Acted {
            live,
            landed,
            outcome,
        }))
    }

    /// Gives up the exit the journal holds open for one that takes its
    /// place: `by` names it (the exit-all, which takes out whatever the
    /// chain holds). Not while a transaction of it may still land, and not
    /// an entry: `false`, and nothing is written.
    pub fn supersede(&self, by: &str) -> anyhow::Result<bool> {
        let entries = self.journal.read()?;
        let Some(open) = open_entries(&entries) else {
            return Ok(false);
        };
        let Entry::Intent {
            id, action, steps, ..
        } = open[0]
        else {
            unreachable!("an open action starts with its intent")
        };
        if kind_of(action, steps) != Kind::Exit || !unconfirmed(&open).is_empty() {
            return Ok(false);
        }
        self.journal.append(&Entry::Abandoned {
            id: id.clone(),
            reason: format!("{SUPERSEDED_BY}{by}"),
        })?;
        Ok(true)
    }

    /// What a step of the live loop does for one run before any new
    /// action: the action the journal holds open, and the exit-all the
    /// pause flag asks for.
    ///
    /// The open action is settled first ([`Trader::resume`]): one a stop
    /// left there, or an exit still to do. An exit put off again leaves
    /// the run waiting, and at `max_exit_failures` tries in a row sets the
    /// pause flag to exit ([`escalate`]). An open action of another run
    /// leaves this one waiting too: the journal's open action is its last,
    /// so nothing is written after it before it is settled.
    ///
    /// Under a flag that says exit, an engine's exit that was put off
    /// gives way to the exit-all ([`Trader::supersede`]), which takes out
    /// whatever the chain holds; the exit-all is carried out once
    /// (`exited` says whether it already was), and one that is put off is
    /// the open action of the next step.
    ///
    /// `outside` is asked, once, only when an entry is to be settled: no
    /// exit waits on what it reads.
    #[allow(clippy::too_many_arguments)]
    pub fn settle(
        &mut self,
        run: &str,
        pause: &PauseFlag,
        max_exit_failures: u32,
        exited: bool,
        value_is_token0: bool,
        now: u64,
        outside: &mut dyn FnMut() -> Outside,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
        max_rounds: usize,
    ) -> anyhow::Result<Settled> {
        let mut settled = Settled {
            exited,
            ..Settled::default()
        };
        let open = match open_entries(&self.journal.read()?).map(|open| open[0].clone()) {
            Some(Entry::Intent {
                id,
                run,
                action,
                steps,
                ..
            }) => Some((id, run, kind_of(&action, &steps))),
            _ => None,
        };
        let mut exit_still_open = None;
        if let Some((id, of_run, kind)) = &open {
            if of_run != run {
                settled.said.push(format!(
                    "{run}: action {id} of run {of_run} is open in the journal; nothing of {run} \
                     is sent before it is settled"
                ));
                settled.waiting = true;
            } else {
                if *kind == Kind::Entry {
                    self.outside = outside();
                }
                if let Some(waited) = self.exit_gas_waited(now)? {
                    settled.said.push(format!(
                        "{run}: exit {id} has waited {waited} s for gas, the longest it waits: \
                         it is sent whatever gas costs"
                    ));
                }
                match self.resume(&pause.state(), now, sign, wait, max_rounds)? {
                    Resumed::PutOff { attempt, reason } => {
                        settled.said.push(format!(
                            "{run}: exit {id} put off (try {attempt} in a row), to be tried \
                             again at the next step: {reason}"
                        ));
                        settled.raised = escalate(
                            pause,
                            id,
                            attempt,
                            max_exit_failures,
                            &reason,
                            AUTOMATIC,
                            now,
                        )?;
                        settled.waiting = true;
                        exit_still_open = Some(id);
                    }
                    resumed => {
                        settled
                            .said
                            .push(format!("{run}: the open action {id}: {resumed:?}"));
                        if is_exit_all(id)
                            && matches!(resumed, Resumed::Finished(_) | Resumed::ReadBack(_))
                        {
                            settled.exited = true;
                        }
                    }
                }
            }
        }
        // The flag as it is now: an exit that keeps failing may just have
        // set it.
        let state = pause.state();
        let State::Exiting(why) = &state else {
            settled.exited = false;
            return Ok(settled);
        };
        // An engine's exit that cannot be carried out gives way to the
        // exit-all, which takes out whatever the chain holds.
        if let Some(id) = exit_still_open.filter(|id| !is_exit_all(id)) {
            if self.supersede("the exit-all")? {
                settled.said.push(format!(
                    "{run}: exit {id} gives way to the exit-all ({why})"
                ));
                settled.waiting = false;
                settled.exited = false;
            }
        }
        if !settled.waiting && !settled.exited {
            match self.exit_all(
                &exit_all_id(run, now),
                run,
                value_is_token0,
                &state,
                now,
                sign,
                wait,
            )? {
                Ok(acted) => {
                    settled.said.push(format!(
                        "{run}: exit-all ({why}): {} transaction(s), {:?}",
                        acted.landed.len(),
                        acted.outcome
                    ));
                    settled.exited = true;
                }
                // Open in the journal: settled at the next step.
                Err(Refusal::PutOff { attempt, reason }) => {
                    settled.said.push(format!(
                        "{run}: exit-all ({why}): put off (try {attempt} in a row), to be tried \
                         again at the next step: {reason}"
                    ));
                    settled.waiting = true;
                }
                // Nothing to take out and nothing to sell.
                Err(refusal) => {
                    settled
                        .said
                        .push(format!("{run}: exit-all ({why}): {refusal}"));
                    settled.exited = true;
                }
            }
        }
        Ok(settled)
    }

    /// Settles the action the journal holds open, before anything else is
    /// sent: one a stop left there, or an exit put off and still to do.
    /// Waits for what was sent (up to `max_rounds` waits) or finds it
    /// dropped, then works out from the chain what the action still has to
    /// do and does that. Never sends a step the chain already holds: a mint
    /// that landed is adopted, a position taken out is not taken out again,
    /// and one whose liquidity is out but whose NFT is left is collected
    /// and burned.
    ///
    /// An entry that cannot be finished is given up ([`Resumed::Abandoned`]).
    /// An exit never is: a transaction of it that reverted, a check that
    /// refuses what is left, a swap that would fail or one still pending
    /// put it off ([`Resumed::PutOff`]), journaled, and the next call
    /// tries again.
    #[allow(clippy::too_many_arguments)]
    pub fn resume(
        &mut self,
        pause: &State,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
        max_rounds: usize,
    ) -> anyhow::Result<Resumed> {
        self.check_custody()?;
        let entries = self.journal.read()?;
        let Some(open) = open_entries(&entries) else {
            return Ok(Resumed::Nothing);
        };
        let Entry::Intent {
            id, action, steps, ..
        } = open[0].clone()
        else {
            unreachable!("an open action starts with its intent")
        };
        let exit = kind_of(&action, &steps) == Kind::Exit;
        let next_index = open
            .iter()
            .filter_map(|e| e.id().strip_prefix(&format!("{id}/")))
            .filter_map(|rest| rest.parse::<usize>().ok())
            .max()
            .map_or(0, |i| i + 1);

        // What was sent: landed, still pending, or dropped.
        let mut reverted = open.iter().find_map(|e| match e {
            Entry::Confirmed {
                success: false,
                hash,
                ..
            } => Some(*hash),
            _ => None,
        });
        for tx in unconfirmed(&open) {
            let mut settled = false;
            for _ in 0..max_rounds.max(1) {
                if let Some((hash, (block, success))) = tx
                    .hashes
                    .iter()
                    .rev()
                    .find_map(|h| {
                        self.node
                            .receipt(*h)
                            .transpose()
                            .map(|r| r.map(|r| (*h, r)))
                    })
                    .transpose()?
                {
                    self.journal.append(&Entry::Confirmed {
                        id: tx.id.clone(),
                        hash,
                        block,
                        success,
                    })?;
                    if !success {
                        reverted = Some(hash);
                    }
                    settled = true;
                    break;
                }
                let mut known = false;
                for h in &tx.hashes {
                    known |= self.node.transaction_known(*h)?;
                }
                if !known {
                    if self.node.mined_nonce(self.custody.sender())? > tx.nonce {
                        anyhow::bail!(
                            "nonce {} is used on the chain but by none of the {} transaction(s) \
                             the journal sent with it for {}: the keeper's key signed something \
                             the executor did not. Pause (`lpbot pause`) and check the key",
                            tx.nonce,
                            tx.hashes.len(),
                            tx.id
                        );
                    }
                    // Never reached the node, or dropped: its nonce is free,
                    // so whatever is sent next takes it, and only one can land.
                    self.journal.append(&Entry::Abandoned {
                        id: tx.id.clone(),
                        reason: format!("not known to the node, nonce {} still free", tx.nonce),
                    })?;
                    settled = true;
                    break;
                }
                wait();
            }
            if !settled {
                let pending = format!(
                    "{} (nonce {}) is still pending after {max_rounds} waits",
                    tx.id, tx.nonce
                );
                if exit {
                    // Waited for again at the next step; nothing else of
                    // the exit is sent before it lands or is dropped.
                    return Ok(Resumed::PutOff {
                        attempt: self.put_off(&id, &pending, now)?,
                        reason: pending,
                    });
                }
                anyhow::bail!(
                    "{pending}; start again to keep waiting. Nothing else is sent before it \
                     lands or is dropped"
                );
            }
        }
        if exit {
            // A transaction of an exit that reverted does not end it: what
            // it still has to do is read from the chain, as on any try.
            // One that gas first put off the longest it waits ago, or
            // longer, is sent whatever gas costs. The policy is put back
            // after the try: the next action starts under the cap.
            let policy = self.fees;
            if self.exit_gas_waited(now)?.is_some() {
                self.fees = policy.without_exit_cap();
            }
            let carried = self.carry_out(&id, &action, &steps, next_index, pause, now, sign, wait);
            self.fees = policy;
            return Ok(match carried? {
                Ok(acted) if acted.landed.is_empty() => Resumed::ReadBack(acted.outcome),
                Ok(acted) => Resumed::Finished(acted),
                Err(reason) => Resumed::PutOff {
                    attempt: self.put_off(&id, &reason, now)?,
                    reason,
                },
            });
        }
        if let Some(hash) = reverted {
            let reason = format!("a transaction of it reverted ({hash}); read the chain back");
            self.journal.append(&Entry::Abandoned {
                id: id.clone(),
                reason: reason.clone(),
            })?;
            return Ok(Resumed::Abandoned(reason));
        }

        // What the entry still has to do, from the chain.
        let mut landed =
            self.finish_drained(&id, &action, &steps, next_index, false, sign, wait)?;
        let index = next_index + landed.len();
        let book = self.book()?;
        let rest = remaining_steps(&steps, book.position.as_ref());
        let market = self.market()?;
        let live = if rest.is_empty() {
            Vec::new()
        } else {
            match anchor(&action, &rest, &market, &book, SwapBound::Recorded) {
                Ok(live) => live,
                Err(Refusal::Nothing(_)) => Vec::new(),
                Err(refusal) => {
                    let reason = format!("on restart: {refusal}");
                    self.journal.append(&Entry::Abandoned {
                        id: id.clone(),
                        reason: reason.clone(),
                    })?;
                    return Ok(Resumed::Abandoned(reason));
                }
            }
        };
        if live.is_empty() {
            let outcome = self.read_back(&id, &steps_made(&steps, &book))?;
            if landed.is_empty() {
                return Ok(Resumed::ReadBack(outcome));
            }
            return Ok(Resumed::Finished(Acted {
                live,
                landed,
                outcome,
            }));
        }
        match self.checked(Kind::Entry, &live, &market, pause, now)? {
            Verdict::Allow => {}
            Verdict::Defer(why) | Verdict::Veto(why) => {
                let reason = format!("on restart, what remained was refused: {why}");
                self.journal.append(&Entry::Abandoned {
                    id: id.clone(),
                    reason: reason.clone(),
                })?;
                return Ok(Resumed::Abandoned(reason));
            }
        }
        let planned = plan(
            &live,
            &self.context(book.position, self.limits.slippage_ppm, now)?,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        let calls = transactions(&planned, &self.custody);
        landed.extend(self.send_all(&id, &action, &calls, index, false, sign, wait)?);
        self.actions
            .record(&format!("{:#x}", self.pool.address), now);
        let outcome = self.read_back(&id, &live)?;
        Ok(Resumed::Finished(Acted {
            live,
            landed,
            outcome,
        }))
    }

    /// What the holder has of the pool's two tokens, its position at the
    /// price now and what the position is owed, all in the value token.
    /// Fees accrued since the position's last update are not counted.
    pub fn value(&self, value_is_token0: bool) -> anyhow::Result<U256> {
        let book = self.book()?;
        let market = self.market()?;
        let (mut held0, mut held1) = (book.balance0, book.balance1);
        if let Some(p) = book.position {
            let found = reconcile::read_position(
                self.node,
                self.contracts.position_manager,
                self.custody.holder(),
                p.token_id,
            )?;
            let sqrt_a =
                get_sqrt_ratio_at_tick(p.tick_lower).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let sqrt_b =
                get_sqrt_ratio_at_tick(p.tick_upper).map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let (a0, a1) =
                get_amounts_for_liquidity(market.sqrt_price_x96, sqrt_a, sqrt_b, p.liquidity)
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            held0 += a0 + U256::from(found.owed0);
            held1 += a1 + U256::from(found.owed1);
        }
        Ok(if value_is_token0 {
            held0 + convert(held1, false, market.sqrt_price_x96)?
        } else {
            held1 + convert(held0, true, market.sqrt_price_x96)?
        })
    }

    /// Takes every position out and swaps the other token back to the value
    /// token: the operator's `exit-all` and the automatic exit, both. An
    /// exit as any other: its swap is held to the pool's price when it is
    /// planned, less the pool's fee, less the exit tolerance, and what
    /// stops it leaves it open in the journal ([`Refusal::PutOff`]).
    #[allow(clippy::too_many_arguments)]
    pub fn exit_all(
        &mut self,
        id: &str,
        run: &str,
        value_is_token0: bool,
        pause: &State,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Result<Acted, Refusal>> {
        let records = self.exit_records(value_is_token0, 0)?;
        self.act(id, run, "close", &records, pause, now, sign, wait)
    }

    /// The operator's exit (`lpbot exit-all`): the open position taken out
    /// and the other token swapped back, built from the chain alone.
    pub fn exit_records(
        &self,
        value_is_token0: bool,
        campaign: u32,
    ) -> anyhow::Result<Vec<StepRecord>> {
        let book = self.book()?;
        let market = self.market()?;
        let mut sim = Vec::new();
        let base = |step| StepRecord {
            block: 0,
            time: 0,
            campaign,
            action: "close".into(),
            sqrt_price_x96: market.sqrt_price_x96,
            step,
        };
        if let Some(p) = book.position {
            sim.push(base(Step::Burn {
                tick_lower: p.tick_lower,
                tick_upper: p.tick_upper,
                liquidity: p.liquidity,
                amount0: U256::ZERO,
                amount1: U256::ZERO,
                fees0: U256::ZERO,
                fees1: U256::ZERO,
            }));
        }
        // Sell the other token. The rate written here is the pool's price,
        // for the record: an exit's swap is held to the price read when it
        // is planned, less the fee and the exit tolerance, not to this.
        let price = market.sqrt_price_x96;
        let (amount_in, amount_out) = if value_is_token0 {
            // token1 -> token0: out = in * 2^192 / price^2
            let q = U256::from(1u8) << 96;
            (q, q * q / price * q / price)
        } else {
            let q = U256::from(1u8) << 96;
            (q, q * price / q * price / q)
        };
        sim.push(base(Step::Swap {
            zero_for_one: !value_is_token0,
            amount_in,
            amount_out,
        }));
        Ok(sim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q96: u128 = 1 << 96;

    fn market_at(tick: i32) -> Market {
        Market {
            sqrt_price_x96: get_sqrt_ratio_at_tick(tick).unwrap(),
            tick,
        }
    }

    fn record(action: &str, step: Step) -> StepRecord {
        StepRecord {
            block: 10,
            time: 100,
            campaign: 1,
            action: action.into(),
            sqrt_price_x96: U256::from(Q96),
            step,
        }
    }

    fn mint(lower: i32, upper: i32, amount0: u64, amount1: u64) -> Step {
        Step::Mint {
            tick_lower: lower,
            tick_upper: upper,
            liquidity: 1,
            amount0: U256::from(amount0),
            amount1: U256::from(amount1),
        }
    }

    fn burn(lower: i32, upper: i32) -> Step {
        Step::Burn {
            tick_lower: lower,
            tick_upper: upper,
            liquidity: 1,
            amount0: U256::ZERO,
            amount1: U256::ZERO,
            fees0: U256::ZERO,
            fees1: U256::ZERO,
        }
    }

    fn book(balance0: u64, balance1: u64, position: Option<(i32, i32, u128)>) -> Book {
        Book {
            balance0: U256::from(balance0),
            balance1: U256::from(balance1),
            position: position.map(|(l, u, liquidity)| OpenPosition {
                token_id: U256::from(7u8),
                tick_lower: l,
                tick_upper: u,
                liquidity,
            }),
        }
    }

    #[test]
    fn an_entry_puts_in_what_the_holder_has_at_most_what_the_engine_did() {
        // Price at tick 0; a range above takes token0 only.
        let sim = [record("open", mint(600, 1_200, 1_000_000, 0))];
        let live = anchor(
            "open",
            &sim,
            &market_at(0),
            &book(400_000, 0, None),
            SwapBound::Recorded,
        )
        .unwrap();
        let Step::Mint {
            amount0,
            amount1,
            liquidity,
            ..
        } = live[0].step
        else {
            panic!()
        };
        assert!(amount1.is_zero());
        assert!(
            amount0 <= U256::from(400_000u64),
            "no more than the holder has"
        );
        assert!(amount0 > U256::from(399_990u64), "{amount0}");
        assert!(liquidity > 0);
        // With more than the engine used, the engine's amount is the cap.
        let live = anchor(
            "open",
            &sim,
            &market_at(0),
            &book(5_000_000, 0, None),
            SwapBound::Recorded,
        )
        .unwrap();
        let Step::Mint { amount0, .. } = live[0].step else {
            panic!()
        };
        assert!(amount0 <= U256::from(1_000_000u64) && amount0 > U256::from(999_990u64));
        assert_eq!(live[0].sqrt_price_x96, market_at(0).sqrt_price_x96);
    }

    #[test]
    fn an_entry_is_refused_when_price_moved_into_its_range_or_it_holds_both() {
        let sim = [record("open", mint(-600, 600, 1_000, 0))];
        let recorded = SwapBound::Recorded;
        assert_eq!(
            anchor("open", &sim, &market_at(0), &book(1_000, 0, None), recorded),
            Err(Refusal::PriceInRange {
                lower: -600,
                upper: 600
            })
        );
        let mixed = [record("open", mint(-600, 600, 1_000, 1_000))];
        assert!(matches!(
            anchor(
                "open",
                &mixed,
                &market_at(0),
                &book(1_000, 1_000, None),
                recorded
            ),
            Err(Refusal::Mixed { .. })
        ));
        let none = [record("open", mint(600, 1_200, 1_000, 0))];
        assert!(matches!(
            anchor("open", &none, &market_at(0), &book(0, 0, None), recorded),
            Err(Refusal::Nothing(_))
        ));
    }

    /// What the exits of these tests are held to: a 0.3% pool, 0.3% of
    /// tolerance.
    const EXIT: SwapBound = SwapBound::Pool {
        fee_pips: 3_000,
        tolerance_ppm: 3_000,
    };

    #[test]
    fn a_close_takes_out_the_real_liquidity_and_sells_what_came_out_at_the_pools_price_less_its_fee(
    ) {
        // A range below the price (tick 0), full of token1 after a fall.
        // The engine sold at 0.99; the pool's price now is 1.
        let sim = [
            record("close", burn(-1_200, -600)),
            record(
                "close",
                Step::Swap {
                    zero_for_one: false,
                    amount_in: U256::from(1_000u64),
                    amount_out: U256::from(990u64),
                },
            ),
        ];
        // The engine thought the range sat below; on the chain it is.
        let held = book(50, 7, Some((-1_200, -600, 1_000_000_000)));
        let live = anchor("close", &sim, &market_at(0), &held, EXIT).unwrap();
        let Step::Burn {
            liquidity,
            amount0,
            amount1,
            ..
        } = live[0].step
        else {
            panic!()
        };
        assert_eq!(
            liquidity, 1_000_000_000,
            "the chain's liquidity, not the engine's"
        );
        assert!(
            amount0.is_zero() && !amount1.is_zero(),
            "all token1 below the price"
        );
        let Step::Swap {
            amount_in,
            amount_out,
            ..
        } = live[1].step
        else {
            panic!()
        };
        assert_eq!(
            amount_in,
            amount1 + U256::from(7u8),
            "everything held of token1"
        );
        // The pool's price (1 at tick 0) less its fee of 0.3%, rounded
        // down: not the engine's 0.99.
        assert_eq!(
            amount_out,
            amount_in * U256::from(997_000u64) / U256::from(1_000_000u64)
        );
        // Held to the engine's own rate, as an entry's swap is, it would
        // have been the 0.99.
        let recorded = anchor("close", &sim, &market_at(0), &held, SwapBound::Recorded).unwrap();
        let Step::Swap {
            amount_out: at_engine_rate,
            ..
        } = recorded[1].step
        else {
            panic!()
        };
        assert_eq!(
            at_engine_rate,
            amount_in * U256::from(990u64) / U256::from(1_000u64)
        );
        // A position the chain does not have is refused.
        assert!(matches!(
            anchor("close", &sim, &market_at(0), &book(0, 0, None), EXIT),
            Err(Refusal::NoSuchPosition { .. })
        ));
        assert!(matches!(
            anchor(
                "close",
                &sim,
                &market_at(0),
                &book(0, 0, Some((0, 600, 5))),
                EXIT
            ),
            Err(Refusal::NoSuchPosition { .. })
        ));
    }

    /// The bound an exit gets: the amount at the pool's price read from
    /// the chain, less the pool's fee, and then the planner's minimum takes
    /// the exit tolerance off. The engine's recorded rate plays no part.
    #[test]
    fn an_exits_swap_is_held_to_the_chains_price_less_the_fee_and_the_tolerance() {
        // The engine sold token0 at a price of 1. The pool has since
        // fallen 200 ticks, 1.98%.
        let sim = [record(
            "close",
            Step::Swap {
                zero_for_one: true,
                amount_in: U256::from(1_000_000u64),
                amount_out: U256::from(997_000u64),
            },
        )];
        let market = market_at(-200);
        let held = book(1_000_000, 0, None);
        let live = anchor("close", &sim, &market, &held, EXIT).unwrap();
        let Step::Swap {
            amount_in,
            amount_out,
            ..
        } = live[0].step
        else {
            panic!()
        };
        assert_eq!(amount_in, U256::from(1_000_000u64));
        // 1.0001^-200 = 0.980199; less 0.3% is 977,258.
        assert_eq!(
            amount_out,
            exit_quote(amount_in, true, market.sqrt_price_x96, 3_000).unwrap()
        );
        assert!(
            amount_out >= U256::from(977_255u64) && amount_out <= U256::from(977_259u64),
            "{amount_out}"
        );
        // The planner's minimum: that less the exit tolerance.
        let token0 = Address::repeat_byte(0x0a);
        let token1 = Address::repeat_byte(0x0c);
        let planned = plan(
            &live,
            &PlanContext {
                chain_id: LOCAL_CHAIN_ID,
                safe: Address::repeat_byte(0x5a),
                position_manager: Address::repeat_byte(0x10),
                router: Address::repeat_byte(0x20),
                multisend: Address::repeat_byte(0x30),
                roles: Address::repeat_byte(0x40),
                role_key: B256::repeat_byte(1),
                token0,
                token1,
                fee: 3_000,
                tick_spacing: 60,
                position: None,
                allowances: Allowances::default(),
                zero_first: Vec::new(),
                slippage_ppm: 3_000,
                price_limit_ppm: 10_000,
                deadline: 1_000,
            },
        )
        .unwrap();
        let swap = planned
            .inner
            .iter()
            .find(|c| c.to == Address::repeat_byte(0x20))
            .unwrap();
        let sent = call_data_of::decode_exact_input_single(&swap.data).unwrap();
        let least = less_slippage(amount_out, 3_000).unwrap();
        assert_eq!(sent.amount_out_minimum, least);
        assert!(
            least >= U256::from(974_323u64) && least <= U256::from(974_328u64),
            "{least}"
        );
        // What the pool gives at its price now is above that minimum, and
        // under what the engine's rate would have demanded (997,000 less
        // 0.3% is 994,009): held to that, the swap could not be made.
        assert!(amount_out > least);
        assert!(amount_out < U256::from(994_009u64));
        // Its price limit is from the chain's price too, not the engine's.
        assert!(sent.sqrt_price_limit_x96 < market.sqrt_price_x96);
        assert!(sent.sqrt_price_limit_x96 > get_sqrt_ratio_at_tick(-320).unwrap());
        // Too little to hold to a minimum above zero: not sold at all.
        assert!(matches!(
            anchor("close", &sim, &market, &book(1, 0, None), EXIT),
            Err(Refusal::Nothing(_))
        ));
        // Nothing recorded to go by does not matter to an exit: it sells
        // what the holder has.
        let unsized_swap = [record(
            "close",
            Step::Swap {
                zero_for_one: true,
                amount_in: U256::ZERO,
                amount_out: U256::ZERO,
            },
        )];
        assert_eq!(
            anchor("close", &unsized_swap, &market, &held, EXIT).unwrap()[0].step,
            live[0].step
        );
        assert!(matches!(
            anchor("close", &unsized_swap, &market, &held, SwapBound::Recorded),
            Err(Refusal::Nothing(_))
        ));
    }

    #[test]
    fn the_exit_quote_is_the_amount_at_the_price_less_the_pools_fee_rounded_down() {
        let one = get_sqrt_ratio_at_tick(0).unwrap();
        let amount = U256::from(1_000_000u64);
        assert_eq!(
            exit_quote(amount, true, one, 3_000).unwrap(),
            U256::from(997_000u64)
        );
        assert_eq!(
            exit_quote(amount, false, one, 500).unwrap(),
            U256::from(999_500u64)
        );
        assert_eq!(
            exit_quote(amount, true, one, 10_000).unwrap(),
            U256::from(990_000u64)
        );
        // A price of 4 token1 a token0: the square root is twice 2^96.
        let four = U256::from(Q96) * U256::from(2u8);
        assert_eq!(
            exit_quote(amount, true, four, 3_000).unwrap(),
            U256::from(3_988_000u64)
        );
        assert_eq!(
            exit_quote(amount, false, four, 3_000).unwrap(),
            U256::from(249_250u64)
        );
        // Rounded down, never up: 3 units less 0.3% is 2.
        assert_eq!(
            exit_quote(U256::from(3u8), true, one, 3_000).unwrap(),
            U256::from(2u8)
        );
        assert_eq!(
            exit_quote(U256::ZERO, true, one, 3_000).unwrap(),
            U256::ZERO
        );
        assert!(matches!(
            exit_quote(amount, true, one, 1_000_001),
            Err(Refusal::Math(_))
        ));
        // Fee and tolerance together, rounded up.
        assert_eq!(exit_bound_ppm(3_000, 3_000), 5_991);
        assert_eq!(exit_bound_ppm(500, 3_000), 3_499);
        assert_eq!(exit_bound_ppm(10_000, 10_000), 19_900);
        assert_eq!(exit_bound_ppm(0, 0), 0);
        assert_eq!(exit_bound_ppm(1_000_000, 3_000), 1_000_000);
    }

    #[test]
    fn an_exit_all_is_told_by_its_id() {
        let id = exit_all_id("forward-dip-1", 1_796_000_000);
        assert_eq!(id, "forward-dip-1/exit-all/1796000000");
        assert!(is_exit_all(&id));
        assert!(!is_exit_all("forward-dip-1/26559876/3/close"));
        assert!(!is_exit_all("exit-all"));
        assert!(!is_exit_all(&format!("{id}/0")), "one of its transactions");
    }

    #[test]
    fn an_action_that_mints_nothing_is_an_exit_whatever_its_name() {
        let swap = Step::Swap {
            zero_for_one: false,
            amount_in: U256::from(10u8),
            amount_out: U256::from(9u8),
        };
        let kind = |action: &str, steps: &[Step]| {
            let records: Vec<StepRecord> =
                steps.iter().map(|s| record(action, s.clone())).collect();
            kind_of(action, &records)
        };
        assert_eq!(kind("close", &[burn(0, 60), swap.clone()]), Kind::Exit);
        assert_eq!(kind("withdraw", &[burn(0, 60)]), Kind::Exit);
        assert_eq!(kind("open", &[mint(0, 60, 1, 0)]), Kind::Entry);
        assert_eq!(
            kind("flip", &[burn(0, 60), mint(60, 120, 1, 0)]),
            Kind::Entry
        );
        assert_eq!(
            kind("recenter", &[burn(0, 60), swap.clone(), mint(0, 120, 1, 1)]),
            Kind::Entry
        );
        // A flip or a recentre whose new range could not open: the engine
        // took the liquidity out and sold back, as a close does.
        assert_eq!(kind("flip", &[burn(0, 60), swap.clone()]), Kind::Exit);
        assert_eq!(kind("recenter", &[burn(0, 60), swap]), Kind::Exit);
        // Anything that mints is held as an entry, though it be named a
        // close.
        assert_eq!(
            kind("close", &[burn(0, 60), mint(0, 60, 1, 0)]),
            Kind::Entry
        );
        // No steps to go by: the name.
        assert_eq!(kind_of("close", &[]), Kind::Exit);
        assert_eq!(kind_of("withdraw", &[]), Kind::Exit);
        assert_eq!(kind_of("open", &[]), Kind::Entry);
    }

    #[test]
    fn a_flip_puts_what_the_burn_gave_into_the_other_side() {
        // Price at 0; the old range was above (all token0 now? no: price
        // went through it, so it holds token1 if price is above). Use a
        // range below the price that holds token1, flipped above the price
        // with token0 bought back is not a flip; a flip keeps the token.
        let sim = [
            record("flip", burn(-1_200, -600)),
            record("flip", mint(-600, 0, 0, 1_000_000)),
        ];
        let held = book(0, 0, Some((-1_200, -600, 1_000_000_000)));
        let live = anchor("flip", &sim, &market_at(60), &held, SwapBound::Recorded).unwrap();
        let (Step::Burn { amount1: out, .. }, Step::Mint { amount1: put, .. }) =
            (&live[0].step, &live[1].step)
        else {
            panic!()
        };
        assert!(put <= out, "no more than the burn gave");
    }

    #[test]
    fn on_a_restart_only_what_the_chain_does_not_hold_yet_is_left_to_do() {
        let flip = [
            record("flip", burn(-1_200, -600)),
            record("flip", mint(-600, 0, 0, 1_000)),
        ];
        let at = |l, u, liquidity| OpenPosition {
            token_id: U256::from(1u8),
            tick_lower: l,
            tick_upper: u,
            liquidity,
        };
        let kinds = |rest: Vec<StepRecord>| -> Vec<&'static str> {
            rest.iter()
                .map(|r| match r.step {
                    Step::Mint { .. } => "mint",
                    Step::Burn { .. } => "burn",
                    Step::Swap { .. } => "swap",
                })
                .collect()
        };
        // Nothing done: the old range still held.
        let old = at(-1_200, -600, 5);
        assert_eq!(kinds(remaining_steps(&flip, Some(&old))), ["burn", "mint"]);
        // Taken out, the new range not made: the mint only.
        assert_eq!(kinds(remaining_steps(&flip, None)), ["mint"]);
        // An old NFT with no liquidity left counts as taken out.
        let emptied = at(-1_200, -600, 0);
        assert_eq!(kinds(remaining_steps(&flip, Some(&emptied))), ["mint"]);
        // The new range made: nothing, so it is never minted twice.
        let new = at(-600, 0, 9);
        assert!(remaining_steps(&flip, Some(&new)).is_empty());
        // A close's swap always stays; anchoring sells what is held, which
        // is nothing once it was done.
        let close = [
            record("close", burn(-1_200, -600)),
            record(
                "close",
                Step::Swap {
                    zero_for_one: false,
                    amount_in: U256::from(10u8),
                    amount_out: U256::from(9u8),
                },
            ),
        ];
        assert_eq!(kinds(remaining_steps(&close, None)), ["swap"]);
        assert!(matches!(
            anchor(
                "close",
                &remaining_steps(&close, None),
                &market_at(0),
                &book(5, 0, None),
                EXIT
            ),
            Err(Refusal::Nothing(_))
        ));
    }

    #[test]
    fn amounts_convert_at_the_pool_price_and_back() {
        // tick 0 is a price of 1; tick 6932 about 2 (1.0001^6932).
        let one = get_sqrt_ratio_at_tick(0).unwrap();
        let amount = U256::from(1_000_000u64);
        assert_eq!(convert(amount, true, one).unwrap(), amount);
        assert_eq!(convert(amount, false, one).unwrap(), amount);
        let two = get_sqrt_ratio_at_tick(6_932).unwrap();
        let in1 = convert(amount, true, two).unwrap();
        assert!(
            in1 > U256::from(1_999_000u64) && in1 < U256::from(2_001_000u64),
            "{in1}"
        );
        let back = convert(in1, false, two).unwrap();
        assert!(back <= amount && back > U256::from(999_990u64), "{back}");
    }

    #[test]
    fn the_automatic_exit_fires_at_the_loss_limit_and_not_before() {
        let limit = LossLimit::new(10.0).unwrap();
        let start = U256::from(1_000_000u64);
        assert_eq!(automatic_exit(&limit, start, U256::from(950_000u64)), None);
        assert_eq!(
            automatic_exit(&limit, start, U256::from(1_200_000u64)),
            None
        );
        let why = automatic_exit(&limit, start, U256::from(900_000u64)).unwrap();
        assert!(why.contains("10.00%"), "{why}");
        // A value that cannot be trusted counts as a breach.
        assert!(automatic_exit(&limit, U256::ZERO, U256::from(1u8)).is_some());
    }

    fn limits() -> Limits {
        Limits {
            min_width_ticks: 60,
            slippage_ppm: 3_000,
            max_slippage_ppm: 5_000,
            price_limit_ppm: 10_000,
            max_swap_impact_ppm: 5_000,
            exit_max_swap_impact_ppm: 30_000,
            max_actions_per_day: 2,
            exit_slippage_ppm: 3_000,
            max_price_gap_ppm: 10_000,
            exit_max_deviation_ppm: 30_000,
        }
    }

    /// One check of `live` as `kind`, on a 0.3% pool at tick 0, with a
    /// base fee of 1 wei under a 20 gwei cap.
    fn verdict(
        kind: Kind,
        live: &[StepRecord],
        limits: &Limits,
        references: &References,
        outside: &Outside,
    ) -> Verdict {
        check(
            kind,
            live,
            &market_at(0),
            &Checked {
                limits,
                pause: &State::Running,
                base_fee: 1,
                gas_cap: 20_000_000_000,
                pool: "p",
                fee_pips: 3_000,
                now: 1_000,
                references,
                outside,
            },
            &mut ActionLog::new(),
        )
    }

    fn an_entry() -> Vec<StepRecord> {
        vec![record("open", mint(600, 1_200, 1_000, 0))]
    }

    /// A close as it is anchored: the liquidity out, then the swap at the
    /// pool's price less its fee.
    fn a_burn() -> Vec<StepRecord> {
        vec![record("close", burn(-1_200, -600))]
    }

    fn a_sale() -> Vec<StepRecord> {
        vec![record(
            "close",
            Step::Swap {
                zero_for_one: false,
                amount_in: U256::from(1_000_000u64),
                amount_out: U256::from(997_000u64),
            },
        )]
    }

    #[test]
    fn entries_wait_for_the_pause_flag_gas_and_the_daily_count_and_exits_do_not() {
        let limits = limits();
        let market = market_at(0);
        let (references, outside) = (References::default(), Outside::default());
        let mut log = ActionLog::new();
        let run = |kind: Kind, pause: &State, base: u128, log: &mut ActionLog| {
            let live = if kind == Kind::Entry {
                an_entry()
            } else {
                a_burn()
            };
            check(
                kind,
                &live,
                &market,
                &Checked {
                    limits: &limits,
                    pause,
                    base_fee: base,
                    gas_cap: 20_000_000_000,
                    pool: "p",
                    fee_pips: 3_000,
                    now: 1_000,
                    references: &references,
                    outside: &outside,
                },
                log,
            )
        };
        let (entry, exit) = (Kind::Entry, Kind::Exit);
        assert_eq!(run(entry, &State::Running, 1, &mut log), Verdict::Allow);
        assert!(!run(entry, &State::Paused("x".into()), 1, &mut log).allowed());
        assert!(run(exit, &State::Exiting("x".into()), 1, &mut log).allowed());
        assert!(!run(entry, &State::Running, 30_000_000_000, &mut log).allowed());
        assert!(run(exit, &State::Running, 30_000_000_000, &mut log).allowed());
        log.record("p", 900);
        log.record("p", 950);
        assert!(!run(entry, &State::Running, 1, &mut log).allowed());
        assert!(run(exit, &State::Running, 1, &mut log).allowed());
        let narrow = [record("open", mint(600, 630, 1_000, 0))];
        assert!(!verdict(entry, &narrow, &limits, &references, &outside).allowed());
    }

    /// `checks::node_mode`, wired: a node behind the public head is
    /// exit-only. Entries wait; exits go.
    #[test]
    fn a_node_behind_the_public_head_holds_entries_and_lets_exits_through() {
        let limits = limits();
        let references = References::default();
        let heads = |local: u64, public: Option<u64>| Outside {
            heads: Some(Heads {
                local,
                public,
                max_lag_blocks: 2,
            }),
            replica: None,
            unread: None,
        };
        let behind = heads(100, Some(103));
        let refused = verdict(Kind::Entry, &an_entry(), &limits, &references, &behind);
        assert!(
            matches!(&refused, Verdict::Defer(r) if r.contains("exit-only") && r.contains("block 100") && r.contains("103")),
            "{refused:?}"
        );
        assert!(verdict(Kind::Exit, &a_burn(), &limits, &references, &behind).allowed());
        assert!(verdict(Kind::Exit, &a_sale(), &limits, &references, &behind).allowed());
        // Within the lag allowed, ahead of the public head, or with no
        // public head to compare with: entries go.
        for outside in [
            heads(100, Some(102)),
            heads(105, Some(100)),
            heads(100, None),
            Outside::default(),
        ] {
            assert!(
                verdict(Kind::Entry, &an_entry(), &limits, &references, &outside).allowed(),
                "{outside:?}"
            );
        }
    }

    /// `checks::check_replica`, wired: a replica that differs from the
    /// chain refuses entries, which were decided on it. An exit is carried
    /// out on what the chain itself shows, and goes.
    #[test]
    fn a_replica_that_differs_from_the_chain_refuses_entries_and_not_exits() {
        let limits = limits();
        let references = References::default();
        let state = PoolState {
            sqrt_price_x96: [7; 32],
            tick: 10,
            liquidity: 5,
        };
        let same = Outside {
            replica: Some((state, state)),
            ..Outside::default()
        };
        let differs = Outside {
            replica: Some((state, PoolState { tick: 11, ..state })),
            ..Outside::default()
        };
        // Heads or a replica that could not be read: an entry cannot be
        // checked and waits; an exit goes.
        let unread = Outside {
            unread: Some("the node did not answer".into()),
            ..Outside::default()
        };
        let waits = verdict(Kind::Entry, &an_entry(), &limits, &references, &unread);
        assert!(
            matches!(&waits, Verdict::Defer(r) if r.contains("the node did not answer")),
            "{waits:?}"
        );
        assert!(verdict(Kind::Exit, &a_sale(), &limits, &references, &unread).allowed());
        assert!(verdict(Kind::Entry, &an_entry(), &limits, &references, &same).allowed());
        let refused = verdict(Kind::Entry, &an_entry(), &limits, &references, &differs);
        assert!(
            matches!(&refused, Verdict::Veto(r) if r.contains("replica differs") && r.contains("(tick)")),
            "{refused:?}"
        );
        assert!(verdict(Kind::Exit, &a_burn(), &limits, &references, &differs).allowed());
        assert!(verdict(Kind::Exit, &a_sale(), &limits, &references, &differs).allowed());
    }

    /// `checks::check_price`, wired, and the exits' floor. The pool is at
    /// tick 0. An entry waits when the pool is over 1% (99 ticks) from its
    /// own average or from its twin. An exit's swap waits only when the
    /// pool is over 3% (295 ticks) from its twin, or with no twin from its
    /// average; taking the liquidity out never waits.
    #[test]
    fn the_pool_is_held_against_its_average_and_its_twin_an_exit_more_loosely() {
        let limits = limits();
        let outside = Outside::default();
        let refs = |average: Option<i32>, twin: Option<i32>| References {
            average_tick: average,
            average_missing: None,
            twin_tick: twin,
        };
        let entry = |references: &References| {
            verdict(Kind::Entry, &an_entry(), &limits, references, &outside)
        };
        let sale =
            |references: &References| verdict(Kind::Exit, &a_sale(), &limits, references, &outside);
        // Entries.
        assert!(entry(&refs(None, None)).allowed(), "nothing to compare");
        assert!(entry(&refs(Some(-99), Some(99))).allowed());
        let off_average = entry(&refs(Some(-100), Some(0)));
        assert!(
            matches!(&off_average, Verdict::Defer(r) if r.contains("time-weighted")),
            "{off_average:?}"
        );
        let off_twin = entry(&refs(Some(0), Some(100)));
        assert!(
            matches!(&off_twin, Verdict::Defer(r) if r.contains("other pool")),
            "{off_twin:?}"
        );
        // The twin alone, when the average is not asked for.
        assert!(entry(&refs(None, Some(99))).allowed());
        assert!(!entry(&refs(None, Some(100))).allowed());
        // An average asked for that cannot be read: the entry waits, and
        // is told what to do.
        let unread = entry(&References {
            average_tick: None,
            average_missing: Some("execution reverted: OLD".into()),
            twin_tick: Some(0),
        });
        assert!(
            matches!(&unread, Verdict::Defer(r) if r.contains("OLD") && r.contains("--price-average-window")),
            "{unread:?}"
        );
        // Exits that sell: the twin decides, at 3%. A fall leaves the pool
        // far from its average with the two pools agreeing: it goes.
        assert!(sale(&refs(None, None)).allowed(), "no reference, no floor");
        assert!(sale(&refs(Some(-900), Some(-295))).allowed());
        let off_twin = sale(&refs(Some(0), Some(-296)));
        assert!(
            matches!(&off_twin, Verdict::Defer(r) if r.contains("other pool") && r.contains("--exit-max-deviation-ppm")),
            "{off_twin:?}"
        );
        // No twin: the pool's own average.
        assert!(sale(&refs(Some(295), None)).allowed());
        assert!(!sale(&refs(Some(296), None)).allowed());
        // An average that cannot be read does not hold an exit: the twin
        // is its floor, and with none there is none.
        let unread = |twin| References {
            average_tick: None,
            average_missing: Some("OLD".into()),
            twin_tick: twin,
        };
        assert!(sale(&unread(Some(100))).allowed());
        assert!(!sale(&unread(Some(300))).allowed());
        assert!(sale(&unread(None)).allowed());
        // Taking the liquidity out sells nothing, and is never held by it.
        assert!(verdict(
            Kind::Exit,
            &a_burn(),
            &limits,
            &refs(Some(5_000), Some(-5_000)),
            &outside
        )
        .allowed());
    }

    /// The limits on an exit's own bound: its tolerance within the most a
    /// tolerance may be, and fee and tolerance together within the most an
    /// exit's swap may give up.
    #[test]
    fn an_exits_tolerance_and_what_it_gives_up_with_the_fee_are_within_their_limits() {
        let (references, outside) = (References::default(), Outside::default());
        let sale = |limits: &Limits| verdict(Kind::Exit, &a_sale(), limits, &references, &outside);
        assert!(sale(&limits()).allowed());
        // 0.3% of fee and 0.3% of tolerance are 5,991 ppm.
        let tight = Limits {
            exit_max_swap_impact_ppm: 5_990,
            ..limits()
        };
        let refused = sale(&tight);
        assert!(
            matches!(&refused, Verdict::Veto(r) if r.contains("5991 ppm") && r.contains("for exits")),
            "{refused:?}"
        );
        assert!(sale(&Limits {
            exit_max_swap_impact_ppm: 5_991,
            ..limits()
        })
        .allowed());
        // The exit tolerance is held to the same most as any tolerance,
        // whatever the entries' one is.
        assert!(!sale(&Limits {
            exit_slippage_ppm: 5_001,
            ..limits()
        })
        .allowed());
        assert!(!sale(&Limits {
            exit_slippage_ppm: 0,
            ..limits()
        })
        .allowed());
        assert!(sale(&Limits {
            slippage_ppm: 9_000,
            ..limits()
        })
        .allowed());
        // An entry's swap is still measured at the engine's rate against
        // the pool's price: 0.3% under it passes, 1% does not.
        let buy = |out: u64| {
            vec![
                record(
                    "open",
                    Step::Swap {
                        zero_for_one: false,
                        amount_in: U256::from(1_000_000u64),
                        amount_out: U256::from(out),
                    },
                ),
                record("open", mint(600, 1_200, 1_000, 0)),
            ]
        };
        let limits = limits();
        assert!(verdict(Kind::Entry, &buy(997_000), &limits, &references, &outside).allowed());
        assert!(!verdict(Kind::Entry, &buy(990_000), &limits, &references, &outside).allowed());
        // The same two limits, said when a run starts, by the pool's fee.
        assert_eq!(limits.exit_problem(3_000), None);
        assert_eq!(limits.exit_problem(10_000), None, "a 1% pool: 12,970 ppm");
        let problem = tight.exit_problem(3_000).expect("over the exits' limit");
        assert!(
            problem.contains("5991 ppm") && problem.contains("--exit-max-swap-impact-ppm"),
            "{problem}"
        );
        assert_eq!(tight.exit_problem(500), None, "a 0.05% pool: 3,499 ppm");
        for exit_slippage_ppm in [0, 5_001] {
            let problem = Limits {
                exit_slippage_ppm,
                ..limits
            }
            .exit_problem(500)
            .expect("outside the tolerance's limits");
            assert!(problem.contains("--exit-slippage-ppm"), "{problem}");
        }
    }

    fn signed(value: i64) -> U256 {
        if value >= 0 {
            U256::from(value as u64)
        } else {
            U256::MAX - U256::from((-(value + 1)) as u64)
        }
    }

    /// What `observe([seconds, 0])` answers: the tick cumulatives then and
    /// now, and the seconds-per-liquidity ones, which are not read.
    fn observed(then: i64, now: i64) -> Vec<u8> {
        [
            U256::from(64u8),
            U256::from(160u8),
            U256::from(2u8),
            signed(then),
            signed(now),
            U256::from(2u8),
            U256::from(11u8),
            U256::from(12u8),
        ]
        .iter()
        .flat_map(|w| w.to_be_bytes::<32>())
        .collect()
    }

    #[test]
    fn the_average_tick_is_the_change_of_the_cumulative_over_the_time_rounded_down() {
        // 300 seconds at tick -200,000, as USDC/WETH sits.
        let then = -7_000_000_000_000i64;
        assert_eq!(
            mean_tick(&observed(then, then - 200_000 * 300), 300).unwrap(),
            -200_000
        );
        assert_eq!(mean_tick(&observed(0, 150 * 300), 300).unwrap(), 150);
        // Rounded toward minus infinity, as OracleLibrary does.
        assert_eq!(mean_tick(&observed(0, 301), 300).unwrap(), 1);
        assert_eq!(mean_tick(&observed(0, -1), 300).unwrap(), -1);
        assert_eq!(mean_tick(&observed(0, -301), 300).unwrap(), -2);
        assert_eq!(mean_tick(&observed(5, 5), 300).unwrap(), 0);
        // An answer that is not what was asked for is refused, not read.
        assert!(mean_tick(&observed(0, 300), 0).is_err(), "no time");
        assert!(mean_tick(&observed(0, 300)[..100], 300).is_err(), "short");
        assert!(mean_tick(&[], 300).is_err());
        let mut three = observed(0, 300);
        three[95] = 3;
        assert!(mean_tick(&three, 300).is_err(), "three cumulatives");
        let mut not_int56 = observed(0, 300);
        not_int56[4 * 32] = 1;
        assert!(mean_tick(&not_int56, 300).is_err());
        assert!(
            mean_tick(&observed(0, 900_000 * 300), 300).is_err(),
            "beyond any pool's ticks"
        );
    }

    #[test]
    fn the_pause_flag_goes_to_exit_once_an_exit_has_failed_often_enough() {
        let path = std::env::temp_dir().join(format!(
            "lpbot-escalate-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let pause = PauseFlag::new(&path);
        let raise = |attempt: u32| {
            escalate(
                &pause,
                "run/150/1/close",
                attempt,
                5,
                "the transaction would fail",
                "lpbot live",
                1_000,
            )
            .unwrap()
        };
        // Under the limit: nothing.
        for attempt in 1..5 {
            assert_eq!(raise(attempt), None);
            assert_eq!(pause.state(), State::Running);
        }
        // At it: the flag says exit, with the exit's id and why, and the
        // error says what to do.
        let error = raise(5).expect("raised");
        assert!(
            error.contains("run/150/1/close")
                && error.contains("5 time(s)")
                && error.contains("tried again at every step")
                && error.contains("lpbot resume"),
            "{error}"
        );
        let State::Exiting(why) = pause.state() else {
            panic!("{:?}", pause.state())
        };
        assert!(
            why.contains("run/150/1/close") && why.contains("the transaction would fail"),
            "{why}"
        );
        // Already at exit: the flag is left as it is and the exit goes on
        // being tried, with the error said again at every fifth try.
        for attempt in 6..10 {
            assert_eq!(raise(attempt), None);
        }
        let again = raise(10).expect("said again at the tenth try");
        assert!(again.contains("10 time(s)"), "{again}");
        let State::Exiting(why) = pause.state() else {
            panic!("{:?}", pause.state())
        };
        assert!(
            why.contains("failed 5 time(s)"),
            "the reason it was set for stays: {why}"
        );
        // A flag the owner set to exit is not rewritten either, and the
        // error is still said at the limit.
        pause.set(true, "the owner's own", "owner", 1_500).unwrap();
        assert!(raise(15).is_some());
        assert!(matches!(pause.state(), State::Exiting(why) if why.contains("the owner's own")));
        // Cleared by the owner with the exit still failing: raised again.
        pause.clear().unwrap();
        assert!(raise(7).is_some());
        assert!(matches!(pause.state(), State::Exiting(_)));
        // A pause the owner set is taken up to exit.
        pause.set(false, "looking", "owner", 2_000).unwrap();
        assert!(raise(8).is_some());
        assert!(matches!(pause.state(), State::Exiting(_)));
        // A limit of zero counts as one.
        pause.clear().unwrap();
        assert!(escalate(&pause, "x", 1, 0, "why", "lpbot live", 1)
            .unwrap()
            .is_some());
        pause.clear().unwrap();
    }
}

#[cfg(test)]
#[path = "trader_exit_tests.rs"]
mod exit_tests;
