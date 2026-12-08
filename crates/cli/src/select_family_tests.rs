//! Families on the ladder, on small result tables written here.

use super::*;
use crate::select_cmd::{
    ladder, parse_ladder, plan_text, read_ladder_plan, standing_rows, work_out_ladder, LadderPlan,
    Plan,
};
use lpbot_sim::tables::{write_table, Column, Table};

const D: u64 = DAY;

/// One run as `lpbot run` writes it, from a capital of 100.
struct Run<'a> {
    id: &'a str,
    pool: &'a str,
    value: &'a str,
    /// The window's first day.
    from: &'a str,
    /// Its window is open at the end.
    forward: bool,
    /// Equity by time, in seconds after the window's first second.
    equity: &'a [(u64, f64)],
    /// Campaigns opened: seconds after the window's first second, and the
    /// block.
    opened: &'a [(u64, u64)],
}

fn run<'a>(id: &'a str, equity: &'a [(u64, f64)], opened: &'a [(u64, u64)]) -> Run<'a> {
    Run {
        id,
        pool: "USDC/WETH 0.05",
        value: "USDC",
        from: "2026-01-01",
        forward: true,
        equity,
        opened,
    }
}

fn day(text: &str) -> u64 {
    text.parse::<Day>().unwrap().start()
}

fn store(results: &Path, run: &Run) {
    let text = |v: &str| Column::Text(vec![Some(v.to_string())]);
    let float = |v: f64| Column::Float(vec![Some(v)]);
    let start = day(run.from);
    let last = run.equity.last().map_or(100.0, |point| point.1);
    let to = if run.forward { "open" } else { "2026-03-01" };
    let runs = Table {
        name: "runs".into(),
        columns: vec![
            ("run_id".into(), text(run.id)),
            ("experiment".into(), text("forward-x")),
            ("pool".into(), text(run.pool)),
            ("value_token".into(), text(run.value)),
            ("sweep".into(), text(&format!("setting={}", run.id))),
            ("window_from".into(), text(run.from)),
            ("window_to".into(), text("2026-03-01")),
            ("start_capital".into(), float(100.0)),
            ("result_pct".into(), float(last - 100.0)),
            ("result_pct_usd".into(), float(last - 100.0)),
            ("hold_value_pct_usd".into(), float(0.0)),
            (
                "campaigns".into(),
                Column::Int(vec![Some(run.opened.len() as i64)]),
            ),
            ("max_drawdown_pct".into(), float(1.5)),
            (
                "halted_by_loss_limit".into(),
                Column::Flag(vec![Some(false)]),
            ),
            (
                "config_yaml".into(),
                text(&format!(
                    "window: {{ from: {}, to: {to} }}\nstrategies:\n  - {{ id: s }}\n",
                    run.from
                )),
            ),
        ],
    };
    write_table(results, run.id, &runs).unwrap();
    let ids = |rows: usize| Column::Text(vec![Some(run.id.to_string()); rows]);
    let times =
        |values: Vec<u64>| Column::Int(values.into_iter().map(|v| Some(v as i64)).collect());
    let series = Table {
        name: "series".into(),
        columns: vec![
            ("run_id".into(), ids(run.equity.len())),
            (
                "time".into(),
                times(run.equity.iter().map(|point| start + point.0).collect()),
            ),
            (
                "equity".into(),
                Column::Float(run.equity.iter().map(|point| Some(point.1)).collect()),
            ),
        ],
    };
    write_table(results, run.id, &series).unwrap();
    let campaigns = Table {
        name: "campaigns".into(),
        columns: vec![
            ("run_id".into(), ids(run.opened.len())),
            (
                "pool".into(),
                Column::Text(vec![Some(run.pool.to_string()); run.opened.len()]),
            ),
            (
                "opened_time".into(),
                times(run.opened.iter().map(|opened| start + opened.0).collect()),
            ),
            (
                "opened_block".into(),
                times(run.opened.iter().map(|opened| opened.1).collect()),
            ),
        ],
    };
    write_table(results, run.id, &campaigns).unwrap();
}

fn temp(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lpbot-select-family-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Gates the families of these tests start from.
const GATES: &str = "{ min_days: 30, min_campaigns: 3, min_result_pct: 0, max_drawdown_pct: 10, \
                     drop_below_pct: -15, drop_negative_after_campaigns: 10, park_after_days: \
                     180, park_below_campaigns: 2 }";

/// A ladder of one track of families. Both arguments are YAML, the second
/// as it stands under `families:`.
fn ladder_yaml(family_gates: &str, families: &str) -> String {
    format!(
        "ladder: families\ngates: {{ min_days: 30, min_campaigns: 3, min_result_pct: 0, \
         max_drawdown_pct: 5 }}\nfamily_gates: {family_gates}\ntracks:\n  - name: dollars\n    \
         value_tokens: [USDC, USDT]\n    capital_usd: 6000\n    families:\n{families}"
    )
}

/// One family as a line under `families:`; `rest` goes on after its
/// results, starting with a comma.
fn family_yaml(name: &str, bet: &str, results: &Path, rest: &str) -> String {
    format!(
        "      - {{ name: {name}, bet: {bet}, results: [{}]{rest} }}\n",
        results.display()
    )
}

/// Works a ladder out and returns it with its one track of families.
fn worked(yaml: &str) -> (LadderPlan, FamilyTrack) {
    let file = parse_ladder(yaml).unwrap();
    let worked = ladder(&file, 1_800_000_000).unwrap();
    let track = worked.family_tracks[0].clone();
    (worked, track)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Up to 104 on day 10, down to 102 on day 20, back to 104 on day 40.
const WAVE: &[(u64, f64)] = &[
    (0, 100.0),
    (10 * D, 104.0),
    (20 * D, 102.0),
    (40 * D, 104.0),
];
const FLAT: &[(u64, f64)] = &[(0, 100.0), (40 * D, 100.0)];
const THREE: &[(u64, u64)] = &[(D, 1_000), (12 * D, 2_000), (25 * D, 3_000)];

#[test]
fn a_family_is_the_average_of_its_runs_and_must_pass_every_gate() {
    let root = temp("gates");
    let results = root.join("steady");
    store(&results, &run("s-000", WAVE, THREE));
    // A run that never traded counts, as zero.
    store(&results, &run("s-001", FLAT, &[]));
    // A backtest in the folder is practice, and a WETH run is another
    // track's: neither is the family's.
    let rich = [(0, 100.0), (40 * D, 150.0)];
    store(
        &results,
        &Run {
            forward: false,
            ..run("s-back", &rich, THREE)
        },
    );
    store(
        &results,
        &Run {
            value: "WETH",
            ..run("s-eth", &rich, THREE)
        },
    );
    let family =
        |gates: &str| family_yaml("steady", "below", &results, &format!(", gates: {gates}"));

    let (plan, track) = worked(&ladder_yaml(GATES, &family("{}")));
    let line = &track.families[0];
    assert_eq!(line.standing, FamilyStanding::Passed, "{line:?}");
    assert_eq!(line.standing.text(), "passed");
    assert_eq!((line.from, line.to), (day("2026-01-01"), day("2026-02-10")));
    assert!(near(line.days, 40.0));
    assert_eq!(line.campaigns, 3);
    // (104 + 100) / 2.
    assert!(near(line.result_pct, 2.0), "{}", line.result_pct);
    // The line is 100, 102, 101, 102: one point down from 102.
    assert!(near(line.max_drawdown_pct, 100.0 / 102.0), "{line:?}");
    assert!(near(line.lowest_pct, 0.0));
    assert_eq!(line.runs.len(), 2);
    assert_eq!(line.runs[0].run_id, "s-000");
    assert_eq!((line.runs[0].campaigns, line.runs[0].traded), (3, true));
    assert!(near(line.runs[0].result_pct, 4.0));
    assert_eq!(line.runs[0].what, "setting=s-000");
    assert_eq!(line.runs[1].run_id, "s-001");
    assert_eq!((line.runs[1].campaigns, line.runs[1].traded), (0, false));
    assert_eq!(line.runs[1].result_pct, 0.0);
    // The backtest stays among the track's runs as practice.
    let lines = &plan.plan.tracks[0].lines;
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[2].run_id, "s-back");
    assert_eq!(lines[2].standing, Standing::Practice);

    // Each gate, failed alone, is named with its figure.
    for (gates, needs) in [
        ("{ min_days: 60 }", "20 more day(s) forward (40.0 of 60)"),
        ("{ min_campaigns: 5 }", "2 more campaign(s) (3 of 5)"),
        (
            "{ min_result_pct: 3 }",
            "a result of +3.00% over holding its value token (it is +2.00%)",
        ),
        (
            "{ max_drawdown_pct: 0.5 }",
            "a drawdown within 0.5% (it reached 0.98%)",
        ),
    ] {
        let (_, track) = worked(&ladder_yaml(GATES, &family(gates)));
        assert_eq!(
            track.families[0].standing,
            FamilyStanding::Forward {
                missing: vec![needs.to_string()]
            },
            "{gates}"
        );
        assert_eq!(track.families[0].share, 0.0);
        assert_eq!(track.cash_share, 1.0);
    }
    let all = "{ min_days: 60, min_campaigns: 5, min_result_pct: 3, max_drawdown_pct: 0.5 }";
    let (_, track) = worked(&ladder_yaml(GATES, &family(all)));
    let FamilyStanding::Forward { missing } = &track.families[0].standing else {
        panic!("short of every gate");
    };
    assert_eq!(missing.len(), 4, "{missing:?}");
    assert!(track.families[0]
        .standing
        .text()
        .starts_with("needs 20 more day(s) forward (40.0 of 60); 2 more"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn since_measures_each_run_from_its_equity_at_the_start_of_that_day() {
    let root = temp("since");
    let results = root.join("frozen");
    // The engine writes a row at the first block after each boundary:
    // here eleven seconds past midnight. 104 on day 10, 106.08 on day 20.
    store(
        &results,
        &run(
            "f-000",
            &[
                (11, 100.0),
                (9 * D + 11, 103.0),
                (10 * D + 11, 104.0),
                (20 * D + 11, 106.08),
            ],
            &[(5 * D, 500), (15 * D, 1_500)],
        ),
    );
    // A run whose window opens on day 15: flat until then, then from its
    // own capital.
    store(
        &results,
        &Run {
            from: "2026-01-16",
            ..run("f-001", &[(11, 100.0), (5 * D + 11, 101.0)], &[(D, 1_700)])
        },
    );

    // From the start: +6.08% and +1%, three campaigns.
    let (_, track) = worked(&ladder_yaml(
        GATES,
        &family_yaml("frozen", "below", &results, ""),
    ));
    let whole = &track.families[0];
    assert_eq!(whole.since, None);
    assert_eq!(whole.from, day("2026-01-01"));
    assert!(near(whole.result_pct, (6.08 + 1.0) / 2.0), "{whole:?}");
    assert_eq!(whole.campaigns, 3);

    // From 11 January: the first run from 104, so +2%, and only the
    // campaigns opened from that day on.
    let (_, track) = worked(&ladder_yaml(
        GATES,
        &family_yaml("frozen", "below", &results, ", since: 2026-01-11"),
    ));
    let since = &track.families[0];
    assert_eq!(since.since.as_deref(), Some("2026-01-11"));
    assert_eq!(since.from, day("2026-01-11"));
    assert_eq!(since.to, day("2026-01-21") + 11);
    assert!((since.days - 10.0).abs() < 0.001);
    assert!(near(since.runs[0].result_pct, 2.0), "{since:?}");
    assert_eq!(since.runs[0].campaigns, 1);
    assert!(near(since.runs[1].result_pct, 1.0));
    assert!(near(since.result_pct, 1.5), "{}", since.result_pct);
    assert_eq!(since.campaigns, 2);
    assert!(since
        .standing
        .text()
        .starts_with("needs 20 more day(s) forward (10.0 of 30)"));

    // A day before every window changes nothing: days run from the later
    // of the two.
    let (_, track) = worked(&ladder_yaml(
        GATES,
        &family_yaml("frozen", "below", &results, ", since: 2025-12-01"),
    ));
    assert_eq!(track.families[0].from, day("2026-01-01"));
    assert!(near(track.families[0].result_pct, whole.result_pct));
    assert_eq!(track.families[0].campaigns, 3);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn runs_that_opened_on_one_day_count_one_campaign_of_the_family() {
    let root = temp("campaigns");
    let results = root.join("one-rule");
    let two = [(D, 1_000), (12 * D, 2_000)];
    store(&results, &run("c-000", WAVE, &two));
    store(&results, &run("c-001", WAVE, &two));
    // The same day on another pool is the same decision of the family: its
    // runs share one price and enter together.
    store(
        &results,
        &Run {
            pool: "WETH/USDT 0.3",
            value: "USDT",
            ..run("c-002", WAVE, &[(D, 1_000)])
        },
    );
    let (_, track) = worked(&ladder_yaml(
        GATES,
        &family_yaml(
            "one-rule",
            "below",
            &results,
            ", gates: { min_campaigns: 2 }",
        ),
    ));
    let line = &track.families[0];
    // Two days with an entry, five entries among the runs.
    assert_eq!(line.campaigns, 2);
    let each: Vec<i64> = line.runs.iter().map(|r| r.campaigns).collect();
    assert_eq!(each, [2, 2, 1]);
    assert_eq!(line.standing, FamilyStanding::Passed);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_family_must_beat_the_median_of_its_twins_over_the_same_days() {
    let root = temp("twins");
    let results = root.join("rule");
    store(&results, &run("r-000", WAVE, THREE));
    store(&results, &run("r-001", FLAT, &[]));
    // Three twins whose tables end on day 20: +0.5%, +0.8% and -1%.
    let twins = root.join("twins");
    let twin = |id: &str, end: f64| {
        store(
            &twins,
            &run(id, &[(0, 100.0), (10 * D, 100.0), (20 * D, end)], &[]),
        );
    };
    twin("t-000", 100.5);
    twin("t-001", 100.8);
    twin("t-002", 99.0);
    let asked = GATES.replace("{ ", "{ beat_twins: median, ");
    let with = |rest: &str| {
        family_yaml(
            "rule",
            "below",
            &results,
            &format!(", twins: [{}]{rest}", twins.display()),
        )
    };

    // Over the days both have, to day 20, the family made (102 + 100) / 2.
    let (plan, track) = worked(&ladder_yaml(&asked, &with("")));
    let line = &track.families[0];
    assert_eq!(line.gates.beat_twins, Some(BeatTwins::Median));
    let text = track_text(&plan.plan.tracks[0], &track);
    assert!(
        text.contains(
            "its twins: 3 run(s), median +0.50% against the family's +1.00% from 2026-01-01 to \
             2026-01-21"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "a result of at least +0.00% over holding its value token and above the median of \
             its random-entry twins over the same days, a drawdown within 10%"
        ),
        "{text}"
    );
    let against = line.twins.unwrap();
    assert_eq!(against.runs, 3);
    assert_eq!(
        (against.from, against.to),
        (day("2026-01-01"), day("2026-01-21"))
    );
    assert!(near(against.median_pct, 0.5), "{against:?}");
    assert!(near(against.family_pct, 1.0), "{against:?}");
    assert_eq!(line.twins_missing, None);
    assert_eq!(line.standing, FamilyStanding::Passed);

    // A fourth twin at +3% makes the median of four (0.5 + 0.8) / 2.
    twin("t-003", 103.0);
    let (_, track) = worked(&ladder_yaml(&asked, &with("")));
    assert!(near(track.families[0].twins.unwrap().median_pct, 0.65));
    assert_eq!(track.families[0].standing, FamilyStanding::Passed);
    // Two more above the family lift it to (0.8 + 1.5) / 2: not beaten.
    twin("t-004", 101.5);
    twin("t-005", 101.6);
    let (_, track) = worked(&ladder_yaml(&asked, &with("")));
    assert_eq!(
        track.families[0].standing,
        FamilyStanding::Forward {
            missing: vec![
                "a result above the median of its 6 twin run(s) over the same days, +1.15% (it \
                 is +1.00%)"
                    .to_string()
            ]
        }
    );
    // With the twins not asked, they are still shown, and nothing hangs
    // on them.
    let (_, track) = worked(&ladder_yaml(GATES, &with("")));
    assert_eq!(track.families[0].standing, FamilyStanding::Passed);
    assert!(near(track.families[0].twins.unwrap().median_pct, 1.15));

    // The same `since` for both: from day 10 the first run fell from 104
    // to 102 and the twins made what they made after day 10.
    let (_, track) = worked(&ladder_yaml(&asked, &with(", since: 2026-01-11")));
    let against = track.families[0].twins.unwrap();
    assert_eq!(
        (against.from, against.to),
        (day("2026-01-11"), day("2026-01-21"))
    );
    assert!(near(
        against.family_pct,
        (102.0 / 104.0 * 100.0 - 100.0) / 2.0
    ));
    assert!(near(against.median_pct, 1.15));

    // A family that made exactly its twins' median is not above it.
    let idle = root.join("idle");
    store(&idle, &run("i-000", FLAT, &[]));
    let idle_twins = root.join("idle-twins");
    store(&idle_twins, &run("it-000", FLAT, &[]));
    let (_, track) = worked(&ladder_yaml(
        &asked,
        &family_yaml(
            "idle",
            "below",
            &idle,
            &format!(
                ", twins: [{}], gates: {{ min_campaigns: 0 }}",
                idle_twins.display()
            ),
        ),
    ));
    assert_eq!(
        track.families[0].standing.text(),
        "needs a result above the median of its 1 twin run(s) over the same days, +0.00% (it is \
         +0.00%)"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_family_asked_to_beat_twins_it_does_not_have_cannot_pass() {
    let root = temp("no-twins");
    let results = root.join("rule");
    store(&results, &run("r-000", WAVE, THREE));
    let asked = GATES.replace("{ ", "{ beat_twins: median, ");
    let needs = |rest: &str| {
        let (_, track) = worked(&ladder_yaml(
            &asked,
            &family_yaml("rule", "below", &results, rest),
        ));
        assert_eq!(track.families[0].twins, None);
        assert_eq!(track.families[0].share, 0.0);
        track.families[0].standing.text()
    };

    // No folder named.
    assert_eq!(
        needs(""),
        "needs random-entry twins to beat: the family names no `twins` folder"
    );
    // A folder that does not exist yet.
    let later = root.join("forward-twins/rule");
    assert_eq!(
        needs(&format!(", twins: [{}]", later.display())),
        format!(
            "needs random-entry twins to beat: {} holds no runs yet",
            later.display()
        )
    );
    // A folder with runs, none of them a forward run of the track.
    store(
        &later,
        &Run {
            value: "WETH",
            ..run("w-000", FLAT, &[])
        },
    );
    assert_eq!(
        needs(&format!(", twins: [{}]", later.display())),
        format!(
            "needs random-entry twins to beat: no forward run in USDC or USDT under {}",
            later.display()
        )
    );
    // The family's own line says it too, where the runs are listed.
    let (plan, track) = worked(&ladder_yaml(
        &asked,
        &family_yaml(
            "rule",
            "below",
            &results,
            &format!(", twins: [{}]", root.join("nowhere").display()),
        ),
    ));
    let text = track_text(&plan.plan.tracks[0], &track);
    assert!(
        text.contains(&format!(
            "its twins: {} holds no runs yet",
            root.join("nowhere").display()
        )),
        "{text}"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_family_is_dropped_when_it_loses_and_parked_when_it_never_trades() {
    let root = temp("drop");
    // Down 16% on day 5 and above its start again by day 40.
    let deep = root.join("deep");
    let dip = [(0, 100.0), (5 * D, 84.0), (40 * D, 101.0)];
    store(&deep, &run("d-000", &dip, THREE));
    // Down 1% with three campaigns.
    let losing = root.join("losing");
    store(&losing, &run("l-000", &[(0, 100.0), (40 * D, 99.0)], THREE));
    // One campaign in forty days.
    let quiet = root.join("quiet");
    store(
        &quiet,
        &run("q-000", &[(0, 100.0), (40 * D, 100.5)], &[(D, 1_000)]),
    );
    let families = |losing_gates: &str, quiet_gates: &str| {
        [
            family_yaml("deep", "a", &deep, ""),
            family_yaml("losing", "b", &losing, losing_gates),
            family_yaml("quiet", "c", &quiet, quiet_gates),
        ]
        .concat()
    };

    let (plan, track) = worked(&ladder_yaml(
        GATES,
        &families(
            ", gates: { drop_negative_after_campaigns: 3 }",
            ", gates: { park_after_days: 30 }",
        ),
    ));
    assert_eq!(
        track.families[0].standing,
        FamilyStanding::Dropped {
            rule: "drop_below_pct".into(),
            why: "its result was -16.00% on 2026-01-06, below the -15% of drop_below_pct".into()
        }
    );
    assert!(near(track.families[0].lowest_pct, -16.0));
    assert_eq!(track.families[0].lowest_at, day("2026-01-06"));
    assert!(near(track.families[0].result_pct, 1.0));
    assert_eq!(
        track.families[1].standing,
        FamilyStanding::Dropped {
            rule: "drop_negative_after_campaigns".into(),
            why: "its result is -1.00% after 3 campaign(s), below zero with the 3 of \
                  drop_negative_after_campaigns reached"
                .into()
        }
    );
    assert_eq!(
        track.families[2].standing,
        FamilyStanding::Parked {
            rule: "park_after_days".into(),
            why: "1 campaign(s) in 40.0 day(s), fewer than the 2 of park_below_campaigns after \
                  the 30 day(s) of park_after_days: untestable at this pace"
                .into()
        }
    );
    // Neither gets a share, and the track says so.
    assert!(track.families.iter().all(|f| f.share == 0.0));
    assert_eq!(track.cash_share, 1.0);
    let text = track_text(&plan.plan.tracks[0], &track);
    assert!(text.contains("dropped: its result was -16.00%"), "{text}");
    assert!(text.contains("parked: 1 campaign(s) in 40.0"), "{text}");
    assert!(
        text.contains("Nothing has passed: the track stays in cash."),
        "{text}"
    );
    // Three bets, none funded: together they are shown at an equal share
    // each, and each bet is its one family.
    assert!(track.joint.if_equal_shares);
    assert_eq!(track.joint.weights.len(), 3);
    assert!(track
        .joint
        .weights
        .iter()
        .all(|w| near(w.weight, 1.0 / 3.0)));
    assert!(near(track.joint.result_pct, (1.0 - 1.0 + 0.5) / 3.0));
    assert_eq!(track.bets.len(), 3);
    assert!(track.bets.iter().all(|b| b.joint.if_equal_shares
        && b.joint.weights.len() == 1
        && b.share == 0.0
        && b.result_pct_per_day.is_none()));

    // Below the rules' own limits the same families only still need
    // something: 10 campaigns and 180 days are not reached.
    let (_, track) = worked(&ladder_yaml(GATES, &families("", "")));
    assert_eq!(
        track.families[1].standing.text(),
        "needs a result of +0.00% over holding its value token (it is -1.00%)"
    );
    assert_eq!(
        track.families[2].standing.text(),
        "needs 2 more campaign(s) (1 of 3)"
    );

    // The ladder keeps no memory: a rule holds only while the tables show
    // it. Once the losing family is above zero it is no longer dropped.
    store(
        &losing,
        &run("l-000", &[(0, 100.0), (40 * D, 100.5)], THREE),
    );
    let (_, track) = worked(&ladder_yaml(
        GATES,
        &families(", gates: { drop_negative_after_campaigns: 3 }", ""),
    ));
    assert_eq!(track.families[1].standing, FamilyStanding::Passed);
    // The fall to -16% is still in the first family's tables: still dropped.
    assert!(matches!(
        track.families[0].standing,
        FamilyStanding::Dropped { .. }
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_family_without_runs_is_named_and_left_out_of_the_joint_line() {
    let root = temp("empty");
    let a = root.join("a");
    store(&a, &run("a-000", WAVE, THREE));
    let later = root.join("later");
    let families = [
        family_yaml("a", "below", &a, ""),
        family_yaml("later", "other", &later, ""),
    ]
    .concat();
    let (plan, track) = worked(&ladder_yaml(GATES, &families));
    // The folder is named on the track and on the family, which needs runs.
    let named = vec![later.display().to_string()];
    assert_eq!(plan.plan.tracks[0].empty, named);
    assert_eq!(track.families[1].empty, named);
    assert_eq!(
        track.families[1].standing.text(),
        format!(
            "needs forward runs in USDC or USDT under {}: there are none yet",
            later.display()
        )
    );
    // The other family is through its gates and holds its bet's share alone.
    assert_eq!(track.families[0].share, 0.5);
    assert_eq!(track.joint.weights.len(), 1);
    assert!(track.bets[1].joint.daily.is_empty());
    let text = track_text(&plan.plan.tracks[0], &track);
    assert!(
        text.contains("Plan: 50% to the bet `below` ($3000), all of it to a; 50% stays in cash."),
        "{text}"
    );
    assert!(
        text.contains("The bet `other`: none of its families has runs yet."),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "{} holds no runs yet; a paper run",
            later.display()
        )),
        "{text}"
    );

    // With no runs on the whole track there is no line to show.
    let (plan, track) = worked(&ladder_yaml(
        GATES,
        &family_yaml("later", "other", &later, ""),
    ));
    assert!(track.joint.daily.is_empty());
    assert_eq!(track.cash_share, 1.0);
    let text = track_text(&plan.plan.tracks[0], &track);
    assert!(
        text.contains("Together, if every family held an equal share: no family has runs yet."),
        "{text}"
    );
    assert!(!text.contains("The bet `other`"), "{text}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn families_of_one_bet_share_one_allocation_within_the_caps() {
    let root = temp("bets");
    // A: +2% over 40 days; one of its two runs traded.
    let a = root.join("a");
    store(&a, &run("a-000", WAVE, THREE));
    store(&a, &run("a-001", FLAT, &[]));
    // B: +4% over 40 days; both runs traded, on blocks of their own.
    let b = root.join("b");
    let up = [(0, 100.0), (40 * D, 104.0)];
    store(&b, &run("b-000", &up, THREE));
    store(
        &b,
        &run(
            "b-001",
            &up,
            &[(2 * D, 1_100), (13 * D, 2_100), (26 * D, 3_100)],
        ),
    );
    // C: +1% in its first 9 days.
    let c = root.join("c");
    store(
        &c,
        &Run {
            from: "2026-02-01",
            ..run("c-000", &[(0, 100.0), (9 * D, 101.0)], &[(D, 5_000)])
        },
    );
    let families = |c_bet: &str, c_gates: &str| {
        [
            family_yaml("a", "below", &a, ""),
            family_yaml("b", "below", &b, ""),
            family_yaml("c", c_bet, &c, c_gates),
        ]
        .concat()
    };

    // One bet, two of its three families through: the bet gets one share,
    // capped at a half, and the two split it.
    let (plan, track) = worked(&ladder_yaml(GATES, &families("below", "")));
    let share = |name: &str| {
        let family = track.families.iter().find(|f| f.family == name).unwrap();
        (family.share, family.capital_usd)
    };
    assert_eq!(share("a"), (0.25, Some(1_500.0)));
    assert_eq!(share("b"), (0.25, Some(1_500.0)));
    assert_eq!(share("c"), (0.0, None));
    assert_eq!(track.cash_share, 0.5);
    assert_eq!(track.bets.len(), 1);
    let bet = &track.bets[0];
    assert_eq!(bet.bet, "below");
    assert_eq!(bet.families, ["a", "b", "c"]);
    assert_eq!(bet.passed, ["a", "b"]);
    assert_eq!((bet.share, bet.capital_usd), (0.5, Some(3_000.0)));
    // (2 / 40 + 4 / 40) / 2 percent a day.
    assert!(near(bet.result_pct_per_day.unwrap(), 0.075));
    // A family's share goes equally to its runs that traded.
    let parts = |family: usize| -> Vec<(f64, Option<f64>)> {
        track.families[family]
            .runs
            .iter()
            .map(|r| (r.share, r.capital_usd))
            .collect()
    };
    assert_eq!(parts(0), [(0.25, Some(1_500.0)), (0.0, None)]);
    assert_eq!(parts(1), [(0.125, Some(750.0)), (0.125, Some(750.0))]);
    assert_eq!(parts(2), [(0.0, None)]);
    // The runs are listed with no share of their own, and the track's
    // cash is what the families leave.
    let runs = &plan.plan.tracks[0];
    assert_eq!(runs.lines.len(), 5);
    assert!(runs
        .lines
        .iter()
        .all(|l| l.share == 0.0 && l.capital_usd.is_none()));
    assert_eq!(runs.cash_share, 0.5);
    let text = track_text(runs, &track);
    assert!(
        text.contains(
            "Plan: 50% to the bet `below` ($3000), shared equally by a, b; 50% stays in cash."
        ),
        "{text}"
    );
    assert!(text.contains("; 12.5% of the track ($750)"), "{text}");
    assert!(text.contains("; never traded"), "{text}");
    assert_eq!(
        gates_text(&track.families[0].gates),
        "30 day(s) forward, 3 campaign(s), a result of at least +0.00% over holding its value \
         token, a drawdown within 10%; dropped below -15% at any time, or below zero once it has \
         10 campaign(s); parked with fewer than 2 campaign(s) after 180 day(s)"
    );
    assert!(
        text.contains(&format!(
            "its gates: {}",
            gates_text(&track.families[0].gates)
        )),
        "{text}"
    );

    // A lower cap is the bet's cap, not each family's.
    let capped = ladder_yaml(GATES, &families("below", "")).replace(
        "ladder: families",
        "ladder: families\nallocation: { min_share: 0.1, max_share: 0.3 }",
    );
    let (_, track) = worked(&capped);
    assert!(near(track.bets[0].share, 0.3));
    assert!(near(track.families[0].share, 0.15));
    assert!(near(track.families[1].share, 0.15));
    assert!(near(track.cash_share, 0.7));

    // C through its gates as a bet of its own: two bets, a half each, so
    // A and B together hold what C holds alone.
    let (_, track) = worked(&ladder_yaml(
        GATES,
        &families("other", ", gates: { min_days: 5, min_campaigns: 1 }"),
    ));
    let shares: Vec<f64> = track.families.iter().map(|f| f.share).collect();
    assert_eq!(shares, [0.25, 0.25, 0.5]);
    assert_eq!(
        track.bets.iter().map(|b| b.share).collect::<Vec<_>>(),
        [0.5, 0.5]
    );
    assert!(track.cash_share.abs() < 1e-12);
    // Nothing held in cash and two bets: each bet's line is its own.
    assert!(!track.joint.if_equal_shares);
    assert_eq!(track.joint.weights.len(), 3);
    assert_eq!(track.bets[1].joint.weights.len(), 1);
    assert!(near(track.bets[1].joint.weights[0].weight, 1.0));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_joint_line_holds_the_families_together_at_the_plans_shares() {
    let root = temp("joint");
    // Day by day: A 100, 110, 99, 105.6 and B 100, 100, 90, 101.
    let a = root.join("a");
    store(
        &a,
        &run(
            "a-000",
            &[(0, 100.0), (D, 110.0), (2 * D, 99.0), (3 * D, 105.6)],
            &[(3_600, 10)],
        ),
    );
    let b = root.join("b");
    store(
        &b,
        &run(
            "b-000",
            &[(0, 100.0), (D, 100.0), (2 * D, 90.0), (3 * D, 101.0)],
            &[(3_600, 20)],
        ),
    );
    let families = [
        family_yaml("a", "below", &a, ""),
        family_yaml("b", "below", &b, ""),
    ]
    .concat();
    let levels = |joint: &JointLine| -> Vec<f64> {
        joint.daily.iter().map(|point| point.equity_pct).collect()
    };
    let all_near = |levels: &[f64], wanted: &[f64]| {
        levels.len() == wanted.len() && levels.iter().zip(wanted).all(|(a, b)| near(*a, *b))
    };

    // Three days are not thirty: nothing has passed, and the line is what
    // an equal share of each would have made: 100, 105, 94.5, 103.3.
    let (plan, track) = worked(&ladder_yaml(GATES, &families));
    assert_eq!(track.cash_share, 1.0);
    let joint = &track.joint;
    assert!(joint.if_equal_shares);
    assert_eq!(joint.cash_weight, 0.0);
    assert_eq!(
        joint
            .weights
            .iter()
            .map(|w| (w.family.as_str(), w.weight))
            .collect::<Vec<_>>(),
        [("a", 0.5), ("b", 0.5)]
    );
    assert_eq!(
        (joint.from, joint.to),
        (day("2026-01-01"), day("2026-01-04"))
    );
    assert!(near(joint.days, 3.0));
    assert!(
        all_near(&levels(joint), &[100.0, 105.0, 94.5, 103.3]),
        "{joint:?}"
    );
    assert_eq!(
        joint.daily.iter().map(|p| p.time).collect::<Vec<_>>(),
        [0, D, 2 * D, 3 * D].map(|after| day("2026-01-01") + after)
    );
    assert!(near(joint.result_pct, 3.3));
    // From 105 to 94.5.
    assert!(near(joint.max_drawdown_pct, 10.0), "{joint:?}");
    assert_eq!(track.bets[0].joint, track.joint);
    let text = track_text(&plan.plan.tracks[0], &track);
    assert!(
        text.contains(
            "Together, if every family held an equal share: +3.30% over 3.0 day(s), worst \
             drawdown 10.00%."
        ),
        "{text}"
    );
    assert!(
        text.contains("    2026-01-01   100.00  105.00   94.50  103.30\n"),
        "{text}"
    );
    assert!(
        text.contains("The bet `below` (a, b) is that same line."),
        "{text}"
    );

    // Both through their gates: the bet holds a half, a quarter each, and
    // the track is 100, 102.5, 97.25, 101.65 with the other half in cash.
    let easy = GATES
        .replace("min_days: 30", "min_days: 1")
        .replace("min_campaigns: 3", "min_campaigns: 1")
        .replace("max_drawdown_pct: 10", "max_drawdown_pct: 20");
    let (plan, track) = worked(&ladder_yaml(&easy, &families));
    assert_eq!(track.cash_share, 0.5);
    let joint = &track.joint;
    assert!(!joint.if_equal_shares);
    assert_eq!(joint.cash_weight, 0.5);
    assert_eq!(
        joint
            .weights
            .iter()
            .map(|w| (w.family.as_str(), w.weight))
            .collect::<Vec<_>>(),
        [("a", 0.25), ("b", 0.25)]
    );
    assert!(
        all_near(&levels(joint), &[100.0, 102.5, 97.25, 101.65]),
        "{joint:?}"
    );
    assert!(near(joint.result_pct, 1.65));
    assert!(near(joint.max_drawdown_pct, 5.25 / 102.5 * 100.0));
    // The bet without the cash: its two families at a half each.
    let bet = &track.bets[0].joint;
    assert!(!bet.if_equal_shares);
    assert_eq!(bet.cash_weight, 0.0);
    assert!(all_near(&levels(bet), &[100.0, 105.0, 94.5, 103.3]));
    assert!(near(bet.max_drawdown_pct, 10.0));
    let text = track_text(&plan.plan.tracks[0], &track);
    assert!(
        text.contains(
            "Together at the plan's shares, 50% in cash: +1.65% over 3.0 day(s), worst drawdown \
             5.12%."
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "The bet `below` at the plan's shares (a, b): +3.30% over 3.0 day(s), worst \
             drawdown 10.00%."
        ),
        "{text}"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn lines_are_blended_step_by_step_and_sampled_once_a_day() {
    let a = vec![(0, 100.0), (D, 110.0), (D + D / 2, 120.0), (2 * D, 99.0)];
    // B begins a day later: flat at 100 until then.
    let b = vec![(D, 100.0), (2 * D, 90.0), (2 * D + 3_600, 95.0)];
    assert_eq!(level_at(&b, 0), 100.0);
    assert_eq!(level_at(&b, 2 * D + 10), 90.0);
    let line = blend(&[(a.as_slice(), 0.5), (b.as_slice(), 0.5)], 0.0, 0);
    assert_eq!(
        line,
        vec![
            (0, 100.0),
            (D, 105.0),
            (D + D / 2, 110.0),
            (2 * D, 94.5),
            (2 * D + 3_600, 97.0)
        ]
    );
    assert_eq!(average(&[a.clone(), b.clone()], 0), line);
    // The fall is measured from the peak between two days' points.
    assert!(near(worst_drawdown(&line), 15.5 / 110.0 * 100.0));
    assert_eq!(
        daily(&line),
        [(0, 100.0), (D, 105.0), (2 * D, 94.5), (2 * D + 3_600, 97.0)]
            .map(|(time, equity_pct)| DayPoint { time, equity_pct })
    );
    // A quarter in A and the rest in cash; a point exists at the start
    // even when no line has one there.
    assert_eq!(
        blend(&[(&a[1..], 0.25)], 0.75, 0)[..2],
        [(0, 100.0), (D, 102.5)]
    );
    assert_eq!(average(&[], 5), vec![(5, 100.0)]);
    assert!(daily(&[]).is_empty());
    assert_eq!(worst_drawdown(&[(0, 100.0), (1, 120.0)]), 0.0);
    assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
    assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
    assert_eq!(median(&[]), 0.0);

    // A run's line is in percent of its capital when it begins inside
    // the days counted, else of its equity at their first row.
    let member = |capital: Option<f64>| Member {
        candidate: Candidate {
            run_id: "m".into(),
            experiment: "x".into(),
            pool: "p".into(),
            value_token: "USDC".into(),
            sweep: String::new(),
            window_from: "1970-01-01".into(),
            window_to: "1970-01-02".into(),
            forward: true,
            agent: None,
            result_pct: 10.0,
            result_pct_usd: 10.0,
            hold_usd_pct: 0.0,
            campaigns: 0,
            max_drawdown_pct: 0.0,
            halted: false,
            curve: vec![(10, 50.0), (20, 75.0)],
        },
        capital,
        openings: Vec::new(),
    };
    assert_eq!(run_line(&member(None), 0), [(10, 100.0), (20, 150.0)]);
    assert_eq!(run_line(&member(Some(40.0)), 0), [(10, 125.0), (20, 187.5)]);
    assert_eq!(run_line(&member(Some(40.0)), 15), [(20, 100.0)]);
    assert!(run_line(&member(Some(40.0)), 30).is_empty());
}

#[test]
fn the_runs_of_a_family_track_are_listed_and_loaded_with_no_share_of_their_own() {
    let root = temp("runs");
    let results = root.join("rule");
    // Through the run gates on its own: 40 days, 3 campaigns, +4%.
    store(&results, &run("p-000", WAVE, THREE));
    store(
        &results,
        &run("p-001", &[(0, 100.0), (40 * D, 99.0)], THREE),
    );
    let file = root.join("ladder.yml");
    let write = |gates: &str| {
        std::fs::write(
            &file,
            ladder_yaml(
                GATES,
                &family_yaml("rule", "below", &results, &format!(", gates: {gates}")),
            ),
        )
        .unwrap();
        work_out_ladder(&file, &root.join("selection"), 1_800_000_000).unwrap()
    };

    // The family has not passed: no run is listed as passed, so nothing
    // tells the owner a candidate is through the gates.
    let (text, worked) = write("{ min_days: 60 }");
    assert_eq!(worked.with_a_share(), (0, Some(0)));
    let lines = &worked.plan.tracks[0].lines;
    assert_eq!(
        lines[0].standing,
        Standing::Forward {
            missing: vec![
                "its family `rule` to pass: on this track only families get shares".to_string()
            ]
        }
    );
    assert!(matches!(&lines[1].standing, Standing::Forward { missing }
        if missing[0].contains("it is -1.00%")));
    let rows = standing_rows(&worked.plan);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.stage == "forward" && r.share == 0.0));
    assert!(rows.iter().all(|r| r.cash_share == 1.0));
    assert!(
        text.contains(
            "Track `dollars`, by family: 1 family(ies), 2 forward run(s), 0 backtest(s) kept as \
             practice."
        ),
        "{text}"
    );
    assert!(
        text.contains("needs 20 more day(s) forward (40.0 of 60)"),
        "{text}"
    );
    assert!(text.contains("p-001"), "{text}");
    assert!(text.contains("nothing is sent"), "{text}");

    // The family through its gates, (104 + 99) / 2: the run that passes
    // the run gates is listed as passed, still with no share of its own.
    let (text, worked) = write("{}");
    assert_eq!(worked.with_a_share(), (0, Some(1)));
    let family = &worked.family_tracks[0].families[0];
    assert_eq!(family.standing, FamilyStanding::Passed);
    assert!(near(family.result_pct, 1.5));
    // Both runs opened at the same three blocks: three campaigns.
    assert_eq!(family.campaigns, 3);
    assert_eq!(family.share, 0.5);
    let lines = &worked.plan.tracks[0].lines;
    assert_eq!(lines[0].standing, Standing::Passed);
    assert!(lines
        .iter()
        .all(|l| l.share == 0.0 && l.capital_usd.is_none()));
    let rows = standing_rows(&worked.plan);
    assert_eq!(
        rows.iter().map(|r| r.stage.as_str()).collect::<Vec<_>>(),
        ["passed", "forward"]
    );
    assert!(rows.iter().all(|r| r.share == 0.0 && r.cash_share == 0.5));
    assert!(text.contains("50% to the bet `below` ($3000)"), "{text}");

    // The plan file holds the runs as before and the families beside
    // them, and reads back both ways.
    let path = root.join("selection/families.json");
    let read = read_ladder_plan(&path).unwrap();
    assert_eq!(read.plan, worked.plan);
    assert_eq!(read.with_a_share(), (0, Some(1)));
    // The owner's yes is to the bytes of this file, families included.
    crate::select_ops::approve(&path, "owner", 1_800_000_100).unwrap();
    let (approved, _) = crate::select_ops::approved_plan(&path, 86_400, 1_800_000_200).unwrap();
    assert_eq!(approved, worked.plan);
    assert_eq!(read.family_tracks.len(), 1);
    let (read_track, track) = (&read.family_tracks[0], &worked.family_tracks[0]);
    assert_eq!(read_track.families[0].standing, family.standing);
    assert_eq!(read_track.families[0].gates, family.gates);
    assert_eq!(read_track.families[0].runs.len(), 2);
    assert!(near(read_track.families[0].result_pct, family.result_pct));
    assert_eq!(read_track.bets[0].passed, ["rule"]);
    assert_eq!(read_track.joint.daily.len(), track.joint.daily.len());
    assert!(near(read_track.joint.result_pct, track.joint.result_pct));
    let bytes = std::fs::read(&path).unwrap();
    let plan: Plan = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(plan, worked.plan);
    let written: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(written["tracks"][0]["lines"][0]["stage"], "passed");
    let track = &written["family_tracks"][0];
    assert_eq!(track["track"], "dollars");
    assert_eq!(track["cash_share"], 0.5);
    assert_eq!(track["families"][0]["family"], "rule");
    assert_eq!(track["families"][0]["stage"], "passed");
    assert_eq!(track["families"][0]["share"], 0.5);
    assert_eq!(track["families"][0]["gates"]["min_days"], 30.0);
    assert_eq!(track["families"][0]["runs"][0]["share"], 0.25);
    assert_eq!(track["bets"][0]["bet"], "below");
    assert_eq!(track["bets"][0]["share"], 0.5);
    assert_eq!(track["joint"]["if_equal_shares"], false);
    assert_eq!(track["joint"]["daily"][0]["equity_pct"], 100.0);
    assert_eq!(
        track["bets"][0]["joint"]["daily"].as_array().unwrap().len(),
        41
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_ladder_without_families_is_worked_out_and_written_as_before() {
    let root = temp("plain");
    let results = root.join("runs");
    store(&results, &run("p-000", WAVE, THREE));
    store(
        &results,
        &run("p-001", &[(0, 100.0), (40 * D, 99.0)], THREE),
    );
    let plain = format!(
        "ladder: plain\ngates: {{ min_days: 30, min_campaigns: 3, min_result_pct: 0, \
         max_drawdown_pct: 5 }}\ntracks:\n  - {{ name: dollars, value_tokens: [USDC], results: \
         [{}], capital_usd: 1000 }}\n",
        results.display()
    );
    // `family_gates` with no family to hold against them changes nothing.
    let with_gates = plain.replace("tracks:", &format!("family_gates: {GATES}\ntracks:"));
    let file = root.join("ladder.yml");
    let mut written = Vec::new();
    for yaml in [&plain, &with_gates] {
        let parsed = parse_ladder(yaml).unwrap();
        assert_eq!(parsed.families, vec![Vec::new()]);
        assert_eq!(parsed.tracks[0].results, vec![results.clone()]);
        std::fs::write(&file, yaml).unwrap();
        let (text, worked) =
            work_out_ladder(&file, &root.join("selection"), 1_800_000_000).unwrap();
        assert!(worked.family_tracks.is_empty());
        assert_eq!(worked.with_a_share(), (1, None));
        let path = root.join("selection/plain.json");
        // The text is the plan's, and the file is the plan and no more.
        assert_eq!(
            text,
            format!(
                "{}\nWritten to {}.\n",
                plan_text(&worked.plan),
                path.display()
            )
        );
        assert!(!text.contains("by family"), "{text}");
        let bytes = std::fs::read_to_string(&path).unwrap();
        assert_eq!(bytes, serde_json::to_string_pretty(&worked.plan).unwrap());
        assert!(!bytes.contains("family_tracks"));
        // The runs stand on their own: one passed and holds its share.
        let lines = &worked.plan.tracks[0].lines;
        assert_eq!(lines[0].standing, Standing::Passed);
        assert_eq!((lines[0].share, lines[0].capital_usd), (0.5, Some(500.0)));
        assert!(text.contains("50% to p-000 ($500)"), "{text}");
        written.push(bytes);
    }
    assert_eq!(written[0], written[1]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_ladder_file_must_set_every_familys_gates_and_drop_rules() {
    let family = "      - { name: a, bet: below, results: [runs/a] }\n";
    let file = parse_ladder(&ladder_yaml(GATES, family)).unwrap();
    assert_eq!(file.families.len(), 1);
    let parsed = &file.families[0][0];
    assert_eq!((parsed.name.as_str(), parsed.bet.as_str()), ("a", "below"));
    assert_eq!(parsed.since, None);
    assert!(parsed.twins.is_empty());
    assert_eq!(
        parsed.gates,
        FamilyGates {
            min_days: 30.0,
            min_campaigns: 3,
            min_result_pct: 0.0,
            max_drawdown_pct: 10.0,
            beat_twins: None,
            drop_below_pct: -15.0,
            drop_negative_after_campaigns: 10,
            park_after_days: 180.0,
            park_below_campaigns: 2,
        }
    );
    // The track's runs are those of its families' folders.
    assert_eq!(file.tracks[0].results, vec![PathBuf::from("runs/a")]);

    // A family's own gates go over the file's, one by one.
    let own = "      - { name: a, bet: below, since: 2026-12-02, results: [runs/a, runs/b], \
               twins: [runs/t], gates: { max_drawdown_pct: 12, beat_twins: median } }\n";
    let file = parse_ladder(&ladder_yaml(GATES, own)).unwrap();
    let parsed = &file.families[0][0];
    assert_eq!(parsed.gates.max_drawdown_pct, 12.0);
    assert_eq!(parsed.gates.beat_twins, Some(BeatTwins::Median));
    assert_eq!(parsed.gates.min_days, 30.0);
    assert_eq!(parsed.since, Some("2026-12-02".parse().unwrap()));
    assert_eq!(parsed.twins, vec![PathBuf::from("runs/t")]);
    assert_eq!(file.tracks[0].results.len(), 2);

    // A gate or a drop rule given nowhere is refused by name; given by
    // the family alone it is enough.
    let without = GATES.replace("max_drawdown_pct: 10, ", "");
    let refused = format!(
        "{:#}",
        parse_ladder(&ladder_yaml(&without, family)).unwrap_err()
    );
    assert!(
        refused.contains("track `dollars`")
            && refused.contains("family `a` has no `max_drawdown_pct`"),
        "{refused}"
    );
    assert!(refused.contains("under `family_gates`"), "{refused}");
    assert!(parse_ladder(&ladder_yaml(&without, own)).is_ok());
    let refused = format!("{:#}", parse_ladder(&ladder_yaml("{}", own)).unwrap_err());
    for name in [
        "`min_days`",
        "`min_campaigns`",
        "`min_result_pct`",
        "`drop_below_pct`",
        "`drop_negative_after_campaigns`",
        "`park_after_days`",
        "`park_below_campaigns`",
    ] {
        assert!(refused.contains(name), "{name}: {refused}");
    }
    assert!(!refused.contains("`max_drawdown_pct`"), "{refused}");
    assert!(!refused.contains("`beat_twins`"), "{refused}");

    // What a family must name, and what makes no sense.
    for (from, to, says) in [
        ("bet: below, ", "", "needs `bet`"),
        ("results: [runs/a]", "results: []", "needs `results`"),
        ("name: a,", "name: a, since: 2026-13-40,", "since"),
        ("name: a,", "name: a, sinse: 2026-12-02,", "sinse"),
        (
            "results: [runs/a]",
            "results: [runs/a], twins: [runs/a]",
            "both its results and its twins",
        ),
        (
            "results: [runs/a]",
            "results: [runs/a], gates: { min_day: 3 }",
            "min_day",
        ),
        (
            "results: [runs/a]",
            "results: [runs/a], gates: { beat_twins: mean }",
            "mean",
        ),
        (
            "results: [runs/a]",
            "results: [runs/a], gates: { drop_below_pct: 0 }",
            "drop_below_pct must be below 0",
        ),
        (
            "results: [runs/a]",
            "results: [runs/a], gates: { min_days: 0 }",
            "min_days must be above 0",
        ),
        (
            "results: [runs/a]",
            "results: [runs/a], gates: { max_drawdown_pct: -1 }",
            "max_drawdown_pct must be above 0",
        ),
        (
            "results: [runs/a]",
            "results: [runs/a], gates: { drop_negative_after_campaigns: 0 }",
            "drop_negative_after_campaigns must be 1 or more",
        ),
        (
            "results: [runs/a]",
            "results: [runs/a], gates: { park_after_days: 0 }",
            "park_after_days must be above 0",
        ),
    ] {
        let yaml = ladder_yaml(GATES, &family.replace(from, to));
        let refused = format!("{:#}", parse_ladder(&yaml).unwrap_err());
        assert!(refused.contains(says), "{to}: {refused}");
    }
    // Two families of one name, or with one folder; a track with both
    // runs and families; two tracks of one name.
    let two = |second: &str| format!("{family}{second}");
    for (families, says) in [
        (
            two("      - { name: a, bet: below, results: [runs/b] }\n"),
            "names the family `a` twice",
        ),
        (
            two("      - { name: b, bet: below, results: [runs/a] }\n"),
            "already belongs to the family `a`",
        ),
        (
            two("    results: [runs/c]\n"),
            "names both `results` and `families`",
        ),
        (
            two("  - { name: dollars, value_tokens: [USDC], results: [runs/c] }\n"),
            "two tracks are called `dollars`",
        ),
    ] {
        let refused = format!(
            "{:#}",
            parse_ladder(&ladder_yaml(GATES, &families)).unwrap_err()
        );
        assert!(refused.contains(says), "{families}: {refused}");
    }
}

#[test]
fn the_ladder_files_in_the_repository_are_read() {
    let selection = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../selection");

    // The example is a ladder of runs, as it was.
    let example = std::fs::read_to_string(selection.join("ladder.example.yml")).unwrap();
    let file = parse_ladder(&example).unwrap();
    assert_eq!(file.ladder, "example");
    assert_eq!(file.families, vec![Vec::new()]);
    assert_eq!(
        file.tracks[0].results,
        ["runs/forward-rules", "runs/mandates-forward"].map(PathBuf::from)
    );
    // Its commented track of families, put in the place of its track of
    // runs, is one too.
    let (head, tail) = example.split_once("\ntracks:\n").unwrap();
    let commented: Vec<&str> = tail
        .lines()
        .filter_map(|line| line.strip_prefix("#  "))
        .collect();
    assert!(commented.len() > 5, "{commented:?}");
    let with_families = format!(
        "{head}\ntracks:\n{}\n",
        commented
            .iter()
            .map(|line| format!("  {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let file = parse_ladder(&with_families).unwrap();
    assert_eq!(file.families[0].len(), 1, "{with_families}");
    let family = &file.families[0][0];
    assert_eq!(family.name, "dip-buyer");
    assert_eq!(family.since, Some("2026-12-02".parse().unwrap()));
    assert_eq!(family.gates.max_drawdown_pct, 10.0);

    // The audit's proposal: three families, one bet.
    let proposed = std::fs::read_to_string(selection.join("ladder.proposed.yml")).unwrap();
    assert!(proposed.contains("the owner has not confirmed these numbers"));
    let file = parse_ladder(&proposed).unwrap();
    assert_eq!(file.ladder, "proposed");
    assert_eq!(file.gates, parse_ladder(&example).unwrap().gates);
    assert_eq!(file.tracks.len(), 1);
    assert_eq!(file.tracks[0].capital_usd, Some(6_000.0));
    let families = &file.families[0];
    let shape: Vec<(&str, &str, String, f64)> = families
        .iter()
        .map(|f| {
            (
                f.name.as_str(),
                f.bet.as_str(),
                f.since.unwrap().to_string(),
                f.gates.max_drawdown_pct,
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            (
                "regime",
                "dollars-below-eth",
                "2026-11-28".to_string(),
                10.0
            ),
            (
                "band-farming",
                "dollars-below-eth",
                "2026-12-02".to_string(),
                12.0
            ),
            (
                "dip-buyer",
                "dollars-below-eth",
                "2026-12-02".to_string(),
                10.0
            ),
        ]
    );
    for family in families {
        assert_eq!(
            family.gates,
            FamilyGates {
                min_days: 90.0,
                min_campaigns: 10,
                min_result_pct: 0.0,
                max_drawdown_pct: family.gates.max_drawdown_pct,
                beat_twins: Some(BeatTwins::Median),
                drop_below_pct: -15.0,
                drop_negative_after_campaigns: 10,
                park_after_days: 180.0,
                park_below_campaigns: 5,
            }
        );
        assert_eq!(family.results.len(), 2);
        assert_eq!(family.twins.len(), 1);
    }
    assert_eq!(
        families[2].results,
        ["runs/paper/forward-dip-usdc", "runs/paper/forward-dip-usdt"].map(PathBuf::from)
    );
    assert_eq!(
        families[2].twins,
        vec![PathBuf::from("runs/forward-twins/dip")]
    );

    // Worked out where only the dip buyer's paper runs exist: the twins
    // it must beat are said to be missing, and the other families' runs.
    let root = temp("proposed");
    let here = proposed.replace("runs/", &format!("{}/runs/", root.display()));
    let dip = root.join("runs/paper/forward-dip-usdc");
    store(
        &dip,
        &Run {
            from: "2026-12-01",
            ..run(
                "forward-dip-usdc-000",
                &[(0, 100.0), (D, 100.0), (5 * D, 111.8), (7 * D, 111.8)],
                &[(4 * D, 26_560_000)],
            )
        },
    );
    store(
        &dip,
        &Run {
            from: "2026-12-01",
            ..run(
                "forward-dip-usdc-001",
                &[(0, 100.0), (D, 100.0), (7 * D, 100.0)],
                &[],
            )
        },
    );
    let worked = ladder(&parse_ladder(&here).unwrap(), 1_800_000_000).unwrap();
    let track = &worked.family_tracks[0];
    let twins = root.join("runs/forward-twins/dip");
    assert_eq!(
        track.families[2].standing.text(),
        format!(
            "needs 84 more day(s) forward (6.0 of 90); 9 more campaign(s) (1 of 10); \
             random-entry twins to beat: {} holds no runs yet",
            twins.display()
        )
    );
    assert!(near(track.families[2].result_pct, 5.9));
    assert!(track.families[0]
        .standing
        .text()
        .starts_with("needs forward runs in USDC or USDT under "));
    assert!(track.families[0]
        .standing
        .text()
        .ends_with("there are none yet"));
    assert_eq!(track.cash_share, 1.0);
    // One bet: its line is the dip buyer's, the only family with runs.
    assert_eq!(track.bets.len(), 1);
    assert_eq!(
        track.bets[0].families,
        ["regime", "band-farming", "dip-buyer"]
    );
    assert_eq!(track.joint.weights.len(), 1);
    assert!(near(track.joint.result_pct, 5.9));
    let text = crate::select_cmd::ladder_text(&worked.plan, &worked.family_tracks);
    assert!(
        text.contains(&format!(
            "{} holds no runs yet",
            root.join("runs/paper/forward-regime-usdc").display()
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("its twins: {} holds no runs yet", twins.display())),
        "{text}"
    );
    std::fs::remove_dir_all(root).unwrap();
}
