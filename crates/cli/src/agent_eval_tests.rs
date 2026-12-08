//! `lpbot agent evaluate` keeping the stored scores that stand, and off the
//! store's lock while it scores, on the simulated pool history.
//!
//! The rule under test: whatever is stored, what a scoring writes is, byte
//! for byte, what replaying every score writes. So each step here scores
//! twice from the same state, once keeping what stands and once with
//! `--full`, and compares the two files, the summaries and the tallies.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use lpbot_core::experiment::ResolvedRun;
use lpbot_data::day::Day;
use lpbot_data::gas::{chunk_of, BlockFees, GasStore, CHUNK};
use lpbot_data::store::EventStore;
use lpbot_data::synth::{generate, write_history, SynthConfig, SynthHistory};
use serde_json::{json, Value};

use super::{load, parse_horizons, score_as, scoring_lock, stored_scores, Loads, Report, Scoring};
use crate::agent_lock;
use crate::agent_log::{self, SCHEMA};
use crate::chain_cmd::Tokens;
use crate::demo_cmd::{demo_pool, DEMO_POOL};

const CHAIN: &str = "ethereum";
const BUILD: &str = "the-build-tested";
const HOUR: u64 = 3_600;

/// One agent's run on the demo pool, with decisions written as a session
/// at the chain's head would have left them.
struct Fixture {
    root: PathBuf,
    lake: PathBuf,
    run: ResolvedRun,
    tokens: Tokens,
    decisions: PathBuf,
    /// The decisions, one line each, and the looks they answer.
    lines: Vec<String>,
    looks: Vec<u64>,
    /// The blocks of the whole simulated history, as (block, time).
    blocks: Vec<(u64, u64)>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The first `days` days of the simulated history the fixtures score on: a
/// swap every quarter of an hour, a fifth of the demo data's, so that the
/// hundreds of replays here stay quick. More days only add to the end.
fn simulated(tokens: &Tokens, days: u32) -> SynthHistory {
    let config = SynthConfig {
        days,
        swaps_per_day: 96,
        ..Default::default()
    };
    generate(&config, demo_pool(tokens).unwrap()).unwrap()
}

/// The demo run with ten days stored, of twelve the simulated history has.
/// `forward` leaves its window open at the end and records where each look
/// was seen; otherwise it is a backtest to 10 January.
fn fixture(label: &str, forward: bool) -> Fixture {
    let (root, mut runs, tokens) = crate::run_cmd::tests::demo(label, 1);
    write_history(&root.join("lake"), CHAIN, &simulated(&tokens, 10)).unwrap();
    let mut run = runs.swap_remove(0);
    if forward {
        run.config.window.as_mut().unwrap().to = lpbot_core::config::OPEN_END.into();
    }
    let decisions = root.join("agent/a.jsonl");
    let strategy = &mut run.config.strategies[0];
    strategy.extra.insert(
        "agent".into(),
        serde_yaml::from_str(&format!(
            "{{decisions: \"{}\", model: test-model}}",
            decisions.display()
        ))
        .unwrap(),
    );
    strategy.extra.insert(
        "pool".into(),
        serde_yaml::Value::String(DEMO_POOL.to_checksum(None)),
    );
    std::fs::create_dir_all(decisions.parent().unwrap()).unwrap();
    let history = simulated(&tokens, 12);
    let blocks: Vec<(u64, u64)> = history.events.iter().map(|e| (e.block, e.time)).collect();
    // The time of the first block at or after a time.
    let block_at = |time: u64| blocks[blocks.partition_point(|(_, t)| *t < time)].1;

    // Each decision: how long after its look it was seen, what it does and
    // when it looks again.
    let enter = "\"action\":\"enter\",\"lower_pct\":-1.0,\"upper_pct\":1.0";
    let below = "\"action\":\"enter\",\"lower_pct\":-2.0,\"upper_pct\":-0.5";
    let plan: Vec<(u64, &str, &str)> = if forward {
        vec![
            (2 * HOUR, enter, "6h"),
            (600, "\"action\":\"hold\"", "12h"),
            (0, "\"action\":\"exit\"", "1d"),
            (300, "\"action\":\"stay_out\"", "1d"),
            // Decided in the evening of the tenth day: the last decision
            // the ten days hold. Its next look is due before that day
            // ends, and is seen ten hours late, in the eleventh.
            (0, below, "2h"),
            (10 * HOUR, "\"action\":\"hold\"", "6h"),
            (0, "\"action\":\"exit\"", "2d"),
        ]
    } else {
        vec![
            (0, enter, "6h"),
            (0, "\"action\":\"hold\"", "6h"),
            (0, "\"action\":\"exit\"", "6h"),
            (0, "\"action\":\"stay_out\"", "12h"),
        ]
    };
    let (mut lines, mut looks) = (Vec::new(), Vec::new());
    let mut look = "2026-01-08".parse::<Day>().unwrap().start();
    for (late, action, next) in plan {
        // A backtest acts at the first block at or after the look.
        let seen = block_at(look + late);
        let at = if forward {
            format!("\"at\":{seen},")
        } else {
            String::new()
        };
        lines.push(format!(
            "{{\"look\":{look},{at}{action},\"next\":\"{next}\",\"note\":\"\"}}\n"
        ));
        looks.push(look);
        look = seen + crate::run_cmd::parse_duration(next).unwrap();
    }
    Fixture {
        lake: root.join("lake"),
        root,
        run,
        tokens,
        decisions,
        lines,
        looks,
        blocks,
    }
}

impl Fixture {
    /// Leaves the first `count` decisions in the decisions file.
    fn decide(&self, count: usize) {
        std::fs::write(&self.decisions, self.lines[..count].concat()).unwrap();
    }

    /// Writes the agent's log: the band it gave at its first look.
    fn expect(&self, confidence: f64) {
        let record = json!({
            "schema": SCHEMA, "kind": "look", "look": self.looks[0],
            "expect": {"low_pct": -1.5, "high_pct": 1.5, "confidence": confidence, "text": "chop"},
        });
        std::fs::write(
            agent_log::records_path(&self.decisions),
            format!("{record}\n"),
        )
        .unwrap();
    }

    /// Stores the simulated history's last two days too.
    fn grow(&self) {
        write_history(&self.lake, CHAIN, &simulated(&self.tokens, 12)).unwrap();
    }

    fn scoring(horizons: &str, full: bool) -> Scoring {
        Scoring {
            horizons: parse_horizons(horizons).unwrap(),
            jobs: 4,
            full,
        }
    }

    fn score_run(
        &self,
        run: &ResolvedRun,
        horizons: &str,
        full: bool,
        now: u64,
        build: Option<&str>,
    ) -> Report {
        let loaded = load(&[run], &self.lake, CHAIN)
            .unwrap()
            .agents
            .pop()
            .unwrap();
        score_as(&loaded, CHAIN, &Self::scoring(horizons, full), now, build).unwrap()
    }

    fn file(&self) -> String {
        std::fs::read_to_string(agent_log::scores_path(&self.decisions)).unwrap()
    }

    fn records(&self) -> Vec<Value> {
        agent_log::read_records(&agent_log::scores_path(&self.decisions)).unwrap()
    }

    /// Scores from the stored scores as they are, keeping what stands,
    /// then again from the same stored scores replaying everything, and
    /// checks that nothing tells the two apart but how much was replayed.
    /// Leaves the file as written and returns (replayed, kept) of the
    /// scoring that keeps.
    fn same_as_full(
        &self,
        run: &ResolvedRun,
        horizons: &str,
        now: u64,
        build: Option<&str>,
    ) -> (usize, usize) {
        let scores = agent_log::scores_path(&self.decisions);
        let before = std::fs::read(&scores).ok();
        let kept = self.score_run(run, horizons, false, now, build);
        let written = self.file();
        match &before {
            Some(before) => std::fs::write(&scores, before).unwrap(),
            None => std::fs::remove_file(&scores).unwrap(),
        }
        let full = self.score_run(run, horizons, true, now, build);
        assert_eq!(
            written,
            self.file(),
            "the file differs from a full scoring's"
        );
        assert_eq!(kept.describe(), full.describe());
        assert_eq!(kept.tallies, full.tallies);
        assert_eq!(kept.summary, full.summary);
        assert_eq!(kept.scored, full.scored);
        assert_eq!(full.kept, 0, "--full replays every score");
        assert_eq!(full.replayed, kept.replayed + kept.kept);
        (kept.replayed, kept.kept)
    }

    /// [`Fixture::same_as_full`] on the fixture's own run, as its build.
    fn same(&self, horizons: &str, now: u64) -> (usize, usize) {
        self.same_as_full(&self.run, horizons, now, Some(BUILD))
    }

    /// One scoring that keeps what stands, over the next look and a day,
    /// where the comparison with a full one is not the point: (replayed,
    /// kept).
    fn keeping(&self, run: &ResolvedRun, build: Option<&str>) -> (usize, usize) {
        let report = self.score_run(run, "next,1d", false, 1_000, build);
        (report.replayed, report.kept)
    }
}

fn record<'a>(records: &'a [Value], number: u64, horizon: &str) -> &'a Value {
    records
        .iter()
        .find(|r| r["number"] == number && r["horizon"] == horizon)
        .unwrap_or_else(|| panic!("no score of decision {number} over {horizon}"))
}

#[test]
fn a_number_read_back_from_json_is_the_number_written() {
    // What keeping a stored score rests on: serde_json's default reading
    // is off by a unit in the last place for about one value in ten
    // (`float_roundtrip` in the workspace's Cargo.toml).
    let mut x: f64 = 0.123_456_789;
    for i in 0..20_000 {
        x = (x * 1.000_001_7 + 1e-7 * f64::from(i).sin()).abs() % 37.0 - 3.0;
        let text = json!({ "v": x }).to_string();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            back["v"].as_f64().map(f64::to_bits),
            Some(x.to_bits()),
            "{text}"
        );
        assert_eq!(back.to_string(), text);
    }
}

#[test]
fn a_scoring_says_how_long_it_held_the_stores_lock_and_how_much_it_replayed() {
    let loads = Loads {
        agents: Vec::new(),
        held: Duration::from_millis(3_260),
    };
    assert_eq!(
        loads.describe(),
        "The stored history was read in 3.3 s, under the store's lock; the scoring that follows \
         does not hold it.\n"
    );
    let report = |replayed: usize, kept: usize| Report {
        name: "a".into(),
        model: "test-model".into(),
        value_token: "WETH".into(),
        summary: Default::default(),
        scored: 7,
        tallies: Vec::new(),
        written: PathBuf::new(),
        replayed,
        kept,
    };
    assert_eq!(report(14, 0).work(), "  All 14 score(s) replayed.\n");
    assert_eq!(
        report(1, 13).work(),
        "  1 of 14 score(s) replayed; 13 kept as stored, what they were computed from being \
         unchanged.\n"
    );
    // The summary itself does not say: it reads the same either way.
    assert_eq!(report(14, 0).describe(), report(1, 13).describe());
}

#[test]
fn only_a_line_this_build_would_write_is_a_stored_score() {
    let dir = std::env::temp_dir().join(format!("lpbot-stored-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.eval.jsonl");
    assert!(stored_scores(&path).is_empty(), "no file, no scores");
    let score = |look: u64, horizon: &str| json!({"schema": SCHEMA, "kind": "eval", "look": look, "horizon": horizon, "x": 0.1});
    // A file that is not text keeps nothing, and stops nothing.
    std::fs::write(&path, [b'{', 0xff, 0xfe, b'}', b'\n']).unwrap();
    assert!(stored_scores(&path).is_empty());
    let spaced = score(3, "next").to_string().replace(':', ": ");
    std::fs::write(
        &path,
        format!(
            "{}\n{}\nnot json\n{spaced}\n{}\n{}",
            score(1, "next"),
            score(1, "1d"),
            json!({"schema": SCHEMA, "kind": "look", "look": 4, "horizon": "next"}),
            score(5, "next"),
        ),
    )
    .unwrap();
    let stored = stored_scores(&path);
    let mut keys: Vec<_> = stored.keys().cloned().collect();
    keys.sort();
    // Not the damaged line, the one written another way, the record of
    // another kind or the last line, cut short.
    assert_eq!(keys, vec![(1, "1d".to_string()), (1, "next".to_string())]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_forward_scoring_keeps_what_stands_and_writes_what_a_full_one_writes() {
    let f = fixture("eval-forward", true);
    f.expect(0.6);

    // Ten days stored, five decisions: the last was made in the evening of
    // the tenth day, and its next look is due before the day ends.
    f.decide(5);
    assert_eq!(f.same("next,1d", 1_000), (10, 0), "nothing stored yet");
    let first = f.records();
    assert_eq!(first.len(), 10);
    // Every score a replay of which ran to the end of the history is
    // stored as not to be kept: the fifth decision's.
    for r in &first {
        let settled = r["number"].as_u64().unwrap() < 5;
        assert_eq!(r["scored_with"]["build"], BUILD);
        assert_eq!(r["scored_with"]["through"].is_u64(), settled, "{r}");
        assert_eq!(r["scored_with"]["inputs"].is_string(), settled, "{r}");
        assert_eq!(r["scored_unix"], 1_000);
    }
    assert_eq!(
        record(&first, 5, "1d")["complete"],
        false,
        "a partial score"
    );
    assert_eq!(record(&first, 4, "next")["complete"], true);
    // The look after the last decision is due and shown at the newest
    // block: the score to it ends at a look, and still depends on where
    // the history ends.
    let newest = |days: u64| {
        let end = f.blocks[0].1 - f.blocks[0].1 % 86_400 + days * 86_400;
        f.blocks[f.blocks.partition_point(|(_, time)| *time < end) - 1].1
    };
    let to_the_head = record(&first, 5, "next");
    assert_eq!(to_the_head["ended"], "look");
    assert_eq!(to_the_head["complete"], false);
    assert_eq!(to_the_head["as_of"], newest(10));
    // A score reads the history no further than where it ended.
    for r in first.iter().filter(|r| r["number"] != 5) {
        assert_eq!(r["scored_with"]["through"], r["as_of"], "{r}");
    }

    // Scored again an hour later with nothing new: only the two are
    // replayed, and every score carries the new time.
    assert_eq!(f.same("next,1d", 2_000), (2, 8));
    assert!(f.records().iter().all(|r| r["scored_unix"] == 2_000));

    // Two days more and no new decision: the same two, which moved. The
    // day is over now, and the look that waits is shown two days later.
    f.grow();
    assert_eq!(f.same("next,1d", 2_500), (2, 8));
    let grown = f.records();
    assert_eq!(record(&grown, 5, "1d")["complete"], true);
    assert!(record(&grown, 5, "1d")["scored_with"]["through"].is_u64());
    assert_eq!(record(&grown, 5, "next")["as_of"], newest(12));
    assert_eq!(record(&grown, 5, "next")["complete"], false);
    assert!(record(&grown, 5, "next")["scored_with"]["through"].is_null());

    // Two decisions more: theirs, and the score that now ends at the
    // first of them.
    f.decide(7);
    assert_eq!(f.same("next,1d", 3_000), (5, 9));
    let second = f.records();
    assert_eq!(second.len(), 14);
    assert_eq!(record(&second, 5, "next")["complete"], true);
    assert_ne!(record(&second, 5, "next")["as_of"], newest(12));
    // What was kept is what was stored, but for when it was scored.
    for old in first.iter().filter(|r| r["number"] != 5) {
        let mut old = old.clone();
        let new = record(
            &second,
            old["number"].as_u64().unwrap(),
            old["horizon"].as_str().unwrap(),
        );
        old["scored_unix"] = json!(3_000);
        assert_eq!(&old, new);
    }
    // And the same file again from no stored scores at all.
    let written = f.file();
    std::fs::remove_file(agent_log::scores_path(&f.decisions)).unwrap();
    assert_eq!(f.same("next,1d", 3_000), (14, 0));
    assert_eq!(f.file(), written);

    // Nothing new: only the last decision's score to its next look, which
    // is not due yet, is replayed.
    assert_eq!(f.same("next,1d", 4_000), (1, 13));
}

/// The forward fixture with all twelve days stored and its seven decisions
/// scored once: fourteen scores, all but one of them to be kept.
fn scored(label: &str) -> Fixture {
    let f = fixture(label, true);
    f.expect(0.6);
    f.grow();
    f.decide(7);
    assert_eq!(f.keeping(&f.run, Some(BUILD)), (14, 0));
    f
}

#[test]
fn a_stored_score_is_replayed_when_its_decisions_its_band_or_the_horizons_changed() {
    let f = scored("eval-stale-decisions");
    assert_eq!(f.same("next,1d", 1_000), (1, 13));

    // The band the agent gave at its first look: that look's scores.
    f.expect(0.9);
    assert_eq!(f.same("next,1d", 1_000), (3, 11));
    assert_eq!(record(&f.records(), 1, "next")["expect"]["confidence"], 0.9);

    // Another set of horizons: the horizon that is new is replayed, the
    // one left out is dropped, and coming back replays it.
    assert_eq!(f.same("next,6h", 1_000), (8, 6));
    assert!(f.records().iter().all(|r| r["horizon"] != "1d"));
    assert_eq!(f.records().len(), 14);
    assert_eq!(f.same("next,1d", 1_000), (8, 6));

    // A changed decision: its own scores, and the score to the next look
    // of the decision before it, which ends where this one was seen.
    let last = f.lines[6].replace("exit", "hold");
    std::fs::write(&f.decisions, format!("{}{last}", f.lines[..6].concat())).unwrap();
    assert_eq!(f.same("next,1d", 1_000), (3, 11));
    assert_eq!(record(&f.records(), 7, "1d")["decision"]["action"], "hold");
    // The first decision's note: every score replays that decision.
    let first = f.lines[0].replace("\"note\":\"\"", "\"note\":\"reworded\"");
    std::fs::write(&f.decisions, format!("{first}{}", f.lines[1..].concat())).unwrap();
    assert_eq!(f.same("next,1d", 1_000), (14, 0));
}

#[test]
fn a_stored_score_is_replayed_by_another_build_or_for_another_run() {
    let f = scored("eval-stale-build");

    // Another build of lpbot; then that build again.
    let other = Some("another-build");
    assert_eq!(f.same_as_full(&f.run, "next,1d", 1_000, other), (14, 0));
    assert_eq!(f.keeping(&f.run, other), (1, 13));
    // A build that cannot say which it is keeps nothing and leaves
    // nothing to keep.
    assert_eq!(f.same_as_full(&f.run, "next,1d", 1_000, None), (14, 0));
    assert!(f
        .records()
        .iter()
        .all(|r| r["scored_with"]["inputs"].is_null() && r["scored_with"]["build"].is_null()));
    assert_eq!(f.keeping(&f.run, None), (14, 0));
    assert_eq!(f.keeping(&f.run, Some(BUILD)), (14, 0));

    // The run's identity; and, from the fixture's own scores again, a
    // setting changed under an identity that stayed.
    let mut renamed = f.run.clone();
    renamed.config_hash.push('x');
    assert_eq!(
        f.same_as_full(&renamed, "next,1d", 1_000, Some(BUILD)),
        (14, 0)
    );
    assert_eq!(f.keeping(&f.run, Some(BUILD)), (14, 0));
    let mut limited = f.run.clone();
    limited.config.run.loss_limit_pct = Some(11.0);
    assert_eq!(
        f.same_as_full(&limited, "next,1d", 1_000, Some(BUILD)),
        (14, 0)
    );
}

#[test]
fn a_stored_score_is_replayed_when_the_history_under_it_changed() {
    let f = scored("eval-stale-history");

    // The last day's events gone, as when a history job stores less past
    // the finalized block: the two scores that ended in that day, and the
    // one that is never kept.
    let last_day = Day::of_time(f.blocks.last().unwrap().1);
    EventStore::new(&f.lake)
        .write_day(CHAIN, DEMO_POOL, last_day, &[], true)
        .unwrap();
    assert_eq!(f.same("next,1d", 1_000), (3, 11));
    assert_eq!(record(&f.records(), 7, "1d")["complete"], false);
    assert_eq!(record(&f.records(), 6, "1d")["complete"], false);
    // Stored again: the same three, the two whole again.
    f.grow();
    assert_eq!(f.same("next,1d", 1_000), (3, 11));
    assert_eq!(record(&f.records(), 7, "1d")["complete"], true);

    // The gas prices of the blocks, every one doubled: every score.
    let (first, last) = (f.blocks[0].0, f.blocks.last().unwrap().0);
    let mut chunk = chunk_of(first);
    while chunk <= last {
        let dear = BlockFees::new(
            chunk,
            vec![2_000_000_000; CHUNK as usize],
            vec![0; CHUNK as usize],
        )
        .unwrap();
        GasStore::new(&f.lake).write_chunk(CHAIN, &dear).unwrap();
        chunk += CHUNK;
    }
    assert_eq!(f.same("next,1d", 1_000), (14, 0));
    assert_eq!(f.keeping(&f.run, Some(BUILD)), (1, 13));
}

#[test]
fn a_backtest_keeps_every_score_until_a_decision_is_added() {
    let f = fixture("eval-backtest", false);
    f.decide(3);
    assert_eq!(f.same("next,6h", 1_000), (6, 0));
    let first = f.records();
    // The third decision's next look is shown and not decided: its score
    // is not complete, but no more history can change it.
    assert_eq!(record(&first, 3, "next")["complete"], false);
    assert!(record(&first, 3, "next")["scored_with"]["through"].is_u64());
    assert_eq!(f.same("next,6h", 1_000), (0, 6));

    // That look decided: the score that ends there is complete now, and
    // is replayed with the new decision's two.
    f.decide(4);
    assert_eq!(f.same("next,6h", 1_000), (3, 5));
    assert_eq!(record(&f.records(), 3, "next")["complete"], true);
    assert_eq!(f.same("next,6h", 1_000), (0, 8));
}

/// The store's lock on another handle, as another process would hold it.
fn store_lock(lake: &Path, nonblocking: bool) -> anyhow::Result<std::fs::File> {
    agent_lock::exclusive(&lake.join(".lpbot-operations.lock"), nonblocking)
}

#[test]
fn the_stores_lock_is_held_while_the_history_is_read_and_not_while_it_is_scored() {
    let f = fixture("eval-lock", true);
    f.decide(5);
    let scoring = Fixture::scoring("next,1d", false);

    // The reading waits for the store's lock.
    let held = store_lock(&f.lake, true).unwrap();
    let (run, lake) = (&f.run, &f.lake);
    let loaded = std::thread::scope(|scope| {
        let (done, reading) = mpsc::channel();
        scope.spawn(move || {
            let _ = done.send(load(&[run], lake, CHAIN));
        });
        assert!(
            reading.recv_timeout(Duration::from_millis(400)).is_err(),
            "the history was read while another job held the store's lock"
        );
        drop(held);
        reading
            .recv_timeout(Duration::from_secs(120))
            .expect("the history is read once the store's lock is free")
    })
    .unwrap()
    .agents
    .pop()
    .unwrap();

    // It is free again once the history is read, and scoring takes it
    // nowhere: held by someone else, with the store itself gone, the
    // replays run and the scores are written.
    let held = store_lock(&f.lake, true).expect("free once the history is read");
    for entry in std::fs::read_dir(&f.lake).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            std::fs::remove_dir_all(path).unwrap();
        }
    }
    let (read, how) = (&loaded, &scoring);
    let report = std::thread::scope(|scope| {
        let (done, scored) = mpsc::channel();
        scope.spawn(move || {
            let _ = done.send(score_as(read, CHAIN, how, 1_000, Some(BUILD)));
        });
        let report = scored.recv_timeout(Duration::from_secs(120));
        // Released first, so that a scoring that did wait for it ends and
        // the test fails instead of hanging.
        drop(held);
        report.expect("scoring waited for the store's lock")
    })
    .unwrap();
    assert_eq!((report.scored, report.replayed), (5, 10));
    assert_eq!(f.records().len(), 10);

    // One scoring of an agent at a time, from its read to its write.
    let own = scoring_lock(&f.decisions);
    assert!(agent_lock::exclusive(&own, true).is_err());
    drop(loaded);
    assert!(agent_lock::exclusive(&own, true).is_ok());
}
