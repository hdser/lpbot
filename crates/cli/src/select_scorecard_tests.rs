//! The scorecard, on small result tables written here.

use super::*;
use std::path::Path;

use lpbot_sim::tables::{write_table, Column};

const D: u64 = 86_400;

/// One run as `lpbot run` writes it.
struct Run<'a> {
    id: &'a str,
    experiment: &'a str,
    pool: &'a str,
    value: &'a str,
    sweep: &'a str,
    capital_usd: f64,
    start_capital: f64,
    result_pct: f64,
    fees: f64,
    gas: f64,
    drawdown: f64,
    /// `chain`, or the fixed gwei.
    gas_prices: Option<f64>,
    /// The gas to open, to close and for a swap, where the config says.
    gas_units: Option<[u64; 3]>,
    /// Days after the window's first, equity, price.
    line: &'a [(u64, f64, f64)],
    /// Each campaign's result and `delta_hedge_pnl`.
    campaigns: &'a [(f64, f64)],
    /// Leave `delta_hedge_pnl` out, as a run from before the column.
    without_hedge: bool,
    /// The day each campaign opened and closed, after the window's
    /// first. Empty writes no times or blocks, as a table without them.
    spans: &'a [(u64, u64)],
}

/// The block the tables here give a day after the window's first.
fn block_of(day: u64) -> u64 {
    1_000_000 + 7_200 * day
}

fn run<'a>(id: &'a str) -> Run<'a> {
    Run {
        id,
        experiment: "score-usdc",
        pool: "USDC/WETH 0.3",
        value: "USDC",
        sweep: "",
        capital_usd: 2_000.0,
        start_capital: 2_000.0,
        result_pct: 0.0,
        fees: 0.0,
        gas: 0.0,
        drawdown: 0.0,
        gas_prices: Some(0.9),
        gas_units: None,
        line: &[(0, 2_000.0, 0.0005), (30, 2_000.0, 0.0005)],
        campaigns: &[],
        without_hedge: false,
        spans: &[],
    }
}

fn first_day() -> u64 {
    "2026-01-01".parse::<Day>().unwrap().start()
}

fn store(results: &Path, run: &Run) {
    let text = |v: &str| Column::Text(vec![Some(v.to_string())]);
    let float = |v: f64| Column::Float(vec![Some(v)]);
    let units = run.gas_units.map_or(String::new(), |[open, close, swap]| {
        format!(", gas_units: {{ open: {open}, close: {close}, swap: {swap} }}")
    });
    let config = match run.gas_prices {
        Some(gwei) => format!("costs: {{ gas: fixed, gas_price_gwei: {gwei}{units} }}\n"),
        None => format!("costs: {{ gas: chain, gas_price_gwei: 1.0{units} }}\n"),
    };
    let runs = Table {
        name: "runs".into(),
        columns: vec![
            ("run_id".into(), text(run.id)),
            ("experiment".into(), text(run.experiment)),
            ("pool".into(), text(run.pool)),
            ("value_token".into(), text(run.value)),
            ("sweep".into(), text(run.sweep)),
            ("window_from".into(), text("2026-01-01")),
            ("window_to".into(), text("2026-01-31")),
            ("capital_usd".into(), float(run.capital_usd)),
            ("start_capital".into(), float(run.start_capital)),
            ("result_pct".into(), float(run.result_pct)),
            ("fees".into(), float(run.fees)),
            ("gas".into(), float(run.gas)),
            (
                "gas_prices".into(),
                text(if run.gas_prices.is_some() {
                    "fixed"
                } else {
                    "chain"
                }),
            ),
            ("max_drawdown_pct".into(), float(run.drawdown)),
            ("config_yaml".into(), text(&config)),
        ],
    };
    write_table(results, run.id, &runs).unwrap();
    let ids = |rows: usize| Column::Text(vec![Some(run.id.to_string()); rows]);
    let series = Table {
        name: "series".into(),
        columns: vec![
            ("run_id".into(), ids(run.line.len())),
            (
                "time".into(),
                Column::Int(
                    run.line
                        .iter()
                        .map(|point| Some((first_day() + point.0 * D) as i64))
                        .collect(),
                ),
            ),
            (
                "block".into(),
                Column::Int(
                    run.line
                        .iter()
                        .map(|point| Some(block_of(point.0) as i64))
                        .collect(),
                ),
            ),
            (
                "equity".into(),
                Column::Float(run.line.iter().map(|point| Some(point.1)).collect()),
            ),
            (
                "price".into(),
                Column::Float(run.line.iter().map(|point| Some(point.2)).collect()),
            ),
        ],
    };
    write_table(results, run.id, &series).unwrap();
    let mut columns = vec![
        ("run_id".into(), ids(run.campaigns.len())),
        (
            "result".into(),
            Column::Float(run.campaigns.iter().map(|c| Some(c.0)).collect()),
        ),
    ];
    if !run.without_hedge {
        columns.push((
            "delta_hedge_pnl".into(),
            Column::Float(run.campaigns.iter().map(|c| Some(c.1)).collect()),
        ));
    }
    if !run.spans.is_empty() {
        let ints = |of: &dyn Fn(&(u64, u64)) -> u64| {
            Column::Int(run.spans.iter().map(|span| Some(of(span) as i64)).collect())
        };
        columns.push(("opened_time".into(), ints(&|span| first_day() + span.0 * D)));
        columns.push(("closed_time".into(), ints(&|span| first_day() + span.1 * D)));
        columns.push(("opened_block".into(), ints(&|span| block_of(span.0))));
        columns.push(("closed_block".into(), ints(&|span| block_of(span.1))));
    }
    let campaigns = Table {
        name: "campaigns".into(),
        columns,
    };
    write_table(results, run.id, &campaigns).unwrap();
}

fn temp(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lpbot-select-scorecard-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn day(text: &str) -> Day {
    text.parse().unwrap()
}

/// Two runs of one capital and gas: one that made 10% and one that lost
/// 2%.
fn two_runs(results: &Path) {
    store(
        results,
        &Run {
            result_pct: 10.0,
            fees: 300.0,
            gas: 20.0,
            drawdown: 4.0,
            line: &[(0, 2_000.0, 0.0005), (30, 2_200.0, 0.0004)],
            campaigns: &[(150.0, -60.0), (80.0, 0.0), (-40.0, 20.0), (10.0, 0.0)],
            ..run("a")
        },
    );
    store(
        results,
        &Run {
            result_pct: -2.0,
            fees: 100.0,
            gas: 10.0,
            drawdown: 6.0,
            line: &[(0, 2_000.0, 0.0005), (30, 1_960.0, 0.0004)],
            campaigns: &[(-50.0, 30.0), (10.0, 10.0)],
            ..run("b")
        },
    );
}

#[test]
fn a_line_is_the_average_of_its_runs_and_says_what_the_result_is_made_of() {
    let results = temp("line");
    two_runs(&results);
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = scorecard("R1", &runs, &[], &[], Vec::new());

    assert_eq!(card.runs, 2);
    assert_eq!(card.lines.len(), 1);
    let line = &card.lines[0];
    assert_eq!((line.capital_usd, line.gas.as_str()), (2_000.0, "0.9 gwei"));
    assert_eq!((line.runs, line.above_zero), (2, 1));
    assert!(near(line.result, 4.0));
    // 300 and 100 of 2,000 are 15% and 5%; 20 and 10 are 1% and 0.5%.
    assert!(near(line.fees, 10.0));
    assert!(near(line.gas_cost, 0.75));
    // The result without fees and gas: 4 - 10 + 0.75.
    assert!(near(line.price, -5.25));
    // A short would have lost 40 on the first run and made 40 on the
    // second: the positions' direction made +2% and -2%.
    assert!(near(line.direction.unwrap(), 0.0));
    assert!(near(line.hedged.unwrap(), 4.0));
    assert!(near(line.campaigns, 3.0));
    // 150 + 80 + 10 of 2,000 is 12%; the second run has two campaigns,
    // which made -2%.
    assert!(near(line.best_three, 5.0));
    assert!(near(line.worst_campaign.unwrap(), -2.5));
    assert!(near(line.drawdown, 5.0));
    assert!(near(line.worst_drawdown, 6.0));
    assert_eq!(line.periods.len(), 1);
    // Equity went from 2,000 to 2,200 and to 1,960.
    assert!(near(line.periods[0].unwrap(), 4.0));
}

#[test]
fn runs_are_grouped_by_capital_and_by_the_gas_they_were_charged() {
    let results = temp("groups");
    store(
        &results,
        &Run {
            result_pct: 1.0,
            ..run("fixed-2k")
        },
    );
    store(
        &results,
        &Run {
            result_pct: 2.0,
            gas_prices: None,
            ..run("chain-2k")
        },
    );
    store(
        &results,
        &Run {
            result_pct: 3.0,
            capital_usd: 6_000.0,
            start_capital: 6_000.0,
            gas_prices: None,
            ..run("chain-6k")
        },
    );
    store(
        &results,
        &Run {
            result_pct: 5.0,
            capital_usd: 6_000.0,
            start_capital: 6_000.0,
            gas_prices: None,
            ..run("chain-6k-again")
        },
    );
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = scorecard("R1", &runs, &[], &[], Vec::new());
    let lines: Vec<(f64, &str, usize, f64)> = card
        .lines
        .iter()
        .map(|line| (line.capital_usd, line.gas.as_str(), line.runs, line.result))
        .collect();
    assert_eq!(
        lines,
        vec![
            (2_000.0, "0.9 gwei", 1, 1.0),
            (2_000.0, "as paid", 1, 2.0),
            (6_000.0, "as paid", 2, 4.0),
        ]
    );
}

#[test]
fn the_runs_are_chosen_by_folder_experiment_and_swept_setting() {
    let (first, second) = (temp("choose-a"), temp("choose-b"));
    store(
        &first,
        &Run {
            experiment: "r1stop-usdc",
            sweep: "entry.width_ticks=600; exit.max_loss_pct=5; pool=0xabc",
            ..run("stop-5")
        },
    );
    store(
        &first,
        &Run {
            experiment: "r1stop-usdc",
            sweep: "entry.width_ticks=600; exit.max_loss_pct=50; pool=0xabc",
            ..run("stop-50")
        },
    );
    store(
        &first,
        &Run {
            experiment: "r1stop-route-usdc",
            sweep: "entry.width_ticks=600; exit.max_loss_pct=5; pool=0xabc",
            ..run("routed")
        },
    );
    store(
        &second,
        &Run {
            experiment: "r1score-usdc-6k",
            sweep: "entry.width_ticks=1200; exit.max_loss_pct=5; pool=0xabc",
            ..run("score")
        },
    );
    let ids = |experiments: &[&str], settings: &[(&str, &str)]| -> Vec<String> {
        let experiments: Vec<String> = experiments.iter().map(|e| e.to_string()).collect();
        let settings: Vec<(String, String)> = settings
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        read_runs(&[first.clone(), second.clone()], &experiments, &settings)
            .unwrap()
            .into_iter()
            .map(|run| run.run_id)
            .collect()
    };
    assert_eq!(ids(&[], &[]), ["routed", "stop-5", "stop-50", "score"]);
    // A prefix, and one of several.
    assert_eq!(ids(&["r1stop-us"], &[]), ["stop-5", "stop-50"]);
    assert_eq!(
        ids(&["r1stop-us", "r1score-"], &[]),
        ["stop-5", "stop-50", "score"]
    );
    // A setting is matched whole: 5 is not 50.
    assert_eq!(
        ids(&[], &[("exit.max_loss_pct", "5")]),
        ["routed", "stop-5", "score"]
    );
    // Every setting asked for must hold.
    assert_eq!(
        ids(
            &["r1stop-us"],
            &[("exit.max_loss_pct", "5"), ("entry.width_ticks", "600")]
        ),
        ["stop-5"]
    );

    // Nothing chosen says what was asked for and what is there.
    let error = read_runs(
        std::slice::from_ref(&first),
        &["r9-".to_string()],
        &[("exit.max_loss_pct".to_string(), "5".to_string())],
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("no runs under"), "{error}");
    assert!(error.contains("starting with r9-"), "{error}");
    assert!(error.contains("with exit.max_loss_pct=5"), "{error}");
    assert!(error.contains("r1stop-route-usdc, r1stop-usdc"), "{error}");

    // A folder without runs names the command that writes them.
    let error = read_runs(&[temp("choose-empty")], &[], &[])
        .unwrap_err()
        .to_string();
    assert!(error.contains("holds no runs"), "{error}");
    assert!(error.contains("lpbot run"), "{error}");
}

#[test]
fn a_setting_asked_for_must_be_written_as_setting_and_value() {
    assert_eq!(
        parse_setting("exit.max_loss_pct = 5").unwrap(),
        ("exit.max_loss_pct".to_string(), "5".to_string())
    );
    assert_eq!(
        parse_setting("exit.max_loss_pct=null").unwrap().1,
        "null".to_string()
    );
    for wrong in ["exit.max_loss_pct", "=5", ""] {
        let error = parse_setting(wrong).unwrap_err().to_string();
        assert!(error.contains("<setting>=<value>"), "{error}");
    }
}

#[test]
fn a_period_is_the_change_of_the_line_between_two_cuts() {
    let line = [(100, 100.0), (200, 110.0), (300, 99.0), (400, 120.0)];
    // No cut: the whole line.
    let whole = period_changes(&line, &[]);
    assert_eq!(whole.len(), 1);
    assert!(near(whole[0].unwrap(), 20.0));
    // Cut at a point, and between two points, where the last value stands.
    let cut = period_changes(&line, &[200, 350]);
    assert!(near(cut[0].unwrap(), 10.0));
    assert!(near(cut[1].unwrap(), -10.0));
    assert!(near(cut[2].unwrap(), 100.0 * (120.0 / 99.0 - 1.0)));
    // A cut before the line starts or after it ends leaves the periods
    // it bounds empty, and the others whole.
    let early = period_changes(&line, &[50, 200]);
    assert_eq!((early[0], early[1]), (None, None));
    assert!(near(early[2].unwrap(), 100.0 * (120.0 / 110.0 - 1.0)));
    let late = period_changes(&line, &[200, 500]);
    assert!(near(late[0].unwrap(), 10.0));
    assert_eq!((late[1], late[2]), (None, None));
    // A cut at the line's own first second makes an empty first period.
    let at_start = period_changes(&line, &[100]);
    assert_eq!(at_start[0], None);
    assert!(near(at_start[1].unwrap(), 20.0));
    // Nothing to measure.
    assert_eq!(period_changes(&[], &[200]), vec![None, None]);
    assert_eq!(period_changes(&[(100, 0.0), (200, 5.0)], &[]), vec![None]);
}

#[test]
fn periods_are_averaged_over_the_runs_that_cover_them() {
    let results = temp("periods");
    store(
        &results,
        &Run {
            result_pct: -1.0,
            line: &[
                (0, 2_000.0, 0.0005),
                (10, 2_200.0, 0.0005),
                (30, 1_980.0, 0.0005),
            ],
            ..run("whole")
        },
    );
    // A run that starts on the day of the cut has no first period.
    store(
        &results,
        &Run {
            result_pct: 4.0,
            line: &[(10, 2_000.0, 0.0005), (30, 2_080.0, 0.0005)],
            ..run("late")
        },
    );
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = scorecard("R1", &runs, &[], &[day("2026-01-11")], Vec::new());
    let periods = &card.lines[0].periods;
    assert_eq!(periods.len(), 2);
    assert!(near(periods[0].unwrap(), 10.0));
    // -10% and +4%.
    assert!(near(periods[1].unwrap(), -3.0));
    assert_eq!(
        period_names(&card),
        ["2026-01-01 to 2026-01-10", "2026-01-11 to 2026-01-31"]
    );
}

#[test]
fn the_other_token_and_half_of_each_are_worked_out_over_the_same_days() {
    let results = temp("benchmarks");
    // A dollar bought 0.0005 ETH, then 0.0004: ETH went from $2,000 to
    // $2,500, by way of $1,600 on the tenth day.
    store(
        &results,
        &Run {
            line: &[
                (0, 2_000.0, 0.0005),
                (10, 2_000.0, 0.000625),
                (30, 2_000.0, 0.0004),
            ],
            ..run("usdc")
        },
    );
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = scorecard("R1", &runs, &[], &[day("2026-01-11")], Vec::new());
    let other = &card.benchmarks[0];
    assert_eq!(other.name, "Holding the other token");
    assert!(near(other.whole.unwrap(), 25.0));
    assert!(near(other.periods[0].unwrap(), -20.0));
    assert!(near(other.periods[1].unwrap(), 56.25));
    let half = &card.benchmarks[1];
    assert_eq!(half.name, "Half of each");
    assert!(near(half.whole.unwrap(), 12.5));
    assert!(near(half.periods[0].unwrap(), -10.0));

    // A second pool, whose other token fell 20%: the average, and the
    // name says so. Two runs of one pool count once.
    store(
        &results,
        &Run {
            pool: "WBTC/USDC 0.3",
            line: &[(0, 2_000.0, 0.00002), (30, 2_000.0, 0.000025)],
            ..run("wbtc")
        },
    );
    store(
        &results,
        &Run {
            pool: "WBTC/USDC 0.3",
            line: &[(0, 2_000.0, 0.00002), (30, 2_100.0, 0.000025)],
            ..run("wbtc-again")
        },
    );
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = scorecard("R1", &runs, &[], &[], Vec::new());
    assert_eq!(
        card.benchmarks[0].name,
        "Holding the other token (average of 2 pools)"
    );
    assert!(near(card.benchmarks[0].whole.unwrap(), 2.5));
    assert!(near(card.benchmarks[1].whole.unwrap(), 1.25));
    assert!(card.benchmarks[0].periods.is_empty());
}

#[test]
fn a_benchmark_the_tables_do_not_hold_is_given_with_its_periods() {
    let lending = parse_benchmark("Lending USDC=19.2,12.4,6.0", 2).unwrap();
    assert_eq!(lending.name, "Lending USDC");
    assert_eq!(lending.whole, Some(19.2));
    assert_eq!(lending.periods, vec![Some(12.4), Some(6.0)]);
    // The whole alone, with a percent sign, a name with an equals sign.
    let whole = parse_benchmark("Lending at 5%=19.2%", 2).unwrap();
    assert_eq!(whole.name, "Lending at 5%");
    assert_eq!(whole.whole, Some(19.2));
    assert_eq!(whole.periods, vec![None, None]);
    let named = parse_benchmark("a=b=-3", 1).unwrap();
    assert_eq!((named.name.as_str(), named.whole), ("a=b", Some(-3.0)));

    let error = parse_benchmark("Lending USDC=19.2,12.4", 2)
        .unwrap_err()
        .to_string();
    assert!(error.contains("gives 1 period(s)"), "{error}");
    assert!(error.contains("the scorecard has 2"), "{error}");
    for wrong in ["Lending", "Lending=", "=4", "Lending=much"] {
        let error = parse_benchmark(wrong, 1).unwrap_err().to_string();
        assert!(error.contains("<name>=<percent>"), "{wrong}: {error}");
    }
}

#[test]
fn a_run_from_before_the_hedge_column_leaves_direction_empty() {
    let results = temp("no-hedge");
    two_runs(&results);
    store(
        &results,
        &Run {
            result_pct: 1.0,
            campaigns: &[(20.0, 0.0)],
            without_hedge: true,
            ..run("old")
        },
    );
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = scorecard("R1", &runs, &[], &[], Vec::new());
    let line = &card.lines[0];
    assert_eq!(line.runs, 3);
    assert_eq!((line.direction, line.hedged), (None, None));
    // The rest still stands.
    assert!(near(line.result, 3.0));
    assert!(near(line.worst_campaign.unwrap(), -2.5));
}

#[test]
fn a_run_without_campaigns_counts_in_every_average() {
    let results = temp("flat");
    two_runs(&results);
    store(&results, &run("flat"));
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let line = &scorecard("R1", &runs, &[], &[], Vec::new()).lines[0];
    assert_eq!((line.runs, line.above_zero), (3, 1));
    assert!(near(line.result, 8.0 / 3.0));
    assert!(near(line.campaigns, 2.0));
    assert!(near(line.best_three, 10.0 / 3.0));
    // Nothing to hedge is a direction of zero, not an unknown one.
    assert!(near(line.direction.unwrap(), 0.0));

    // Alone, it has no worst campaign.
    let flat = temp("flat-alone");
    store(&flat, &run("flat"));
    let runs = read_runs(&[flat], &[], &[]).unwrap();
    let line = &scorecard("R1", &runs, &[], &[], Vec::new()).lines[0];
    assert_eq!(line.worst_campaign, None);
    assert!(near(line.best_three, 0.0));
}

#[test]
fn the_gas_is_named_from_the_run() {
    let results = temp("gas");
    store(&results, &run("fixed"));
    store(
        &results,
        &Run {
            gas_prices: None,
            ..run("chain")
        },
    );
    store(
        &results,
        &Run {
            gas_prices: Some(5.0),
            ..run("five")
        },
    );
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let gas: Vec<(&str, &str)> = runs
        .iter()
        .map(|run| (run.run_id.as_str(), run.gas.as_str()))
        .collect();
    assert_eq!(
        gas,
        [
            ("chain", "as paid"),
            ("five", "5 gwei"),
            ("fixed", "0.9 gwei")
        ]
    );

    // A fixed price the stored config does not say.
    let table = Table {
        name: "runs".into(),
        columns: vec![(
            "gas_prices".into(),
            Column::Text(vec![Some("fixed".into())]),
        )],
    };
    assert_eq!(gas_label(&table), "fixed");
}

/// What the base config charges, and what a campaign through the Safe
/// measured.
const BASE_UNITS: [u64; 3] = [450_000, 300_000, 180_000];
const SAFE_UNITS: [u64; 3] = [780_000, 425_000, 455_000];

#[test]
fn the_gas_an_action_is_charged_is_read_from_the_stored_config() {
    let results = temp("units");
    store(&results, &run("unsaid"));
    store(
        &results,
        &Run {
            gas_units: Some(SAFE_UNITS),
            ..run("safe")
        },
    );
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let units: Vec<(&str, Option<[u64; 3]>)> = runs
        .iter()
        .map(|run| (run.run_id.as_str(), run.gas_units))
        .collect();
    assert_eq!(units, [("safe", Some(SAFE_UNITS)), ("unsaid", None)]);

    // One of the three missing, or not a count of gas: not guessed.
    let stored = |costs: &str| Table {
        name: "runs".into(),
        columns: vec![(
            "config_yaml".into(),
            Column::Text(vec![Some(format!("costs: {costs}\n"))]),
        )],
    };
    assert_eq!(
        gas_units(&stored(
            "{ gas_units: { open: 450000, close: 300000, swap: 180000 } }"
        )),
        Some(BASE_UNITS)
    );
    assert_eq!(
        gas_units(&stored("{ gas_units: { open: 450000, close: 300000 } }")),
        None
    );
    assert_eq!(
        gas_units(&stored(
            "{ gas_units: { open: -1, close: 300000, swap: 180000 } }"
        )),
        None
    );
    assert_eq!(gas_units(&stored("{ gas: chain }")), None);
    assert_eq!(round_trip(SAFE_UNITS), 1_660_000);
}

#[test]
fn runs_that_charge_an_action_differently_are_never_one_line() {
    let results = temp("mixed-units");
    store(
        &results,
        &Run {
            result_pct: 8.0,
            gas_units: Some(BASE_UNITS),
            ..run("base")
        },
    );
    for (id, result) in [("safe-a", 5.0), ("safe-b", 7.0)] {
        store(
            &results,
            &Run {
                result_pct: result,
                gas_units: Some(SAFE_UNITS),
                ..run(id)
            },
        );
    }
    // Twins at the Safe's gas: held against the family's line at it.
    for (id, result) in [("t1", 2.0), ("t2", 6.5)] {
        store(
            &results,
            &Run {
                experiment: "scoretwin-usdc",
                result_pct: result,
                gas_units: Some(SAFE_UNITS),
                ..run(id)
            },
        );
    }
    let family = read_runs(std::slice::from_ref(&results), &["score-".to_string()], &[]).unwrap();
    let twins = read_runs(
        std::slice::from_ref(&results),
        &["scoretwin-".to_string()],
        &[],
    )
    .unwrap();
    let card = scorecard("R1", &family, &twins, &[], Vec::new());
    assert_eq!(card.gas_units, [Some(BASE_UNITS), Some(SAFE_UNITS)]);
    let lines: Vec<(&str, usize, f64)> = card
        .lines
        .iter()
        .map(|line| (line.gas.as_str(), line.runs, line.result))
        .collect();
    assert_eq!(
        lines,
        vec![
            ("0.9 gwei, 1,660,000 a round trip", 2, 6.0),
            ("0.9 gwei, 930,000 a round trip", 1, 8.0),
        ]
    );
    assert_eq!(card.twins.len(), 1);
    assert_eq!(card.twins[0].gas, "0.9 gwei, 1,660,000 a round trip");
    // The family made 6% at the Safe's gas: one twin did at least as well.
    assert_eq!(card.twins[0].family, Some((6.0, 1)));
    let text = scorecard_text(&card);
    assert!(
        text.contains("do not all charge the same gas for an action"),
        "{text}"
    );
    assert!(!text.contains("Gas charged:"), "{text}");

    // The family alone at one set of units: twins at another have no
    // line of it to be held against, and each line's gas still says so.
    let base: Vec<ScoreRun> = family
        .iter()
        .filter(|run| run.gas_units == Some(BASE_UNITS))
        .cloned()
        .collect();
    let card = scorecard("R1", &base, &twins, &[], Vec::new());
    assert_eq!(card.lines[0].gas, "0.9 gwei, 930,000 a round trip");
    assert_eq!(card.twins[0].family, None);

    // A run whose config does not say, beside one that does.
    store(&results, &run("unsaid"));
    let all = read_runs(std::slice::from_ref(&results), &["score-".to_string()], &[]).unwrap();
    let card = scorecard("R1", &all, &[], &[], Vec::new());
    assert!(card
        .lines
        .iter()
        .any(|line| line.gas == "0.9 gwei, units not stored" && line.runs == 1));
}

#[test]
fn runs_that_all_charge_the_same_say_it_once() {
    let results = temp("one-units");
    for id in ["a", "b"] {
        store(
            &results,
            &Run {
                gas_units: Some(SAFE_UNITS),
                ..run(id)
            },
        );
    }
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = scorecard("R1", &runs, &[], &[], Vec::new());
    assert_eq!(card.gas_units, [Some(SAFE_UNITS)]);
    assert_eq!(card.lines.len(), 1);
    assert_eq!(card.lines[0].gas, "0.9 gwei");
    let text = scorecard_text(&card);
    assert_eq!(
        text.lines().nth(1),
        Some(
            "Gas charged: 780,000 to open, 425,000 to close and 455,000 for a swap, so \
             1,660,000 a round trip with one swap."
        ),
        "{text}"
    );

    // No stored config says: no such line.
    assert_eq!(gas_units_text(&[None]), "");
    assert_eq!(gas_units_text(&[]), "");
    assert_eq!(grouped(0), "0");
    assert_eq!(grouped(999), "999");
    assert_eq!(grouped(1_000), "1,000");
}

#[test]
fn the_text_holds_the_lines_the_periods_and_the_benchmarks() {
    let results = temp("text");
    two_runs(&results);
    store(
        &results,
        &Run {
            result_pct: 3.0,
            capital_usd: 6_000.0,
            start_capital: 6_000.0,
            gas_prices: None,
            experiment: "score-usdt",
            pool: "WETH/USDT 0.3",
            value: "USDT",
            ..run("c")
        },
    );
    let text = scorecard_report(&ScorecardArgs {
        family: "R1",
        results: std::slice::from_ref(&results),
        experiments: &[],
        settings: &[],
        splits: &["2026-01-11".to_string()],
        benchmarks: &["Lending USDC=0.4,0.1,0.3".to_string()],
        twins: &[],
        lend: None,
    })
    .unwrap();
    assert!(
        text.starts_with(
            "Scorecard of R1: 3 run(s) of score-usdc, score-usdt; USDC/WETH 0.3, WETH/USDT 0.3; \
             value token USDC and USDT; 2026-01-01 to 2026-01-31.\n"
        ),
        "{text}"
    );
    let lines: Vec<&str> = text.lines().collect();
    let row = |start: &str| -> Vec<String> {
        lines
            .iter()
            .find(|line| line.starts_with(start))
            .unwrap_or_else(|| panic!("no line starting with `{start}` in:\n{text}"))
            .split('|')
            .map(|cell| cell.trim().to_string())
            .filter(|cell| !cell.is_empty())
            .collect()
    };
    assert_eq!(
        row("| $2,000"),
        [
            "$2,000", "0.9 gwei", "2", "+4.0%", "1 of 2", "10.0%", "0.8%", "-5.3%", "0.0%",
            "+4.0%", "3.0", "+5.0%", "-2.5%", "5.0%", "6.0%"
        ]
    );
    assert_eq!(
        row("| $6,000")[..5],
        ["$6,000", "as paid", "1", "+3.0%", "1 of 1"]
    );
    // Every table is Markdown: a rule under its header, figures to the right.
    assert!(lines
        .iter()
        .any(|line| line.starts_with("| ------- | -------- | ---: |")));
    assert_eq!(
        row("| Capital | Gas      | 2026"),
        [
            "Capital",
            "Gas",
            "2026-01-01 to 2026-01-10",
            "2026-01-11 to 2026-01-31"
        ]
    );
    assert_eq!(
        row("| Lending USDC"),
        ["Lending USDC", "+0.4%", "+0.1%", "+0.3%"]
    );
    assert_eq!(row("| Half of each").len(), 4);

    // A day that is not one, a benchmark that is not one.
    let wrong = |splits: &[String], benchmarks: &[String]| {
        scorecard_report(&ScorecardArgs {
            family: "R1",
            results: std::slice::from_ref(&results),
            experiments: &[],
            settings: &[],
            splits,
            benchmarks,
            twins: &[],
            lend: None,
        })
        .unwrap_err()
        .to_string()
    };
    assert!(wrong(&["May".to_string()], &[]).contains("YYYY-MM-DD"));
    assert!(wrong(&[], &["Lending".to_string()]).contains("<name>=<percent>"));
}

#[test]
fn capitals_are_written_in_dollars_with_thousands() {
    assert_eq!(dollars(2_000.0), "$2,000");
    assert_eq!(dollars(500.0), "$500");
    assert_eq!(dollars(1_250_000.4), "$1,250,000");
    assert_eq!(dollars(f64::NAN), "unknown");
}

#[test]
fn twins_are_held_run_by_run_against_the_line_of_their_capital_and_gas() {
    let results = temp("twins");
    two_runs(&results);
    for (id, result) in [("t1", -6.0), ("t2", 1.0), ("t3", 4.0), ("t4", 9.0)] {
        store(
            &results,
            &Run {
                experiment: "scoretwin-usdc",
                result_pct: result,
                ..run(id)
            },
        );
    }
    // Twins at a capital the family has no line for.
    for (id, result) in [("t5", 2.0), ("t6", -1.0), ("t7", 5.0)] {
        store(
            &results,
            &Run {
                experiment: "scoretwin-usdc",
                result_pct: result,
                capital_usd: 6_000.0,
                start_capital: 6_000.0,
                ..run(id)
            },
        );
    }
    let family = read_runs(std::slice::from_ref(&results), &["score-".to_string()], &[]).unwrap();
    let twins = read_runs(
        std::slice::from_ref(&results),
        &["scoretwin-".to_string()],
        &[],
    )
    .unwrap();
    let card = scorecard("R1", &family, &twins, &[], Vec::new());
    assert_eq!(card.runs, 2);
    assert_eq!(card.twins.len(), 2);
    let twin = &card.twins[0];
    assert_eq!(
        (twin.capital_usd, twin.gas.as_str(), twin.runs),
        (2_000.0, "0.9 gwei", 4)
    );
    assert!(near(twin.average, 2.0));
    // An even number: halfway between the two in the middle.
    assert!(near(twin.median, 2.5));
    assert!(near(twin.best, 9.0));
    // The family made 4%: the twins at 4% and 9% did at least as well.
    assert_eq!(twin.family, Some((4.0, 2)));
    let other = &card.twins[1];
    assert_eq!((other.capital_usd, other.runs), (6_000.0, 3));
    assert!(near(other.median, 2.0));
    assert_eq!(other.family, None);

    let text = scorecard_report(&ScorecardArgs {
        family: "R1",
        results: std::slice::from_ref(&results),
        experiments: &["score-".to_string()],
        settings: &[],
        splits: &[],
        benchmarks: &[],
        twins: &["scoretwin-".to_string()],
        lend: None,
    })
    .unwrap();
    assert!(
        text.starts_with("Scorecard of R1: 2 run(s) of score-usdc;"),
        "{text}"
    );
    let twin_rows: Vec<&str> = text
        .lines()
        .skip_while(|line| !line.starts_with("Its random-entry twins"))
        .filter(|line| line.starts_with("| $"))
        .collect();
    let cells = |line: &str| -> Vec<String> {
        line.split('|')
            .map(|cell| cell.trim().to_string())
            .collect()
    };
    assert_eq!(
        cells(twin_rows[0])[1..9],
        ["$2,000", "0.9 gwei", "4", "+2.0%", "+2.5%", "+9.0%", "+4.0%", "2 of 4"]
    );
    assert_eq!(
        cells(twin_rows[1])[1..9],
        ["$6,000", "0.9 gwei", "3", "+2.0%", "+2.0%", "+5.0%", "", ""]
    );

    // No twins asked for: no such table.
    let text = scorecard_report(&ScorecardArgs {
        family: "R1",
        results: std::slice::from_ref(&results),
        experiments: &["score-".to_string()],
        settings: &[],
        splits: &[],
        benchmarks: &[],
        twins: &[],
        lend: None,
    })
    .unwrap();
    assert!(!text.contains("random-entry twins"), "{text}");
}

// Lending the idle capital (`--lend`).

use lpbot_data::gas::{BlockFees, GasStore, CHUNK};
use lpbot_data::lending::{LendingIndex, LendingStore, Sample, RAY};

use crate::select_lending::{lend_card, LendArgs, LendRules};

/// Stores an index of `token` on `venue` under `data` that is 1.00 ten
/// days before the runs' first day and 0.001 more each day, for `days`
/// days after the first.
fn store_index(data: &Path, venue: &str, token: &str, days: u64) {
    let samples = (0..=(days + 10) / 10)
        .map(|n| Sample {
            block: block_of(0) - 72_000 + 72_000 * n,
            time: first_day() - 10 * D + n * 10 * D,
            index: RAY + u128::from(n) * (RAY / 100),
        })
        .collect();
    LendingStore::new(data)
        .write(
            "ethereum",
            venue,
            token,
            &LendingIndex::new(samples).unwrap(),
        )
        .unwrap();
}

/// Lending as the tests here ask for it: 200,000 gas to supply, 300,000
/// to withdraw, supplied as soon as the capital is idle.
fn lend<'a>(venue: &'a str, data: &'a Path) -> LendArgs<'a> {
    LendArgs {
        venue,
        chain: "ethereum",
        data_dir: data,
        rules: LendRules {
            supply_units: 200_000,
            withdraw_units: 300_000,
            after: 0,
        },
    }
}

/// A run of 2,000 USDC at 10 gwei that was in a pool from day 10 to day
/// 20 and made 20 there. A USDC is 0.0005 ETH, so 200,000 gas is 4 USDC
/// and 300,000 is 6.
fn one_campaign<'a>(id: &'a str) -> Run<'a> {
    Run {
        result_pct: 1.0,
        gas_prices: Some(10.0),
        line: &[
            (0, 2_000.0, 0.0005),
            (10, 2_000.0, 0.0005),
            (20, 2_020.0, 0.0005),
            (30, 2_020.0, 0.0005),
        ],
        campaigns: &[(20.0, 0.0)],
        spans: &[(10, 20)],
        ..run(id)
    }
}

#[test]
fn the_idle_capital_is_lent_on_the_stored_index() {
    let (results, data) = (temp("lend"), temp("lend-data"));
    store(&results, &one_campaign("a"));
    store_index(&data, "aave_v3", "USDC", 30);
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    assert_eq!(runs[0].spans.len(), 1);
    assert_eq!(runs[0].blocks, [0, 10, 20, 30].map(block_of));
    let card = lend_card(&lend("aave_v3", &data), &runs, &[], &[day("2026-01-11")]).unwrap();

    assert_eq!(card.venue, "Aave v3");
    assert_eq!(card.lines.len(), 1);
    let line = &card.lines[0];
    assert_eq!((line.capital_usd, line.gas.as_str()), (2_000.0, "10 gwei"));
    assert_eq!((line.runs, line.ahead), (1, 0));
    assert!(near(line.result, 1.0));
    // Lent for the 20 days it was in no campaign, of 30.
    assert!(near(line.lent, 100.0 * 20.0 / 30.0));
    // The index is 1.01 on the first day and 0.01 more every ten days.
    // 1,996 are lent for the first ten: 19.76. After the campaign 2,020,
    // what lending made, less its three transactions: 2,025.76 for ten
    // days, 19.67.
    let first = 1_996.0 * (1.02 / 1.01 - 1.0);
    let second = (2_020.0 + first - 14.0) * (1.04 / 1.03 - 1.0);
    assert!(
        near(line.interest, (first + second) / 20.0),
        "{}",
        line.interest
    );
    assert!(near(line.gas_cost, 14.0 / 20.0));
    assert!(near(
        line.with_lending,
        1.0 + (first + second - 14.0) / 20.0
    ));
    // Lending alone pays one supply and is lent all 30 days.
    assert!(near(line.alone, 1_996.0 * (1.04 / 1.01) / 20.0 - 100.0));
    // By period, cut on day 10: the line with what lending added.
    let at_cut = 2_000.0 + first - 10.0;
    assert!(near(line.periods[0].unwrap(), at_cut / 20.0 - 100.0));
    let at_end = 2_020.0 + first + second - 14.0;
    assert!(near(
        line.periods[1].unwrap(),
        100.0 * (at_end / at_cut - 1.0)
    ));
    assert!(near(
        line.alone_periods[0].unwrap(),
        1_996.0 * (1.02 / 1.01) / 20.0 - 100.0
    ));
    assert!(near(
        line.alone_periods[1].unwrap(),
        100.0 * (1.04 / 1.02 - 1.0)
    ));
    // What the market paid, before gas.
    assert_eq!(card.benchmarks.len(), 1);
    assert_eq!(card.benchmarks[0].name, "Lending USDC on Aave v3");
    assert!(near(
        card.benchmarks[0].whole.unwrap(),
        100.0 * (1.04 / 1.01 - 1.0)
    ));
    assert!(near(
        card.benchmarks[0].periods[1].unwrap(),
        100.0 * (1.04 / 1.02 - 1.0)
    ));
}

#[test]
fn the_report_has_the_lending_section_only_when_asked() {
    let (results, data) = (temp("lend-text"), temp("lend-text-data"));
    store(&results, &one_campaign("a"));
    store_index(&data, "aave_v3", "USDC", 30);
    let report = |lend: Option<LendArgs>| {
        scorecard_report(&ScorecardArgs {
            family: "R1",
            results: std::slice::from_ref(&results),
            experiments: &[],
            settings: &[],
            splits: &["2026-01-11".to_string()],
            benchmarks: &["Lending USDC=0.4,0.1,0.3".to_string()],
            twins: &[],
            lend,
        })
        .unwrap()
    };
    let plain = report(None);
    assert!(!plain.contains("With the capital lent"), "{plain}");
    assert!(!plain.contains("on Aave v3"), "{plain}");

    let text = report(Some(lend("aave_v3", &data)));
    assert!(
        text.contains(
            "With the capital lent on Aave v3 while no campaign is open: supplied as soon as a \
             campaign closes and withdrawn for the next entry, charged 200,000 gas to supply and \
             300,000 to withdraw"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "| $2,000  | 10 gwei |    1 |  +1.0% | 66.7% |     2.0% |          0.7% |        +2.3% |         \
             +2.8% | 0 of 1 |"
        ),
        "{text}"
    );
    assert!(
        text.contains("| $2,000  | 10 gwei | With lending  |                    +0.5% |"),
        "{text}"
    );
    assert!(
        text.contains("| $2,000  | 10 gwei | Lending alone |                    +0.8% |"),
        "{text}"
    );
    // The market's own figure stands with the benchmarks, beside one
    // given by hand.
    assert!(text.contains("| Lending USDC on Aave v3"), "{text}");
    assert!(text.contains("| Lending USDC  "), "{text}");
    let market = text.find("| Lending USDC on Aave v3").unwrap();
    assert!(text[market..].contains("+3.0% |"), "{text}");
    assert!(market < text.find("With the capital lent").unwrap());

    // With a wait, the text says it.
    let waiting = report(Some(LendArgs {
        rules: LendRules {
            supply_units: 460_000,
            withdraw_units: 380_000,
            after: 3_600,
        },
        ..lend("aave_v3", &data)
    }));
    assert!(
        waiting.contains("supplied once it has been idle for 1h and withdrawn"),
        "{waiting}"
    );
}

#[test]
fn runs_charged_each_blocks_gas_pay_lending_at_those_blocks() {
    let (results, data) = (temp("lend-chain"), temp("lend-chain-data"));
    store(
        &results,
        &Run {
            gas_prices: None,
            ..one_campaign("a")
        },
    );
    store_index(&data, "aave_v3", "USDC", 30);
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    assert!(runs[0].gas_basis.from_chain);

    // Without the blocks' prices it says what to run.
    let error = lend_card(&lend("aave_v3", &data), &runs, &[], &[])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("lpbot gas-history --from 2026-01-01"),
        "{error}"
    );
    assert!(error.contains("--data-dir"), "{error}");

    // 20 gwei with a tip of 5 up to the day the campaign opens, and 40
    // with a tip of 10 from then on.
    let (first, opened, last) = (block_of(0), block_of(10), block_of(30));
    let gwei = |n: u64| n * 1_000_000_000;
    let store = GasStore::new(&data);
    for chunk in (first..=last).step_by(CHUNK as usize).take(2) {
        let blocks = (chunk..(chunk + CHUNK).min(last + 1)).map(|block| block < opened);
        let fees = BlockFees::new(
            chunk,
            blocks
                .clone()
                .map(|early| gwei(if early { 20 } else { 40 }))
                .collect(),
            blocks
                .map(|early| gwei(if early { 5 } else { 10 }))
                .collect(),
        )
        .unwrap();
        store.write_chunk("ethereum", &fees).unwrap();
    }
    // Stored up to block 1,199,999: the run's last blocks are not, and
    // nothing is paid for in them.
    assert!(GasStore::new(&data)
        .read("ethereum", first, last)
        .unwrap()
        .is_none());
    let card = lend_card(&lend("aave_v3", &data), &runs, &[], &[]).unwrap();
    let line = &card.lines[0];
    assert_eq!(line.gas, "as paid");
    // A supply in the first block at 25 gwei is 10 USDC. The withdrawal
    // is in the block the campaign opens in: the base fee is 40 there,
    // and the tip the median of the last 20 blocks, still 5: 27 USDC. The
    // supply after the campaign pays 50 gwei: 20 USDC.
    assert!(
        near(line.gas_cost, (10.0 + 27.0 + 20.0) / 20.0),
        "{}",
        line.gas_cost
    );
    assert!(near(line.alone, 1_990.0 * (1.04 / 1.01) / 20.0 - 100.0));
}

#[test]
fn lending_refuses_with_what_to_do_when_it_cannot_be_counted() {
    let (results, data) = (temp("lend-refuse"), temp("lend-refuse-data"));
    store(&results, &one_campaign("a"));
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let refusal = |venue: &str, runs: &[ScoreRun]| {
        lend_card(&lend(venue, &data), runs, &[], &[])
            .unwrap_err()
            .to_string()
    };

    // A market the chain does not have.
    let error = refusal("compound", &runs);
    assert!(
        error.contains("aave_v3") && error.contains("aave_v2"),
        "{error}"
    );
    // No index stored.
    let error = refusal("aave_v3", &runs);
    assert!(
        error.contains("no index of USDC on aave_v3 is stored")
            && error.contains("lpbot lending-history --venue aave_v3 --from 2026-01-01"),
        "{error}"
    );
    // An index that ends before the run does.
    store_index(&data, "aave_v3", "USDC", 20);
    let error = refusal("aave_v3", &runs);
    assert!(
        error.contains("is stored for 2025-12-22 to 2026-01-21")
            && error.contains("runs from 2026-01-01 to 2026-01-31")
            && error.contains("lpbot lending-history --venue aave_v3"),
        "{error}"
    );
    store_index(&data, "aave_v3", "USDC", 30);
    assert!(lend_card(&lend("aave_v3", &data), &runs, &[], &[]).is_ok());

    // A campaigns table without times and blocks.
    let old = temp("lend-refuse-old");
    store(
        &old,
        &Run {
            spans: &[],
            ..one_campaign("b")
        },
    );
    let old_runs = read_runs(std::slice::from_ref(&old), &[], &[]).unwrap();
    let error = refusal("aave_v3", &old_runs);
    assert!(
        error.contains("has 1 campaign(s) and the times and blocks of 0"),
        "{error}"
    );

    // A pool without WETH and no price of ETH in the stored config.
    let stable = temp("lend-refuse-stable");
    store(
        &stable,
        &Run {
            pool: "USDC/USDT 0.01",
            ..one_campaign("c")
        },
    );
    let stable_runs = read_runs(std::slice::from_ref(&stable), &[], &[]).unwrap();
    let error = refusal("aave_v3", &stable_runs);
    assert!(error.contains("costs.eth_price_usd"), "{error}");
}

#[test]
fn a_run_in_weth_lends_weth_and_pays_gas_in_it() {
    let (results, data) = (temp("lend-weth"), temp("lend-weth-data"));
    store(
        &results,
        &Run {
            value: "WETH",
            capital_usd: 2_000.0,
            start_capital: 1.0,
            result_pct: 0.0,
            gas_prices: Some(10.0),
            line: &[(0, 1.0, 2_000.0), (30, 1.0, 2_000.0)],
            ..run("w")
        },
    );
    store_index(&data, "aave_v2", "WETH", 30);
    let runs = read_runs(std::slice::from_ref(&results), &[], &[]).unwrap();
    let card = lend_card(&lend("aave_v2", &data), &runs, &[], &[]).unwrap();
    assert_eq!(card.venue, "Aave v2");
    assert_eq!(card.benchmarks[0].name, "Lending WETH on Aave v2");
    let line = &card.lines[0];
    // One supply of 200,000 gas at 10 gwei: 0.002 ETH of 1.
    assert!(near(line.gas_cost, 0.2));
    assert!(near(line.lent, 100.0));
    assert!(near(line.interest, 100.0 * 0.998 * (1.04 / 1.01 - 1.0)));
    assert!(near(line.with_lending, line.alone), "it is lending alone");
    assert_eq!(line.ahead, 0, "and so not ahead of it");
}
