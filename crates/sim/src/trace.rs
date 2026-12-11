//! What a run looked at and did, kept only when asked for (`lpbot explain`).
//!
//! The engine fills a [`Trace`] beside its output when one is switched on
//! ([`crate::engine::run_traced`], [`crate::engine::Stream::traced`]): why a
//! flat run made no entry at each look, the first condition that stopped it
//! in the order the engine checks them, merged into spans; the blocks at
//! which a campaign's exit was held for its gas (`exit.max_gas_pct`), merged
//! the same way; and every action, with what was measured when it was
//! decided and what it got when it was carried out. Nothing in the engine reads a trace, so a run's output is
//! the same with one and without.
//!
//! Everything here is for reading: percentages and prices are floating
//! point, worked out from the engine's ticks and exact amounts.

use lpbot_core::Tick;

/// A moment of the run: the end of a block, or the block an action landed
/// in, and the pool then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct At {
    pub time: u64,
    pub block: u64,
    pub tick: Tick,
    /// The volatile token's price: the other token's in the value token,
    /// or, when the value token is the volatile one of a pool with a dollar
    /// stable (ETH against USDC), the value token's in dollars. It is the
    /// price the move signals and the regime gates read.
    pub price: f64,
}

/// What a measurement is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// The volatile token's price change over `entry.move_window`, in
    /// percent, a rise positive (`entry.after_move_pct`). A fall of at least
    /// `-max` is asked, a rise of at least `min`, or either.
    Move,
    /// The day's realized volatility, in percent of the price
    /// (`entry.max_vol_to_width`, `entry.max_daily_vol_pct`,
    /// `exit.max_vol_to_width`).
    Volatility,
    /// The volatile token's price change over `regime.trend_window`, in
    /// percent (`regime.trend_*_pct`, `exit.trend_*_pct`).
    Trend,
    /// How straight price went over `regime.chop_window`, 0 to 1
    /// (`regime.*_efficiency`).
    Straightness,
    /// Where price sits between its low (0) and its high (1) over
    /// `regime.band_window` (`regime.band_*`).
    Band,
    /// The most passes a day, on the longest lookback, of the ranges a look
    /// could enter (`entry.min_passes_per_day`); for an entry, its range's.
    Passes,
    /// The chance a look lets a campaign start (`entry.random.rate`).
    Chance,
    /// The gas price of the block, in gwei (`entry.max_gas_gwei`).
    Gas,
    /// What an entry would put in, in whole value tokens, against the least
    /// its gas asks for (`entry.min_gas_multiple`).
    PutIn,
    /// Seconds since the last campaign ended (`entry.cooldown`).
    SinceClose,
    /// The campaign's loss, in percent of what went in
    /// (`exit.max_loss_pct`).
    Loss,
    /// The campaign's fall from its best, in percent of what went in
    /// (`exit.max_drawdown_pct`).
    Drawdown,
    /// The run's loss, in percent of its capital (`run.loss_limit_pct`).
    RunLoss,
    /// Seconds the campaign has been open (`exit.max_hold`).
    Held,
    /// Round trips the campaign has made (`exit.after_round_trips`).
    RoundTrips,
    /// How far past its range price had run before it came back, in
    /// percent, at least (`exit.exit_on_return_pct`).
    Past,
    /// Seconds the position has been wholly in the other token
    /// (`patience.max_wait`, and at a patience decision).
    Stranded,
    /// Seconds the position has been wholly in one token
    /// (`exit.recenter_after`).
    OutOfRange,
    /// How far price is from a resting range, in percent
    /// (`entry.max_gap_ticks`).
    Gap,
    /// Passes a day of a resting range on the longest lookback, against
    /// those of the range the zone choice now prefers (`entry.move_margin`).
    OwnPasses,
    /// What ending the campaign would be charged in gas at the block's
    /// price, in percent of what went in (`exit.max_gas_pct`).
    ExitGas,
    /// How long an exit had waited for gas when it went because that is
    /// the longest it waits, in seconds (`exit.max_gas_wait`).
    ExitWait,
}

impl What {
    /// The name used in the JSON output.
    pub fn name(self) -> &'static str {
        match self {
            What::Move => "move_pct",
            What::Volatility => "daily_vol_pct",
            What::Trend => "trend_pct",
            What::Straightness => "straightness",
            What::Band => "band_position",
            What::Passes => "passes_per_day",
            What::Chance => "chance",
            What::Gas => "gas_gwei",
            What::PutIn => "put_in",
            What::SinceClose => "seconds_since_close",
            What::Loss => "loss_pct",
            What::Drawdown => "drawdown_pct",
            What::RunLoss => "run_loss_pct",
            What::Held => "seconds_held",
            What::RoundTrips => "round_trips",
            What::Past => "past_range_pct",
            What::Stranded => "seconds_stranded",
            What::OutOfRange => "seconds_out_of_range",
            What::Gap => "gap_pct",
            What::OwnPasses => "own_passes_per_day",
            What::ExitGas => "exit_gas_pct",
            What::ExitWait => "seconds_exit_waited",
        }
    }
}

/// One thing the engine measured against what a setting allows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measure {
    pub what: What,
    /// What it measured; `None` without the history to measure it.
    pub value: Option<f64>,
    /// The least and the most the setting allows, where it sets one.
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// The window it was measured over, in seconds, where it has one.
    pub window: Option<u64>,
}

impl Measure {
    pub fn new(what: What, value: Option<f64>) -> Self {
        Self {
            what,
            value,
            min: None,
            max: None,
            window: None,
        }
    }

    pub fn at_least(mut self, min: f64) -> Self {
        self.min = Some(min);
        self
    }

    pub fn at_most(mut self, max: f64) -> Self {
        self.max = Some(max);
        self
    }

    pub fn between(mut self, min: Option<f64>, max: Option<f64>) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    pub fn over(mut self, window: u64) -> Self {
        self.window = Some(window);
        self
    }
}

/// The condition that stopped an entry at a look. The first eight are
/// checked at the look, in this order; the next six when the entry it
/// scheduled came to be filled. The last is not about an entry: it held a
/// campaign's exit at the end of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockerKind {
    /// `entry.cooldown`: a campaign ended too recently.
    Cooldown,
    /// The volatility gates: the day too volatile for the range.
    Volatility,
    /// The move signal: price has not moved enough over the window.
    Move,
    /// The regime's trend gate.
    Trend,
    /// The regime's chop gate.
    Chop,
    /// The regime's band gate.
    Band,
    /// No range to enter: none of the candidates qualifies.
    NoRange,
    /// The random-entry twin's draw.
    Random,
    /// The gas cap on entries.
    GasCap,
    /// Too small for its gas (`entry.min_gas_multiple`), whether or not
    /// the share cap made it so.
    GasMultiple,
    /// The gas of the entry is more than the free capital.
    GasOverCapital,
    /// Price had moved onto or past the range (around the price: out of
    /// it) by the time the entry landed.
    PriceMoved,
    /// The pool has no liquidity in part of the range to take a share of.
    NoLiquidity,
    /// The capital buys no liquidity in the range.
    BuysNothing,
    /// The run had stopped trading, or held a position already.
    NotFlat,
    /// An exit rule asked for the open campaign to end, and the gas of
    /// ending it was over the bound (`exit.max_gas_pct`): it stays open, and
    /// the next block asks again.
    ExitGas,
    /// An exit was decided and due, and the gas price of the block was
    /// over the cap on what an exit's transaction pays
    /// (`exit.max_gas_gwei`): it stays decided, the position stays open,
    /// and the next block tries again.
    ExitGasCap,
}

impl BlockerKind {
    /// The name used in the JSON output.
    pub fn name(self) -> &'static str {
        match self {
            BlockerKind::Cooldown => "cooldown",
            BlockerKind::Volatility => "volatility",
            BlockerKind::Move => "move",
            BlockerKind::Trend => "trend",
            BlockerKind::Chop => "chop",
            BlockerKind::Band => "band",
            BlockerKind::NoRange => "no_range",
            BlockerKind::Random => "random",
            BlockerKind::GasCap => "gas_cap",
            BlockerKind::GasMultiple => "gas_multiple",
            BlockerKind::GasOverCapital => "gas_over_capital",
            BlockerKind::PriceMoved => "price_moved",
            BlockerKind::NoLiquidity => "no_liquidity",
            BlockerKind::BuysNothing => "buys_nothing",
            BlockerKind::NotFlat => "not_flat",
            BlockerKind::ExitGas => "exit_gas",
            BlockerKind::ExitGasCap => "exit_gas_cap",
        }
    }
}

/// A range a look could have entered, and what the zone map said of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub range: Range,
    /// Whether price crossed it within the shortest lookback.
    pub crossed_lately: bool,
    /// Full passes a day on the shortest and on the longest lookback.
    pub passes_per_day_short: f64,
    pub passes_per_day_long: f64,
    /// Whether there is history enough to rank on.
    pub enough_history: bool,
}

/// A range, as ticks and as the volatile token's prices, low then high.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub lower: Tick,
    pub upper: Tick,
    pub price_low: f64,
    pub price_high: f64,
}

/// Why a look made no entry, or why a block's end left a campaign open that
/// an exit rule had asked to end.
#[derive(Debug, Clone, PartialEq)]
pub struct Blocker {
    pub kind: BlockerKind,
    /// What the condition measured, when it measures anything.
    pub measure: Option<Measure>,
    /// For `NoRange`: every range the look could have entered. The range
    /// around the price has one.
    pub candidates: Vec<Candidate>,
    /// For a condition met when the entry landed: the block it landed in.
    pub landed: Option<At>,
    /// For `GasMultiple`: the cap on the entry's share of the liquidity in
    /// its range had shrunk it first.
    pub capped: bool,
    /// For `ExitGas`: the exit rule that asked for the campaign to end, as
    /// a campaign's `exit_reason` names it. For `ExitGasCap`: the reason of
    /// the exit that was put off, in the same terms.
    pub rule: Option<&'static str>,
}

impl Blocker {
    pub fn new(kind: BlockerKind, measure: Option<Measure>) -> Self {
        Self {
            kind,
            measure,
            candidates: Vec::new(),
            landed: None,
            capped: false,
            rule: None,
        }
    }
}

/// Consecutive looks that made no entry for the same reason, or consecutive
/// block ends at which a campaign's exit was held for its gas.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub first: At,
    pub last: At,
    /// How many looks; for an exit held, how many block ends.
    pub looks: u32,
    /// The condition, as the last look of the span measured it.
    pub blocker: Blocker,
    /// The lowest and the highest its measurement was over the span's
    /// looks, each with the time of the look: the largest fall and the
    /// largest rise while the move signal kept the run out. `None` when it
    /// measures nothing, or never could.
    pub low: Option<(f64, u64)>,
    pub high: Option<(f64, u64)>,
}

impl Span {
    fn new(at: At, blocker: Blocker) -> Self {
        let mut span = Self {
            first: at,
            last: at,
            looks: 0,
            blocker,
            low: None,
            high: None,
        };
        span.count(at);
        span
    }

    /// Counts a look at `at`, with the span's blocker as that look had it.
    fn count(&mut self, at: At) {
        self.last = at;
        self.looks += 1;
        let Some(value) = self.blocker.measure.and_then(|m| m.value) else {
            return;
        };
        if self.low.is_none_or(|(low, _)| value < low) {
            self.low = Some((value, at.time));
        }
        if self.high.is_none_or(|(high, _)| value > high) {
            self.high = Some((value, at.time));
        }
    }
}

/// How a campaign ended, when an action ended it. Amounts in whole value
/// tokens.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    pub exit_reason: String,
    pub opened_time: u64,
    pub amount_in: f64,
    pub result: f64,
    pub fees: f64,
    pub gas: f64,
    pub passes: u32,
}

/// An action the run decided, and what came of it.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionTrace {
    /// `open`, `close`, `withdraw`, `flip` or `recenter`, as the steps name
    /// it.
    pub action: &'static str,
    /// The campaign it belongs to, counted from 1.
    pub campaign: u32,
    /// For a close or a withdrawal: the exit rule that asked for it.
    pub reason: Option<&'static str>,
    /// What was measured when it was decided: for an entry what its gates
    /// read, for an exit the values behind its reason.
    pub why: Vec<Measure>,
    /// The end of the block it was decided at, and the pool price then.
    pub decided: At,
    /// The block it landed in, and the pool price it was filled on. `None`
    /// when the history ended before that block.
    pub filled: Option<At>,
    /// The gas price of the block it landed in, in gwei.
    pub gas_gwei: Option<f64>,
    /// When it landed and nothing was done: why.
    pub not_made: Option<&'static str>,
    /// The range it opened: an entry's, a flip's, a move's.
    pub range: Option<Range>,
    /// What an entry put in, and what the run had free, in whole value
    /// tokens.
    pub put_in: Option<f64>,
    pub free: Option<f64>,
    /// The cap on the share of the liquidity in the range shrank the entry.
    pub capped: bool,
    /// The price its swap got, as the volatile token's price, when it
    /// swapped: what a close sold the other token at.
    pub swap_price: Option<f64>,
    /// The campaign it ended, if it ended one.
    pub ended: Option<Ended>,
}

/// One line of the trace.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Blocked(Span),
    Action(ActionTrace),
}

impl Item {
    /// When the item starts, and when it ends.
    pub fn times(&self) -> (u64, u64) {
        match self {
            Item::Blocked(span) => (span.first.time, span.last.time),
            Item::Action(action) => (
                action.decided.time,
                action.filled.map_or(action.decided.time, |at| at.time),
            ),
        }
    }
}

/// What a run looked at and did, in the order it happened.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Trace {
    pub items: Vec<Item>,
}

impl Trace {
    /// A look at `at` that made no entry, or a block end at `at` that held
    /// an exit. It joins the span before it when that one is the last item
    /// and has the same kind of blocker and, for an exit held, the same
    /// rule asking: a stop held, then a round trip held, are two spans.
    pub fn blocked(&mut self, at: At, blocker: Blocker) {
        if let Some(Item::Blocked(span)) = self.items.last_mut() {
            if span.blocker.kind == blocker.kind && span.blocker.rule == blocker.rule {
                span.blocker = blocker;
                span.count(at);
                return;
            }
        }
        self.items.push(Item::Blocked(Span::new(at, blocker)));
    }

    /// An action, decided and carried out or not.
    pub fn action(&mut self, action: ActionTrace) {
        self.items.push(Item::Action(action));
    }

    /// The spans, in order.
    pub fn spans(&self) -> impl Iterator<Item = &Span> {
        self.items.iter().filter_map(|item| match item {
            Item::Blocked(span) => Some(span),
            Item::Action(_) => None,
        })
    }

    /// The actions, in order.
    pub fn actions(&self) -> impl Iterator<Item = &ActionTrace> {
        self.items.iter().filter_map(|item| match item {
            Item::Action(action) => Some(action),
            Item::Blocked(_) => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: u64) -> At {
        At {
            time,
            block: time / 12,
            tick: 0,
            price: 1.0,
        }
    }

    fn moved(pct: Option<f64>) -> Blocker {
        Blocker::new(
            BlockerKind::Move,
            Some(Measure::new(What::Move, pct).at_most(-4.0).over(14_400)),
        )
    }

    fn open(time: u64) -> ActionTrace {
        ActionTrace {
            action: "open",
            campaign: 1,
            reason: None,
            why: Vec::new(),
            decided: at(time),
            filled: Some(at(time + 12)),
            gas_gwei: None,
            not_made: None,
            range: None,
            put_in: None,
            free: None,
            capped: false,
            swap_price: None,
            ended: None,
        }
    }

    #[test]
    fn looks_stopped_by_the_same_condition_merge_into_one_span() {
        let mut trace = Trace::default();
        trace.blocked(at(100), moved(Some(-1.0)));
        trace.blocked(at(200), moved(Some(-2.1)));
        trace.blocked(at(300), moved(None));
        trace.blocked(at(400), moved(Some(0.5)));
        assert_eq!(trace.items.len(), 1);
        let span = trace.spans().next().unwrap();
        assert_eq!((span.first.time, span.last.time, span.looks), (100, 400, 4));
        // The largest fall and the largest rise, with when; a look that
        // could not measure counts as a look and nothing else.
        assert_eq!(span.low, Some((-2.1, 200)));
        assert_eq!(span.high, Some((0.5, 400)));
        // The blocker is the last look's.
        assert_eq!(span.blocker.measure.unwrap().value, Some(0.5));
        assert_eq!(Item::Blocked(span.clone()).times(), (100, 400));
    }

    #[test]
    fn another_condition_or_an_action_starts_a_new_span() {
        let mut trace = Trace::default();
        trace.blocked(at(100), moved(Some(-1.0)));
        trace.blocked(at(200), Blocker::new(BlockerKind::NoRange, None));
        trace.blocked(at(300), Blocker::new(BlockerKind::NoRange, None));
        trace.action(open(400));
        // The same condition as before the campaign, a span of its own.
        trace.blocked(at(900), Blocker::new(BlockerKind::NoRange, None));
        trace.blocked(at(1_000), moved(Some(-3.0)));
        let kinds: Vec<(BlockerKind, u32)> = trace
            .spans()
            .map(|span| (span.blocker.kind, span.looks))
            .collect();
        assert_eq!(
            kinds,
            [
                (BlockerKind::Move, 1),
                (BlockerKind::NoRange, 2),
                (BlockerKind::NoRange, 1),
                (BlockerKind::Move, 1)
            ]
        );
        assert_eq!(trace.actions().count(), 1);
        assert_eq!(trace.items.len(), 5);
        assert_eq!(trace.items[2].times(), (400, 412));
        // A condition that measures nothing has no extremes.
        assert_eq!(trace.spans().nth(1).unwrap().low, None);
    }

    #[test]
    fn an_exit_held_is_one_span_for_each_rule_that_asked() {
        let held = |rule: &'static str, cost: f64| Blocker {
            rule: Some(rule),
            ..Blocker::new(
                BlockerKind::ExitGas,
                Some(Measure::new(What::ExitGas, Some(cost)).at_most(2.0)),
            )
        };
        let mut trace = Trace::default();
        trace.action(open(100));
        // The stop asks at two block ends, then, price back, the round trip.
        trace.blocked(at(200), held("stop_loss", 6.9));
        trace.blocked(at(212), held("stop_loss", 5.1));
        trace.blocked(at(224), held("round_trip_exit", 3.0));
        trace.blocked(at(236), held("round_trip_exit", 2.1));
        trace.blocked(at(248), held("round_trip_exit", 2.6));
        let spans: Vec<_> = trace
            .spans()
            .map(|span| {
                (
                    span.blocker.rule,
                    span.looks,
                    span.first.time,
                    span.last.time,
                )
            })
            .collect();
        assert_eq!(
            spans,
            [
                (Some("stop_loss"), 2, 200, 212),
                (Some("round_trip_exit"), 3, 224, 248)
            ]
        );
        // Each keeps the least and the most its exit would have cost.
        let later = trace.spans().nth(1).unwrap();
        assert_eq!(
            (later.low, later.high),
            (Some((2.1, 236)), Some((3.0, 224)))
        );
    }

    #[test]
    fn every_measurement_and_condition_has_a_name_of_its_own() {
        let whats = [
            What::Move,
            What::Volatility,
            What::Trend,
            What::Straightness,
            What::Band,
            What::Passes,
            What::Chance,
            What::Gas,
            What::PutIn,
            What::SinceClose,
            What::Loss,
            What::Drawdown,
            What::RunLoss,
            What::Held,
            What::RoundTrips,
            What::Past,
            What::Stranded,
            What::OutOfRange,
            What::Gap,
            What::OwnPasses,
            What::ExitGas,
            What::ExitWait,
        ];
        let names: std::collections::BTreeSet<_> = whats.iter().map(|w| w.name()).collect();
        assert_eq!(names.len(), whats.len());
        let kinds = [
            BlockerKind::Cooldown,
            BlockerKind::Volatility,
            BlockerKind::Move,
            BlockerKind::Trend,
            BlockerKind::Chop,
            BlockerKind::Band,
            BlockerKind::NoRange,
            BlockerKind::Random,
            BlockerKind::GasCap,
            BlockerKind::GasMultiple,
            BlockerKind::GasOverCapital,
            BlockerKind::PriceMoved,
            BlockerKind::NoLiquidity,
            BlockerKind::BuysNothing,
            BlockerKind::NotFlat,
            BlockerKind::ExitGas,
            BlockerKind::ExitGasCap,
        ];
        let names: std::collections::BTreeSet<_> = kinds.iter().map(|k| k.name()).collect();
        assert_eq!(names.len(), kinds.len());
        let m = Measure::new(What::Trend, Some(-3.0))
            .between(Some(-5.0), None)
            .over(86_400);
        assert_eq!((m.min, m.max, m.window), (Some(-5.0), None, Some(86_400)));
        assert_eq!(Measure::new(What::Gas, None).at_least(1.0).min, Some(1.0));
    }
}
