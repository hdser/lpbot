//! Families on the ladder: what `lpbot select ladder` does on a track that
//! names `families` (`docs/DESIGN.md`, "From a backtest to real positions").
//!
//! The runs of one rule are neighbouring settings on pools that share one
//! ETH price, so they are one candidate, not many. A family is judged on
//! the equal-weight average of all its runs, those that never traded
//! included; it is dropped when it loses and parked when it never trades;
//! families that are the same bet share one allocation; and the joint line
//! shows what the track and each bet have done together. Everything is
//! worked out again from the result tables each time: the ladder keeps no
//! memory, so a family stays dropped or parked only while its rule still
//! holds.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use lpbot_data::day::Day;
use lpbot_sim::tables::{read_table, table_path};
use serde::{Deserialize, Serialize};

use crate::select_cmd::{
    cell_float, floats, read_candidates, shares, Allocation, Candidate, Line, Standing, Track,
    TrackPlan, DAY,
};

/// How a family must compare with its random-entry twins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BeatTwins {
    /// Above the median result of its twin runs over the same days.
    Median,
}

/// A family's gates as a ladder file writes them: under `family_gates` for
/// every family, and under a family's own `gates` where it differs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FamilyGatesGiven {
    pub min_days: Option<f64>,
    pub min_campaigns: Option<i64>,
    pub min_result_pct: Option<f64>,
    pub max_drawdown_pct: Option<f64>,
    pub beat_twins: Option<BeatTwins>,
    pub drop_below_pct: Option<f64>,
    pub drop_negative_after_campaigns: Option<i64>,
    pub park_after_days: Option<f64>,
    pub park_below_campaigns: Option<i64>,
}

impl FamilyGatesGiven {
    /// These gates, and `defaults` where one is left out.
    pub fn or(self, defaults: Self) -> Self {
        Self {
            min_days: self.min_days.or(defaults.min_days),
            min_campaigns: self.min_campaigns.or(defaults.min_campaigns),
            min_result_pct: self.min_result_pct.or(defaults.min_result_pct),
            max_drawdown_pct: self.max_drawdown_pct.or(defaults.max_drawdown_pct),
            beat_twins: self.beat_twins.or(defaults.beat_twins),
            drop_below_pct: self.drop_below_pct.or(defaults.drop_below_pct),
            drop_negative_after_campaigns: self
                .drop_negative_after_campaigns
                .or(defaults.drop_negative_after_campaigns),
            park_after_days: self.park_after_days.or(defaults.park_after_days),
            park_below_campaigns: self.park_below_campaigns.or(defaults.park_below_campaigns),
        }
    }

    /// The gates of the family called `family`, or the ones it lacks. Only
    /// `beat_twins` may be left out: the rest are the owner's to set.
    pub fn resolve(self, family: &str) -> Result<FamilyGates> {
        let mut absent: Vec<&str> = Vec::new();
        macro_rules! given {
            ($field:ident) => {
                self.$field.unwrap_or_else(|| {
                    absent.push(stringify!($field));
                    Default::default()
                })
            };
        }
        let gates = FamilyGates {
            min_days: given!(min_days),
            min_campaigns: given!(min_campaigns),
            min_result_pct: given!(min_result_pct),
            max_drawdown_pct: given!(max_drawdown_pct),
            beat_twins: self.beat_twins,
            drop_below_pct: given!(drop_below_pct),
            drop_negative_after_campaigns: given!(drop_negative_after_campaigns),
            park_after_days: given!(park_after_days),
            park_below_campaigns: given!(park_below_campaigns),
        };
        if !absent.is_empty() {
            bail!(
                "family `{family}` has no {}: a family's gates and drop rules have no defaults; \
                 set {} under `family_gates`, or under the family's own `gates`",
                absent
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                if absent.len() == 1 { "it" } else { "them" }
            );
        }
        let above_zero = |value: f64| value.is_finite() && value > 0.0;
        if !above_zero(gates.min_days) {
            bail!("family `{family}`: min_days must be above 0: no days forward show nothing");
        }
        if !above_zero(gates.max_drawdown_pct) {
            bail!("family `{family}`: max_drawdown_pct must be above 0");
        }
        if !gates.min_result_pct.is_finite() {
            bail!("family `{family}`: min_result_pct must be a number");
        }
        if !(gates.drop_below_pct.is_finite() && gates.drop_below_pct < 0.0) {
            bail!(
                "family `{family}`: drop_below_pct must be below 0: it is the result at which \
                 the family is dropped"
            );
        }
        if !above_zero(gates.park_after_days) {
            bail!("family `{family}`: park_after_days must be above 0");
        }
        if gates.min_campaigns < 0 || gates.park_below_campaigns < 0 {
            bail!("family `{family}`: min_campaigns and park_below_campaigns cannot be below 0");
        }
        if gates.drop_negative_after_campaigns < 1 {
            bail!("family `{family}`: drop_negative_after_campaigns must be 1 or more");
        }
        Ok(gates)
    }
}

/// What a family must show before it may hold real positions, and when it
/// is dropped or parked.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FamilyGates {
    /// Days the family has been forward.
    pub min_days: f64,
    /// Distinct campaigns its runs have opened.
    pub min_campaigns: i64,
    /// Its result over holding the value token, in percent.
    pub min_result_pct: f64,
    /// The worst fall of its equity line from a peak, in percent.
    pub max_drawdown_pct: f64,
    /// Left out: its twins are not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beat_twins: Option<BeatTwins>,
    /// Dropped once its result was below this at any time.
    pub drop_below_pct: f64,
    /// Dropped while its result is below zero with this many campaigns.
    pub drop_negative_after_campaigns: i64,
    /// Parked while it has fewer than `park_below_campaigns` campaigns
    /// after this many days.
    pub park_after_days: f64,
    pub park_below_campaigns: i64,
}

/// A family as a ladder file writes it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FamilyGiven {
    pub name: String,
    #[serde(default)]
    pub bet: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub results: Vec<PathBuf>,
    #[serde(default)]
    pub twins: Vec<PathBuf>,
    #[serde(default)]
    pub gates: FamilyGatesGiven,
}

/// The runs of one rule, judged as one candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Family {
    pub name: String,
    /// Families with the same bet share one allocation.
    pub bet: String,
    /// Days, campaigns and results count only from this day's first second.
    pub since: Option<Day>,
    /// Result folders whose forward runs are the family's runs.
    pub results: Vec<PathBuf>,
    /// Result folders of its random-entry twin runs.
    pub twins: Vec<PathBuf>,
    pub gates: FamilyGates,
}

/// Checks the families of the track called `track` and works out each
/// one's gates over `defaults`, the file's `family_gates`.
pub fn resolve_families(
    track: &str,
    given: Vec<FamilyGiven>,
    defaults: FamilyGatesGiven,
) -> Result<Vec<Family>> {
    let mut families: Vec<Family> = Vec::new();
    for family in given {
        let name = family.name.trim().to_string();
        if name.is_empty() {
            bail!("track `{track}`: a family needs a `name`");
        }
        if families.iter().any(|other| other.name == name) {
            bail!("track `{track}` names the family `{name}` twice");
        }
        let at = format!("track `{track}`, family `{name}`");
        let bet = family
            .bet
            .map(|bet| bet.trim().to_string())
            .filter(|bet| !bet.is_empty())
            .ok_or_else(|| {
                anyhow!(
                    "{at} needs `bet`: families with the same bet share one allocation, and a \
                     family that is a bet of its own says so"
                )
            })?;
        if family.results.is_empty() {
            bail!("{at} needs `results`: the result folders of its forward runs");
        }
        for folder in &family.results {
            if let Some(other) = families.iter().find(|f| f.results.contains(folder)) {
                bail!(
                    "{at}: {} already belongs to the family `{}`; a run is of one family",
                    folder.display(),
                    other.name
                );
            }
            if family.twins.contains(folder) {
                bail!(
                    "{at}: {} is both its results and its twins; a family is not its own twin",
                    folder.display()
                );
            }
        }
        let since = family
            .since
            .map(|text| text.trim().parse::<Day>())
            .transpose()
            .map_err(|error| anyhow!("{at}: since: {error}"))?;
        let gates = family
            .gates
            .or(defaults)
            .resolve(&name)
            .with_context(|| format!("track `{track}`"))?;
        families.push(Family {
            name,
            bet,
            since,
            results: family.results,
            twins: family.twins,
            gates,
        });
    }
    Ok(families)
}

/// A run with what a family reads beyond the candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub candidate: Candidate,
    /// Its starting capital in the value token, where `runs` holds it.
    pub capital: Option<f64>,
    /// When each of its campaigns opened: the time and the block.
    pub openings: Vec<(u64, u64)>,
}

/// Every run written under `results`, with its campaigns.
pub fn read_members(results: &Path) -> Result<Vec<Member>> {
    read_candidates(results, None)?
        .into_iter()
        .map(|candidate| {
            let runs = read_table(&table_path(results, "runs", &candidate.run_id))?;
            let campaigns = read_table(&table_path(results, "campaigns", &candidate.run_id))
                .context(
                    "a family counts its campaigns from this table, which `lpbot run` and \
                     `lpbot paper` write beside `runs`",
                )?;
            let openings = floats(&campaigns, "opened_time")
                .into_iter()
                .zip(floats(&campaigns, "opened_block"))
                .filter_map(|(time, block)| Some((time? as u64, block? as u64)))
                .collect();
            Ok(Member {
                capital: cell_float(&runs, "start_capital")
                    .filter(|capital| capital.is_finite() && *capital > 0.0),
                openings,
                candidate,
            })
        })
        .collect()
}

/// What the result tables hold for one family.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FamilyData {
    /// Its forward runs in the track's value tokens.
    pub runs: Vec<Member>,
    /// Its result folders that hold no runs yet.
    pub empty: Vec<String>,
    /// Its twins' forward runs in the track's value tokens.
    pub twins: Vec<Member>,
    /// Its twins' folders that hold no runs yet.
    pub twins_empty: Vec<String>,
}

/// The forward runs of the track's value tokens under `folders`, and the
/// folders that hold no runs yet.
fn read_folders(track: &Track, folders: &[PathBuf]) -> Result<(Vec<Member>, Vec<String>)> {
    let mut members = Vec::new();
    let mut empty = Vec::new();
    for folder in folders {
        if !folder.join("runs").is_dir() {
            empty.push(folder.display().to_string());
            continue;
        }
        members.extend(
            read_members(folder)
                .with_context(|| format!("track `{}`", track.name))?
                .into_iter()
                .filter(|member| {
                    member.candidate.forward
                        && track.value_tokens.contains(&member.candidate.value_token)
                }),
        );
    }
    Ok((members, empty))
}

/// Reads a family's runs and its twins'.
pub fn read_family(track: &Track, family: &Family) -> Result<FamilyData> {
    let (runs, empty) = read_folders(track, &family.results)?;
    let (twins, twins_empty) = read_folders(track, &family.twins)?;
    Ok(FamilyData {
        runs,
        empty,
        twins,
        twins_empty,
    })
}

/// When a run's window opens: the first second of its `window_from`, or
/// its first row where that is not a date.
fn opens(member: &Member) -> Option<u64> {
    member
        .candidate
        .window_from
        .parse::<Day>()
        .ok()
        .map(Day::start)
        .or_else(|| member.candidate.curve.first().map(|point| point.0))
}

/// The newest row of these runs' series.
fn newest(members: &[Member]) -> Option<u64> {
    members
        .iter()
        .filter_map(|member| member.candidate.curve.last().map(|point| point.0))
        .max()
}

/// A run's equity from `start` on, in percent of its base: its starting
/// capital when its series begins at `start` or later, else its equity at
/// the first row at or after `start` (the engine writes a row at the first
/// block after each boundary of `sim.series_every`, so for the start of a
/// day that row is the day's first). Empty, which reads as flat, when the
/// run has no row from `start` on.
pub fn run_line(member: &Member, start: u64) -> Vec<(u64, f64)> {
    let curve = &member.candidate.curve;
    let first = curve.partition_point(|point| point.0 < start);
    let rows = &curve[first..];
    let base = if first == 0 {
        member.capital.or(rows.first().map(|point| point.1))
    } else {
        rows.first().map(|point| point.1)
    };
    match base {
        Some(base) if base.is_finite() && base > 0.0 => rows
            .iter()
            .map(|&(time, equity)| (time, equity / base * 100.0))
            .collect(),
        _ => Vec::new(),
    }
}

/// A line's level at `time`: its last point at or before it, and 100, where
/// every line begins, before its first.
pub fn level_at(line: &[(u64, f64)], time: u64) -> f64 {
    let after = line.partition_point(|point| point.0 <= time);
    after.checked_sub(1).map_or(100.0, |at| line[at].1)
}

/// Lines held together at fixed weights, with `cash` of the whole held
/// flat: one point at `start` and one at every time any line has one. A
/// line counts as flat at 100 until its first point.
pub fn blend(parts: &[(&[(u64, f64)], f64)], cash: f64, start: u64) -> Vec<(u64, f64)> {
    let mut events: Vec<(u64, usize, f64)> = Vec::new();
    for (index, (line, _)) in parts.iter().enumerate() {
        events.extend(
            line.iter()
                .map(|&(time, level)| (time.max(start), index, level)),
        );
    }
    // Stable, so a line's own points keep their order.
    events.sort_by_key(|event| event.0);
    let mut levels = vec![100.0; parts.len()];
    let total = |levels: &[f64]| {
        parts
            .iter()
            .zip(levels)
            .map(|((_, weight), level)| weight * level)
            .sum::<f64>()
            + cash * 100.0
    };
    let mut line = Vec::new();
    if events.first().is_none_or(|event| event.0 > start) {
        line.push((start, total(&levels)));
    }
    let mut at = 0;
    while at < events.len() {
        let time = events[at].0;
        while at < events.len() && events[at].0 == time {
            levels[events[at].1] = events[at].2;
            at += 1;
        }
        line.push((time, total(&levels)));
    }
    line
}

/// The equal-weight average of lines from `start`; flat when there are none.
pub fn average(lines: &[Vec<(u64, f64)>], start: u64) -> Vec<(u64, f64)> {
    if lines.is_empty() {
        return vec![(start, 100.0)];
    }
    let weight = 1.0 / lines.len() as f64;
    let parts: Vec<(&[(u64, f64)], f64)> =
        lines.iter().map(|line| (line.as_slice(), weight)).collect();
    blend(&parts, 0.0, start)
}

/// The worst fall of a line from a peak before it, in percent of the peak.
pub fn worst_drawdown(line: &[(u64, f64)]) -> f64 {
    let mut peak = f64::NEG_INFINITY;
    let mut worst: f64 = 0.0;
    for &(_, level) in line {
        peak = peak.max(level);
        if peak > 0.0 {
            worst = worst.max((peak - level) / peak * 100.0);
        }
    }
    worst
}

/// One point of a line in the plan file.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DayPoint {
    /// Seconds since 1970.
    pub time: u64,
    /// Equity in percent of the capital the line began with: 100 at its
    /// start.
    pub equity_pct: f64,
}

/// A line once a day from its first point, and at its last.
pub fn daily(line: &[(u64, f64)]) -> Vec<DayPoint> {
    let (Some(first), Some(last)) = (line.first(), line.last()) else {
        return Vec::new();
    };
    let mut points = Vec::new();
    let mut time = first.0;
    while time < last.0 {
        points.push(DayPoint {
            time,
            equity_pct: level_at(line, time),
        });
        time += DAY;
    }
    points.push(DayPoint {
        time: last.0,
        equity_pct: last.1,
    });
    points
}

/// The median of `values`; of an even number, the mean of the middle two.
fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    match sorted.len() {
        0 => 0.0,
        n if n % 2 == 1 => sorted[middle],
        _ => (sorted[middle - 1] + sorted[middle]) / 2.0,
    }
}

/// A family against its random-entry twins, over the same days.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TwinsLine {
    /// Twin runs compared with.
    pub runs: usize,
    /// The days compared over: from the later of the family's start and
    /// the twins' earliest window, to the earlier of the two newest rows.
    pub from: u64,
    pub to: u64,
    /// The median result of the twin runs over those days, in percent.
    pub median_pct: f64,
    /// The family's result over those days, in percent.
    pub family_pct: f64,
}

/// Measures a family and its twins over the days both have, each run from
/// its base at the start of them.
fn against_twins(runs: &[Member], twins: &[Member], from: u64, to: u64) -> TwinsLine {
    let from = twins
        .iter()
        .filter_map(opens)
        .min()
        .map_or(from, |opens| opens.max(from));
    let to = newest(twins).map_or(to, |newest| newest.min(to)).max(from);
    let results = |members: &[Member]| -> Vec<f64> {
        members
            .iter()
            .map(|member| level_at(&run_line(member, from), to) - 100.0)
            .collect()
    };
    let family = results(runs);
    TwinsLine {
        runs: twins.len(),
        from,
        to,
        median_pct: median(&results(twins)),
        family_pct: family.iter().sum::<f64>() / family.len().max(1) as f64,
    }
}

/// Where a family stands on the ladder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum FamilyStanding {
    /// Forward, with gates still to pass: what is missing.
    Forward { missing: Vec<String> },
    /// Through every gate.
    Passed,
    /// A drop rule holds: the rule's name in the ladder file, and its
    /// figures.
    Dropped { rule: String, why: String },
    /// Too few campaigns to test at this pace.
    Parked { rule: String, why: String },
}

impl FamilyStanding {
    /// As the ladder prints it.
    pub fn text(&self) -> String {
        match self {
            FamilyStanding::Passed => "passed".to_string(),
            FamilyStanding::Forward { missing } => format!("needs {}", missing.join("; ")),
            FamilyStanding::Dropped { why, .. } => format!("dropped: {why}"),
            FamilyStanding::Parked { why, .. } => format!("parked: {why}"),
        }
    }
}

/// One run of a family, for information: a run has no standing and no
/// share of its own on a track of families.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FamilyRun {
    pub run_id: String,
    pub experiment: String,
    pub what: String,
    pub pool: String,
    pub value_token: String,
    /// Campaigns it opened in the family's days.
    pub campaigns: i64,
    /// It opened at least one.
    pub traded: bool,
    /// Its result over the family's days, in percent of its base.
    pub result_pct: f64,
    /// Its loss limit stopped it.
    pub halted: bool,
    /// Its part of the family's share: the family's share split equally
    /// among its runs that traded.
    pub share: f64,
    pub capital_usd: Option<f64>,
}

/// One family's line of the plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FamilyLine {
    pub family: String,
    pub bet: String,
    /// The day it is counted from, where the ladder file names one.
    pub since: Option<String>,
    pub results: Vec<String>,
    pub twin_folders: Vec<String>,
    pub gates: FamilyGates,
    /// Its days: from the later of `since` and its runs' earliest window,
    /// to the newest row of its runs' series.
    pub from: u64,
    pub to: u64,
    pub days: f64,
    /// The days in that span on which any of its runs opened a campaign.
    pub campaigns: i64,
    /// The last point of its equity line less 100: the equal-weight
    /// average of its runs' results.
    pub result_pct: f64,
    /// The worst fall of its equity line from a peak.
    pub max_drawdown_pct: f64,
    /// The lowest its result has been, and when.
    pub lowest_pct: f64,
    pub lowest_at: u64,
    /// Against its twins, where any twin run was found.
    pub twins: Option<TwinsLine>,
    /// Why there is nothing to compare with, where no twin run was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twins_missing: Option<String>,
    #[serde(flatten)]
    pub standing: FamilyStanding,
    /// Its share of the track's capital: 0 unless it passed.
    pub share: f64,
    pub capital_usd: Option<f64>,
    pub runs: Vec<FamilyRun>,
    /// Its result folders that hold no runs yet.
    pub empty: Vec<String>,
}

/// A family's weight in a joint line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Weight {
    pub family: String,
    pub weight: f64,
}

/// One equity line for several families held together at fixed weights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointLine {
    /// `false`: the weights are the plan's shares. `true`: no family of
    /// the line holds a share, and it shows what every family with runs
    /// would have made together at an equal share.
    pub if_equal_shares: bool,
    pub weights: Vec<Weight>,
    /// What is held flat beside them.
    pub cash_weight: f64,
    pub from: u64,
    pub to: u64,
    pub days: f64,
    pub result_pct: f64,
    /// Its worst fall from a peak, measured on every row of the runs'
    /// series, not only on the daily points.
    pub max_drawdown_pct: f64,
    pub daily: Vec<DayPoint>,
}

/// A family's name and equity line, and its weight in a joint line.
type Part<'a> = (&'a str, &'a [(u64, f64)], f64);

/// The families at `weights` (each an index and a weight) as parts of a
/// joint line.
fn parts<'a>(
    lines: &'a [FamilyLine],
    equity: &'a [Vec<(u64, f64)>],
    weights: &[(usize, f64)],
) -> Vec<Part<'a>> {
    weights
        .iter()
        .map(|(index, weight)| {
            (
                lines[*index].family.as_str(),
                equity[*index].as_slice(),
                *weight,
            )
        })
        .collect()
}

/// An equal weight for each of `members` that has runs.
fn equal(equity: &[Vec<(u64, f64)>], members: &[usize]) -> Vec<(usize, f64)> {
    let with_runs: Vec<usize> = members
        .iter()
        .copied()
        .filter(|index| !equity[*index].is_empty())
        .collect();
    let weight = 1.0 / with_runs.len().max(1) as f64;
    with_runs.into_iter().map(|index| (index, weight)).collect()
}

fn joint(parts: &[Part], cash: f64, if_equal_shares: bool) -> JointLine {
    let from = parts
        .iter()
        .filter_map(|(_, line, _)| line.first().map(|point| point.0))
        .min()
        .unwrap_or(0);
    let lines: Vec<(&[(u64, f64)], f64)> = parts
        .iter()
        .map(|(_, line, weight)| (*line, *weight))
        .collect();
    let line = if parts.is_empty() {
        Vec::new()
    } else {
        blend(&lines, cash, from)
    };
    let to = line.last().map_or(from, |point| point.0);
    JointLine {
        if_equal_shares,
        weights: parts
            .iter()
            .map(|(family, _, weight)| Weight {
                family: family.to_string(),
                weight: *weight,
            })
            .collect(),
        cash_weight: cash,
        from,
        to,
        days: (to - from) as f64 / DAY as f64,
        result_pct: line.last().map_or(0.0, |point| point.1 - 100.0),
        max_drawdown_pct: worst_drawdown(&line),
        daily: daily(&line),
    }
}

/// The families of one bet, which share one allocation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BetLine {
    pub bet: String,
    /// Its families, in the ladder file's order, and those that passed.
    pub families: Vec<String>,
    pub passed: Vec<String>,
    /// What its share follows: the equal-weight average of its passed
    /// families' results per day, in percent. `None` when none passed.
    pub result_pct_per_day: Option<f64>,
    /// Its share of the track's capital, split equally among its passed
    /// families.
    pub share: f64,
    pub capital_usd: Option<f64>,
    /// Its families together: the passed ones at the plan's shares, or,
    /// when none passed, all of them at an equal share.
    pub joint: JointLine,
}

/// A track of families: what the plan file holds for it beside its runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FamilyTrack {
    pub track: String,
    pub capital_usd: Option<f64>,
    pub families: Vec<FamilyLine>,
    pub bets: Vec<BetLine>,
    /// The share no family takes.
    pub cash_share: f64,
    /// The whole track at the plan's shares, cash included, or, when
    /// nothing passed, every family at an equal share.
    pub joint: JointLine,
}

fn folders(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect()
}

/// Holds one family against its gates. Returns its line of the plan,
/// without a share yet, and its equity line.
pub fn family_line(
    track: &Track,
    family: &Family,
    data: &FamilyData,
    what: &dyn Fn(&Candidate) -> String,
) -> (FamilyLine, Vec<(u64, f64)>) {
    let gates = &family.gates;
    let runs = &data.runs;
    let opens = runs.iter().filter_map(opens).min();
    let from = match (family.since, opens) {
        (Some(since), Some(opens)) => since.start().max(opens),
        (Some(since), None) => since.start(),
        (None, opens) => opens.unwrap_or(0),
    };
    let to = newest(runs).unwrap_or(from).max(from);
    let days = (to - from) as f64 / DAY as f64;
    let lines: Vec<Vec<(u64, f64)>> = runs.iter().map(|run| run_line(run, from)).collect();
    let line = if runs.is_empty() {
        Vec::new()
    } else {
        average(&lines, from)
    };
    let result_pct = line.last().map_or(0.0, |point| point.1 - 100.0);
    let max_drawdown_pct = worst_drawdown(&line);
    let (lowest_at, lowest_pct) = line
        .iter()
        .copied()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or((from, 0.0), |(time, level)| (time, level - 100.0));

    // A family's campaigns are the days on which it entered, not its
    // entries. Its runs are neighbouring settings on pools that share one
    // price, so they enter together: on 3 December 2026 band farming
    // opened on eight pools within 90 minutes, which is one decision of
    // the family, not eight.
    let mut openings: BTreeSet<Day> = BTreeSet::new();
    let mut family_runs = Vec::new();
    for (run, line) in runs.iter().zip(&lines) {
        let own: Vec<u64> = run
            .openings
            .iter()
            .map(|(time, _)| *time)
            .filter(|time| *time >= from)
            .collect();
        openings.extend(own.iter().map(|time| Day::of_time(*time)));
        family_runs.push(FamilyRun {
            run_id: run.candidate.run_id.clone(),
            experiment: run.candidate.experiment.clone(),
            what: what(&run.candidate),
            pool: run.candidate.pool.clone(),
            value_token: run.candidate.value_token.clone(),
            campaigns: own.len() as i64,
            traded: !own.is_empty(),
            result_pct: line.last().map_or(0.0, |point| point.1 - 100.0),
            halted: run.candidate.halted,
            share: 0.0,
            capital_usd: None,
        });
    }
    let campaigns = openings.len() as i64;

    let twins = (!runs.is_empty() && !data.twins.is_empty())
        .then(|| against_twins(runs, &data.twins, from, to));
    let twins_missing = if !data.twins.is_empty() {
        None
    } else if family.twins.is_empty() {
        Some("the family names no `twins` folder".to_string())
    } else if !data.twins_empty.is_empty() {
        Some(format!(
            "{} {} no runs yet",
            data.twins_empty.join(", "),
            if data.twins_empty.len() == 1 {
                "holds"
            } else {
                "hold"
            }
        ))
    } else {
        Some(format!(
            "no forward run in {} under {}",
            track.value_tokens.join(" or "),
            folders(&family.twins).join(", ")
        ))
    };

    let standing = if runs.is_empty() {
        FamilyStanding::Forward {
            missing: vec![format!(
                "forward runs in {} under {}: there are none yet",
                track.value_tokens.join(" or "),
                folders(&family.results).join(", ")
            )],
        }
    } else if lowest_pct < gates.drop_below_pct {
        FamilyStanding::Dropped {
            rule: "drop_below_pct".to_string(),
            why: format!(
                "its result was {lowest_pct:+.2}% on {}, below the {:+}% of drop_below_pct",
                Day::of_time(lowest_at),
                gates.drop_below_pct
            ),
        }
    } else if campaigns >= gates.drop_negative_after_campaigns && result_pct < 0.0 {
        FamilyStanding::Dropped {
            rule: "drop_negative_after_campaigns".to_string(),
            why: format!(
                "its result is {result_pct:+.2}% after {campaigns} campaign(s), below zero with \
                 the {} of drop_negative_after_campaigns reached",
                gates.drop_negative_after_campaigns
            ),
        }
    } else if days >= gates.park_after_days && campaigns < gates.park_below_campaigns {
        FamilyStanding::Parked {
            rule: "park_after_days".to_string(),
            why: format!(
                "{campaigns} campaign(s) in {days:.1} day(s), fewer than the {} of \
                 park_below_campaigns after the {} day(s) of park_after_days: untestable at this \
                 pace",
                gates.park_below_campaigns, gates.park_after_days
            ),
        }
    } else {
        let mut missing = Vec::new();
        if days < gates.min_days {
            missing.push(format!(
                "{:.0} more day(s) forward ({days:.1} of {})",
                (gates.min_days - days).ceil(),
                gates.min_days
            ));
        }
        if campaigns < gates.min_campaigns {
            missing.push(format!(
                "{} more campaign(s) ({campaigns} of {})",
                gates.min_campaigns - campaigns,
                gates.min_campaigns
            ));
        }
        if result_pct < gates.min_result_pct {
            missing.push(format!(
                "a result of {:+.2}% over holding its value token (it is {result_pct:+.2}%)",
                gates.min_result_pct
            ));
        }
        if max_drawdown_pct > gates.max_drawdown_pct {
            missing.push(format!(
                "a drawdown within {}% (it reached {max_drawdown_pct:.2}%)",
                gates.max_drawdown_pct
            ));
        }
        if gates.beat_twins == Some(BeatTwins::Median) {
            match (&twins, &twins_missing) {
                (Some(twins), _) if twins.family_pct > twins.median_pct => {}
                (Some(twins), _) => missing.push(format!(
                    "a result above the median of its {} twin run(s) over the same days, \
                     {:+.2}% (it is {:+.2}%)",
                    twins.runs, twins.median_pct, twins.family_pct
                )),
                (None, why) => missing.push(format!(
                    "random-entry twins to beat: {}",
                    why.as_deref().unwrap_or("none was found")
                )),
            }
        }
        if missing.is_empty() {
            FamilyStanding::Passed
        } else {
            FamilyStanding::Forward { missing }
        }
    };

    let family_line = FamilyLine {
        family: family.name.clone(),
        bet: family.bet.clone(),
        since: family.since.map(|day| day.to_string()),
        results: folders(&family.results),
        twin_folders: folders(&family.twins),
        gates: *gates,
        from,
        to,
        days,
        campaigns,
        result_pct,
        max_drawdown_pct,
        lowest_pct,
        lowest_at,
        twins,
        twins_missing,
        standing,
        share: 0.0,
        capital_usd: None,
        runs: family_runs,
        empty: data.empty.clone(),
    };
    (family_line, line)
}

/// Works out a track of families from what was read for each: every
/// family's standing, the bets' shares, and the joint lines.
pub fn family_track(
    track: &Track,
    families: &[(&Family, FamilyData)],
    allocation: Allocation,
    what: &dyn Fn(&Candidate) -> String,
) -> FamilyTrack {
    let (mut lines, equity): (Vec<FamilyLine>, Vec<Vec<(u64, f64)>>) = families
        .iter()
        .map(|(family, data)| family_line(track, family, data, what))
        .unzip();

    // Families of one bet are one position: the bet gets one share, by
    // the rule that gives a run its share on a track of runs.
    let mut bets: Vec<(String, Vec<usize>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        match bets.iter_mut().find(|(bet, _)| *bet == line.bet) {
            Some((_, members)) => members.push(index),
            None => bets.push((line.bet.clone(), vec![index])),
        }
    }
    let passed = |lines: &[FamilyLine], members: &[usize]| -> Vec<usize> {
        members
            .iter()
            .copied()
            .filter(|index| lines[*index].standing == FamilyStanding::Passed)
            .collect()
    };
    let scores: Vec<Option<f64>> = bets
        .iter()
        .map(|(_, members)| {
            let passed = passed(&lines, members);
            (!passed.is_empty()).then(|| {
                passed
                    .iter()
                    .map(|index| lines[*index].result_pct / lines[*index].days.max(1.0))
                    .sum::<f64>()
                    / passed.len() as f64
            })
        })
        .collect();
    let funded: Vec<f64> = scores.iter().copied().flatten().collect();
    let mut bet_shares = shares(&funded, allocation).into_iter();
    let bet_shares: Vec<f64> = scores
        .iter()
        .map(|score| score.and_then(|_| bet_shares.next()).unwrap_or(0.0))
        .collect();
    for ((_, members), bet_share) in bets.iter().zip(&bet_shares) {
        let passed = passed(&lines, members);
        for index in &passed {
            let line = &mut lines[*index];
            line.share = bet_share / passed.len() as f64;
            line.capital_usd = track.capital_usd.map(|capital| capital * line.share);
            let traded = line.runs.iter().filter(|run| run.traded).count();
            for run in line.runs.iter_mut().filter(|run| run.traded) {
                run.share = line.share / traded as f64;
                run.capital_usd = track.capital_usd.map(|capital| capital * run.share);
            }
        }
    }
    let cash_share = (1.0 - bet_shares.iter().sum::<f64>()).max(0.0);

    // What the families have done together. A family with no runs yet has
    // done nothing and is left out.
    let all: Vec<usize> = (0..lines.len()).collect();
    let track_joint = if cash_share < 1.0 {
        let held: Vec<(usize, f64)> = all
            .iter()
            .filter(|index| lines[**index].share > 0.0)
            .map(|index| (*index, lines[*index].share))
            .collect();
        joint(&parts(&lines, &equity, &held), cash_share, false)
    } else {
        joint(&parts(&lines, &equity, &equal(&equity, &all)), 0.0, true)
    };
    let bet_lines = bets
        .iter()
        .zip(&scores)
        .zip(&bet_shares)
        .map(|(((bet, members), score), share)| {
            let passed = passed(&lines, members);
            let joint = if *share > 0.0 {
                let held: Vec<(usize, f64)> = passed
                    .iter()
                    .map(|index| (*index, lines[*index].share / share))
                    .collect();
                joint(&parts(&lines, &equity, &held), 0.0, false)
            } else {
                joint(&parts(&lines, &equity, &equal(&equity, members)), 0.0, true)
            };
            BetLine {
                bet: bet.clone(),
                families: members
                    .iter()
                    .map(|index| lines[*index].family.clone())
                    .collect(),
                passed: passed
                    .iter()
                    .map(|index| lines[*index].family.clone())
                    .collect(),
                result_pct_per_day: *score,
                share: *share,
                capital_usd: track.capital_usd.map(|capital| capital * share),
                joint,
            }
        })
        .collect();
    FamilyTrack {
        track: track.name.clone(),
        capital_usd: track.capital_usd,
        bets: bet_lines,
        cash_share,
        joint: track_joint,
        families: lines,
    }
}

/// Reads every family of a track of families and works the track out.
/// `lines` are the track's runs as the ladder lists them, for what tells
/// each run from the others of its experiment.
pub fn work_out(
    track: &Track,
    families: &[Family],
    allocation: Allocation,
    lines: &[Line],
) -> Result<FamilyTrack> {
    let read = families
        .iter()
        .map(|family| Ok((family, read_family(track, family)?)))
        .collect::<Result<Vec<_>>>()?;
    let what = |candidate: &Candidate| {
        lines
            .iter()
            .find(|line| line.run_id == candidate.run_id && line.experiment == candidate.experiment)
            .map_or_else(|| candidate.label(), |line| line.what.clone())
    };
    Ok(family_track(track, &read, allocation, &what))
}

/// On a track of families a run is not a candidate: it has no share of its
/// own, the track's cash is what no family takes, and a run through the
/// run gates is not listed as passed while its family has not passed.
pub fn apply_to_runs(plan: &mut TrackPlan, view: &FamilyTrack) {
    for line in &mut plan.lines {
        line.share = 0.0;
        line.capital_usd = None;
        if line.standing != Standing::Passed {
            continue;
        }
        let family = view.families.iter().find(|family| {
            family
                .runs
                .iter()
                .any(|run| run.run_id == line.run_id && run.experiment == line.experiment)
        });
        if let Some(family) = family.filter(|f| f.standing != FamilyStanding::Passed) {
            line.standing = Standing::Forward {
                missing: vec![format!(
                    "its family `{}` to pass: on this track only families get shares",
                    family.family
                )],
            };
        }
    }
    plan.cash_share = view.cash_share;
}

/// A family's gates and drop rules in one sentence.
pub fn gates_text(gates: &FamilyGates) -> String {
    format!(
        "{} day(s) forward, {} campaign(s), a result of at least {:+.2}% over holding its value \
         token{}, a drawdown within {}%; dropped below {:+}% at any time, or below zero once it \
         has {} campaign(s); parked with fewer than {} campaign(s) after {} day(s)",
        gates.min_days,
        gates.min_campaigns,
        gates.min_result_pct,
        match gates.beat_twins {
            Some(BeatTwins::Median) =>
                " and above the median of its random-entry twins over the same days",
            None => "",
        },
        gates.max_drawdown_pct,
        gates.drop_below_pct,
        gates.drop_negative_after_campaigns,
        gates.park_below_campaigns,
        gates.park_after_days
    )
}

fn dollars(capital: Option<f64>) -> String {
    capital
        .map(|capital| format!(" (${capital:.0})"))
        .unwrap_or_default()
}

fn joint_text(text: &mut String, title: &str, joint: &JointLine) {
    if joint.daily.is_empty() {
        let _ = writeln!(text, "  {title}: no family has runs yet.");
        return;
    }
    let _ = writeln!(
        text,
        "  {title}: {:+.2}% over {:.1} day(s), worst drawdown {:.2}%. In percent of the capital \
         it began with, one figure a day from {}, the last at the newest row:",
        joint.result_pct,
        joint.days,
        joint.max_drawdown_pct,
        Day::of_time(joint.from)
    );
    for week in joint.daily.chunks(7) {
        let _ = write!(text, "    {} ", Day::of_time(week[0].time));
        for point in week {
            let _ = write!(text, " {:>7.2}", point.equity_pct);
        }
        let _ = writeln!(text);
    }
}

/// A track of families as text: one line a family, its runs under it, the
/// plan, and the joint lines.
pub fn track_text(track: &TrackPlan, view: &FamilyTrack) -> String {
    let mut text = String::new();
    let forward = track
        .lines
        .iter()
        .filter(|line| line.standing != Standing::Practice)
        .count();
    let _ = writeln!(
        text,
        "\nTrack `{}`, by family: {} family(ies), {} forward run(s), {} backtest(s) kept as \
         practice. Only families get shares, and the families of one bet share one.",
        track.track,
        view.families.len(),
        forward,
        track.lines.len() - forward
    );
    for folder in &track.empty {
        let _ = writeln!(
            text,
            "  {folder} holds no runs yet; a paper run (`lpbot paper <experiment>`) writes \
             runs/paper/<experiment>, and `lpbot run <experiment> --results-dir {folder}` writes \
             any folder"
        );
    }
    let _ = writeln!(
        text,
        "  {:<18} {:<20} {:>5} {:>6} {:>6} {:>6} {:>9} {:>8} {:>7}  standing",
        "family", "bet", "runs", "traded", "days", "camps", "result %", "max dd %", "share"
    );
    for family in &view.families {
        let _ = writeln!(
            text,
            "  {:<18} {:<20} {:>5} {:>6} {:>6.1} {:>6} {:>9.2} {:>8.2} {:>6.0}%  {}",
            family.family,
            family.bet,
            family.runs.len(),
            family.runs.iter().filter(|run| run.traded).count(),
            family.days,
            family.campaigns,
            family.result_pct,
            family.max_drawdown_pct,
            family.share * 100.0,
            family.standing.text()
        );
        let _ = writeln!(
            text,
            "    {}its gates: {}",
            family
                .since
                .as_ref()
                .map(|day| format!("counted from {day}; "))
                .unwrap_or_default(),
            gates_text(&family.gates)
        );
        match (&family.twins, &family.twins_missing) {
            (Some(twins), _) => {
                let _ = writeln!(
                    text,
                    "    its twins: {} run(s), median {:+.2}% against the family's {:+.2}% from \
                     {} to {}",
                    twins.runs,
                    twins.median_pct,
                    twins.family_pct,
                    Day::of_time(twins.from),
                    Day::of_time(twins.to)
                );
            }
            (None, Some(why)) if !family.twin_folders.is_empty() => {
                let _ = writeln!(text, "    its twins: {why}");
            }
            _ => {}
        }
        for run in &family.runs {
            let _ = writeln!(
                text,
                "    {:<40} {:<16} {:>3} campaign(s) {:>+8.2}%  {}{}{}{}",
                run.run_id,
                run.pool,
                run.campaigns,
                run.result_pct,
                run.what,
                if run.traded { "" } else { "; never traded" },
                if run.halted {
                    "; stopped by its loss limit"
                } else {
                    ""
                },
                if run.share > 0.0 {
                    format!(
                        "; {:.1}% of the track{}",
                        run.share * 100.0,
                        dollars(run.capital_usd)
                    )
                } else {
                    String::new()
                }
            );
        }
    }
    let funded: Vec<&BetLine> = view.bets.iter().filter(|bet| bet.share > 0.0).collect();
    if funded.is_empty() {
        let _ = writeln!(text, "  Nothing has passed: the track stays in cash.");
    } else {
        let _ = writeln!(
            text,
            "  Plan: {}; {:.0}% stays in cash. A family's share goes equally to its runs that \
             traded.",
            funded
                .iter()
                .map(|bet| format!(
                    "{:.0}% to the bet `{}`{}, {} {}",
                    bet.share * 100.0,
                    bet.bet,
                    dollars(bet.capital_usd),
                    if bet.passed.len() == 1 {
                        "all of it to"
                    } else {
                        "shared equally by"
                    },
                    bet.passed.join(", ")
                ))
                .collect::<Vec<_>>()
                .join("; "),
            view.cash_share * 100.0
        );
    }
    let equal = "if every family held an equal share";
    if view.joint.if_equal_shares {
        joint_text(&mut text, &format!("Together, {equal}"), &view.joint);
    } else {
        joint_text(
            &mut text,
            &format!(
                "Together at the plan's shares, {:.0}% in cash",
                view.cash_share * 100.0
            ),
            &view.joint,
        );
    }
    for bet in &view.bets {
        // With no runs on the whole track there is nothing more to say.
        if view.joint.daily.is_empty() {
            break;
        }
        let of: Vec<&str> = bet
            .joint
            .weights
            .iter()
            .map(|weight| weight.family.as_str())
            .collect();
        if bet.joint.daily.is_empty() {
            let _ = writeln!(
                text,
                "  The bet `{}`: none of its families has runs yet.",
                bet.bet
            );
            continue;
        }
        if bet.joint == view.joint {
            let _ = writeln!(
                text,
                "  The bet `{}` ({}) is that same line.",
                bet.bet,
                of.join(", ")
            );
            continue;
        }
        let title = if bet.joint.if_equal_shares {
            format!("The bet `{}`, {equal} ({})", bet.bet, of.join(", "))
        } else {
            format!(
                "The bet `{}` at the plan's shares ({})",
                bet.bet,
                of.join(", ")
            )
        };
        joint_text(&mut text, &title, &bet.joint);
    }
    text
}

#[cfg(test)]
#[path = "select_family_tests.rs"]
mod tests;
