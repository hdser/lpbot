//! What lending a run's capital while it is in no campaign would have
//! added, counted from the run's stored tables and the stored supply index
//! of a lending market (`docs/DESIGN.md`, "Lending the idle capital").
//!
//! The run is not replayed and nothing of it changes: its campaigns are
//! taken as they were. Between two campaigns the capital is supplied once
//! it has been idle for a while and withdrawn for the next entry; lending
//! pays its own gas for both, at the gas price the run pays in those
//! blocks. What lending has made so far is lent with the capital, so it
//! compounds, and stays out of the campaigns. This is reporting: every
//! figure is a decimal, as the result tables' own are.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::rc::Rc;

use anyhow::{anyhow, bail, Result};
use lpbot_data::day::Day;
use lpbot_data::gas::{BlockFees, GasStore};
use lpbot_data::lending::{venue, LendingIndex, LendingStore, Venue};

use crate::run_cmd::TIP_BLOCKS;
use crate::select_scorecard::{
    dollars, gas_unit_kinds, group_of, grouped, markdown, mean, period_changes, share, signed,
    signed_or_empty, Benchmark, ScoreRun,
};

/// One campaign of a run, as its row of the campaigns table has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub opened: u64,
    pub closed: u64,
    pub opened_block: u64,
    pub closed_block: u64,
    /// In the value token.
    pub result: f64,
}

/// How the idle capital is lent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LendRules {
    /// Gas to supply and to withdraw.
    pub supply_units: u64,
    pub withdraw_units: u64,
    /// Seconds the capital is idle before it is supplied: a campaign that
    /// closes to open again at once is not lent in between.
    pub after: u64,
}

/// Where a block's gas price comes from.
pub trait BlockGas {
    /// The block's base fee and the priority fee a sender would set in
    /// it, in wei per gas. `None` when they are not known.
    fn at(&self, block: u64) -> Option<(u64, u64)>;
}

impl BlockGas for BlockFees {
    fn at(&self, block: u64) -> Option<(u64, u64)> {
        BlockFees::at(self, block)
    }
}

/// The stored gas prices, read a block at a time. A count asks for a few
/// blocks of a run, its first and those its campaigns open and close in,
/// so the run's newest blocks need not be stored yet.
pub struct StoredGas {
    store: GasStore,
    chain: String,
    seen: RefCell<HashMap<u64, Option<(u64, u64)>>>,
    /// The first file that could not be read.
    problem: RefCell<Option<String>>,
}

impl StoredGas {
    pub fn new(root: &Path, chain: &str) -> Self {
        Self {
            store: GasStore::new(root),
            chain: chain.to_string(),
            seen: RefCell::new(HashMap::new()),
            problem: RefCell::new(None),
        }
    }

    /// What went wrong reading the store, when something did.
    pub fn problem(&self) -> Option<String> {
        self.problem.borrow().clone()
    }
}

impl BlockGas for StoredGas {
    fn at(&self, block: u64) -> Option<(u64, u64)> {
        if let Some(known) = self.seen.borrow().get(&block) {
            return *known;
        }
        // The tip is the median of the last blocks', as a run is charged.
        let read = match self
            .store
            .read_with_recent_tips(&self.chain, block, block, TIP_BLOCKS)
        {
            Ok(fees) => fees.and_then(|fees| fees.at(block)),
            Err(error) => {
                self.problem
                    .borrow_mut()
                    .get_or_insert_with(|| error.to_string());
                None
            }
        };
        self.seen.borrow_mut().insert(block, read);
        read
    }
}

/// The gas price a run pays, in wei per gas.
#[derive(Clone)]
pub enum GasPaid {
    /// The same on every block.
    Fixed(f64),
    /// Each block's base fee plus `tip`, or plus the priority fee a
    /// sender would set in that block when `tip` is `None`.
    Blocks {
        fees: Rc<dyn BlockGas>,
        tip: Option<f64>,
    },
}

/// How the ETH that gas costs becomes the run's value token.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EthWorth {
    /// The value token is WETH.
    Value,
    /// The other token is WETH: at the pool's price at the time.
    Other,
    /// Value tokens for one ETH, the same all run.
    Fixed(f64),
}

/// What gas costs one run.
#[derive(Clone)]
pub struct RunGas {
    pub paid: GasPaid,
    pub eth: EthWorth,
}

const WEI_PER_ETH: f64 = 1e18;

impl RunGas {
    /// What `units` of gas cost in `block`, in whole value tokens, with
    /// the value token worth `price` of the other token then.
    pub fn cost(&self, units: u64, block: u64, price: Option<f64>) -> Result<f64, LendError> {
        let wei_per_gas = match &self.paid {
            GasPaid::Fixed(wei) => *wei,
            GasPaid::Blocks { fees, tip } => {
                let (base, block_tip) = fees.at(block).ok_or(LendError::NoGas { block })?;
                base as f64 + tip.unwrap_or(block_tip as f64)
            }
        };
        let value_per_eth = match self.eth {
            EthWorth::Value => 1.0,
            EthWorth::Other => price
                .filter(|p| p.is_finite() && *p > 0.0)
                .ok_or(LendError::NoPrice { block })?
                .recip(),
            EthWorth::Fixed(worth) => worth,
        };
        Ok(units as f64 * wei_per_gas / WEI_PER_ETH * value_per_eth)
    }
}

/// One run with its idle capital lent. Amounts are in the value token.
#[derive(Debug, Clone, PartialEq)]
pub struct Lent {
    /// What lending paid.
    pub interest: f64,
    /// What lending's own transactions cost.
    pub gas: f64,
    /// Seconds the capital was lent, of `window_seconds`.
    pub lent_seconds: u64,
    pub window_seconds: u64,
    /// Times the capital was supplied.
    pub supplies: u32,
    /// At each time of the run's line: what lending has added so far,
    /// interest less gas.
    pub added: Vec<f64>,
    /// At each time of the run's line: the starting capital lent since
    /// the first, less one supply; the first is the capital before it.
    pub alone: Vec<f64>,
}

/// Why a run's idle capital could not be counted as lent.
#[derive(Debug, Clone, PartialEq)]
pub enum LendError {
    /// The run's line is empty: there is no window to lend over.
    NoLine,
    /// The index does not cover the run's days.
    NotCovered { from: u64, to: u64 },
    /// The gas price of a block is not known.
    NoGas { block: u64 },
    /// The pool's price at a block, which turns the ETH gas costs into
    /// the value token, is not known.
    NoPrice { block: u64 },
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Open(usize),
    Close(usize),
    Mark(usize),
}

/// A run's capital of `start_capital`, lent on `index` whenever none of
/// `spans` is open. `line` is the run's series: time, block and the price
/// of the value token in the other token.
pub fn lend_idle(
    start_capital: f64,
    line: &[(u64, u64, f64)],
    spans: &[Span],
    index: &LendingIndex,
    rules: &LendRules,
    gas: &RunGas,
) -> Result<Lent, LendError> {
    let (Some(first), Some(last)) = (line.first().copied(), line.last().copied()) else {
        return Err(LendError::NoLine);
    };
    let not_covered = LendError::NotCovered {
        from: first.0,
        to: last.0,
    };
    let growth = |from: u64, to: u64| index.growth(from, to).ok_or(not_covered.clone());
    growth(first.0, last.0)?;
    // The pool's price at a time: the line's last point at or before it.
    let price_at = |time: u64| {
        let after = line.partition_point(|point| point.0 <= time);
        line.get(after.saturating_sub(1)).map(|point| point.2)
    };
    let cost = |units: u64, block: u64, time: u64| gas.cost(units, block, price_at(time));

    let mut steps: Vec<(u64, u8, usize, Step)> = Vec::with_capacity(line.len() + 2 * spans.len());
    let mut ordered: Vec<&Span> = spans.iter().collect();
    ordered.sort_by_key(|span| (span.opened, span.closed));
    for (k, span) in ordered.iter().enumerate() {
        // A campaign is counted inside the run's line.
        let opened = span.opened.clamp(first.0, last.0);
        let closed = span.closed.clamp(opened, last.0);
        steps.push((opened, 0, 2 * k, Step::Open(k)));
        steps.push((closed, 0, 2 * k + 1, Step::Close(k)));
    }
    for (i, point) in line.iter().enumerate() {
        steps.push((point.0, 1, i, Step::Mark(i)));
    }
    steps.sort_by_key(|step| (step.0, step.1, step.2));

    // The run's own free capital, and what lending has added to it that is
    // not in a stretch still running.
    let mut cash = start_capital;
    let mut settled = 0.0;
    let mut interest = 0.0;
    let mut gas_paid = 0.0;
    let mut lent_seconds = 0;
    let mut supplies = 0;
    // The stretch running: since when, and how much was supplied.
    let mut lent: Option<(u64, f64)> = None;
    // The supply waiting for the capital to have been idle long enough:
    // when, and the block whose gas it pays.
    let mut due: Option<(u64, u64)> = Some((first.0.saturating_add(rules.after), first.1));
    let mut added = vec![0.0; line.len()];

    for (time, _, _, step) in steps {
        // A supply falls due strictly before this step: a campaign that
        // opens at that very time takes the capital instead, and a point
        // of the line at that time shows the capital before the supply.
        if let Some((when, block)) = due.filter(|(when, _)| *when < time) {
            due = None;
            let fee = cost(rules.supply_units, block, when)?;
            let supplied = cash + settled - fee;
            if supplied > 0.0 {
                settled -= fee;
                gas_paid += fee;
                supplies += 1;
                lent = Some((when, supplied));
            }
        }
        match step {
            Step::Open(k) => {
                due = None;
                if let Some((since, supplied)) = lent.take() {
                    let earned = supplied * (growth(since, time)? - 1.0);
                    let fee = cost(rules.withdraw_units, ordered[k].opened_block, time)?;
                    interest += earned;
                    gas_paid += fee;
                    settled += earned - fee;
                    lent_seconds += time - since;
                }
            }
            Step::Close(k) => {
                cash += ordered[k].result;
                due = Some((time.saturating_add(rules.after), ordered[k].closed_block));
            }
            Step::Mark(i) => {
                let running = match lent {
                    Some((since, supplied)) => supplied * (growth(since, time)? - 1.0),
                    None => 0.0,
                };
                added[i] = settled + running;
            }
        }
    }
    if let Some((since, supplied)) = lent {
        interest += supplied * (growth(since, last.0)? - 1.0);
        lent_seconds += last.0 - since;
    }

    // Lending alone: supplied at the start, so the line's first point is
    // the capital before the supply.
    let first_supply = cost(rules.supply_units, first.1, first.0)?;
    let alone = line
        .iter()
        .enumerate()
        .map(|(i, point)| {
            if i == 0 {
                return Ok(start_capital);
            }
            Ok((start_capital - first_supply).max(0.0) * growth(first.0, point.0)?)
        })
        .collect::<Result<Vec<f64>, LendError>>()?;
    Ok(Lent {
        interest,
        gas: gas_paid,
        lent_seconds,
        window_seconds: last.0 - first.0,
        supplies,
        added,
        alone,
    })
}

/// Gas a supply and a withdrawal are charged unless told otherwise. Neither
/// is measured through the Safe; they are put together from what was
/// measured (`docs/RESEARCH.md`, 16 December 2026):
///
/// - Direct calls of Aave v3 on the chain, 60 of each for USDC and for
///   USDT on 13 to 16 December 2026: a supply used 158,000 to 161,000 at
///   the median and 174,000 at the 90th percentile, a withdrawal 170,000
///   to 173,000 and 184,000 to 190,000. The higher figure is taken, since
///   a position that is emptied and filled again writes its balance anew
///   each time: 175,000 and 185,000.
/// - The token approval the Safe sends before a supply: 110,000, from the
///   102,572 and 113,434 an approval cost through the Safe on a fork (9
///   December 2026).
/// - 65,000 a transaction for going through the Safe and its roles
///   module: an approval of USDC costs 55,570 sent directly and cost
///   102,572 through the Safe, and one of WETH about 46,000 and 113,434.
pub const SUPPLY_UNITS: u64 = 350_000;
pub const WITHDRAW_UNITS: u64 = 250_000;

/// How long the capital is idle before it is supplied, unless told
/// otherwise.
pub const LEND_AFTER: &str = "1h";

/// A run is ahead of lending alone when it made this much more, in percent
/// of its capital: a run that was never in a campaign is lending alone and
/// differs from it only by rounding.
const AHEAD_BY: f64 = 1e-6;

/// What `--lend` asks for.
#[derive(Debug, Clone, Copy)]
pub struct LendArgs<'a> {
    /// The lending market, as `lpbot lending-history --venue` names it.
    pub venue: &'a str,
    pub chain: &'a str,
    /// Where the market's index is stored and, for runs charged each
    /// block's gas, the gas prices.
    pub data_dir: &'a Path,
    pub rules: LendRules,
}

/// The runs of one capital charged one gas, with their capital lent while
/// no campaign is open. Figures are in percent of the starting capital,
/// averaged over the runs.
#[derive(Debug, Clone, PartialEq)]
pub struct LendLine {
    pub capital_usd: f64,
    pub gas: String,
    pub runs: usize,
    /// The runs' own result.
    pub result: f64,
    /// The share of the days the capital was lent, in percent.
    pub lent: f64,
    pub interest: f64,
    /// Lending's own gas.
    pub gas_cost: f64,
    /// The result with the interest and without lending's gas.
    pub with_lending: f64,
    /// The starting capital lent all the days, less one supply.
    pub alone: f64,
    /// Runs that made more with lending than lending alone made.
    pub ahead: usize,
    pub periods: Vec<Option<f64>>,
    pub alone_periods: Vec<Option<f64>>,
}

/// A scorecard's lines with their idle capital lent.
#[derive(Debug, Clone, PartialEq)]
pub struct LendCard {
    /// The market, as a report names it.
    pub venue: String,
    pub rules: LendRules,
    pub lines: Vec<LendLine>,
    /// What the market paid on each value token over the runs' days,
    /// before gas.
    pub benchmarks: Vec<Benchmark>,
}

fn day_of(time: u64) -> String {
    Day::of_time(time).to_string()
}

/// What gas costs `run`, as its stored config charges it.
fn run_gas(run: &ScoreRun, stored: &Rc<StoredGas>) -> Result<RunGas> {
    let basis = run.gas_basis;
    let paid = if basis.from_chain {
        if run.blocks.first().is_none_or(|block| *block == 0) {
            bail!(
                "run {} was charged each block's gas and its series names no block, so lending's \
                 gas cannot be charged the same way",
                run.run_id
            );
        }
        GasPaid::Blocks {
            fees: Rc::clone(stored) as Rc<dyn BlockGas>,
            tip: basis.tip_gwei.map(|gwei| gwei * 1e9),
        }
    } else {
        let gwei = basis.price_gwei.ok_or_else(|| {
            anyhow!(
                "run {}'s stored config has no costs.gas_price_gwei, so lending's gas cannot be \
                 charged as the run's is",
                run.run_id
            )
        })?;
        GasPaid::Fixed(gwei * 1e9)
    };
    // A pool is named by its two tokens and its fee: `USDC/WETH 0.3`.
    let pair = run.pool.split_whitespace().next().unwrap_or_default();
    let other = pair
        .split('/')
        .find(|token| *token != run.value_token)
        .unwrap_or_default();
    let eth = if run.value_token == "WETH" {
        EthWorth::Value
    } else if other == "WETH" {
        EthWorth::Other
    } else {
        match basis.eth_price_usd.zip(basis.usd_per_value) {
            Some((eth_usd, usd)) if usd > 0.0 => EthWorth::Fixed(eth_usd / usd),
            _ => bail!(
                "run {} trades {}, which holds no WETH, and its stored config has no \
                 costs.eth_price_usd: lending's gas cannot be priced in {}",
                run.run_id,
                run.pool,
                run.value_token
            ),
        }
    };
    Ok(RunGas { paid, eth })
}

/// The change of each of `lines` over each period the `cuts` make, averaged
/// over the lines that cover the period.
fn periods_of(lines: impl Iterator<Item = Vec<(u64, f64)>>, cuts: &[u64]) -> Vec<Option<f64>> {
    let changes: Vec<Vec<Option<f64>>> = lines.map(|line| period_changes(&line, cuts)).collect();
    (0..=cuts.len())
        .map(|period| mean(changes.iter().filter_map(|change| change[period])))
        .collect()
}

/// `runs` with their capital lent on the market `args` names while no
/// campaign is open: one line for each capital and gas, as the scorecard
/// groups them, and what the market paid alone on each value token.
pub fn lend_card(
    args: &LendArgs,
    runs: &[ScoreRun],
    twins: &[ScoreRun],
    splits: &[Day],
) -> Result<LendCard> {
    let market: Venue = venue(args.chain, args.venue)?;
    let store = LendingStore::new(args.data_dir);
    let cuts: Vec<u64> = splits.iter().map(|day| day.start()).collect();
    let mut indexes: BTreeMap<&str, LendingIndex> = BTreeMap::new();
    for run in runs {
        if indexes.contains_key(run.value_token.as_str()) {
            continue;
        }
        let index = store
            .read(args.chain, market.name, &run.value_token)?
            .ok_or_else(|| {
                anyhow!(
                    "no index of {} on {} is stored under {}: run `lpbot lending-history --venue \
                     {} --from {}` where the node can be reached, or point --data-dir at the \
                     store that has it",
                    run.value_token,
                    market.name,
                    args.data_dir.display(),
                    market.name,
                    run.window_from
                )
            })?;
        indexes.insert(run.value_token.as_str(), index);
    }
    let mixed = gas_unit_kinds(runs, twins).len() > 1;
    let stored = Rc::new(StoredGas::new(args.data_dir, args.chain));
    let mut groups: BTreeMap<(i64, String), Vec<(&ScoreRun, Lent)>> = BTreeMap::new();
    for run in runs {
        if run.spans.len() != run.campaigns.len() {
            bail!(
                "run {} has {} campaign(s) and the times and blocks of {}: its campaigns table \
                 was written without them, so what was idle cannot be told; run the experiment \
                 again",
                run.run_id,
                run.campaigns.len(),
                run.spans.len()
            );
        }
        let index = &indexes[run.value_token.as_str()];
        let gas = run_gas(run, &stored)?;
        let line: Vec<(u64, u64, f64)> = run
            .line
            .iter()
            .zip(&run.blocks)
            .map(|(point, block)| (point.0, *block, point.2))
            .collect();
        let lent = lend_idle(
            run.start_capital,
            &line,
            &run.spans,
            index,
            &args.rules,
            &gas,
        )
        .map_err(|error| match error {
            LendError::NoLine => anyhow!(
                "run {} has no series, so there are no days to lend over",
                run.run_id
            ),
            LendError::NotCovered { from, to } => {
                let stored = index
                    .first()
                    .zip(index.last())
                    .map_or("nothing".to_string(), |(first, last)| {
                        format!("{} to {}", day_of(first.time), day_of(last.time))
                    });
                anyhow!(
                    "the index of {} on {} is stored for {stored}, and run {} runs from {} to \
                     {}: bring it up to date with `lpbot lending-history --venue {}`, or name the \
                     market that was there in those days (--lend {})",
                    run.value_token,
                    market.name,
                    run.run_id,
                    day_of(from),
                    day_of(to),
                    market.name,
                    lpbot_data::lending::venues(args.chain)
                        .iter()
                        .map(|venue| venue.name)
                        .collect::<Vec<_>>()
                        .join(" or ")
                )
            }
            LendError::NoGas { block } => anyhow!(
                "run {} was charged each block's gas, and the gas price of block {block} is not \
                 stored under {}{}: point --data-dir at the store the run was made on, or run \
                 `lpbot gas-history --from {}`",
                run.run_id,
                args.data_dir.display(),
                stored
                    .problem()
                    .map_or(String::new(), |problem| format!(" ({problem})")),
                run.window_from
            ),
            LendError::NoPrice { block } => anyhow!(
                "lending's gas in block {block} of run {} cannot be priced in {}: the run's \
                 series has no price of the pool then",
                run.run_id,
                run.value_token
            ),
        })?;
        groups
            .entry(group_of(run, mixed))
            .or_default()
            .push((run, lent));
    }

    let of_capital = |run: &ScoreRun, amount: f64| 100.0 * amount / run.start_capital;
    let lines = groups
        .iter()
        .map(|(group, members)| {
            let count = members.len().max(1) as f64;
            let average = |of: &dyn Fn(&ScoreRun, &Lent) -> f64| {
                members.iter().map(|(run, lent)| of(run, lent)).sum::<f64>() / count
            };
            let with_lending = |run: &ScoreRun, lent: &Lent| {
                run.result_pct + of_capital(run, lent.interest - lent.gas)
            };
            let alone = |run: &ScoreRun, lent: &Lent| {
                of_capital(run, lent.alone.last().copied().unwrap_or(run.start_capital)) - 100.0
            };
            LendLine {
                capital_usd: members[0].0.capital_usd,
                gas: group.1.clone(),
                runs: members.len(),
                result: average(&|run, _| run.result_pct),
                lent: average(&|_, lent| {
                    100.0 * lent.lent_seconds as f64 / lent.window_seconds.max(1) as f64
                }),
                interest: average(&|run, lent| of_capital(run, lent.interest)),
                gas_cost: average(&|run, lent| of_capital(run, lent.gas)),
                with_lending: average(&with_lending),
                alone: average(&alone),
                ahead: members
                    .iter()
                    .filter(|(run, lent)| with_lending(run, lent) > alone(run, lent) + AHEAD_BY)
                    .count(),
                periods: periods_of(
                    members.iter().map(|(run, lent)| {
                        run.line
                            .iter()
                            .zip(&lent.added)
                            .map(|(point, added)| (point.0, point.1 + added))
                            .collect()
                    }),
                    &cuts,
                ),
                alone_periods: periods_of(
                    members.iter().map(|(run, lent)| {
                        run.line
                            .iter()
                            .zip(&lent.alone)
                            .map(|(point, alone)| (point.0, *alone))
                            .collect()
                    }),
                    &cuts,
                ),
            }
        })
        .collect();

    let benchmarks = indexes
        .iter()
        .map(|(token, index)| {
            let paid: Vec<Vec<(u64, f64)>> = runs
                .iter()
                .filter(|run| run.value_token == *token)
                .map(|run| {
                    run.line
                        .iter()
                        .filter_map(|point| Some((point.0, index.at(point.0)?)))
                        .collect()
                })
                .collect();
            let whole = mean(paid.iter().filter_map(|line| period_changes(line, &[])[0]));
            let periods = if cuts.is_empty() {
                Vec::new()
            } else {
                periods_of(paid.iter().cloned(), &cuts)
            };
            Benchmark {
                name: format!("Lending {token} on {}", market.title),
                whole,
                periods,
            }
        })
        .collect();
    Ok(LendCard {
        venue: market.title.to_string(),
        rules: args.rules,
        lines,
        benchmarks,
    })
}

/// Seconds as the shortest of `2d`, `1h`, `30m` or `45s` that says them.
fn duration_text(seconds: u64) -> String {
    match seconds {
        s if s > 0 && s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s > 0 && s % 3_600 == 0 => format!("{}h", s / 3_600),
        s if s > 0 && s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// The scorecard's section on lending: what it says, a line for each
/// capital and gas, and with `by_period` the same by the periods `names`.
pub fn lend_text(card: &LendCard, names: &[String], by_period: bool) -> String {
    let mut text = String::new();
    let wait = if card.rules.after == 0 {
        "as soon as a campaign closes".to_string()
    } else {
        format!(
            "once it has been idle for {}",
            duration_text(card.rules.after)
        )
    };
    let _ = writeln!(
        text,
        "\nWith the capital lent on {} while no campaign is open: supplied {wait} and withdrawn \
         for the next entry, charged {} gas to supply and {} to withdraw at the gas price the run \
         pays in that block. The runs are as they were: this is counted from their campaigns and \
         the market's stored index. Lent is the share of the days the capital was lent. Interest, \
         lending's gas and the result with lending are in percent of the starting capital, \
         averaged over the runs of a line. Lending alone is the starting capital lent all the \
         days, less one supply, and ahead is the runs that made more with lending than that.\n",
        card.venue,
        grouped(card.rules.supply_units),
        grouped(card.rules.withdraw_units)
    );
    let header: Vec<String> = [
        "Capital",
        "Gas",
        "Runs",
        "Result",
        "Lent",
        "Interest",
        "Lending's gas",
        "With lending",
        "Lending alone",
        "Ahead",
    ]
    .iter()
    .map(|name| name.to_string())
    .collect();
    let rows: Vec<Vec<String>> = card
        .lines
        .iter()
        .map(|line| {
            vec![
                dollars(line.capital_usd),
                line.gas.clone(),
                line.runs.to_string(),
                signed(line.result),
                share(line.lent),
                share(line.interest),
                share(line.gas_cost),
                signed(line.with_lending),
                signed(line.alone),
                format!("{} of {}", line.ahead, line.runs),
            ]
        })
        .collect();
    text.push_str(&markdown(&header, &rows, 2));
    if by_period {
        let _ = writeln!(text, "\nBy period, with lending and lending alone:\n");
        let mut header = vec!["Capital".to_string(), "Gas".to_string(), "".to_string()];
        header.extend(names.iter().cloned());
        let mut rows: Vec<Vec<String>> = Vec::new();
        for line in &card.lines {
            for (what, periods) in [
                ("With lending", &line.periods),
                ("Lending alone", &line.alone_periods),
            ] {
                let mut row = vec![
                    dollars(line.capital_usd),
                    line.gas.clone(),
                    what.to_string(),
                ];
                let mut periods = periods.clone();
                periods.resize(names.len(), None);
                row.extend(periods.iter().map(|change| signed_or_empty(*change)));
                rows.push(row);
            }
        }
        text.push_str(&markdown(&header, &rows, 3));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use lpbot_data::lending::{Sample, RAY};

    const DAY: u64 = 86_400;

    /// An index that pays 1% of one every ten days, on a straight line,
    /// from day 0 to day 100.
    fn index() -> LendingIndex {
        LendingIndex::new(
            (0..=10)
                .map(|n| Sample {
                    block: 7_200 * (n + 1),
                    time: n * 10 * DAY,
                    index: RAY + u128::from(n) * (RAY / 100),
                })
                .collect(),
        )
        .unwrap()
    }

    /// A line with a point a day from day 0 to day `days`, the block a
    /// hundred a day, the value token worth 0.0005 of the other.
    fn line(days: u64) -> Vec<(u64, u64, f64)> {
        (0..=days).map(|d| (d * DAY, 100 * d, 0.0005)).collect()
    }

    fn free() -> RunGas {
        RunGas {
            paid: GasPaid::Fixed(0.0),
            eth: EthWorth::Other,
        }
    }

    fn rules(after: u64) -> LendRules {
        LendRules {
            supply_units: 200_000,
            withdraw_units: 300_000,
            after,
        }
    }

    fn span(opened_day: u64, closed_day: u64, result: f64) -> Span {
        Span {
            opened: opened_day * DAY,
            closed: closed_day * DAY,
            opened_block: 100 * opened_day,
            closed_block: 100 * closed_day,
            result,
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_run_without_campaigns_is_lending_alone() {
        let lent = lend_idle(1_000.0, &line(100), &[], &index(), &rules(0), &free()).unwrap();
        assert!(near(lent.interest, 100.0), "{}", lent.interest);
        assert_eq!(lent.gas, 0.0);
        assert_eq!(lent.lent_seconds, 100 * DAY);
        assert_eq!(lent.window_seconds, 100 * DAY);
        assert_eq!(lent.supplies, 1);
        assert!(near(lent.added[50], 50.0));
        assert!(near(lent.added[100], 100.0));
        assert!(near(lent.alone[100], 1_100.0));
        assert!(near(lent.alone[0], 1_000.0));
    }

    #[test]
    fn the_capital_is_lent_only_while_no_campaign_is_open() {
        // In a pool from day 20 to day 60, where it made 50.
        let spans = [span(20, 60, 50.0)];
        let lent = lend_idle(1_000.0, &line(100), &spans, &index(), &rules(0), &free()).unwrap();
        // Days 0 to 20: 1,000 grows by 1.02.
        let before = 1_000.0 * 0.02;
        // Days 60 to 100: the capital, what the campaign made and what
        // lending made before, by 1.10 / 1.06.
        let after = (1_050.0 + before) * (1.10 / 1.06 - 1.0);
        assert!(near(lent.interest, before + after), "{}", lent.interest);
        assert_eq!(lent.lent_seconds, 60 * DAY);
        assert_eq!(lent.supplies, 2);
        assert!(near(lent.added[20], before));
        assert!(
            near(lent.added[40], before),
            "nothing accrues in a campaign"
        );
        assert!(near(lent.added[60], before));
        assert!(near(lent.added[100], before + after));
    }

    #[test]
    fn lending_pays_its_own_gas_at_the_price_the_run_pays() {
        // 10 gwei, the other token is ETH and one value token is 0.0005
        // of it: 200,000 gas is 0.002 ETH, 4 value tokens; 300,000 is 6.
        let gas = RunGas {
            paid: GasPaid::Fixed(10e9),
            eth: EthWorth::Other,
        };
        assert!(near(gas.cost(200_000, 0, Some(0.0005)).unwrap(), 4.0));
        let spans = [span(20, 60, 0.0)];
        let lent = lend_idle(1_000.0, &line(100), &spans, &index(), &rules(0), &gas).unwrap();
        // Supplied at the start and after the campaign, withdrawn for it.
        assert!(near(lent.gas, 4.0 + 6.0 + 4.0), "{}", lent.gas);
        let before = (1_000.0 - 4.0) * 0.02;
        assert!(
            near(lent.added[20], before - 4.0 - 6.0),
            "{}",
            lent.added[20]
        );
        let supplied = 1_000.0 + before - 4.0 - 6.0 - 4.0;
        let after = supplied * (1.10 / 1.06 - 1.0);
        assert!(near(lent.interest, before + after));
        assert!(near(lent.added[100], lent.interest - lent.gas));
        // Lending alone pays one supply.
        assert!(near(lent.alone[100], 996.0 * 1.10));
    }

    #[test]
    fn capital_idle_for_less_than_the_wait_is_not_lent() {
        // Out on day 30, in again on day 31, and a wait of two days.
        let spans = [span(10, 30, 0.0), span(31, 50, 0.0)];
        let gas = RunGas {
            paid: GasPaid::Fixed(10e9),
            eth: EthWorth::Other,
        };
        let lent = lend_idle(1_000.0, &line(100), &spans, &index(), &rules(2 * DAY), &gas).unwrap();
        // Supplied on day 2 and on day 52; withdrawn on day 10 only.
        assert_eq!(lent.supplies, 2);
        assert!(near(lent.gas, 4.0 + 6.0 + 4.0), "{}", lent.gas);
        assert_eq!(lent.lent_seconds, (8 + 48) * DAY);
        // With no wait it is lent for the day between, and pays for it.
        let eager = lend_idle(1_000.0, &line(100), &spans, &index(), &rules(0), &gas).unwrap();
        assert_eq!(eager.supplies, 3);
        assert!(near(eager.gas, 3.0 * 4.0 + 2.0 * 6.0));
    }

    #[test]
    fn a_campaign_that_opens_as_another_closes_leaves_nothing_to_lend() {
        let spans = [span(10, 30, 0.0), span(30, 50, 0.0)];
        let lent = lend_idle(1_000.0, &line(100), &spans, &index(), &rules(0), &free()).unwrap();
        assert_eq!(lent.supplies, 2, "at the start and after day 50");
        assert_eq!(lent.lent_seconds, (10 + 50) * DAY);
    }

    #[test]
    fn a_campaign_still_open_at_the_end_is_not_followed_by_a_supply() {
        let spans = [span(90, 100, -20.0)];
        let lent = lend_idle(1_000.0, &line(100), &spans, &index(), &rules(0), &free()).unwrap();
        assert_eq!(lent.supplies, 1);
        assert!(near(lent.interest, 1_000.0 * 0.09));
        assert_eq!(lent.lent_seconds, 90 * DAY);
    }

    #[test]
    fn gas_at_each_blocks_price_reads_the_block_it_is_paid_in() {
        // Blocks 0 to 9,999: the base fee is the block number in gwei
        // and the stored tip 1 gwei.
        let fees = BlockFees::new(
            0,
            (0..10_000u64).map(|b| b * 1_000_000_000).collect(),
            vec![1_000_000_000; 10_000],
        )
        .unwrap();
        let gas = RunGas {
            paid: GasPaid::Blocks {
                fees: Rc::new(fees),
                tip: None,
            },
            eth: EthWorth::Value,
        };
        // 100,000 gas at 2,001 gwei is 0.2001 ETH, the value token.
        assert!(near(gas.cost(100_000, 2_000, None).unwrap(), 0.2001));
        assert_eq!(
            gas.cost(100_000, 10_000, None),
            Err(LendError::NoGas { block: 10_000 }),
            "not stored"
        );
        let fixed_tip = RunGas {
            paid: match gas.paid.clone() {
                GasPaid::Blocks { fees, .. } => GasPaid::Blocks {
                    fees,
                    tip: Some(0.0),
                },
                other => other,
            },
            eth: EthWorth::Fixed(2_000.0),
        };
        assert!(near(fixed_tip.cost(100_000, 2_000, None).unwrap(), 400.0));
        // A campaign opened in block 2,000 pays that block's price to
        // withdraw; the supply at the start pays block 0's.
        let spans = [span(20, 100, 0.0)];
        let lent = lend_idle(1_000.0, &line(100), &spans, &index(), &rules(0), &gas).unwrap();
        let supply = 200_000.0 * 1e9 / 1e18;
        let withdraw = 300_000.0 * 2_001e9 / 1e18;
        assert!(near(lent.gas, supply + withdraw), "{}", lent.gas);
    }

    #[test]
    fn what_cannot_be_counted_says_why() {
        assert_eq!(
            lend_idle(1_000.0, &[], &[], &index(), &rules(0), &free()),
            Err(LendError::NoLine)
        );
        // The index ends on day 100, and is carried on three days.
        assert_eq!(
            lend_idle(1_000.0, &line(104), &[], &index(), &rules(0), &free()),
            Err(LendError::NotCovered {
                from: 0,
                to: 104 * DAY
            })
        );
        assert!(lend_idle(1_000.0, &line(103), &[], &index(), &rules(0), &free()).is_ok());
        // The pool's price is needed to turn ETH into the value token.
        let no_price: Vec<(u64, u64, f64)> = (0..=10).map(|d| (d * DAY, 100 * d, 0.0)).collect();
        let gas = RunGas {
            paid: GasPaid::Fixed(10e9),
            eth: EthWorth::Other,
        };
        assert_eq!(
            lend_idle(1_000.0, &no_price, &[], &index(), &rules(0), &gas),
            Err(LendError::NoPrice { block: 0 })
        );
    }

    #[test]
    fn capital_that_does_not_cover_a_supply_is_not_supplied() {
        let gas = RunGas {
            paid: GasPaid::Fixed(10e9),
            eth: EthWorth::Other,
        };
        let lent = lend_idle(3.0, &line(100), &[], &index(), &rules(0), &gas).unwrap();
        assert_eq!(lent.supplies, 0);
        assert_eq!(lent.interest, 0.0);
        assert_eq!(lent.gas, 0.0);
        assert_eq!(lent.alone[100], 0.0);
        assert_eq!(lent.alone[0], 3.0);
    }

    #[test]
    fn the_first_point_of_each_line_is_the_capital_before_any_supply() {
        let gas = RunGas {
            paid: GasPaid::Fixed(10e9),
            eth: EthWorth::Other,
        };
        let lent = lend_idle(1_000.0, &line(100), &[], &index(), &rules(0), &gas).unwrap();
        assert_eq!(lent.added[0], 0.0);
        assert_eq!(lent.alone[0], 1_000.0);
        // From the second point on both have paid the supply.
        assert!(
            near(lent.added[10], -4.0 + 996.0 * 0.01),
            "{}",
            lent.added[10]
        );
        assert!(near(lent.alone[10], 996.0 * 1.01));
        // With its capital lent all the days a run is lending alone.
        assert!(near(1_000.0 + lent.added[100], lent.alone[100]));
    }
}
