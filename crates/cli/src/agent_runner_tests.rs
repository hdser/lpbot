use super::*;
use clap::Parser as _;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(fresh_name("lpbot-runner-regression"));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config(root: &Path) -> Config {
    Config {
        experiment: root.join("experiment.yml"),
        experiment_sha256: String::new(),
        agents: vec![Agent {
            name: "solo".into(),
            decisions: root.join("solo.jsonl"),
        }],
        state_dir: root.join("state"),
        codex: PathBuf::from("/usr/bin/false"),
        codex_exec: PathBuf::from("/usr/bin/false"),
        codex_exec_sha256: "0".repeat(64),
        codex_home: root.join("auth"),
        results_dir: root.join("results"),
        poll_seconds: 30,
        timeout_seconds: 300,
        daily_timeout_seconds: 3 * 3600,
        min_disk_gb: 150,
        max_load: 4.0,
        max_cpu_c: 80.0,
    }
}

fn response() -> codex_worker::Response {
    codex_worker::Response {
        action: "enter".into(),
        next: "15m".into(),
        note: "-- exact note\n  second line  ".into(),
        reasoning: "- First observation\n- Second observation\n  ".into(),
        expect_low: -2.0,
        expect_high: 3.0,
        expect_confidence: 0.75,
        expect_text: "- Expected path\n  keep this spacing  ".into(),
        lower_pct: Some(-1.0),
        upper_pct: Some(1.0),
        stance: Some("own".into()),
        toward: None,
    }
}

fn attempt() -> Attempt {
    Attempt {
        count_before: 0,
        look: 100,
        as_of: 200,
        response: response_json(&response()),
        review: None,
        decide_job: None,
    }
}

fn running(_: &Job) -> Result<bool> {
    Ok(true)
}

fn ended(_: &Job) -> Result<bool> {
    Ok(false)
}

#[test]
fn restarting_waits_for_a_delayed_command_before_rotating_its_token() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let agent = &config.agents[0];
    let owner = agent_lock::sibling(&agent.decisions, ".runner-owner.json");
    agent_lock::atomic(&owner, br#"{"token":"old-owner"}"#).unwrap();
    let job = decide_job(&config, &attempt());
    let active = Slot::Commands("solo").active(&config.state_dir);
    agent_lock::atomic(&active, &serde_json::to_vec(&job).unwrap()).unwrap();
    let worker_owner = owner.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        let value: Value = serde_json::from_slice(&std::fs::read(worker_owner).unwrap()).unwrap();
        assert_eq!(
            value["token"], "old-owner",
            "the delayed child still owns its token"
        );
        finish(&job, true, "done\n");
    });
    wait_before_owner_rotation(&config, agent, &running).unwrap();
    agent_lock::atomic(&owner, br#"{"token":"new-owner"}"#).unwrap();
    worker.join().unwrap();
    assert!(
        active.exists(),
        "reconciliation must still see the exact old command"
    );
    assert!(!Slot::Commands("solo").last(&config.state_dir).exists());
}

#[test]
fn new_jobs_use_the_private_server_and_old_job_records_keep_their_server() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let job = prepare(
        &config,
        Slot::Commands("solo"),
        "owner",
        "next",
        &["agent".into(), "next".into()],
    )
    .unwrap();
    assert_eq!(job.tmux_socket.as_deref(), Some("lpbot-codex-runner"));
    let command = tmux_command(job.tmux_socket.as_deref());
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["-L", "lpbot-codex-runner"]
    );
    let mut legacy = serde_json::to_value(&job).unwrap();
    legacy.as_object_mut().unwrap().remove("tmux_socket");
    let legacy: Job = serde_json::from_value(legacy).unwrap();
    assert!(legacy.tmux_socket.is_none());
    assert_eq!(
        tmux_command(legacy.tmux_socket.as_deref())
            .get_args()
            .count(),
        0
    );
}

#[test]
fn a_completed_review_clears_a_transient_error_while_waiting_but_keeps_inspection_errors() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let review_dir = dir.0.join("review");
    std::fs::create_dir(&review_dir).unwrap();
    let independent = serde_json::to_vec(&response_json(&response())).unwrap();
    std::fs::write(review_dir.join("stage1.json"), &independent).unwrap();
    std::fs::write(review_dir.join("stage1.sha256"), digest(&independent)).unwrap();
    std::fs::write(
        review_dir.join("stage2.json"),
        r#"{"assessment":"agreed","justification":"permitted look","limitations":"no outcome"}"#,
    )
    .unwrap();
    let mut agent = AgentState {
        error: Some("temporary model error".into()),
        pending_review: Some(ReviewTask {
            directory: review_dir,
            input: "permitted look".into(),
            author: json!({"action":"stay_out"}),
            observation_day: "2026-11-27".into(),
        }),
        ..Default::default()
    };
    let mut all = State {
        schema: "lpbot.codex-runner/1".into(),
        experiment_sha256: String::new(),
        activated_unix: 0,
        context: "test".into(),
        resolved_config_hashes: BTreeMap::new(),
        evaluation_day: String::new(),
        evaluation: None,
        agents: BTreeMap::new(),
    };
    let initial = now() + 3_600;
    let result = cycle(
        &config,
        &config.agents[0],
        "owner",
        initial,
        &mut agent,
        &config.state_dir.join("state.json"),
        &mut all,
    );
    assert!(result.is_ok());
    record_cycle_result(&mut agent, &result);
    assert!(agent.pending_review.is_none());
    assert_eq!(agent.reviewed_day.as_deref(), Some("2026-11-27"));
    assert_eq!(agent.next_due, initial);
    assert!(agent.error.is_none());

    agent.stopped = true;
    agent.error = Some("committed without audit: inspect".into());
    record_cycle_result(&mut agent, &Ok(()));
    assert_eq!(
        agent.error.as_deref(),
        Some("committed without audit: inspect")
    );
}

/// The decide job the attempt saved, in a folder of its own, with its
/// exact recording arguments; it has not exited yet.
fn decide_job(config: &Config, attempt: &Attempt) -> Job {
    let waiting = agent_cmd::Pending {
        look: attempt.look,
        at: Some(attempt.as_of),
        number: None,
        day: None,
        seen: None,
        record: None,
    };
    let job = Job {
        args: recording_args(config, &config.agents[0], &waiting, &response()).unwrap(),
        token: "old-token".into(),
        directory: config.state_dir.join("jobs").join("own-decide"),
        session: "own-decide".into(),
        tmux_socket: None,
        data_root: config.state_dir.join("lake"),
    };
    std::fs::create_dir_all(&job.directory).unwrap();
    agent_lock::atomic(
        &job.directory.join("job.json"),
        &serde_json::to_vec(&job).unwrap(),
    )
    .unwrap();
    job
}

/// What a job leaves when it ends: its output, then its exit record.
fn finish(job: &Job, success: bool, stdout: &str) {
    std::fs::write(job.directory.join("stdout.txt"), stdout).unwrap();
    agent_lock::atomic(
        &job.directory.join("exit.json"),
        json!({"success": success, "code": i32::from(!success)})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
}

/// Another job of the same agent or panel that ended since, here a daily
/// evaluation, with its record in a slot's `last/`.
fn other_job(config: &Config, slot: Slot) -> Job {
    let job = Job {
        args: vec!["agent".into(), "evaluate".into(), "experiment.yml".into()],
        token: String::new(),
        directory: config.state_dir.join("jobs").join("daily-evaluate"),
        session: "daily-evaluate".into(),
        tmux_socket: None,
        data_root: config.state_dir.join("lake"),
    };
    std::fs::create_dir_all(&job.directory).unwrap();
    finish(&job, true, "Scored.\n");
    agent_lock::atomic(
        &slot.last(&config.state_dir),
        &serde_json::to_vec(&job).unwrap(),
    )
    .unwrap();
    job
}

/// The decision and its reasoning record, as `agent decide` commits them.
fn commit(config: &Config, attempt: &Attempt) {
    let path = &config.agents[0].decisions;
    std::fs::write(path, format!("{}\n", canonical(attempt))).unwrap();
    std::fs::write(
        agent_log::records_path(path),
        format!("{}\n", audit_record(attempt)),
    )
    .unwrap();
}

fn due_ack(attempt: &Attempt) -> String {
    format!(
        "Recorded.\nNext look due: {}Z\n",
        agent_cmd::iso(attempt.as_of + 900)
    )
}

fn canonical(attempt: &Attempt) -> Value {
    json!({
        "look": attempt.look,
        "at": attempt.as_of,
        "action": attempt.response["action"],
        "next": attempt.response["next"],
        "note": attempt.response["note"],
        "lower_pct": attempt.response["lower_pct"],
        "upper_pct": attempt.response["upper_pct"],
    })
}

fn audit_record(attempt: &Attempt) -> Value {
    json!({
        "kind": "look",
        "look": attempt.look,
        "as_of": attempt.as_of,
        "decision": {
            "action": attempt.response["action"],
            "next": attempt.response["next"],
            "lower_pct": attempt.response["lower_pct"],
            "upper_pct": attempt.response["upper_pct"],
        },
        "note": attempt.response["note"],
        "reasoning": attempt.response["reasoning"],
        "expect": {
            "low_pct": attempt.response["expect_low"],
            "high_pct": attempt.response["expect_high"],
            "confidence": attempt.response["expect_confidence"],
            "text": attempt.response["expect_text"],
        },
        "stance": { "kind": "own", "toward": null },
    })
}

#[test]
fn release_refuses_a_delayed_model_or_command_without_durable_exit() {
    let dir = TestDir::new();
    assert!(verify_jobs_drained(&dir.0).is_ok());
    let active = dir.0.join("active");
    let job_dir = dir.0.join("jobs").join("delayed-own-job");
    std::fs::create_dir_all(&active).unwrap();
    std::fs::create_dir_all(&job_dir).unwrap();
    let spec = Job {
        args: vec!["runner-model-job".into(), "private-input.json".into()],
        token: "old-owner".into(),
        directory: job_dir.clone(),
        session: "delayed-own-job".into(),
        tmux_socket: None,
        data_root: dir.0.join("lake"),
    };
    std::fs::write(
        active.join("model.json"),
        serde_json::to_vec(&spec).unwrap(),
    )
    .unwrap();
    assert!(verify_jobs_drained(&dir.0).is_err());
    std::fs::write(job_dir.join("exit.json"), "{}").unwrap();
    assert!(verify_jobs_drained(&dir.0).is_err());
    std::fs::write(job_dir.join("exit.json"), r#"{"success":false,"code":1}"#).unwrap();
    assert!(verify_jobs_drained(&dir.0).is_ok());
    std::fs::write(job_dir.join("exit.json"), r#"{"success":true,"code":0}"#).unwrap();
    assert!(verify_jobs_drained(&dir.0).is_ok());
}

#[test]
fn model_fields_survive_cli_parsing_with_leading_hyphens_and_newlines() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let waiting = agent_cmd::Pending {
        look: 100,
        at: Some(200),
        number: Some(1),
        day: Some(0.0),
        seen: None,
        record: None,
    };
    let response = response();
    let args = recording_args(&config, &config.agents[0], &waiting, &response).unwrap();
    let parsed = crate::Cli::try_parse_from(std::iter::once("lpbot".to_owned()).chain(args))
        .expect("model prose is an exact value, including a leading hyphen");
    let crate::Command::Agent(crate::AgentCommand::Decide(decision)) = parsed.command else {
        panic!("expected an agent decide command");
    };
    assert_eq!(decision.note, response.note);
    assert_eq!(decision.reasoning, response.reasoning);
    assert_eq!(decision.expect, response.expect_text);
    assert_eq!(decision.action, response.action);
    assert_eq!(decision.next, response.next);
    assert_eq!(decision.lower, response.lower_pct);
    assert_eq!(decision.upper, response.upper_pct);
    assert_eq!(decision.expect_low, Some(response.expect_low));
    assert_eq!(decision.expect_high, Some(response.expect_high));
    assert_eq!(decision.expect_confidence, Some(response.expect_confidence));
    assert_eq!(decision.expected_look, Some(waiting.look));
    assert_eq!(decision.expected_as_of, waiting.at);
}

#[test]
fn decision_acknowledgement_must_match_the_canonical_due_time() {
    assert!(verify_due_ack("Recorded.\nNext look due: 1970-01-01T00:15:00Z\n", 900).is_ok());
    assert!(verify_due_ack("Recorded.\nNext look due: 1970-01-01T00:15:01Z\n", 900).is_err());
    assert!(verify_due_ack("Recorded.\n", 900).is_err());
}

#[test]
fn entry_reviews_do_not_replace_the_daily_other_decision_review() {
    let mut state = AgentState::default();
    let mut task = ReviewTask {
        directory: PathBuf::new(),
        input: String::new(),
        author: json!({"action":"enter"}),
        observation_day: "2026-11-26".into(),
    };
    mark_reviewed_other(&mut state, &task);
    assert!(state.reviewed_day.is_none());
    task.author["action"] = json!("exit");
    mark_reviewed_other(&mut state, &task);
    assert!(state.reviewed_day.is_none());
    task.author["action"] = json!("hold");
    mark_reviewed_other(&mut state, &task);
    assert_eq!(state.reviewed_day.as_deref(), Some("2026-11-26"));
    task.observation_day = "2026-11-27".into();
    task.author["action"] = json!("enter");
    mark_reviewed_other(&mut state, &task);
    assert_eq!(state.reviewed_day.as_deref(), Some("2026-11-26"));
}

#[test]
fn recovered_commit_reads_its_own_decide_job_and_due_acknowledgement() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let agent = &config.agents[0];
    let mut attempt = attempt();
    let due = attempt.as_of + 900;
    let job = decide_job(&config, &attempt);
    finish(&job, true, &due_ack(&attempt));
    // The old runner's pointer: a matching job in the agent's last/ record
    // proves nothing when the attempt does not name its own.
    agent_lock::atomic(
        &Slot::Commands("solo").last(&config.state_dir),
        &serde_json::to_vec(&job).unwrap(),
    )
    .unwrap();
    assert!(recovered_recording(&config, agent, &attempt, due, &ended).is_err());
    attempt.decide_job = Some(dir.0.join("no-such-job"));
    assert!(recovered_recording(&config, agent, &attempt, due, &ended).is_err());
    attempt.decide_job = Some(job.directory.clone());
    assert!(!recovered_recording(&config, agent, &attempt, due, &ended).unwrap());
    finish(&job, false, &due_ack(&attempt));
    assert!(recovered_recording(&config, agent, &attempt, due, &ended).is_err());
    finish(&job, true, "Recorded without a due acknowledgement.\n");
    assert!(recovered_recording(&config, agent, &attempt, due, &ended).is_err());
    finish(&job, true, "The loss limit stopped the run\n");
    assert!(recovered_recording(&config, agent, &attempt, due, &ended).unwrap());
    let mut mismatched = Job {
        args: job.args.clone(),
        ..job
    };
    mismatched.args.push("different".into());
    let record = mismatched.directory.join("job.json");
    agent_lock::atomic(&record, &serde_json::to_vec(&mismatched).unwrap()).unwrap();
    assert!(recovered_recording(&config, agent, &attempt, due, &ended).is_err());
    mismatched.args.pop();
    mismatched.directory = dir.0.join("another-folder");
    agent_lock::atomic(&record, &serde_json::to_vec(&mismatched).unwrap()).unwrap();
    assert!(
        recovered_recording(&config, agent, &attempt, due, &ended).is_err(),
        "a record naming another folder is not this job's"
    );
}

#[test]
fn slots_never_share_a_record_whatever_the_agents_are_named() {
    let dir = TestDir::new();
    let state = dir.0.join("state");
    let names = ["model", "daily", "panel", "solo", "solo-model", "model_1"];
    let mut slots = vec![Slot::Daily];
    for name in names {
        assert!(is_handle(name));
        slots.push(Slot::Commands(name));
        slots.push(Slot::Model(name));
    }
    let mut seen = std::collections::HashSet::new();
    for slot in &slots {
        assert!(
            seen.insert(slot.active(&state)),
            "{slot:?} shares an active record"
        );
        assert!(
            !slot.session("next").contains(['.', ':']),
            "tmux names take no dots"
        );
        if !matches!(slot, Slot::Commands(_)) {
            assert!(
                !is_handle(&slot.key()),
                "no agent can be named like the {slot:?} slot"
            );
        }
    }
    assert_ne!(
        Slot::Model("solo").last(&state),
        Slot::Commands("model").last(&state),
        "a model call never lands in the record of an agent named model"
    );
    for name in ["", "a.model", "panel.daily", "a b", "a/b"] {
        assert!(!is_handle(name), "{name:?} is not a handle");
    }
}

#[test]
fn a_daily_job_between_a_decide_and_its_reconciliation_changes_nothing() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let agent = &config.agents[0];
    // Committed: the decide ran to the end, but the cycle failed before it
    // reconciled; the daily job ran in between. Before, the daily job used
    // the first agent's slot and left its own record in last/solo.json.
    let mut attempt = attempt();
    let job = decide_job(&config, &attempt);
    attempt.decide_job = Some(job.directory.clone());
    finish(&job, true, &due_ack(&attempt));
    commit(&config, &attempt);
    other_job(&config, Slot::Commands("solo"));
    other_job(&config, Slot::Daily);
    let mut state = AgentState {
        attempt: Some(attempt.clone()),
        phase: "recording".into(),
        ..AgentState::default()
    };
    let canonical = reconcile(&config, agent, 0, &mut state, &ended).unwrap();
    assert_eq!(canonical.count, 1);
    assert!(state.attempt.is_none());
    assert!(!state.stopped, "{}", state.phase);
    assert_eq!(state.phase, "reconciled_committed_decision");
    assert_eq!(state.next_due, attempt.as_of + 900);

    // Not committed: the decide never wrote, and the daily job ran since.
    // The response is discarded, never sent again, and nothing stops.
    let dir = TestDir::new();
    let config = self::config(&dir.0);
    let mut attempt = self::attempt();
    let job = decide_job(&config, &attempt);
    attempt.decide_job = Some(job.directory.clone());
    finish(&job, true, &due_ack(&attempt));
    other_job(&config, Slot::Daily);
    let mut state = AgentState {
        attempt: Some(attempt),
        ..AgentState::default()
    };
    reconcile(&config, &config.agents[0], 0, &mut state, &ended).unwrap();
    assert!(state.attempt.is_none());
    assert!(!state.stopped);
    assert_eq!(state.phase, "refresh_after_uncommitted_attempt");
}

#[test]
fn a_crash_with_the_decide_job_still_running_waits_for_it() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let agent = &config.agents[0];
    let mut attempt = attempt();
    let job = decide_job(&config, &attempt);
    attempt.decide_job = Some(job.directory.clone());
    let active = Slot::Commands("solo").active(&config.state_dir);
    agent_lock::atomic(&active, &serde_json::to_vec(&job).unwrap()).unwrap();
    // A later job of the same agent's slot is not the decide job.
    other_job(&config, Slot::Commands("solo"));
    let mut state = AgentState {
        attempt: Some(attempt.clone()),
        phase: "recording".into(),
        ..AgentState::default()
    };

    // Its tmux session is gone and it left no exit: nothing is decided
    // about the attempt, and its record stays for inspection.
    assert!(reconcile(&config, agent, 0, &mut state, &ended).is_err());
    assert!(state.attempt.is_some());
    assert!(!state.stopped);
    assert!(active.exists());

    // Still running: the coordinator waits for it to commit and exit.
    let (finished, commits) = (
        Job {
            args: job.args.clone(),
            ..job
        },
        attempt.clone(),
    );
    let config_for_job = self::config(&dir.0);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        commit(&config_for_job, &commits);
        finish(&finished, true, &due_ack(&commits));
    });
    let canonical = reconcile(&config, agent, 0, &mut state, &running).unwrap();
    worker.join().unwrap();
    assert_eq!(canonical.count, 1);
    assert!(state.attempt.is_none());
    assert!(!state.stopped, "{}", state.phase);
    assert_eq!(state.phase, "reconciled_committed_decision");
    assert!(!active.exists());
    let last: Job = serde_json::from_slice(
        &std::fs::read(Slot::Commands("solo").last(&config.state_dir)).unwrap(),
    )
    .unwrap();
    assert_eq!(last.directory, attempt.decide_job.unwrap());
}

#[test]
fn a_job_never_starts_in_a_slot_that_still_holds_one() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    let attempt = attempt();
    let held = decide_job(&config, &attempt);
    let slot = Slot::Commands("solo");
    agent_lock::atomic(
        &slot.active(&config.state_dir),
        &serde_json::to_vec(&held).unwrap(),
    )
    .unwrap();
    let Err(error) = launch(&config, slot, &held) else {
        panic!("a held slot started another job");
    };
    assert!(format!("{error:#}").contains("still holds a job"));
}

#[test]
fn canonical_recovery_refuses_unterminated_or_duplicate_decisions() {
    let dir = TestDir::new();
    let path = dir.0.join("solo.jsonl");
    assert_eq!(
        snapshot(&path, 55).unwrap(),
        Snapshot {
            count: 0,
            last_look: None,
            next_due: 55,
        }
    );
    let line = canonical(&attempt()).to_string();
    std::fs::write(&path, &line).unwrap();
    assert!(
        snapshot(&path, 55).is_err(),
        "a final newline commits the line"
    );
    std::fs::write(&path, format!("{line}\n")).unwrap();
    assert_eq!(
        snapshot(&path, 55).unwrap(),
        Snapshot {
            count: 1,
            last_look: Some(100),
            next_due: 1_100,
        }
    );
    std::fs::write(&path, format!("{line}\n{line}\n")).unwrap();
    assert!(
        snapshot(&path, 55).is_err(),
        "a duplicate look needs inspection"
    );
}

#[test]
fn committed_decision_needs_a_complete_matching_shared_audit_record() {
    let dir = TestDir::new();
    let path = dir.0.join("solo.jsonl");
    let attempt = attempt();
    assert!(!committed_audit(&path, &attempt).unwrap());
    std::fs::write(&path, format!("{}\n", canonical(&attempt))).unwrap();
    assert!(snapshot(&path, 0).is_ok(), "the action itself is committed");
    assert!(
        !committed_audit(&path, &attempt).unwrap(),
        "a crash before reasoning persistence must not silently reconcile"
    );
    let record = audit_record(&attempt);
    let log = agent_log::records_path(&path);
    std::fs::write(&log, record.to_string()).unwrap();
    assert!(
        !committed_audit(&path, &attempt).unwrap(),
        "a parseable but unterminated shared log is uncommitted"
    );
    std::fs::write(&log, format!("{record}\n")).unwrap();
    assert!(committed_audit(&path, &attempt).unwrap());
    for (field, replacement) in [
        ("reasoning", json!("another response")),
        ("as_of", json!(201)),
        ("note", json!("another note")),
    ] {
        let mut changed = record.clone();
        changed[field] = replacement;
        std::fs::write(&log, format!("{changed}\n")).unwrap();
        assert!(
            !committed_audit(&path, &attempt).unwrap(),
            "a mismatched {field} must not acknowledge the saved attempt"
        );
    }
    for (pointer, replacement) in [
        ("/decision/lower_pct", json!(-2.0)),
        ("/decision/upper_pct", json!(2.0)),
        ("/expect/low_pct", json!(-3.0)),
        ("/expect/high_pct", json!(4.0)),
        ("/expect/confidence", json!(0.5)),
        ("/expect/text", json!("different expectation")),
        ("/stance/kind", json!("adapt")),
        ("/stance/toward", json!("another-agent")),
    ] {
        let mut changed = record.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        std::fs::write(&log, format!("{changed}\n")).unwrap();
        assert!(
            !committed_audit(&path, &attempt).unwrap(),
            "a mismatched {pointer} must not acknowledge the saved attempt"
        );
    }
    std::fs::write(&log, format!("{record}\n")).unwrap();
    for (field, replacement) in [
        ("action", json!("stay_out")),
        ("lower_pct", json!(-2.0)),
        ("upper_pct", json!(2.0)),
        ("at", json!(201)),
    ] {
        let mut changed = canonical(&attempt);
        changed[field] = replacement;
        std::fs::write(&path, format!("{changed}\n")).unwrap();
        assert!(
            !committed_audit(&path, &attempt).unwrap(),
            "the canonical {field} must match the recorded response"
        );
    }
}

#[test]
fn changing_only_the_shared_base_cannot_reuse_an_active_run() {
    let dir = TestDir::new();
    let mut config = config(&dir.0);
    let base_path = dir.0.join("base.yml");
    let mut base = json!({
        "mode": "backtest",
        "run": { "capital_usd": 10_000, "loss_limit_pct": 5 },
        "universe": { "tokens": ["WETH", "USDC"] },
        "strategies": [{
            "id": "zone",
            "kind": "zone_round_trip",
            "value_token": "WETH",
            "agent": { "name": "solo", "model": "test", "decisions": config.agents[0].decisions },
        }],
        "risk": { "max_actions_per_day": 12 },
    });
    std::fs::write(&base_path, serde_yaml::to_string(&base).unwrap()).unwrap();
    let experiment = json!({
        "experiment": "runner-base-regression",
        "base": base_path,
        "mode": "backtest",
        "window": { "from": "2026-11-20", "to": "open" },
        "strategy": "zone",
    });
    let experiment_bytes = serde_yaml::to_string(&experiment).unwrap();
    std::fs::write(&config.experiment, &experiment_bytes).unwrap();
    config.experiment_sha256 = digest(experiment_bytes.as_bytes());
    let runs =
        lpbot_core::resolve_experiment(&config.experiment, &lpbot_core::RunOverrides::default())
            .unwrap();
    let state = State {
        schema: "lpbot.codex-runner/1".into(),
        experiment_sha256: config.experiment_sha256.clone(),
        activated_unix: 0,
        context: "test".into(),
        resolved_config_hashes: resolved_hashes(&config, &runs).unwrap(),
        evaluation_day: "2026-11-20".into(),
        evaluation: None,
        agents: BTreeMap::new(),
    };
    verify_resolved_runs(&config, &state, &runs).unwrap();
    base["risk"]["max_actions_per_day"] = json!(13);
    std::fs::write(&base_path, serde_yaml::to_string(&base).unwrap()).unwrap();
    assert_eq!(
        digest(&std::fs::read(&config.experiment).unwrap()),
        config.experiment_sha256,
        "the experiment checksum alone cannot detect a changed shared base"
    );
    let changed_runs =
        lpbot_core::resolve_experiment(&config.experiment, &lpbot_core::RunOverrides::default())
            .unwrap();
    assert_ne!(runs[0].config_hash, changed_runs[0].config_hash);
    let error = verify_resolved_runs(&config, &state, &changed_runs).unwrap_err();
    assert!(format!("{error:#}").contains("base config"));
}

#[test]
fn a_binary_a_rebuild_replaced_is_noticed_and_an_untouched_one_is_not() {
    let dir = TestDir::new();
    let binary = dir.0.join("lpbot");
    std::fs::write(&binary, b"old").unwrap();
    let started = file_id(&binary);
    assert!(started.is_some());
    assert!(!replaced(&binary, started));
    // cargo writes the new binary beside the old one, then moves it into place.
    let new = dir.0.join("lpbot.new");
    std::fs::write(&new, b"new").unwrap();
    std::fs::rename(&new, &binary).unwrap();
    assert!(replaced(&binary, started));
    // A moment with no file at the path counts as replaced too.
    std::fs::remove_file(&binary).unwrap();
    assert!(replaced(&binary, started));
    // A runner that could not tell its binary when it started never exits for it.
    assert!(!replaced(&binary, None));
}

#[test]
fn a_deferral_is_told_apart_from_an_error_by_its_type_not_its_words() {
    let error = deferred("server load 4.19 exceeds resource gate");
    assert_eq!(
        format!("{error:#}"),
        "deferred: server load 4.19 exceeds resource gate"
    );
    assert_eq!(
        deferral(&error).as_deref(),
        Some("server load 4.19 exceeds resource gate")
    );
    let wrapped = deferred("the store's lock is busy").context("cycle for solo");
    assert_eq!(
        deferral(&wrapped).as_deref(),
        Some("the store's lock is busy")
    );
    assert!(deferral(&anyhow!("deferred: only in its words")).is_none());
}

#[test]
fn a_look_put_off_is_recorded_as_put_off_and_leaves_the_last_error() {
    let mut state = AgentState::default();
    record_cycle_result(
        &mut state,
        &Err(deferred("server load 5.00 exceeds resource gate")),
    );
    assert_eq!(
        state.deferred.as_deref(),
        Some("server load 5.00 exceeds resource gate")
    );
    assert_eq!(state.error, None);
    assert_eq!(state.phase, "deferred");
    record_cycle_result(&mut state, &Err(anyhow!("agent next failed")));
    assert_eq!(state.error.as_deref(), Some("agent next failed"));
    assert_eq!(state.deferred, None);
    // Put off again: nothing was tried, so the error stays.
    record_cycle_result(&mut state, &Err(deferred("the store's lock is busy")));
    assert_eq!(state.error.as_deref(), Some("agent next failed"));
    assert_eq!(state.deferred.as_deref(), Some("the store's lock is busy"));
    record_cycle_result(&mut state, &Ok(()));
    assert_eq!(state.error, None);
    assert_eq!(state.deferred, None);
}

#[test]
fn the_start_waits_out_deferrals_and_stops_for_an_error_or_a_rebuild() {
    // Put off twice for one reason and once for another, then the gates clear.
    let mut checks = vec![
        Err(deferred("a")),
        Err(deferred("a")),
        Err(deferred("b")),
        Ok(()),
    ]
    .into_iter();
    let mut said = Vec::new();
    let mut pauses = 0;
    wait_out_deferrals(
        || checks.next().unwrap(),
        || false,
        |reason| {
            said.push(reason.to_string());
            Ok(())
        },
        || pauses += 1,
    )
    .unwrap();
    assert_eq!(said, ["a", "b"]);
    assert_eq!(pauses, 3);

    // Any other error ends the wait at once.
    let mut paused = false;
    let error = wait_out_deferrals(
        || Err(anyhow!("cannot measure available disk")),
        || false,
        |_| Ok(()),
        || paused = true,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "cannot measure available disk");
    assert!(!paused);

    // A rebuild while it waits ends the wait, so the service starts the new binary.
    let mut rounds = 0;
    let error = wait_out_deferrals(
        || Err(deferred("a")),
        || {
            rounds += 1;
            rounds > 2
        },
        |_| Ok(()),
        || {},
    )
    .unwrap_err();
    assert!(error.to_string().contains("rebuilt"), "{error}");
    assert_eq!(rounds, 3);
}

#[test]
fn the_panels_daily_work_has_its_own_longer_limit() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    // An agent's command or model call: its inference timeout four times
    // over, and two minutes.
    let agent = Duration::from_secs(300 * 4 + 120);
    assert_eq!(job_timeout(&config, Slot::Commands("solo")), agent);
    assert_eq!(job_timeout(&config, Slot::Model("solo")), agent);
    // Scoring took 27 minutes on 8 December 2026, past that limit.
    let daily = job_timeout(&config, Slot::Daily);
    assert_eq!(daily, Duration::from_secs(3 * 3600));
    assert!(daily > Duration::from_secs(27 * 60) && daily > agent);

    // A daily job still running at its own limit is left for inspection, its
    // record kept; the agents' 22 minutes play no part.
    let job = Job {
        args: vec!["agent".into(), "evaluate".into(), "experiment.yml".into()],
        token: String::new(),
        directory: config.state_dir.join("jobs").join("slow-evaluate"),
        session: "slow-evaluate".into(),
        tmux_socket: None,
        data_root: config.state_dir.join("lake"),
    };
    std::fs::create_dir_all(&job.directory).unwrap();
    let active = Slot::Daily.active(&config.state_dir);
    agent_lock::atomic(&active, &serde_json::to_vec(&job).unwrap()).unwrap();
    let root = dir.0.clone();
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut config = self::config(&root);
        config.daily_timeout_seconds = 1;
        let outcome = drain(&config, Slot::Daily, &running).map(|_| ());
        let _ = sent.send(outcome.map_err(|e| format!("{e:#}")));
    });
    let outcome = received
        .recv_timeout(Duration::from_secs(30))
        .expect("the daily slot waited past its own limit");
    let error = outcome.expect_err("an unfinished job cannot be an answer");
    assert!(error.contains("still running"), "{error}");
    assert!(active.exists());
}

#[test]
fn a_daily_job_held_from_an_earlier_day_runs_again_and_an_agents_command_does_not() {
    let dir = TestDir::new();
    let config = config(&dir.0);
    // An agent's command is never sent twice: its earlier run stands.
    let decide = decide_job(&config, &attempt());
    assert!(reuse_held(Slot::Commands("solo"), &decide, &decide.args));
    let next: Vec<String> = vec!["agent".into(), "next".into()];
    assert!(!reuse_held(Slot::Commands("solo"), &decide, &next));
    // The daily scoring of 8 December 2026 finished after the runner gave up
    // on it; on 9 December its output would have stood for a fresh scoring.
    let evaluate = other_job(&config, Slot::Daily);
    assert!(!reuse_held(Slot::Daily, &evaluate, &evaluate.args));
}

#[test]
fn a_daily_limit_of_zero_is_refused() {
    let dir = TestDir::new();
    let mut config = config(&dir.0);
    config.daily_timeout_seconds = 0;
    let Err(error) = validate(&config) else {
        panic!("a zero daily limit was accepted");
    };
    assert!(format!("{error:#}").contains("positive"), "{error:#}");
    // A config written before the setting existed takes the default.
    let yaml = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/agents/codex-panel.example.yml"),
    )
    .unwrap()
    .lines()
    .filter(|line| !line.starts_with("daily_timeout_seconds"))
    .collect::<Vec<_>>()
    .join("\n");
    let parsed: Config = serde_yaml::from_str(&yaml).unwrap();
    assert_eq!(parsed.daily_timeout_seconds, 3 * 3600);
}
