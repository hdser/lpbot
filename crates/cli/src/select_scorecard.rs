//! `lpbot select scorecard`: a family's runs on the table every family is
//! read with (`docs/PIPELINE.md`, "One scorecard"; build B1).
//!
//! The runs are grouped by their capital and by the gas they were charged,
//! and each group is one line: the result, what it is made of (fees, gas,
//! what price and swaps took, and of that the part a hedge would have
//! offset), how concentrated it is, and its parts by period. The
//! benchmarks the result tables hold (the other token, half of each) are
//! worked out over the same days; one they do not hold is given on the
//! command line. With `--lend`, lending is worked out too, from the stored
//! index of a lending market: what it paid alone, and what each line makes
//! with its capital lent while no campaign is open (`select_lending`).
//! Everything is read from the stored result tables, and nothing here
//! decides anything: the ladder does that.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{anyhow, bail, Context, Result};
use lpbot_data::day::Day;
use lpbot_sim::tables::{read_table, table_path, Table};

use crate::select_cmd::{cell_float, cell_text, floats, sweep_parts};
use crate::select_lending::{lend_card, lend_text, LendArgs, LendCard, Span};

/// One run with what the scorecard reads of it. Amounts are in the run's
/// value token.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreRun {
    pub run_id: String,
    pub experiment: String,
    pub pool: String,
    pub value_token: String,
    pub window_from: String,
    pub window_to: String,
    pub capital_usd: f64,
    /// What gas it was charged: `as paid` for each block's own price, or
    /// the fixed price, such as `0.9 gwei`.
    pub gas: String,
    /// The gas it charges to open, to close and for a swap
    /// (`costs.gas_units`), where its stored config says all three.
    pub gas_units: Option<[u64; 3]>,
    pub start_capital: f64,
    pub result_pct: f64,
    pub fees: f64,
    pub gas_paid: f64,
    pub max_drawdown_pct: f64,
    /// By time: the equity, and the price of the value token in the other
    /// token.
    pub line: Vec<(u64, f64, f64)>,
    /// Each campaign's result, with its `delta_hedge_pnl` where the run
    /// has the column.
    pub campaigns: Vec<(f64, Option<f64>)>,
    /// The block of each point of `line`; 0 where the series has none.
    pub blocks: Vec<u64>,
    /// Each campaign's times, blocks and result, where its row has them.
    pub spans: Vec<Span>,
    pub gas_basis: GasBasis,
}

/// What a run was charged for gas, as its row of the runs table says:
/// enough to charge something else, such as lending, the same way.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GasBasis {
    /// Each block's own price (`costs.gas: chain`), not one price.
    pub from_chain: bool,
    /// The one price, in gwei (`costs.gas_price_gwei`).
    pub price_gwei: Option<f64>,
    /// The priority fee in gwei when the config sets a number; `None` is
    /// the median of recent blocks.
    pub tip_gwei: Option<f64>,
    /// Dollars one ETH is taken to be worth in a pool without WETH
    /// (`costs.eth_price_usd`).
    pub eth_price_usd: Option<f64>,
    /// Dollars one value token was worth when the run started.
    pub usd_per_value: Option<f64>,
}

/// The gas basis of a run, from its row of the runs table.
fn gas_basis(runs: &Table) -> GasBasis {
    let costs = stored_costs(runs);
    let number = |key: &str| {
        costs
            .as_ref()
            .and_then(|costs| costs.get(key))
            .and_then(serde_yaml::Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
    };
    GasBasis {
        from_chain: cell_text(runs, "gas_prices").as_deref() == Some("chain"),
        price_gwei: number("gas_price_gwei"),
        tip_gwei: number("priority_fee_gwei"),
        eth_price_usd: number("eth_price_usd"),
        usd_per_value: cell_float(runs, "start_usd")
            .zip(cell_float(runs, "start_capital"))
            .filter(|(usd, capital)| usd.is_finite() && *capital > 0.0)
            .map(|(usd, capital)| usd / capital),
    }
}

/// The `costs` of a run's stored config, from its row of the runs table.
fn stored_costs(runs: &Table) -> Option<serde_yaml::Value> {
    cell_text(runs, "config_yaml")
        .and_then(|yaml| serde_yaml::from_str::<serde_yaml::Value>(&yaml).ok())
        .and_then(|config| config.get("costs").cloned())
}

/// The gas price a run was charged, from its row of the runs table.
fn gas_label(runs: &Table) -> String {
    if cell_text(runs, "gas_prices").as_deref() == Some("chain") {
        return "as paid".to_string();
    }
    let fixed = stored_costs(runs).and_then(|costs| {
        costs
            .get("gas_price_gwei")
            .and_then(serde_yaml::Value::as_f64)
    });
    match fixed {
        Some(gwei) => format!("{gwei} gwei"),
        None => "fixed".to_string(),
    }
}

/// The gas a run charges to open, to close and for a swap, from its row
/// of the runs table. `None` unless its stored config says all three: what
/// the engine takes for a missing one is not the scorecard's to guess.
fn gas_units(runs: &Table) -> Option<[u64; 3]> {
    let costs = stored_costs(runs)?;
    let units = costs.get("gas_units")?;
    let of = |action: &str| {
        units
            .get(action)
            .and_then(serde_yaml::Value::as_f64)
            .filter(|gas| gas.is_finite() && *gas >= 0.0)
            .map(|gas| gas as u64)
    };
    Some([of("open")?, of("close")?, of("swap")?])
}

/// A `--where` argument, `<setting>=<value>`.
pub fn parse_setting(text: &str) -> Result<(String, String)> {
    match text.split_once('=') {
        Some((setting, value)) if !setting.trim().is_empty() => {
            Ok((setting.trim().to_string(), value.trim().to_string()))
        }
        _ => bail!(
            "`{text}` is not <setting>=<value>, such as exit.max_loss_pct=5: write a swept \
             setting as the runs table's `sweep` column names it"
        ),
    }
}

/// The runs under `results` whose experiment starts with one of
/// `experiments` (any experiment when none is given) and whose sweep holds
/// every one of `settings`.
pub fn read_runs(
    results: &[PathBuf],
    experiments: &[String],
    settings: &[(String, String)],
) -> Result<Vec<ScoreRun>> {
    let mut runs = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for folder in results {
        let entries = std::fs::read_dir(folder.join("runs")).with_context(|| {
            format!(
                "{} holds no runs; `lpbot run <experiment> --results-dir {}` writes them",
                folder.join("runs").display(),
                folder.display()
            )
        })?;
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.extension().is_some_and(|e| e == "parquet"))
            .collect();
        paths.sort();
        for path in paths {
            let table = read_table(&path)?;
            let text = |name: &str| {
                cell_text(&table, name).ok_or_else(|| anyhow!("{} has no `{name}`", path.display()))
            };
            let float = |name: &str| {
                cell_float(&table, name)
                    .ok_or_else(|| anyhow!("{} has no `{name}`", path.display()))
            };
            let experiment = text("experiment")?;
            seen.insert(experiment.clone());
            if !experiments.is_empty() && !experiments.iter().any(|e| experiment.starts_with(e)) {
                continue;
            }
            let sweep = cell_text(&table, "sweep").unwrap_or_default();
            let swept = sweep_parts(&sweep);
            if !settings
                .iter()
                .all(|(setting, value)| swept.contains(&(setting.as_str(), value.as_str())))
            {
                continue;
            }
            let run_id = text("run_id")?;
            let series = read_table(&table_path(folder, "series", &run_id))?;
            let series_blocks = floats(&series, "block");
            let mut line: Vec<(u64, f64, f64)> = Vec::new();
            let mut blocks: Vec<u64> = Vec::new();
            for (row, ((time, equity), price)) in floats(&series, "time")
                .into_iter()
                .zip(floats(&series, "equity"))
                .zip(floats(&series, "price"))
                .enumerate()
            {
                let (Some(time), Some(equity), Some(price)) = (time, equity, price) else {
                    continue;
                };
                line.push((time as u64, equity, price));
                blocks.push(
                    series_blocks
                        .get(row)
                        .copied()
                        .flatten()
                        .map_or(0, |block| block as u64),
                );
            }
            let campaigns_path = table_path(folder, "campaigns", &run_id);
            let (campaigns, spans) = if campaigns_path.exists() {
                let campaigns = read_table(&campaigns_path)?;
                let hedges = floats(&campaigns, "delta_hedge_pnl");
                let results = floats(&campaigns, "result");
                let column = |name: &str| floats(&campaigns, name);
                let (opened, closed) = (column("opened_time"), column("closed_time"));
                let (opened_block, closed_block) = (column("opened_block"), column("closed_block"));
                let at = |column: &[Option<f64>], row: usize| {
                    column.get(row).copied().flatten().map(|v| v as u64)
                };
                let spans = (0..results.len())
                    .filter_map(|row| {
                        Some(Span {
                            opened: at(&opened, row)?,
                            closed: at(&closed, row)?,
                            opened_block: at(&opened_block, row)?,
                            closed_block: at(&closed_block, row)?,
                            result: results[row]?,
                        })
                    })
                    .collect();
                let campaigns = results
                    .into_iter()
                    .enumerate()
                    .filter_map(|(row, result)| Some((result?, hedges.get(row).copied().flatten())))
                    .collect();
                (campaigns, spans)
            } else {
                (Vec::new(), Vec::new())
            };
            runs.push(ScoreRun {
                experiment,
                pool: text("pool")?,
                value_token: text("value_token")?,
                window_from: text("window_from")?,
                window_to: text("window_to")?,
                capital_usd: float("capital_usd")?,
                gas: gas_label(&table),
                gas_units: gas_units(&table),
                start_capital: float("start_capital")?,
                result_pct: float("result_pct")?,
                fees: float("fees")?,
                gas_paid: float("gas")?,
                max_drawdown_pct: float("max_drawdown_pct")?,
                gas_basis: gas_basis(&table),
                line,
                campaigns,
                blocks,
                spans,
                run_id,
            });
        }
    }
    if runs.is_empty() {
        let folders: Vec<String> = results.iter().map(|f| f.display().to_string()).collect();
        let mut wanted = String::new();
        if !experiments.is_empty() {
            let _ = write!(
                wanted,
                " of an experiment starting with {}",
                experiments.join(" or ")
            );
        }
        for (setting, value) in settings {
            let _ = write!(wanted, " with {setting}={value}");
        }
        let found: Vec<&str> = seen.iter().map(String::as_str).take(12).collect();
        bail!(
            "no runs under {}{wanted}. Experiments there: {}",
            folders.join(", "),
            if found.is_empty() {
                "none".to_string()
            } else {
                found.join(", ")
            }
        );
    }
    Ok(runs)
}

/// The value of `line` at `time`: its last point at or before it.
fn value_at(line: &[(u64, f64)], time: u64) -> Option<f64> {
    let after = line.partition_point(|point| point.0 <= time);
    line.get(after.checked_sub(1)?).map(|point| point.1)
}

/// The change of `line`, in percent, over each period the `splits` cut
/// its span into: one more period than there are splits. A period the
/// line does not cover from end to end is `None`.
pub fn period_changes(line: &[(u64, f64)], splits: &[u64]) -> Vec<Option<f64>> {
    let (Some(first), Some(last)) = (line.first(), line.last()) else {
        return vec![None; splits.len() + 1];
    };
    let mut edges = Vec::with_capacity(splits.len() + 2);
    edges.push(first.0);
    edges.extend_from_slice(splits);
    edges.push(last.0);
    edges
        .windows(2)
        .map(|edge| {
            let (from, to) = (edge[0], edge[1]);
            if from < first.0 || to > last.0 || from >= to {
                return None;
            }
            let (start, end) = (value_at(line, from)?, value_at(line, to)?);
            if start == 0.0 {
                return None;
            }
            Some(100.0 * (end / start - 1.0))
        })
        .collect()
}

/// The average of the values there are; `None` when there is none.
pub(crate) fn mean(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values
        .into_iter()
        .fold((0.0, 0usize), |(sum, count), value| {
            (sum + value, count + 1)
        });
    if count == 0 {
        return None;
    }
    Some(sum / count as f64)
}

/// The runs of one capital charged one gas, as one line. Figures are in
/// percent of the starting capital, averaged over the runs unless said
/// otherwise.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoreLine {
    pub capital_usd: f64,
    pub gas: String,
    pub runs: usize,
    pub result: f64,
    /// Runs that ended above zero.
    pub above_zero: usize,
    pub fees: f64,
    pub gas_cost: f64,
    /// What price and swaps did: the result without fees and gas.
    pub price: f64,
    /// The part of `price` a short of the other token the position held
    /// would have offset. `None` when a run has no `delta_hedge_pnl`.
    pub direction: Option<f64>,
    /// The result without `direction`, the hedge costing nothing.
    pub hedged: Option<f64>,
    pub campaigns: f64,
    pub drawdown: f64,
    /// The worst drawdown of any run.
    pub worst_drawdown: f64,
    /// The worst single campaign of any run.
    pub worst_campaign: Option<f64>,
    /// What each run's three best campaigns made.
    pub best_three: f64,
    pub periods: Vec<Option<f64>>,
}

/// One line for `runs`, which share a capital and a gas, named `gas`.
fn score_line(runs: &[&ScoreRun], gas: &str, splits: &[u64]) -> ScoreLine {
    let count = runs.len().max(1) as f64;
    let of_capital = |run: &ScoreRun, amount: f64| 100.0 * amount / run.start_capital;
    let average =
        |of: &dyn Fn(&ScoreRun) -> f64| runs.iter().map(|run| of(run)).sum::<f64>() / count;
    let result = average(&|run| run.result_pct);
    let fees = average(&|run| of_capital(run, run.fees));
    let gas_cost = average(&|run| of_capital(run, run.gas_paid));
    let hedge_of = |run: &ScoreRun| -> Option<f64> {
        run.campaigns
            .iter()
            .map(|campaign| campaign.1)
            .sum::<Option<f64>>()
            .map(|hedge| of_capital(run, hedge))
    };
    let hedges: Option<Vec<f64>> = runs.iter().map(|run| hedge_of(run)).collect();
    let direction = hedges.map(|hedges| -hedges.iter().sum::<f64>() / count);
    let best_three = average(&|run| {
        let mut results: Vec<f64> = run.campaigns.iter().map(|campaign| campaign.0).collect();
        results.sort_by(|a, b| b.total_cmp(a));
        of_capital(run, results.iter().take(3).sum())
    });
    let worst_campaign = runs
        .iter()
        .flat_map(|run| {
            run.campaigns
                .iter()
                .map(|campaign| of_capital(run, campaign.0))
        })
        .min_by(f64::total_cmp);
    let by_run: Vec<Vec<Option<f64>>> = runs
        .iter()
        .map(|run| {
            let equity: Vec<(u64, f64)> = run.line.iter().map(|p| (p.0, p.1)).collect();
            period_changes(&equity, splits)
        })
        .collect();
    let periods = (0..=splits.len())
        .map(|period| mean(by_run.iter().filter_map(|changes| changes[period])))
        .collect();
    ScoreLine {
        capital_usd: runs.first().map_or(f64::NAN, |run| run.capital_usd),
        gas: gas.to_string(),
        runs: runs.len(),
        result,
        above_zero: runs.iter().filter(|run| run.result_pct > 0.0).count(),
        fees,
        gas_cost,
        price: result - fees + gas_cost,
        direction,
        hedged: direction.map(|direction| result - direction),
        campaigns: average(&|run| run.campaigns.len() as f64),
        drawdown: average(&|run| run.max_drawdown_pct),
        worst_drawdown: runs
            .iter()
            .map(|run| run.max_drawdown_pct)
            .fold(0.0, f64::max),
        worst_campaign,
        best_three,
        periods,
    }
}

/// A benchmark over the runs' days, in percent.
#[derive(Debug, Clone, PartialEq)]
pub struct Benchmark {
    pub name: String,
    pub whole: Option<f64>,
    pub periods: Vec<Option<f64>>,
}

/// A `--benchmark` argument: `<name>=<percent>`, then a percent for each
/// period, separated by commas.
pub fn parse_benchmark(text: &str, periods: usize) -> Result<Benchmark> {
    let wrong = || {
        anyhow!(
            "`{text}` is not <name>=<percent>[,<percent of each period>...], such as \
             \"Lending USDC=19.2,12.4,1.3,4.7\""
        )
    };
    let (name, figures) = text.rsplit_once('=').ok_or_else(wrong)?;
    let figures: Vec<f64> = figures
        .split(',')
        .map(|figure| figure.trim().trim_end_matches('%').parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| wrong())?;
    if name.trim().is_empty() || figures.is_empty() {
        return Err(wrong());
    }
    if figures.len() > 1 && figures.len() != periods + 1 {
        bail!(
            "`{text}` gives {} period(s) and the scorecard has {periods}: give the whole, then \
             one figure for each period, or the whole alone",
            figures.len() - 1
        );
    }
    let mut by_period: Vec<Option<f64>> = figures[1..].iter().copied().map(Some).collect();
    by_period.resize(periods, None);
    Ok(Benchmark {
        name: name.trim().to_string(),
        whole: Some(figures[0]),
        periods: by_period,
    })
}

/// A pool, its value token, and a window's first and last day.
type PoolAndWindow<'a> = (&'a str, &'a str, &'a str, &'a str);

/// Holding the other token, and half of each, over the days of the runs:
/// one line a pool and window, averaged. Holding the value token is zero
/// by definition, since every result is counted in it.
fn held_benchmarks(runs: &[ScoreRun], splits: &[u64]) -> Vec<Benchmark> {
    let mut lines: BTreeMap<PoolAndWindow, Vec<(u64, f64)>> = BTreeMap::new();
    for run in runs {
        let key = (
            run.pool.as_str(),
            run.value_token.as_str(),
            run.window_from.as_str(),
            run.window_to.as_str(),
        );
        // The other token's worth in the value token is one over the price.
        let line: Vec<(u64, f64)> = run
            .line
            .iter()
            .filter(|point| point.2 > 0.0 && point.2.is_finite())
            .map(|point| (point.0, 1.0 / point.2))
            .collect();
        let known = lines.entry(key).or_default();
        if line.len() > known.len() {
            *known = line;
        }
    }
    let whole: Vec<Option<f64>> = lines
        .values()
        .map(|line| period_changes(line, &[])[0])
        .collect();
    let by_line: Vec<Vec<Option<f64>>> = lines
        .values()
        .map(|line| period_changes(line, splits))
        .collect();
    let other_whole = mean(whole.iter().flatten().copied());
    let other_periods: Vec<Option<f64>> = (0..=splits.len())
        .map(|period| mean(by_line.iter().filter_map(|changes| changes[period])))
        .collect();
    let pools = lines.len();
    let name = if pools > 1 {
        format!("Holding the other token (average of {pools} pools)")
    } else {
        "Holding the other token".to_string()
    };
    vec![
        Benchmark {
            name,
            whole: other_whole,
            periods: if splits.is_empty() {
                Vec::new()
            } else {
                other_periods.clone()
            },
        },
        Benchmark {
            name: "Half of each".to_string(),
            whole: other_whole.map(|change| change / 2.0),
            periods: if splits.is_empty() {
                Vec::new()
            } else {
                other_periods
                    .iter()
                    .map(|change| change.map(|c| c / 2.0))
                    .collect()
            },
        },
    ]
}

/// The random-entry twins of one capital and gas, run by run, in percent.
#[derive(Debug, Clone, PartialEq)]
pub struct TwinLine {
    pub capital_usd: f64,
    pub gas: String,
    pub runs: usize,
    pub average: f64,
    pub median: f64,
    pub best: f64,
    /// The family's result at the same capital and gas, and how many twin
    /// runs made at least that. `None` when the family has no such line.
    pub family: Option<(f64, usize)>,
}

/// A round trip's gas: an open, a close and one swap.
fn round_trip(units: [u64; 3]) -> u64 {
    units.iter().sum()
}

/// The capital and gas a run is grouped by. Capitals are whole dollars in
/// every experiment, so a cent apart is the same capital. With `mixed`,
/// the runs on the card do not all charge an action the same gas, and a
/// run's gas also says its round trip: runs that pay differently for the
/// same campaign are never one line.
pub(crate) fn group_of(run: &ScoreRun, mixed: bool) -> (i64, String) {
    let capital = if run.capital_usd.is_finite() {
        run.capital_usd.round() as i64
    } else {
        i64::MIN
    };
    let gas = match (mixed, run.gas_units) {
        (false, _) => run.gas.clone(),
        (true, Some(units)) => {
            format!("{}, {} a round trip", run.gas, grouped(round_trip(units)))
        }
        (true, None) => format!("{}, units not stored", run.gas),
    };
    (capital, gas)
}

/// The twins' runs by capital and gas, each group against the family's
/// line of the same two.
fn twin_lines(
    twins: &[ScoreRun],
    lines: &BTreeMap<(i64, String), ScoreLine>,
    mixed: bool,
) -> Vec<TwinLine> {
    let mut groups: BTreeMap<(i64, String), Vec<&ScoreRun>> = BTreeMap::new();
    for twin in twins {
        groups.entry(group_of(twin, mixed)).or_default().push(twin);
    }
    groups
        .iter()
        .map(|(group, runs)| {
            let mut results: Vec<f64> = runs.iter().map(|run| run.result_pct).collect();
            results.sort_by(f64::total_cmp);
            let middle = results.len() / 2;
            let median = if results.len().is_multiple_of(2) {
                (results[middle - 1] + results[middle]) / 2.0
            } else {
                results[middle]
            };
            TwinLine {
                capital_usd: runs[0].capital_usd,
                gas: group.1.clone(),
                runs: runs.len(),
                average: results.iter().sum::<f64>() / results.len() as f64,
                median,
                best: results[results.len() - 1],
                family: lines.get(group).map(|line| {
                    (
                        line.result,
                        results
                            .iter()
                            .filter(|result| **result >= line.result)
                            .count(),
                    )
                }),
            }
        })
        .collect()
}

/// What the runs and the twins charge to open, to close and for a swap:
/// one entry when they all charge the same. With more than one, a line's
/// gas also says its round trip (`group_of`).
pub(crate) fn gas_unit_kinds(runs: &[ScoreRun], twins: &[ScoreRun]) -> Vec<Option<[u64; 3]>> {
    runs.iter()
        .chain(twins)
        .map(|run| run.gas_units)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// A family's scorecard, worked out.
#[derive(Debug, Clone, PartialEq)]
pub struct Scorecard {
    pub family: String,
    pub runs: usize,
    pub experiments: Vec<String>,
    pub pools: Vec<String>,
    pub value_tokens: Vec<String>,
    /// The earliest first day and the latest last day of the runs.
    pub from: String,
    pub to: String,
    /// The days the periods are cut at.
    pub splits: Vec<Day>,
    /// What the runs and the twins charge to open, to close and for a
    /// swap: one entry when they all charge the same, and `None` for runs
    /// whose stored config does not say.
    pub gas_units: Vec<Option<[u64; 3]>>,
    pub lines: Vec<ScoreLine>,
    pub benchmarks: Vec<Benchmark>,
    pub twins: Vec<TwinLine>,
    /// The lines with their capital lent while no campaign is open, when
    /// it was asked for (`--lend`).
    pub lending: Option<LendCard>,
}

/// The scorecard of `runs`: one line for each capital and gas, in that
/// order, the benchmarks over the same days, the held ones first, and
/// the family's random-entry `twins` by the same capital and gas. Where
/// the runs and twins do not all charge an action the same gas, a line's
/// gas is its price and its round trip.
pub fn scorecard(
    family: &str,
    runs: &[ScoreRun],
    twins: &[ScoreRun],
    splits: &[Day],
    given: Vec<Benchmark>,
) -> Scorecard {
    let mut splits: Vec<Day> = splits.to_vec();
    splits.sort();
    splits.dedup();
    let cuts: Vec<u64> = splits.iter().map(|day| day.start()).collect();
    let gas_units = gas_unit_kinds(runs, twins);
    let mixed = gas_units.len() > 1;
    let mut groups: BTreeMap<(i64, String), Vec<&ScoreRun>> = BTreeMap::new();
    for run in runs {
        groups.entry(group_of(run, mixed)).or_default().push(run);
    }
    let lines: BTreeMap<(i64, String), ScoreLine> = groups
        .iter()
        .map(|(group, runs)| (group.clone(), score_line(runs, &group.1, &cuts)))
        .collect();
    let distinct = |of: &dyn Fn(&ScoreRun) -> String| -> Vec<String> {
        runs.iter()
            .map(of)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };
    let mut benchmarks = held_benchmarks(runs, &cuts);
    benchmarks.extend(given);
    Scorecard {
        family: family.to_string(),
        runs: runs.len(),
        experiments: distinct(&|run| run.experiment.clone()),
        pools: distinct(&|run| run.pool.clone()),
        value_tokens: distinct(&|run| run.value_token.clone()),
        from: runs
            .iter()
            .map(|run| run.window_from.clone())
            .min()
            .unwrap_or_default(),
        to: if runs.iter().any(|run| run.window_to == "open") {
            "open".to_string()
        } else {
            runs.iter()
                .map(|run| run.window_to.clone())
                .max()
                .unwrap_or_default()
        },
        twins: twin_lines(twins, &lines, mixed),
        lines: lines.into_values().collect(),
        benchmarks,
        splits,
        gas_units,
        lending: None,
    }
}

/// What each period is called: its first day to its last.
pub(crate) fn period_names(card: &Scorecard) -> Vec<String> {
    let mut starts = vec![card.from.clone()];
    starts.extend(card.splits.iter().map(Day::to_string));
    let mut ends: Vec<String> = card
        .splits
        .iter()
        .map(|day| day.minus(1).to_string())
        .collect();
    ends.push(card.to.clone());
    starts
        .iter()
        .zip(&ends)
        .map(|(start, end)| {
            if end == "open" {
                format!("From {start}")
            } else {
                format!("{start} to {end}")
            }
        })
        .collect()
}

/// `value` to one decimal, a half rounded away from zero and never a
/// negative zero.
fn tenth(value: f64) -> f64 {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

/// A change in percent with its sign; zero has none.
pub(crate) fn signed(value: f64) -> String {
    let value = tenth(value);
    if value == 0.0 {
        "0.0%".to_string()
    } else {
        format!("{value:+.1}%")
    }
}

/// A share in percent, which has no sign to show.
pub(crate) fn share(value: f64) -> String {
    format!("{:.1}%", tenth(value))
}

pub(crate) fn signed_or_empty(value: Option<f64>) -> String {
    value.map(signed).unwrap_or_default()
}

/// A whole number with its thousands apart: `1,660,000`.
pub(crate) fn grouped(whole: u64) -> String {
    let digits = whole.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

pub(crate) fn dollars(capital: f64) -> String {
    if !capital.is_finite() {
        return "unknown".to_string();
    }
    format!("${}", grouped(capital.round().abs() as u64))
}

/// The line that says what gas the runs charge an action, or that they
/// differ. Empty when no stored config says.
fn gas_units_text(units: &[Option<[u64; 3]>]) -> String {
    match units {
        [Some(units)] => format!(
            "Gas charged: {} to open, {} to close and {} for a swap, so {} a round trip with \
             one swap.\n",
            grouped(units[0]),
            grouped(units[1]),
            grouped(units[2]),
            grouped(round_trip(*units))
        ),
        [] | [None] => String::new(),
        _ => "The runs do not all charge the same gas for an action, so each line's gas also \
              says its round trip: an open, a close and one swap. Runs that differ in it are \
              never one line.\n"
            .to_string(),
    }
}

/// A table in Markdown, its columns padded so it also reads in a
/// terminal. The first `left` columns are text; the rest are figures.
pub(crate) fn markdown(header: &[String], rows: &[Vec<String>], left: usize) -> String {
    let width = |column: usize| {
        rows.iter()
            .map(|row| row[column].chars().count())
            .chain([header[column].chars().count(), 3])
            .max()
            .unwrap_or(3)
    };
    let widths: Vec<usize> = (0..header.len()).map(width).collect();
    let pad = |text: &str, column: usize| {
        let gap = " ".repeat(widths[column] - text.chars().count());
        if column < left {
            format!("{text}{gap}")
        } else {
            format!("{gap}{text}")
        }
    };
    let line = |cells: &[String]| {
        let padded: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(column, cell)| pad(cell, column))
            .collect();
        format!("| {} |\n", padded.join(" | "))
    };
    let mut text = line(header);
    let rule: Vec<String> = widths
        .iter()
        .enumerate()
        .map(|(column, width)| {
            if column < left {
                "-".repeat(*width)
            } else {
                format!("{}:", "-".repeat(width - 1))
            }
        })
        .collect();
    let _ = writeln!(text, "| {} |", rule.join(" | "));
    for row in rows {
        text.push_str(&line(row));
    }
    text
}

/// The scorecard as text: Markdown tables under a few lines that say
/// what the columns are.
pub fn scorecard_text(card: &Scorecard) -> String {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "Scorecard of {}: {} run(s) of {}; {}; value token {}; {} to {}.",
        card.family,
        card.runs,
        card.experiments.join(", "),
        card.pools.join(", "),
        card.value_tokens.join(" and "),
        card.from,
        card.to
    );
    text.push_str(&gas_units_text(&card.gas_units));
    let _ = writeln!(
        text,
        "\nIn percent of the starting capital, in the value token, averaged over the runs of a \
         line. Price is what price and swaps did: the result without fees and gas. Direction is \
         the part of it a short of the other token the position held would have offset \
         (`delta_hedge_pnl` with its sign turned), and hedged is the result without that part, \
         the hedge costing nothing. Best three is what each run's three best campaigns made. \
         Worst campaign and worst drawdown are the worst of any run.\n"
    );
    let header: Vec<String> = [
        "Capital",
        "Gas",
        "Runs",
        "Result",
        "Above zero",
        "Fees",
        "Gas cost",
        "Price",
        "Direction",
        "Hedged",
        "Campaigns",
        "Best three",
        "Worst campaign",
        "Drawdown",
        "Worst drawdown",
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
                format!("{} of {}", line.above_zero, line.runs),
                share(line.fees),
                share(line.gas_cost),
                signed(line.price),
                signed_or_empty(line.direction),
                signed_or_empty(line.hedged),
                format!("{:.1}", tenth(line.campaigns)),
                signed(line.best_three),
                signed_or_empty(line.worst_campaign),
                share(line.drawdown),
                share(line.worst_drawdown),
            ]
        })
        .collect();
    text.push_str(&markdown(&header, &rows, 2));
    let names = period_names(card);
    if !card.splits.is_empty() {
        let _ = writeln!(text, "\nBy period, the result:\n");
        let mut header = vec!["Capital".to_string(), "Gas".to_string()];
        header.extend(names.iter().cloned());
        let rows: Vec<Vec<String>> = card
            .lines
            .iter()
            .map(|line| {
                let mut row = vec![dollars(line.capital_usd), line.gas.clone()];
                row.extend(line.periods.iter().map(|change| signed_or_empty(*change)));
                row
            })
            .collect();
        text.push_str(&markdown(&header, &rows, 2));
    }
    let _ = writeln!(
        text,
        "\nOver the same days (holding the value token is 0% by definition):\n"
    );
    let mut header = vec!["Benchmark".to_string(), "Whole".to_string()];
    if !card.splits.is_empty() {
        header.extend(names.iter().cloned());
    }
    let rows: Vec<Vec<String>> = card
        .benchmarks
        .iter()
        .map(|benchmark| {
            let mut row = vec![benchmark.name.clone(), signed_or_empty(benchmark.whole)];
            if !card.splits.is_empty() {
                let mut periods = benchmark.periods.clone();
                periods.resize(names.len(), None);
                row.extend(periods.iter().map(|change| signed_or_empty(*change)));
            }
            row
        })
        .collect();
    text.push_str(&markdown(&header, &rows, 1));
    if let Some(lending) = &card.lending {
        text.push_str(&lend_text(lending, &names, !card.splits.is_empty()));
    }
    if !card.twins.is_empty() {
        let _ = writeln!(
            text,
            "\nIts random-entry twins, run by run, against the family's line of the same capital \
             and gas (a twin is one run and the family's result an average, so a twin's result \
             spreads wider):\n"
        );
        let header: Vec<String> = [
            "Capital",
            "Gas",
            "Twins",
            "Average",
            "Median",
            "Best",
            "The family",
            "Twins at least as good",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect();
        let rows: Vec<Vec<String>> = card
            .twins
            .iter()
            .map(|twin| {
                vec![
                    dollars(twin.capital_usd),
                    twin.gas.clone(),
                    twin.runs.to_string(),
                    signed(twin.average),
                    signed(twin.median),
                    signed(twin.best),
                    signed_or_empty(twin.family.map(|family| family.0)),
                    twin.family
                        .map(|family| format!("{} of {}", family.1, twin.runs))
                        .unwrap_or_default(),
                ]
            })
            .collect();
        text.push_str(&markdown(&header, &rows, 2));
    }
    text
}

/// What `lpbot select scorecard` is asked for.
pub struct ScorecardArgs<'a> {
    pub family: &'a str,
    pub results: &'a [PathBuf],
    pub experiments: &'a [String],
    /// `<setting>=<value>` each.
    pub settings: &'a [String],
    /// Days, as YYYY-MM-DD.
    pub splits: &'a [String],
    /// `<name>=<percent>[,<percent>...]` each.
    pub benchmarks: &'a [String],
    /// What the names of the experiments of its random-entry twins start
    /// with.
    pub twins: &'a [String],
    /// Count the capital as lent while no campaign is open, and how.
    pub lend: Option<LendArgs<'a>>,
}

/// Reads the runs, works the scorecard out and returns its text.
pub fn scorecard_report(args: &ScorecardArgs) -> Result<String> {
    let settings: Vec<(String, String)> = args
        .settings
        .iter()
        .map(|text| parse_setting(text))
        .collect::<Result<_>>()?;
    let mut splits: Vec<Day> = args
        .splits
        .iter()
        .map(|text| {
            text.parse::<Day>().map_err(|_| {
                anyhow!("--split takes a day as YYYY-MM-DD, the first of a period: got `{text}`")
            })
        })
        .collect::<Result<_>>()?;
    splits.sort();
    splits.dedup();
    let given: Vec<Benchmark> = args
        .benchmarks
        .iter()
        .map(|text| parse_benchmark(text, splits.len() + 1))
        .collect::<Result<_>>()?;
    let runs = read_runs(args.results, args.experiments, &settings)?;
    // Twins are named by experiment alone: their sweeps are seeds and
    // rates, not the family's settings.
    let twins = if args.twins.is_empty() {
        Vec::new()
    } else {
        read_runs(args.results, args.twins, &[])?
    };
    let mut card = scorecard(args.family, &runs, &twins, &splits, given);
    if let Some(lend) = &args.lend {
        let lending = lend_card(lend, &runs, &twins, &splits)?;
        // Lending alone, before gas, with the other benchmarks; a figure
        // given by hand under the same name stays beside it.
        let at = card
            .benchmarks
            .iter()
            .position(|benchmark| {
                !benchmark.name.starts_with("Hold") && benchmark.name != "Half of each"
            })
            .unwrap_or(card.benchmarks.len());
        for (offset, benchmark) in lending.benchmarks.iter().enumerate() {
            card.benchmarks.insert(at + offset, benchmark.clone());
        }
        card.lending = Some(lending);
    }
    Ok(scorecard_text(&card))
}

#[cfg(test)]
#[path = "select_scorecard_tests.rs"]
mod tests;
