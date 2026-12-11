//! `lpbot explain`: why a run entered, did not enter and left.
//!
//! It replays one run of an experiment from the stored history with the
//! engine's trace switched on (`lpbot_sim::trace`) and prints, in the order
//! things happened: each stretch of looks that made no entry, with the first
//! condition that stopped it and how near it came; and each action, with
//! what was measured when it was decided, the block it was decided at, the
//! block it landed in, the pool price at each and the price its swap got.
//!
//! It reads the store as far as it is stored, a window open at the end
//! included, and writes nothing: no result tables, no journal, no decisions.
//! It does not bring the store up to the chain's head, and it holds the
//! store's lock only while it reads, not while it replays, so a paper run
//! or an agent's look waits for it no longer than for any reader.

use std::path::Path;

use anyhow::{anyhow, bail, Context as _, Result};
use lpbot_core::experiment::ResolvedRun;
use lpbot_data::day::Day;
use lpbot_sim::engine::{self, Dollar, Fill, Output};
use lpbot_sim::trace::{
    ActionTrace, At, BlockerKind, Candidate, Item, Measure, Range, Span, Trace, What,
};
use serde_json::{json, Value};

use crate::agent_lock;
use crate::run_cmd::{setup, Caches, RunSetup};

/// What `lpbot explain` is asked.
pub struct ExplainArgs<'a> {
    pub runs: &'a [ResolvedRun],
    pub root: &'a Path,
    pub chain: &'a str,
    /// The run's id, or its index in the experiment's runs.
    pub run: Option<&'a str>,
    /// Only what happened from this day on, and up to this one.
    pub from: Option<Day>,
    pub to: Option<Day>,
    pub json: bool,
}

/// What the lines need to know of the run they explain.
#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    pub run_id: String,
    pub pool: String,
    /// The value token's symbol.
    pub value: String,
    /// The volatile token's symbol, and the token its price is given in.
    pub volatile: String,
    pub counted_in: String,
    pub window_from: String,
    pub window_to: String,
    /// The shortest and the longest zone lookback, in seconds.
    pub lookbacks: (u64, u64),
    pub fill: Fill,
    pub latency_blocks: u64,
    /// Whether an agent or a followed provider decides the entries.
    pub decided_elsewhere: Option<&'static str>,
}

/// The run `--run` names: by its id, by its index in the experiment's runs
/// from 0, or the only one.
pub fn pick<'a>(runs: &'a [ResolvedRun], wanted: Option<&str>) -> Result<&'a ResolvedRun> {
    let list = || {
        runs.iter()
            .map(|run| format!("  {}  {}", run.index, run.run_id))
            .collect::<Vec<_>>()
            .join("\n")
    };
    match wanted {
        None => match runs {
            [only] => Ok(only),
            [] => bail!("the experiment has no runs"),
            _ => bail!(
                "the experiment has {} runs; say which with --run <run id or index>:\n{}",
                runs.len(),
                list()
            ),
        },
        Some(text) => {
            let found = match text.parse::<usize>() {
                Ok(index) => runs.get(index),
                Err(_) => runs.iter().find(|run| run.run_id == text),
            };
            found.ok_or_else(|| {
                anyhow!(
                    "--run {text}: the experiment has no such run; its runs, by index and id, \
                     are:\n{}",
                    list()
                )
            })
        }
    }
}

/// The context of a run that is set up.
fn context(ready: &RunSetup) -> Context {
    let value = ready.info.value_token.clone();
    // The pool's name is `<token0>/<token1> <fee>`.
    let pair = ready.pool_name.split(' ').next().unwrap_or_default();
    let (symbol0, symbol1) = pair.split_once('/').unwrap_or((pair, pair));
    let other = if symbol0 == value { symbol1 } else { symbol0 }.to_string();
    // The volatile token is the other one, unless the other one is the
    // dollar: then it is the value token, priced in dollars.
    let (volatile, counted_in) = match ready.settings.dollar {
        Dollar::Value | Dollar::Neither => (other, value.clone()),
        Dollar::Other => (value.clone(), other),
    };
    let lookbacks = &ready.settings.lookbacks;
    Context {
        run_id: ready.info.run_id.clone(),
        pool: ready.pool_name.clone(),
        value,
        volatile,
        counted_in,
        window_from: ready.info.window_from.clone(),
        window_to: ready.info.window_to.clone(),
        lookbacks: (
            lookbacks.iter().copied().min().unwrap_or(0),
            lookbacks.iter().copied().max().unwrap_or(0),
        ),
        fill: ready.settings.fill,
        latency_blocks: ready.settings.latency_blocks.max(1),
        decided_elsewhere: if ready.settings.agent.is_some() {
            Some("an agent's decisions")
        } else if ready.settings.follow.is_some() {
            Some("a followed provider's positions")
        } else {
            None
        },
    }
}

/// Replays `run` from the stored history with the trace on. The store's
/// lock is held while the history is read and let go before the replay.
pub fn replay(run: &ResolvedRun, root: &Path, chain: &str) -> Result<(Context, Output, Trace)> {
    if !root.is_dir() {
        bail!(
            "no stored history at {}; give --data-dir, or set LPBOT_DATA_DIR",
            root.display()
        );
    }
    let ready = {
        let _operations = agent_lock::lake(root)?;
        setup(run, root, chain, &mut Caches::default(), "backtest")?
    };
    let (out, trace) = engine::run_traced(
        ready.history.snapshot.state.clone(),
        &ready.history.events,
        &ready.settings,
    )
    .with_context(|| format!("run {} failed", run.run_id))?;
    Ok((context(&ready), out, trace))
}

/// Replays the run asked for and prints what it looked at and did.
pub fn explain(args: &ExplainArgs<'_>) -> Result<()> {
    let run = pick(args.runs, args.run)?;
    let (context, out, trace) = replay(run, args.root, args.chain)?;
    let lines = if args.json {
        json_lines(&context, &out, &trace, args.from, args.to)
    } else {
        text_lines(&context, &out, &trace, args.from, args.to)
    };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// The items that overlap the days asked for.
fn shown(trace: &Trace, from: Option<Day>, to: Option<Day>) -> Vec<&Item> {
    trace
        .items
        .iter()
        .filter(|item| {
            let (start, end) = item.times();
            from.is_none_or(|day| end >= day.start()) && to.is_none_or(|day| start < day.end())
        })
        .collect()
}

// --- the text ----------------------------------------------------------------

/// A time as `2026-12-05T00:41:23Z`.
pub fn utc(time: u64) -> String {
    let seconds = time % 86_400;
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        Day::of_time(time),
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// A length of time as `1d2h`, `4h`, `5m30s`: its two largest units.
fn duration(seconds: f64) -> String {
    let mut left = seconds.max(0.0).round() as u64;
    let mut parts = Vec::new();
    for (unit, length) in [('d', 86_400), ('h', 3_600), ('m', 60), ('s', 1)] {
        let whole = left / length;
        left %= length;
        if whole > 0 {
            parts.push(format!("{whole}{unit}"));
        }
        if parts.len() == 2 {
            break;
        }
    }
    if parts.is_empty() {
        "0s".to_string()
    } else {
        parts.concat()
    }
}

/// A price or an amount of tokens, with the decimals its size needs.
fn number(value: f64) -> String {
    match value.abs() {
        size if size >= 100.0 => format!("{value:.2}"),
        size if size >= 1.0 => format!("{value:.4}"),
        _ => format!("{value:.6}"),
    }
}

fn pct(value: f64) -> String {
    format!("{value:.2}%")
}

fn range_text(range: &Range) -> String {
    format!(
        "{} to {} (ticks {} to {})",
        number(range.price_low),
        number(range.price_high),
        range.lower,
        range.upper
    )
}

/// `fallen 2.12%`, `risen 0.50%` or `not moved`.
fn moved(pct_moved: f64) -> String {
    if pct_moved < 0.0 {
        format!("fallen {}", pct(-pct_moved))
    } else if pct_moved > 0.0 {
        format!("risen {}", pct(pct_moved))
    } else {
        "not moved".to_string()
    }
}

/// What the move signal asks for: `a fall of 4.00%`.
fn move_needed(measure: &Measure) -> String {
    match (measure.min, measure.max) {
        (Some(rise), Some(_)) => format!("a move of {} either way", pct(rise)),
        (Some(rise), None) => format!("a rise of {}", pct(rise)),
        (None, Some(fall)) => format!("a fall of {}", pct(-fall)),
        (None, None) => "a move".to_string(),
    }
}

/// `at least 1.00`, `at most 2.00` or `1.00 to 2.00`, with `show` for each.
fn bounds(measure: &Measure, show: impl Fn(f64) -> String) -> Option<String> {
    match (measure.min, measure.max) {
        (Some(min), Some(max)) => Some(format!("{} to {}", show(min), show(max))),
        (Some(min), None) => Some(format!("at least {}", show(min))),
        (None, Some(max)) => Some(format!("at most {}", show(max))),
        (None, None) => None,
    }
}

fn window(measure: &Measure) -> String {
    measure
        .window
        .map_or_else(String::new, |seconds| duration(seconds as f64))
}

/// One measurement behind a decision, as a clause.
fn measure_text(context: &Context, measure: &Measure) -> String {
    let over = window(measure);
    let Some(value) = measure.value else {
        return match measure.what {
            What::Past => match measure.min {
                Some(least) => format!(
                    "price had run at least {} past its range and was back in it",
                    pct(least)
                ),
                None => "price had run past its range and was back in it".to_string(),
            },
            what => format!("{} could not be measured yet", what.name()),
        };
    };
    let allowed = |show: &dyn Fn(f64) -> String| {
        bounds(measure, show).map_or_else(String::new, |text| format!(" (allowed: {text})"))
    };
    let plain = |v: f64| format!("{v:.2}");
    match measure.what {
        What::Move => format!(
            "price had {} over {over} ({} is needed)",
            moved(value),
            move_needed(measure)
        ),
        What::Volatility => format!("the day's volatility was {}{}", pct(value), allowed(&pct)),
        What::Trend => format!("the {over} trend was {}{}", pct(value), allowed(&pct)),
        What::Straightness => format!(
            "price went {value:.2} straight over {over}{}",
            allowed(&plain)
        ),
        What::Band => format!(
            "price sat at {value:.2} of its {over} band{}",
            allowed(&plain)
        ),
        What::Passes => format!(
            "its range is crossed {value:.2} times a day over {over}{}",
            match measure.min {
                Some(least) if least > 0.0 => format!(" (at least {least:.2} asked)"),
                _ => String::new(),
            }
        ),
        What::Chance => format!(
            "the random draw let it through (a chance of {})",
            pct(value * 100.0)
        ),
        What::Gas => format!(
            "gas was {value:.1} gwei{}",
            match measure.max {
                Some(cap) => format!(" (entries wait above {cap:.1})"),
                None => String::new(),
            }
        ),
        What::PutIn => format!(
            "it would have put in {} {}{}",
            number(value),
            context.value,
            match measure.min {
                Some(least) => format!(" (at least {} asked)", number(least)),
                None => String::new(),
            }
        ),
        What::SinceClose => format!(
            "the last campaign had ended {} before{}",
            duration(value),
            match measure.min {
                Some(wait) => format!(" (no new one for {})", duration(wait)),
                None => String::new(),
            }
        ),
        What::Loss => format!(
            "it was {} under what went in{}",
            pct(value),
            match measure.max {
                Some(stop) => format!(" (the stop is at {})", pct(stop)),
                None => String::new(),
            }
        ),
        What::Drawdown => format!(
            "it was {} of what went in under its best{}",
            pct(value),
            match measure.max {
                Some(stop) => format!(" (the trailing stop is at {})", pct(stop)),
                None => String::new(),
            }
        ),
        What::RunLoss => format!(
            "the run was {} under its capital{}",
            pct(value),
            match measure.max {
                Some(limit) => format!(" (the loss limit is {})", pct(limit)),
                None => String::new(),
            }
        ),
        What::Held => format!(
            "it had been open {}{}",
            duration(value),
            match measure.max {
                Some(limit) => format!(" (the longest hold is {})", duration(limit)),
                None => String::new(),
            }
        ),
        What::RoundTrips => format!(
            "it had made {value:.0} round trip(s){}",
            match measure.min {
                Some(asked) => format!(" ({asked:.0} asked)"),
                None => String::new(),
            }
        ),
        What::Past => format!(
            "price had run {} past its range and was back in it",
            pct(value)
        ),
        What::Stranded => format!(
            "it had been wholly in the other token for {}{}",
            duration(value),
            match measure.max {
                Some(limit) => format!(" (the longest wait is {})", duration(limit)),
                None => String::new(),
            }
        ),
        What::OutOfRange => format!(
            "price had been out of its range for {}{}",
            duration(value),
            match measure.min {
                Some(after) => format!(" (it moves after {})", duration(after)),
                None => String::new(),
            }
        ),
        What::Gap => format!(
            "price was {} from its range{}",
            pct(value),
            match measure.max {
                Some(most) => format!(" (it stays within {})", pct(most)),
                None => String::new(),
            }
        ),
        What::OwnPasses => format!("its range is crossed {value:.2} times a day"),
        What::ExitWait => format!(
            "it had waited {} for gas{}",
            duration(value),
            match measure.min {
                Some(longest) => format!(
                    " (the longest an exit waits is {}), so it went whatever gas cost",
                    duration(longest)
                ),
                None => String::new(),
            }
        ),
        What::ExitGas => format!(
            "ending it would have cost {} of what went in in gas{}",
            pct(value),
            match measure.max {
                Some(most) => format!(" (an exit waits above {})", pct(most)),
                None => String::new(),
            }
        ),
    }
}

/// `was X` for one look, `was between X and Y` for several.
fn seen(span: &Span, show: impl Fn(f64) -> String) -> Option<String> {
    let (low, high) = (span.low?.0, span.high?.0);
    Some(if span.looks == 1 || low == high {
        show(low)
    } else {
        format!("between {} and {}", show(low), show(high))
    })
}

fn candidate_text(context: &Context, candidate: &Candidate) -> String {
    let (short, long) = (
        duration(context.lookbacks.0 as f64),
        duration(context.lookbacks.1 as f64),
    );
    format!(
        "{}, {} within {short}, {:.2} passes a day over {long}",
        range_text(&candidate.range),
        if candidate.crossed_lately {
            "crossed"
        } else {
            "not crossed"
        },
        candidate.passes_per_day_long
    )
}

/// Why the looks of a span made no entry.
fn blocker_text(context: &Context, span: &Span) -> String {
    let blocker = &span.blocker;
    let measure = blocker.measure.as_ref();
    let several = span.looks > 1;
    let over = measure.map_or_else(String::new, window);
    let unmeasured = |what: &str| format!("There was not yet the history to measure {what}.");
    let allowed = |show: &dyn Fn(f64) -> String| {
        measure
            .and_then(|m| bounds(m, show))
            .map_or_else(String::new, |text| format!("; allowed: {text}"))
    };
    let plain = |v: f64| format!("{v:.2}");
    match blocker.kind {
        BlockerKind::Cooldown => {
            let since = measure.and_then(|m| m.value).map_or_else(String::new, |v| {
                format!(
                    " The last campaign had ended {} before{}",
                    duration(v),
                    if several { " at the last of them" } else { "" }
                )
            });
            let wait = measure.and_then(|m| m.min).map_or_else(String::new, |v| {
                format!("; no new one starts for {}", duration(v))
            });
            format!("the cooldown.{since}{wait}.")
        }
        BlockerKind::Volatility => match seen(span, pct) {
            Some(was) => format!(
                "the volatility gate. The day's volatility, over {over}, was {was}{}.",
                allowed(&pct)
            ),
            None => format!(
                "the volatility gate. {}",
                unmeasured("the day's volatility")
            ),
        },
        BlockerKind::Move => {
            let Some(measure) = measure else {
                return "the move signal.".to_string();
            };
            let needed = move_needed(measure);
            // The nearest it came to what is asked: the largest fall, the
            // largest rise, or the larger of the two.
            let nearest = match (measure.min, measure.max) {
                (None, Some(_)) => span.low,
                (Some(_), None) => span.high,
                _ => match (span.low, span.high) {
                    (Some(low), Some(high)) if -low.0 > high.0 => Some(low),
                    (_, high) => high,
                },
            };
            match nearest {
                None => format!(
                    "the move signal. {} {needed} is needed.",
                    unmeasured(&format!("a move over {over}"))
                ),
                Some((value, _)) if !several => format!(
                    "the move signal. Price had {} over {over}; {needed} is needed.",
                    moved(value)
                ),
                Some((value, when)) => format!(
                    "the move signal. The nearest it came: price had {} over {over}, at {}; \
                     {needed} is needed.",
                    moved(value),
                    utc(when)
                ),
            }
        }
        BlockerKind::Trend => match seen(span, pct) {
            Some(was) => format!(
                "the trend gate. Over {over} price had changed by {was}{}.",
                allowed(&pct)
            ),
            None => format!(
                "the trend gate. {}",
                unmeasured(&format!("{over} of trend"))
            ),
        },
        BlockerKind::Chop => match seen(span, plain) {
            Some(was) => format!(
                "the chop gate. Over {over} price went {was} straight (0: back where it \
                 started, 1: one way only){}.",
                allowed(&plain)
            ),
            None => format!(
                "the chop gate. {}",
                unmeasured(&format!("how straight price went over {over}"))
            ),
        },
        BlockerKind::Band => match seen(span, plain) {
            Some(was) => format!(
                "the band gate. Price sat at {was} of its {over} band (0: its low, 1: its \
                 high){}.",
                allowed(&plain)
            ),
            None => format!(
                "the band gate. {}",
                unmeasured(&format!("the band over {over}"))
            ),
        },
        BlockerKind::NoRange => {
            let candidates = &blocker.candidates;
            if candidates.is_empty() {
                return "no range to enter: none of the run's width lies within reach of the \
                        price."
                    .to_string();
            }
            let listed: Vec<String> = candidates
                .iter()
                .take(4)
                .map(|candidate| candidate_text(context, candidate))
                .collect();
            let more = match candidates.len().saturating_sub(4) {
                0 => String::new(),
                n => format!("; and {n} more"),
            };
            let asked = match measure.and_then(|m| m.min) {
                Some(least) if least > 0.0 => format!(
                    " A range must have been crossed within {}, and at least {least:.2} times a \
                     day over {}.",
                    duration(context.lookbacks.0 as f64),
                    duration(context.lookbacks.1 as f64)
                ),
                _ => format!(
                    " A range must have been crossed within {}.",
                    duration(context.lookbacks.0 as f64)
                ),
            };
            format!(
                "no range to enter. Of the {} within reach of the price{}, none qualifies: \
                 {}{more}.{asked}",
                candidates.len(),
                if several { " at the last of them" } else { "" },
                listed.join("; ")
            )
        }
        BlockerKind::Random => format!(
            "the random-entry draw{}.",
            measure
                .and_then(|m| m.value)
                .map_or_else(String::new, |rate| format!(
                    ": a look with a range to enter starts a campaign with a chance of {}",
                    pct(rate * 100.0)
                ))
        ),
        BlockerKind::GasCap => {
            let cap = measure.and_then(|m| m.max).map_or_else(String::new, |cap| {
                format!("; entries wait above {cap:.1} gwei")
            });
            match seen(span, |v| format!("{v:.1}")) {
                Some(was) => format!("the gas cap. Gas was {was} gwei{cap}."),
                None => format!("the gas cap{cap}."),
            }
        }
        BlockerKind::ExitGasCap => {
            let rule = blocker
                .rule
                .map_or_else(String::new, |rule| format!(" ({rule})"));
            let cap = measure.and_then(|m| m.max).map_or_else(String::new, |cap| {
                format!("; an exit's transaction waits above {cap:.1} gwei")
            });
            let gas = seen(span, |v| format!("{v:.1}"))
                .map_or_else(String::new, |was| format!(", and gas was {was} gwei"));
            format!("the cap on an exit's gas price. The exit{rule} was decided and due{gas}{cap}.")
        }
        BlockerKind::ExitGas => {
            let rule = blocker
                .rule
                .map_or_else(String::new, |rule| format!(" ({rule})"));
            let most = measure
                .and_then(|m| m.max)
                .map_or_else(String::new, |most| {
                    format!("; an exit waits above {}", pct(most))
                });
            let cost = seen(span, pct).map_or_else(String::new, |was| {
                format!(", and ending it would have cost {was} of what went in in gas")
            });
            format!(
                "the bound on an exit's gas. An exit rule{rule} asked for the campaign to \
                 end{cost}{most}."
            )
        }
        // Met when the entry a look decided came to land.
        kind => {
            let entry = if several {
                "Each entry decided there was not made when it landed"
            } else {
                "The entry decided there was not made when it landed"
            };
            let at = blocker.landed.map_or_else(String::new, |at| {
                format!(
                    " ({}block {}, price {})",
                    if several { "the last in " } else { "" },
                    at.block,
                    number(at.price)
                )
            });
            let why = match kind {
                BlockerKind::GasMultiple => format!(
                    "too small for its gas{}{}",
                    measure.map_or_else(String::new, |m| format!(": {}", measure_text(context, m))),
                    if blocker.capped {
                        ", after the cap on its share of the range's liquidity shrank it"
                    } else {
                        ""
                    }
                ),
                BlockerKind::GasOverCapital => "its gas is more than the free capital".to_string(),
                BlockerKind::PriceMoved => "price had moved onto or past its range".to_string(),
                BlockerKind::NoLiquidity => {
                    "the pool has no liquidity in part of its range to take a share of".to_string()
                }
                BlockerKind::NotFlat => {
                    "the run had stopped trading, or held a position already".to_string()
                }
                _ => "the capital buys no liquidity in its range".to_string(),
            };
            format!("the entry itself. {entry}{at}: {why}.")
        }
    }
}

fn span_text(context: &Context, span: &Span) -> String {
    // An exit held is counted at every block end; a look is paced by
    // `entry.check_every`.
    let (what, counted) = match span.blocker.kind {
        BlockerKind::ExitGas => ("exit held", "block ends"),
        BlockerKind::ExitGasCap => ("exit put off", "blocks"),
        _ => ("no entry", "looks"),
    };
    let (when, looks) = if span.looks == 1 {
        (utc(span.first.time), what.to_string())
    } else {
        (
            format!("{} to {}", utc(span.first.time), utc(span.last.time)),
            format!("{what} at {} {counted}", span.looks),
        )
    };
    format!("{when}  {looks}: {}", blocker_text(context, span))
}

/// `Decided at block N with price at P`, and why.
fn decided_text(context: &Context, action: &ActionTrace) -> String {
    let why: Vec<String> = action
        .why
        .iter()
        .map(|measure| measure_text(context, measure))
        .collect();
    format!(
        "Decided at block {} with price at {}{}.",
        action.decided.block,
        number(action.decided.price),
        if why.is_empty() {
            String::new()
        } else {
            format!(": {}", why.join("; "))
        }
    )
}

fn filled_text(action: &ActionTrace, filled: &At) -> String {
    let gas = action
        .gas_gwei
        .map_or_else(String::new, |gwei| format!(", gas {gwei:.1} gwei"));
    let swap = action.swap_price.map_or_else(String::new, |got| {
        let against = |price: f64, name: &str| {
            let apart = (got / price - 1.0) * 100.0;
            format!(
                "{} {} the {name} price",
                pct(apart.abs()),
                if apart < 0.0 { "under" } else { "over" }
            )
        };
        format!(
            "; its swap got {}, {} and {}",
            number(got),
            against(filled.price, "pool"),
            against(action.decided.price, "decision")
        )
    });
    format!(
        "Filled at block {} ({}) on a pool price of {}{gas}{swap}.",
        filled.block,
        utc(filled.time),
        number(filled.price)
    )
}

fn action_name(action: &ActionTrace) -> String {
    let reason = action
        .reason
        .map_or_else(String::new, |reason| format!(" ({reason})"));
    match action.action {
        "open" => "an entry".to_string(),
        "close" => format!("a close{reason}"),
        "withdraw" => format!("a withdrawal{reason}"),
        "flip" => "a flip".to_string(),
        "recenter" => "a move to the range around the price".to_string(),
        other => other.to_string(),
    }
}

fn action_text(context: &Context, action: &ActionTrace) -> String {
    let when = utc(action.decided.time);
    let campaign = action.campaign;
    let decided = decided_text(context, action);
    let range = action
        .range
        .as_ref()
        .map_or_else(String::new, |range| format!(" into {}", range_text(range)));
    let Some(filled) = &action.filled else {
        return format!(
            "{when}  campaign {campaign}: {}{range} was decided, and the stored history ends \
             before the block it lands in. {decided}",
            action_name(action)
        );
    };
    if let Some(why) = action.not_made {
        return format!(
            "{when}  campaign {campaign}: {} was decided and not made when it landed: {why}. \
             {decided} Landed at block {} ({}) on a pool price of {}.",
            action_name(action),
            filled.block,
            utc(filled.time),
            number(filled.price)
        );
    }
    let ended = action.ended.as_ref().map_or_else(String::new, |ended| {
        format!(
            " The campaign ended ({}) {} after it opened: {:+} {} on {} put in (fees {}, gas \
             {}), {} pass(es).",
            ended.exit_reason,
            duration(filled.time.saturating_sub(ended.opened_time) as f64),
            SignedNumber(ended.result),
            context.value,
            number(ended.amount_in),
            number(ended.fees),
            number(ended.gas),
            ended.passes
        )
    });
    let reason = action
        .reason
        .map_or_else(String::new, |reason| format!(" ({reason})"));
    let what = match action.action {
        "open" => {
            let put_in = action.put_in.map_or_else(String::new, |amount| {
                format!(": {} {}{range}", number(amount), context.value)
            });
            let capped = match (action.capped, action.free) {
                (true, Some(free)) => format!(
                    ", held to that by the cap on its share of the range's liquidity ({} {} \
                     was free)",
                    number(free),
                    context.value
                ),
                _ => String::new(),
            };
            format!("entered{put_in}{capped}")
        }
        "close" => format!("closed{reason}"),
        "withdraw" => format!("withdrawn{reason}"),
        "flip" => format!("flipped{range}"),
        "recenter" => format!("moved{range}"),
        other => other.to_string(),
    };
    format!(
        "{when}  campaign {campaign} {what}. {decided} {}{ended}",
        filled_text(action, filled)
    )
}

/// A number with its sign and the decimals its size needs.
struct SignedNumber(f64);

impl std::fmt::Display for SignedNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sign = if self.0 < 0.0 {
            "-"
        } else if f.sign_plus() {
            "+"
        } else {
            ""
        };
        write!(f, "{sign}{}", number(self.0.abs()))
    }
}

/// The lines `lpbot explain` prints: the run, how to read the lines, then
/// one line a span and an action, in the order they happened.
pub fn text_lines(
    context: &Context,
    out: &Output,
    trace: &Trace,
    from: Option<Day>,
    to: Option<Day>,
) -> Vec<String> {
    let summary = &out.summary;
    let mut lines = vec![
        format!(
            "{} on {}, {} to {}: {} campaign(s), result {:+.3}% in {}{}.",
            context.run_id,
            context.pool,
            context.window_from,
            context.window_to,
            summary.campaigns,
            summary.result_pct,
            context.value,
            if summary.halted_by_loss_limit {
                ", stopped by the loss limit"
            } else {
                ""
            }
        ),
        format!(
            "Times are UTC. Prices are {} in {}. The move signal counts a fall as the rise that \
             undoes it, as its setting does. An action is decided at the end of a block and \
             lands in the first block with an event of the pool {} block(s) later or more, \
             filled {} that block's events (sim.fill: {}).",
            context.volatile,
            context.counted_in,
            context.latency_blocks,
            match context.fill {
                Fill::BlockStart => "before",
                Fill::BlockEnd => "after",
            },
            context.fill.name()
        ),
    ];
    if let Some(who) = context.decided_elsewhere {
        lines.push(format!(
            "Its entries are {who}, not a rule's: only the actions are explained."
        ));
    }
    if from.is_some() || to.is_some() {
        lines.push(format!(
            "Showing {} to {}.",
            from.map_or_else(|| context.window_from.clone(), |day| day.to_string()),
            to.map_or_else(|| context.window_to.clone(), |day| day.to_string())
        ));
    }
    let items = shown(trace, from, to);
    if items.is_empty() {
        lines.push("Nothing to explain: the run made no look and took no action then.".into());
    }
    for item in items {
        lines.push(match item {
            Item::Blocked(span) => span_text(context, span),
            Item::Action(action) => action_text(context, action),
        });
    }
    lines
}

// --- the JSON ----------------------------------------------------------------

fn at_json(at: &At) -> Value {
    json!({
        "time": utc(at.time),
        "block": at.block,
        "tick": at.tick,
        "price": at.price,
    })
}

fn measure_json(measure: &Measure) -> Value {
    json!({
        "what": measure.what.name(),
        "value": measure.value,
        "min": measure.min,
        "max": measure.max,
        "window_seconds": measure.window,
    })
}

fn range_json(range: &Range) -> Value {
    json!({
        "tick_lower": range.lower,
        "tick_upper": range.upper,
        "price_low": range.price_low,
        "price_high": range.price_high,
    })
}

fn extreme_json(extreme: Option<(f64, u64)>) -> Value {
    match extreme {
        Some((value, time)) => json!({ "value": value, "time": utc(time) }),
        None => Value::Null,
    }
}

fn item_json(item: &Item) -> Value {
    match item {
        Item::Blocked(span) => json!({
            "kind": "blocked",
            "by": span.blocker.kind.name(),
            "from": at_json(&span.first),
            "to": at_json(&span.last),
            "looks": span.looks,
            "measure": span.blocker.measure.as_ref().map(measure_json),
            "low": extreme_json(span.low),
            "high": extreme_json(span.high),
            "candidates": span.blocker.candidates.iter().map(|candidate| json!({
                "range": range_json(&candidate.range),
                "crossed_lately": candidate.crossed_lately,
                "passes_per_day_short": candidate.passes_per_day_short,
                "passes_per_day_long": candidate.passes_per_day_long,
                "enough_history": candidate.enough_history,
            })).collect::<Vec<_>>(),
            "landed": span.blocker.landed.as_ref().map(at_json),
            "capped": span.blocker.capped,
            "rule": span.blocker.rule,
        }),
        Item::Action(action) => json!({
            "kind": "action",
            "action": action.action,
            "campaign": action.campaign,
            "reason": action.reason,
            "why": action.why.iter().map(measure_json).collect::<Vec<_>>(),
            "decided": at_json(&action.decided),
            "filled": action.filled.as_ref().map(at_json),
            "gas_gwei": action.gas_gwei,
            "not_made": action.not_made,
            "range": action.range.as_ref().map(range_json),
            "put_in": action.put_in,
            "free": action.free,
            "capped": action.capped,
            "swap_price": action.swap_price,
            "ended": action.ended.as_ref().map(|ended| json!({
                "exit_reason": ended.exit_reason,
                "opened": utc(ended.opened_time),
                "amount_in": ended.amount_in,
                "result": ended.result,
                "fees": ended.fees,
                "gas": ended.gas,
                "passes": ended.passes,
            })),
        }),
    }
}

/// One JSON object a line: the run first, then every span and action.
pub fn json_lines(
    context: &Context,
    out: &Output,
    trace: &Trace,
    from: Option<Day>,
    to: Option<Day>,
) -> Vec<String> {
    let mut lines = vec![json!({
        "kind": "run",
        "run_id": context.run_id,
        "pool": context.pool,
        "value_token": context.value,
        "prices": format!("{} in {}", context.volatile, context.counted_in),
        "window_from": context.window_from,
        "window_to": context.window_to,
        "fill": context.fill.name(),
        "latency_blocks": context.latency_blocks,
        "campaigns": out.summary.campaigns,
        "result_pct": out.summary.result_pct,
        "shown_from": from.map(|day| day.to_string()),
        "shown_to": to.map(|day| day.to_string()),
    })
    .to_string()];
    lines.extend(
        shown(trace, from, to)
            .into_iter()
            .map(|item| item_json(item).to_string()),
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_cmd::tests::demo;
    use lpbot_sim::trace::{Blocker, Ended};

    fn context() -> Context {
        Context {
            run_id: "dip-000-abcdef12".into(),
            pool: "USDC/WETH 0.3".into(),
            value: "USDC".into(),
            volatile: "WETH".into(),
            counted_in: "USDC".into(),
            window_from: "2026-12-01".into(),
            window_to: "2026-12-07".into(),
            lookbacks: (7 * 86_400, 90 * 86_400),
            fill: Fill::BlockEnd,
            latency_blocks: 2,
            decided_elsewhere: None,
        }
    }

    /// 1 December 2026, 00:00 UTC.
    const DEC1: u64 = 1_796_083_200;

    fn at(time: u64, price: f64) -> At {
        At {
            time,
            block: 26_500_000 + (time - DEC1) / 12,
            tick: 0,
            price,
        }
    }

    fn range(low: f64, high: f64) -> Range {
        Range {
            lower: 201_120,
            upper: 201_720,
            price_low: low,
            price_high: high,
        }
    }

    fn action(name: &'static str, decided: At) -> ActionTrace {
        ActionTrace {
            action: name,
            campaign: 1,
            reason: None,
            why: Vec::new(),
            decided,
            filled: None,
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

    /// A dip buyer's week: kept out by the move signal, then by having no
    /// range, in, stopped out, and kept out by the gas cap.
    fn a_week() -> Trace {
        let down = |value: Option<f64>| {
            Blocker::new(
                BlockerKind::Move,
                Some(
                    Measure::new(What::Move, value)
                        .at_most(-4.0)
                        .over(4 * 3_600),
                ),
            )
        };
        let mut trace = Trace::default();
        trace.blocked(at(DEC1, 1_520.0), down(Some(-0.4)));
        trace.blocked(at(DEC1 + 27 * 3_600, 1_490.0), down(Some(-2.1)));
        trace.blocked(at(DEC1 + 68 * 3_600, 1_500.0), down(Some(0.3)));
        let candidate = |crossed, passes| Candidate {
            range: range(1_303.2, 1_383.52),
            crossed_lately: crossed,
            passes_per_day_short: if crossed { 0.3 } else { 0.0 },
            passes_per_day_long: passes,
            enough_history: true,
        };
        let none = Blocker {
            candidates: vec![candidate(false, 0.31)],
            ..Blocker::new(
                BlockerKind::NoRange,
                Some(
                    Measure::new(What::Passes, Some(0.31))
                        .at_least(0.0)
                        .over(90 * 86_400),
                ),
            )
        };
        trace.blocked(at(DEC1 + 69 * 3_600, 1_441.0), none.clone());
        trace.blocked(at(DEC1 + 70 * 3_600, 1_440.0), none);
        let decided = at(DEC1 + 71 * 3_600, 1_390.12);
        trace.action(ActionTrace {
            why: vec![
                Measure::new(What::Move, Some(-4.3))
                    .at_most(-4.0)
                    .over(4 * 3_600),
                Measure::new(What::Passes, Some(2.1))
                    .at_least(0.0)
                    .over(90 * 86_400),
                Measure::new(What::Gas, Some(0.31)).at_most(30.0),
            ],
            filled: Some(at(DEC1 + 71 * 3_600 + 24, 1_388.4)),
            gas_gwei: Some(0.31),
            range: Some(range(1_303.2, 1_383.52)),
            put_in: Some(1_999.4),
            free: Some(2_000.0),
            ..action("open", decided)
        });
        let stopped = at(DEC1 + 95 * 3_600, 1_310.0);
        trace.action(ActionTrace {
            reason: Some("stop_loss"),
            why: vec![Measure::new(What::Loss, Some(5.9)).at_most(5.0)],
            filled: Some(at(DEC1 + 95 * 3_600 + 24, 1_290.0)),
            gas_gwei: Some(12.5),
            swap_price: Some(1_286.13),
            ended: Some(Ended {
                exit_reason: "stop_loss".into(),
                opened_time: DEC1 + 71 * 3_600 + 24,
                amount_in: 1_999.4,
                result: -146.2,
                fees: 3.1,
                gas: 0.45,
                passes: 1,
            }),
            ..action("close", stopped)
        });
        let gas = |gwei: f64| {
            Blocker::new(
                BlockerKind::GasCap,
                Some(Measure::new(What::Gas, Some(gwei)).at_most(30.0)),
            )
        };
        trace.blocked(at(DEC1 + 96 * 3_600, 1_300.0), gas(48.0));
        trace.blocked(at(DEC1 + 97 * 3_600, 1_305.0), gas(35.5));
        trace
    }

    fn out() -> Output {
        let mut out = Output::default();
        out.summary.campaigns = 1;
        out.summary.result_pct = -7.31;
        out
    }

    #[test]
    fn the_lines_say_what_kept_the_run_out_and_what_each_action_got() {
        let lines = text_lines(&context(), &out(), &a_week(), None, None);
        let expected = [
            "dip-000-abcdef12 on USDC/WETH 0.3, 2026-12-01 to 2026-12-07: 1 campaign(s), result \
             -7.310% in USDC.",
            "Times are UTC. Prices are WETH in USDC. The move signal counts a fall as the rise \
             that undoes it, as its setting does. An action is decided at the end of a block and \
             lands in the first block with an event of the pool 2 block(s) later or more, filled \
             after that block's events (sim.fill: block_end).",
            "2026-12-01T00:00:00Z to 2026-12-03T20:00:00Z  no entry at 3 looks: the move signal. \
             The nearest it came: price had fallen 2.10% over 4h, at 2026-12-02T03:00:00Z; a \
             fall of 4.00% is needed.",
            "2026-12-03T21:00:00Z to 2026-12-03T22:00:00Z  no entry at 2 looks: no range to \
             enter. Of the 1 within reach of the price at the last of them, none qualifies: \
             1303.20 to 1383.52 (ticks 201120 to 201720), not crossed within 7d, 0.31 passes a \
             day over 90d. A range must have been crossed within 7d.",
            "2026-12-03T23:00:00Z  campaign 1 entered: 1999.40 USDC into 1303.20 to 1383.52 \
             (ticks 201120 to 201720). Decided at block 26521300 with price at 1390.12: price \
             had fallen 4.30% over 4h (a fall of 4.00% is needed); its range is crossed 2.10 \
             times a day over 90d; gas was 0.3 gwei (entries wait above 30.0). Filled at block \
             26521302 (2026-12-03T23:00:24Z) on a pool price of 1388.40, gas 0.3 gwei.",
            "2026-12-04T23:00:00Z  campaign 1 closed (stop_loss). Decided at block 26528500 with \
             price at 1310.00: it was 5.90% under what went in (the stop is at 5.00%). Filled at \
             block 26528502 (2026-12-04T23:00:24Z) on a pool price of 1290.00, gas 12.5 gwei; \
             its swap got 1286.13, 0.30% under the pool price and 1.82% under the decision \
             price. The campaign ended (stop_loss) 1d after it opened: -146.20 USDC on 1999.40 \
             put in (fees 3.1000, gas 0.450000), 1 pass(es).",
            "2026-12-05T00:00:00Z to 2026-12-05T01:00:00Z  no entry at 2 looks: the gas cap. Gas \
             was between 35.5 and 48.0 gwei; entries wait above 30.0 gwei.",
        ];
        for (line, wanted) in lines.iter().zip(expected) {
            assert_eq!(line, wanted);
        }
        assert_eq!(lines.len(), expected.len());
        // The same trace gives the same lines.
        assert_eq!(lines, text_lines(&context(), &out(), &a_week(), None, None));
    }

    #[test]
    fn only_the_days_asked_for_are_shown() {
        let day = |text: &str| text.parse::<Day>().unwrap();
        let (context, trace) = (context(), a_week());
        // 4 December: the entry made the evening before is not shown, the
        // stop is; a span that reaches into the day would be.
        let lines = text_lines(
            &context,
            &out(),
            &trace,
            Some(day("2026-12-04")),
            Some(day("2026-12-04")),
        );
        assert_eq!(lines[2], "Showing 2026-12-04 to 2026-12-04.");
        assert_eq!(lines.len(), 4);
        assert!(lines[3].contains("closed (stop_loss)"), "{}", lines[3]);
        // From a day on: everything that ends on it or later.
        let later = text_lines(&context, &out(), &trace, Some(day("2026-12-03")), None);
        assert_eq!(later[2], "Showing 2026-12-03 to 2026-12-07.");
        assert_eq!(later.len(), 3 + 5, "the move span ends on 3 December");
        // A stretch with nothing in it says so.
        let empty = text_lines(&context, &out(), &trace, Some(day("2026-12-06")), None);
        assert!(empty[3].starts_with("Nothing to explain"), "{}", empty[3]);
    }

    #[test]
    fn an_exit_held_for_its_gas_names_the_rule_and_what_ending_would_have_cost() {
        let held = |cost: f64| Blocker {
            rule: Some("stop_loss"),
            ..Blocker::new(
                BlockerKind::ExitGas,
                Some(Measure::new(What::ExitGas, Some(cost)).at_most(2.0)),
            )
        };
        let mut trace = Trace::default();
        trace.blocked(at(DEC1 + 3_600, 1_300.0), held(7.9));
        trace.blocked(at(DEC1 + 3_612, 1_298.0), held(5.2));
        trace.blocked(at(DEC1 + 3_624, 1_297.0), held(2.4));
        let lines = text_lines(&context(), &out(), &trace, None, None);
        assert_eq!(
            lines[2],
            "2026-12-01T01:00:00Z to 2026-12-01T01:00:24Z  exit held at 3 block ends: the bound \
             on an exit's gas. An exit rule (stop_loss) asked for the campaign to end, and ending \
             it would have cost between 2.40% and 7.90% of what went in in gas; an exit waits \
             above 2.00%."
        );
        // One block end, and the same figure as a measurement on its own.
        let mut once = Trace::default();
        once.blocked(at(DEC1 + 3_600, 1_300.0), held(7.9));
        let lines = text_lines(&context(), &out(), &once, None, None);
        assert!(
            lines[2].starts_with("2026-12-01T01:00:00Z  exit held: the bound on an exit's gas."),
            "{}",
            lines[2]
        );
        assert_eq!(
            measure_text(
                &context(),
                &Measure::new(What::ExitGas, Some(7.9)).at_most(2.0)
            ),
            "ending it would have cost 7.90% of what went in in gas (an exit waits above 2.00%)"
        );

        let parsed: Vec<Value> = json_lines(&context(), &out(), &trace, None, None)
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let span = &parsed[1];
        assert_eq!(
            (&span["kind"], &span["by"], &span["rule"]),
            (&json!("blocked"), &json!("exit_gas"), &json!("stop_loss"))
        );
        assert_eq!(span["looks"], 3);
        assert_eq!(span["measure"]["what"], "exit_gas_pct");
        assert_eq!(span["measure"]["max"], 2.0);
        assert_eq!(span["high"]["value"], 7.9);
    }

    #[test]
    fn an_exit_put_off_names_the_gas_price_and_one_that_waited_says_for_how_long() {
        let put_off = |gwei: f64| Blocker {
            rule: Some("stop_loss"),
            ..Blocker::new(
                BlockerKind::ExitGasCap,
                Some(Measure::new(What::Gas, Some(gwei)).at_most(150.0)),
            )
        };
        let mut trace = Trace::default();
        trace.blocked(at(DEC1 + 3_600, 1_300.0), put_off(226.3));
        trace.blocked(at(DEC1 + 3_612, 1_298.0), put_off(180.0));
        let lines = text_lines(&context(), &out(), &trace, None, None);
        assert_eq!(
            lines[2],
            "2026-12-01T01:00:00Z to 2026-12-01T01:00:12Z  exit put off at 2 blocks: the cap on \
             an exit's gas price. The exit (stop_loss) was decided and due, and gas was between \
             180.0 and 226.3 gwei; an exit's transaction waits above 150.0 gwei."
        );
        let parsed: Vec<Value> = json_lines(&context(), &out(), &trace, None, None)
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            (&parsed[1]["by"], &parsed[1]["rule"]),
            (&json!("exit_gas_cap"), &json!("stop_loss"))
        );
        assert_eq!(parsed[1]["measure"]["what"], "gas_gwei");

        // An exit that went because it had waited the longest says so.
        assert_eq!(
            measure_text(
                &context(),
                &Measure::new(What::ExitWait, Some(3_612.0)).at_least(3_600.0)
            ),
            "it had waited 1h12s for gas (the longest an exit waits is 1h), so it went whatever \
             gas cost"
        );
    }

    #[test]
    fn json_gives_one_object_a_line() {
        let lines = json_lines(&context(), &out(), &a_week(), None, None);
        assert_eq!(lines.len(), 1 + 5);
        let parsed: Vec<Value> = lines
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(lines.iter().all(|line| !line.contains('\n')));
        assert_eq!(parsed[0]["kind"], "run");
        assert_eq!(parsed[0]["prices"], "WETH in USDC");
        assert_eq!(parsed[0]["fill"], "block_end");
        let moved = &parsed[1];
        assert_eq!(
            (&moved["kind"], &moved["by"]),
            (&json!("blocked"), &json!("move"))
        );
        assert_eq!(moved["looks"], 3);
        assert_eq!(moved["low"]["value"], -2.1);
        assert_eq!(moved["low"]["time"], "2026-12-02T03:00:00Z");
        assert_eq!(moved["measure"]["max"], -4.0);
        assert_eq!(moved["measure"]["window_seconds"], 14_400);
        assert_eq!(parsed[2]["candidates"][0]["crossed_lately"], false);
        let stop = &parsed[4];
        assert_eq!(stop["action"], "close");
        assert_eq!(stop["reason"], "stop_loss");
        assert_eq!(stop["why"][0]["what"], "loss_pct");
        assert_eq!(stop["decided"]["price"], 1_310.0);
        assert_eq!(stop["filled"]["block"], 26_528_502u64);
        assert_eq!(stop["swap_price"], 1_286.13);
        assert_eq!(stop["ended"]["result"], -146.2);
        assert_eq!(parsed[3]["ended"], Value::Null);
    }

    #[test]
    fn what_was_decided_and_never_carried_out_is_said() {
        let context = context();
        let decided = at(DEC1, 1_500.0);
        let waiting = ActionTrace {
            range: Some(range(1_303.2, 1_383.52)),
            ..action("open", decided)
        };
        assert_eq!(
            action_text(&context, &waiting),
            "2026-12-01T00:00:00Z  campaign 1: an entry into 1303.20 to 1383.52 (ticks 201120 \
             to 201720) was decided, and the stored history ends before the block it lands in. \
             Decided at block 26500000 with price at 1500.00."
        );
        let skipped = ActionTrace {
            reason: Some("repositioned"),
            filled: Some(at(DEC1 + 12, 1_499.0)),
            not_made: Some("the position was no longer wholly in the value token, or gone"),
            ..action("withdraw", decided)
        };
        assert_eq!(
            action_text(&context, &skipped),
            "2026-12-01T00:00:00Z  campaign 1: a withdrawal (repositioned) was decided and not \
             made when it landed: the position was no longer wholly in the value token, or \
             gone. Decided at block 26500000 with price at 1500.00. Landed at block 26500001 \
             (2026-12-01T00:00:12Z) on a pool price of 1499.00."
        );
        // An entry not made when it landed is a look that made none.
        let mut trace = Trace::default();
        let small = Blocker {
            landed: Some(at(DEC1 + 12, 1_499.0)),
            ..Blocker::new(
                BlockerKind::GasMultiple,
                Some(Measure::new(What::PutIn, Some(12.5)).at_least(180.0)),
            )
        };
        trace.blocked(decided, small);
        assert_eq!(
            text_lines(&context, &out(), &trace, None, None)[2],
            "2026-12-01T00:00:00Z  no entry: the entry itself. The entry decided there was not \
             made when it landed (block 26500001, price 1499.00): too small for its gas: it \
             would have put in 12.5000 USDC (at least 180.00 asked)."
        );
    }

    #[test]
    fn times_lengths_and_numbers_read_plainly() {
        assert_eq!(utc(DEC1), "2026-12-01T00:00:00Z");
        assert_eq!(utc(DEC1 + 86_399), "2026-12-01T23:59:59Z");
        for (seconds, text) in [
            (0.0, "0s"),
            (45.0, "45s"),
            (330.0, "5m30s"),
            (14_400.0, "4h"),
            (93_780.0, "1d2h"),
            (7.0 * 86_400.0, "7d"),
        ] {
            assert_eq!(duration(seconds), text);
        }
        assert_eq!(number(1_390.123), "1390.12");
        assert_eq!(number(1.05184), "1.0518");
        assert_eq!(number(0.000_431_2), "0.000431");
        assert_eq!(moved(-2.118), "fallen 2.12%");
        assert_eq!(moved(0.5), "risen 0.50%");
        assert_eq!(format!("{:+}", SignedNumber(245.1)), "+245.10");
        assert_eq!(format!("{:+}", SignedNumber(-0.5)), "-0.500000");
    }

    #[test]
    fn a_run_is_named_by_its_id_or_its_index() {
        let (root, runs, _) = demo("explain-pick", 2);
        assert_eq!(runs.len(), 12);
        assert_eq!(pick(&runs, Some("3")).unwrap().index, 3);
        let id = runs[5].run_id.clone();
        assert_eq!(pick(&runs, Some(&id)).unwrap().index, 5);
        // Neither, or none where there are several: refused with the list.
        for wanted in [None, Some("12"), Some("demo-patience-000")] {
            let refused = pick(&runs, wanted).unwrap_err().to_string();
            assert!(refused.contains(&runs[11].run_id), "{refused}");
            assert!(refused.contains("--run"), "{refused}");
        }
        assert_eq!(pick(&runs[..1], None).unwrap().index, 0);
        assert!(pick(&[], None).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every file under `folder`, with its size.
    fn files(folder: &Path) -> Vec<(std::path::PathBuf, u64)> {
        let mut found = Vec::new();
        let mut folders = vec![folder.to_path_buf()];
        while let Some(next) = folders.pop() {
            for entry in std::fs::read_dir(next).unwrap() {
                let entry = entry.unwrap();
                let meta = entry.metadata().unwrap();
                if meta.is_dir() {
                    folders.push(entry.path());
                } else {
                    found.push((entry.path(), meta.len()));
                }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn a_run_is_explained_from_the_store_and_nothing_is_written() {
        let (root, runs, _) = demo("explain", 12);
        let lake = root.join("lake");
        // The run under the wait rule, 20 ticks wide.
        let run = &runs[1];
        let before = files(&root);
        let (context, out, trace) = replay(run, &lake, "ethereum").unwrap();
        assert_eq!(context.run_id, run.run_id);
        assert!(context.pool.starts_with("USDC/WETH "), "{}", context.pool);
        // WETH is the value token here: it is the volatile one, in dollars.
        assert_eq!(
            (
                context.value.as_str(),
                context.volatile.as_str(),
                context.counted_in.as_str()
            ),
            ("WETH", "WETH", "USDC")
        );
        assert_eq!(
            (context.fill, context.latency_blocks),
            (Fill::BlockStart, 1)
        );
        // The run is the one `lpbot run` replays.
        let ready = setup(run, &lake, "ethereum", &mut Caches::default(), "backtest").unwrap();
        let plain = engine::run(
            ready.history.snapshot.state.clone(),
            &ready.history.events,
            &ready.settings,
        )
        .unwrap();
        assert_eq!(out, plain);
        assert!(!out.campaigns.is_empty());
        // Every campaign is entered and ended in the trace, in order.
        let entered = trace.actions().filter(|a| a.action == "open").count();
        assert_eq!(entered, out.campaigns.len());
        let lines = text_lines(&context, &out, &trace, None, None);
        assert!(lines[0].starts_with(&run.run_id), "{}", lines[0]);
        assert!(lines[1].contains("Prices are WETH in USDC"), "{}", lines[1]);
        assert_eq!(lines.len(), 2 + trace.items.len());
        assert!(lines.iter().any(|line| line.contains("campaign 1 entered")));
        assert!(lines[2..].iter().all(|line| line.starts_with("2026-01-")));
        // Prices are dollars per WETH, in the thousands on the demo pool.
        let first = trace.actions().next().unwrap();
        assert!(
            (500.0..10_000.0).contains(&first.decided.price),
            "{first:?}"
        );
        // The same store gives the same lines, as text and as JSON.
        let (_, _, again) = replay(run, &lake, "ethereum").unwrap();
        assert_eq!(text_lines(&context, &out, &again, None, None), lines);
        let json = json_lines(&context, &out, &trace, None, None);
        assert_eq!(json.len(), 1 + trace.items.len());
        for line in &json {
            let value: Value = serde_json::from_str(line).unwrap();
            assert!(value["kind"].is_string(), "{line}");
        }

        // Nothing was written but the store's lock file: no tables, no
        // journal.
        let after: Vec<_> = files(&root)
            .into_iter()
            .filter(|(path, _)| !path.ends_with(".lpbot-operations.lock"))
            .collect();
        assert_eq!(after, before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_forward_run_is_explained_up_to_the_newest_stored_block_without_a_node() {
        let (root, mut runs, _) = demo("explain-forward", 12);
        let lake = root.join("lake");
        let run = &mut runs[1];
        run.config.window.as_mut().unwrap().to = "open".into();
        // No node is asked: the store is read as it stands.
        let (context, out, trace) = replay(run, &lake, "ethereum").unwrap();
        assert_eq!(context.window_to, "2026-01-12", "the newest stored day");
        assert!(!trace.items.is_empty());
        let newest = trace.items.iter().map(|item| item.times().1).max().unwrap();
        assert_eq!(Day::of_time(newest).to_string(), "2026-01-12");
        assert!(!out.campaigns.is_empty());
        // A folder that holds no store is refused, and not created.
        let nowhere = root.join("no-lake");
        let refused = replay(run, &nowhere, "ethereum").unwrap_err().to_string();
        assert!(refused.contains("--data-dir"), "{refused}");
        assert!(!nowhere.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
