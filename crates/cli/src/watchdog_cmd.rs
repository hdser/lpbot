//! `lpbot watchdog`: the third exit path (`docs/PLAN.md`, piece 8;
//! `lpbot_exec::watchdog`), meant for a small machine away from the node,
//! with its own key and its own RPC endpoint.
//!
//! It listens for the trader's signed heartbeat (`POST /heartbeat`, one
//! JSON object) and, once no beat has been accepted for the grace time,
//! takes every position the holder owns out: decrease and collect, the
//! tokens paid to the holder, nothing else. It tells the owner on Telegram
//! when a silence reaches half the grace time, when it pulls, when a pull
//! fails, and when the beats come back. What it heard and did is kept in
//! `<state-dir>/state.json` and `<state-dir>/journal.jsonl`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::{Address, B256};
use anyhow::{anyhow, bail, Context, Result};
use lpbot_exec::journal::Journal;
use lpbot_exec::submit::{FeePolicy, RpcNode};
use lpbot_exec::watchdog::{Due, Guard, Heard, Pulled, Puller, SignedBeat, WatchdogCustody};
use lpbot_signer::{Eip1559Tx, Key};
use serde_json::json;

use crate::telegram::{Outbox, Telegram};

/// Anvil's development key #1: public, accepted on chain id 31337 only,
/// where it is the watchdog's own account in tests on a fork.
pub const TEST_WATCHDOG_KEY: &str =
    "59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d";
/// Anvil's development account #0: the trader's test account, whose
/// positions a test watchdog guards.
pub const TEST_HOLDER: Address =
    alloy_primitives::address!("f39Fd6e51aad88F6F4ce6aB8827279cffFb92266");

/// The largest heartbeat request accepted, in bytes.
const MAX_BODY: usize = 4_096;
/// Connections handled at once; more are closed.
const MAX_CONNECTIONS: usize = 16;

/// How the watchdog's calls reach the chain.
pub enum CustodyArg {
    /// Anvil's account #1 acting on account #0's positions, which #0
    /// approved: a local fork only.
    TestAccount { holder: Address },
    /// The Safe's roles modifier with the watchdog's role; the watchdog's
    /// key from its keystore.
    Roles {
        safe: Address,
        roles: Address,
        role_key: B256,
        keystore: PathBuf,
    },
}

pub struct WatchdogArgs<'a> {
    pub rpc: &'a str,
    pub custody: CustodyArg,
    /// The trader's heartbeat key.
    pub trader: Address,
    pub grace: u64,
    pub max_skew: u64,
    pub listen: &'a str,
    pub every: Duration,
    pub steps: Option<u32>,
    pub state_dir: PathBuf,
    pub slippage_ppm: u32,
    pub max_gas_wei: u128,
    pub telegram: Option<Telegram>,
}

/// What the endpoint and the loop share.
struct Shared {
    heard: Heard,
    outbox: Outbox,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn minutes(seconds: u64) -> String {
    if seconds >= 3_600 {
        format!("{:.1} h", seconds as f64 / 3_600.0)
    } else if seconds >= 120 {
        format!("{} min", seconds / 60)
    } else {
        format!("{seconds} s")
    }
}

/// Reads what the watchdog heard and did, or nothing yet.
pub fn load_state(path: &Path) -> Result<Heard> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("{} is not the watchdog's state", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Heard::default()),
        Err(e) => Err(anyhow!("reading {}: {e}", path.display())),
    }
}

/// Writes the state whole, through a temporary file, so a crash leaves the
/// old one or the new one.
pub fn save_state(path: &Path, heard: &Heard) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(heard)?)
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

/// The answer to one heartbeat body: an HTTP status and a JSON body. An
/// accepted beat is saved before it is answered.
fn answer_beat(
    guard: &Guard,
    shared: &Mutex<Shared>,
    state: &Path,
    body: &str,
    at: u64,
    started: u64,
) -> (u16, String) {
    let beat: SignedBeat = match serde_json::from_str(body) {
        Ok(beat) => beat,
        Err(e) => {
            return (
                400,
                json!({"error": format!("not a heartbeat: {e}")}).to_string(),
            )
        }
    };
    let mut shared = shared.lock().expect("the watchdog's state");
    match guard.accept(&mut shared.heard, &beat, at, started) {
        Ok(accepted) => {
            if let Err(e) = save_state(state, &shared.heard) {
                eprintln!("watchdog: the beat was accepted but not saved: {e:#}");
            }
            if let Some(silent) = accepted.ended_silence {
                let text = format!(
                    "lpbot watchdog: heartbeats from the trader are back after {}.",
                    minutes(silent)
                );
                println!("{text}");
                shared.outbox.push(text);
            }
            (
                200,
                json!({"ok": true, "counter": beat.beat.counter}).to_string(),
            )
        }
        Err(refusal) => {
            println!("watchdog: heartbeat refused: {refusal}");
            let status = match refusal {
                lpbot_exec::watchdog::BeatRefusal::Replay { .. } => 409,
                _ => 403,
            };
            (status, json!({"error": refusal.to_string()}).to_string())
        }
    }
}

/// Reads one HTTP request: the method, the path and the body, refusing
/// anything long.
fn read_request(stream: &TcpStream) -> Result<(String, String, String)> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut first = String::new();
    reader.by_ref().take(1_024).read_line(&mut first)?;
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut length = 0usize;
    for _ in 0..64 {
        let mut line = String::new();
        reader.by_ref().take(2_048).read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body)?;
            return Ok((method, path, String::from_utf8_lossy(&body).into_owned()));
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(usize::MAX);
                if length > MAX_BODY {
                    bail!("a heartbeat is at most {MAX_BODY} bytes");
                }
            }
        }
    }
    bail!("too many header lines")
}

fn respond(mut stream: &TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Error",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: \
         {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// Serves `POST /heartbeat` on `listener` until the process ends, each
/// connection on its own thread, at most [`MAX_CONNECTIONS`] at once.
fn serve(
    listener: TcpListener,
    guard: Guard,
    shared: Arc<Mutex<Shared>>,
    state: PathBuf,
    started: u64,
) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming().flatten() {
        if open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            continue;
        }
        open.fetch_add(1, Ordering::SeqCst);
        let (shared, state, open) = (Arc::clone(&shared), state.clone(), Arc::clone(&open));
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            match read_request(&stream) {
                Ok((method, path, body)) if method == "POST" && path == "/heartbeat" => {
                    let (status, reply) =
                        answer_beat(&guard, &shared, &state, &body, now(), started);
                    respond(&stream, status, &reply);
                }
                Ok(_) => respond(
                    &stream,
                    404,
                    &json!({"error": "POST /heartbeat only"}).to_string(),
                ),
                Err(e) => respond(&stream, 400, &json!({"error": e.to_string()}).to_string()),
            }
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// One turn of the loop at `at`: tells, pulls when due, and returns what to
/// print. `pull` takes the positions out for the silence it is given.
fn tick(
    guard: &Guard,
    shared: &Mutex<Shared>,
    state: &Path,
    started: u64,
    at: u64,
    said_nothing_open: &mut Option<u64>,
    pull: &mut dyn FnMut(u64) -> Result<Pulled>,
) -> Result<Vec<String>> {
    let due = {
        let s = shared.lock().expect("the watchdog's state");
        guard.due(&s.heard, started, at)
    };
    let mut said = Vec::new();
    match due {
        Due::Pulled { .. } => {}
        Due::Wait {
            since,
            silent_for,
            warn,
        } => {
            if warn {
                let text = format!(
                    "lpbot watchdog: no heartbeat from the trader for {}. Every position the \
                     holder owns is taken out after {} of silence, in {}, unless it comes back.",
                    minutes(silent_for),
                    minutes(guard.grace),
                    minutes(guard.grace - silent_for)
                );
                let mut s = shared.lock().expect("the watchdog's state");
                s.heard.warned_for = Some(since);
                save_state(state, &s.heard)?;
                s.outbox.push(text.clone());
                said.push(text);
            }
        }
        Due::Pull { since, silent_for } => {
            let outcome = pull(since);
            let mut s = shared.lock().expect("the watchdog's state");
            match outcome {
                Ok(pulled) if pulled.done.is_empty() && pulled.complete() => {
                    if *said_nothing_open != Some(since) {
                        *said_nothing_open = Some(since);
                        said.push(format!(
                            "watchdog: silent for {}, past the grace time; no position is open",
                            minutes(silent_for)
                        ));
                    }
                }
                Ok(pulled) => {
                    let done: Vec<String> = pulled
                        .done
                        .iter()
                        .map(|(id, landed)| {
                            let hashes: Vec<String> =
                                landed.iter().map(|l| l.hash.to_string()).collect();
                            format!("position {id} ({})", hashes.join(", "))
                        })
                        .collect();
                    if pulled.complete() {
                        s.heard.pulled_for = Some(since);
                        save_state(state, &s.heard)?;
                        let text = format!(
                            "lpbot watchdog: the trader was silent for {}. Took out {}: {}. The \
                             tokens are in the holder as they came out; nothing was swapped.",
                            minutes(silent_for),
                            if done.len() == 1 {
                                "1 position".to_string()
                            } else {
                                format!("{} positions", done.len())
                            },
                            done.join("; ")
                        );
                        s.outbox.push(text.clone());
                        said.push(text);
                    } else {
                        let failed: Vec<String> = pulled
                            .failed
                            .iter()
                            .map(|(id, why)| format!("position {id}: {why}"))
                            .collect();
                        let text = format!(
                            "lpbot watchdog: CRITICAL, the pull after {} of silence is not \
                             complete. Took out: {}. Not taken out: {}. Tried again at the next \
                             step; take them out by hand if it keeps failing.",
                            minutes(silent_for),
                            if done.is_empty() {
                                "none".into()
                            } else {
                                done.join("; ")
                            },
                            failed.join("; ")
                        );
                        s.outbox.push(text.clone());
                        said.push(text);
                    }
                }
                Err(e) => {
                    let text = format!(
                        "lpbot watchdog: CRITICAL, could not pull after {} of silence: {e:#}. \
                         Tried again at the next step.",
                        minutes(silent_for)
                    );
                    s.outbox.push(text.clone());
                    said.push(text);
                }
            }
        }
    }
    Ok(said)
}

/// Runs the watchdog until stopped, or for `args.steps` turns of its loop.
pub fn run(args: WatchdogArgs<'_>) -> Result<()> {
    let client = lpbot_chain::RpcClient::new(args.rpc);
    let node = RpcNode { client: &client };
    let chain_id = {
        let v = client.call("eth_chainId", json!([]))?;
        u64::from_str_radix(v.as_str().unwrap_or("0x0").trim_start_matches("0x"), 16)?
    };
    let (key, custody) = match &args.custody {
        CustodyArg::TestAccount { holder } => {
            if chain_id != lpbot_exec::trader::LOCAL_CHAIN_ID {
                bail!(
                    "--test-account is for a local fork only (chain id 31337); this node answers \
                     {chain_id}. With the Safe: --safe, --roles, --role-key and --keystore"
                );
            }
            (
                Key::from_secret(&hex::decode(TEST_WATCHDOG_KEY)?)?,
                WatchdogCustody::Direct { holder: *holder },
            )
        }
        CustodyArg::Roles {
            safe,
            roles,
            role_key,
            keystore,
        } => {
            let text = std::fs::read_to_string(keystore)
                .map_err(|e| anyhow!("reading {}: {e}", keystore.display()))?;
            let password = lpbot_signer::password::read_password("Watchdog keystore password: ")?;
            let key = lpbot_signer::keystore::decrypt(&text, &password)?;
            drop(password);
            crate::live_cmd::check_roles_custody(&node, *safe, *roles, key.address())?;
            (
                key,
                WatchdogCustody::Roles {
                    safe: *safe,
                    roles: *roles,
                    role_key: *role_key,
                },
            )
        }
    };
    let guard = Guard {
        chain_id,
        holder: custody.holder(),
        trader: args.trader,
        max_skew: args.max_skew,
        grace: args.grace,
    };
    std::fs::create_dir_all(&args.state_dir)
        .with_context(|| format!("creating {}", args.state_dir.display()))?;
    let state = args.state_dir.join("state.json");
    let shared = Arc::new(Mutex::new(Shared {
        heard: load_state(&state)?,
        outbox: Outbox::default(),
    }));
    let started = now();
    let listener =
        TcpListener::bind(args.listen).with_context(|| format!("listening on {}", args.listen))?;
    println!(
        "watchdog for holder {:#x} on chain {chain_id}: heartbeats from {:#x} on {}, grace {}, \
         acting as {:#x}; alerts {}",
        guard.holder,
        guard.trader,
        listener.local_addr()?,
        minutes(guard.grace),
        key.address(),
        if args.telegram.is_some() {
            "to Telegram"
        } else {
            "printed only: TELEGRAM_BOT_TOKEN and TELEGRAM_CHAT_ID are not set"
        }
    );
    {
        let (guard, shared, state) = (guard, Arc::clone(&shared), state.clone());
        std::thread::spawn(move || serve(listener, guard, shared, state, started));
    }
    let puller = Puller {
        node: &node,
        chain_id,
        custody,
        sender: key.address(),
        position_manager: crate::live_cmd::MAINNET.position_manager,
        slippage_ppm: args.slippage_ppm,
        fees: FeePolicy {
            priority_wei: 2_000_000_000,
            cap_wei: args.max_gas_wei,
            exit_cap_wei: args.max_gas_wei,
            exit_wait: None,
            bump_ppm: 125_000,
            wait_blocks: 3,
            gas_margin_ppm: 300_000,
        },
        journal: Journal::new(args.state_dir.join("journal.jsonl")),
    };
    puller.check_custody()?;
    let mut sign = |tx: &Eip1559Tx| key.sign(tx).map_err(anyhow::Error::from);
    let mut wait = || std::thread::sleep(Duration::from_secs(4));
    let mut said_nothing_open = None;
    let mut turns = 0u32;
    loop {
        let at = now();
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            at,
            &mut said_nothing_open,
            &mut |since| puller.pull(since, at, &mut sign, &mut wait),
        )?;
        for line in said {
            println!("{line}");
        }
        {
            let mut s = shared.lock().expect("the watchdog's state");
            if let (_, Some(e)) = s.outbox.flush(args.telegram.as_ref()) {
                eprintln!(
                    "telegram: {} message(s) not sent yet, tried again at the next step: {e}",
                    s.outbox.len()
                );
            }
        }
        turns += 1;
        if args.steps.is_some_and(|steps| turns >= steps) {
            return Ok(());
        }
        std::thread::sleep(args.every);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::U256;
    use lpbot_exec::watchdog::Heartbeat;

    const BEAT_KEY: &str = "5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a";

    fn setup(label: &str) -> (Guard, Key, Arc<Mutex<Shared>>, PathBuf) {
        let trader = Key::from_secret(&hex::decode(BEAT_KEY).unwrap()).unwrap();
        let guard = Guard {
            chain_id: 31_337,
            holder: TEST_HOLDER,
            trader: trader.address(),
            max_skew: 120,
            grace: 600,
        };
        let dir = std::env::temp_dir().join(format!("lpbot-wd-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let shared = Arc::new(Mutex::new(Shared {
            heard: Heard::default(),
            outbox: Outbox::default(),
        }));
        (guard, trader, shared, dir)
    }

    fn body(trader: &Key, counter: u64, time: u64) -> String {
        serde_json::to_string(
            &Heartbeat {
                chain_id: 31_337,
                holder: TEST_HOLDER,
                time,
                counter,
            }
            .sign(trader)
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn durations_read_as_seconds_minutes_or_hours() {
        assert_eq!(minutes(40), "40 s");
        assert_eq!(minutes(1_800), "30 min");
        assert_eq!(minutes(5_400), "1.5 h");
    }

    #[test]
    fn the_endpoint_accepts_a_beat_saves_it_and_refuses_a_replay_or_junk() {
        let (guard, trader, shared, dir) = setup("endpoint");
        let state = dir.join("state.json");
        let at = 1_000_000;
        let beat = body(&trader, 1, at);
        let (status, reply) = answer_beat(&guard, &shared, &state, &beat, at, at - 5);
        assert_eq!(status, 200, "{reply}");
        assert_eq!(load_state(&state).unwrap().last_counter, Some(1));
        let (status, reply) = answer_beat(&guard, &shared, &state, &beat, at + 1, at - 5);
        assert_eq!(status, 409, "{reply}");
        assert!(reply.contains("replay"), "{reply}");
        let (status, _) = answer_beat(&guard, &shared, &state, "{}", at, at);
        assert_eq!(status, 400);
        let other = Key::from_secret(&[7u8; 32]).unwrap();
        let (status, reply) =
            answer_beat(&guard, &shared, &state, &body(&other, 2, at), at, at - 5);
        assert_eq!(status, 403, "{reply}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn heartbeats_reach_the_watchdog_over_http() {
        let (guard, trader, shared, dir) = setup("http");
        let state = dir.join("state.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/heartbeat", listener.local_addr().unwrap());
        {
            let (shared, state) = (Arc::clone(&shared), state.clone());
            std::thread::spawn(move || serve(listener, guard, shared, state, now()));
        }
        let at = now();
        let sent = ureq::post(&url)
            .set("Content-Type", "application/json")
            .send_string(&body(&trader, 5, at))
            .unwrap();
        assert_eq!(sent.status(), 200);
        match ureq::post(&url).send_string(&body(&trader, 5, at)) {
            Err(ureq::Error::Status(409, _)) => {}
            other => panic!("a replay must be refused: {other:?}"),
        }
        match ureq::get(&url).call() {
            Err(ureq::Error::Status(404, _)) => {}
            other => panic!("only POST /heartbeat: {other:?}"),
        }
        let huge = "x".repeat(MAX_BODY + 1);
        assert!(ureq::post(&url).send_string(&huge).is_err());
        assert_eq!(shared.lock().unwrap().heard.last_counter, Some(5));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_loop_warns_pulls_once_and_says_when_the_beats_come_back() {
        let (guard, trader, shared, dir) = setup("loop");
        let state = dir.join("state.json");
        let started = 1_000_000;
        let mut nothing = None;
        let pulls = std::cell::RefCell::new(Vec::new());
        let landed = lpbot_exec::submit::Landed {
            hash: B256::repeat_byte(0xab),
            block: 1,
            success: true,
            nonce: 0,
            sent: 1,
        };
        let mut pull = |since: u64| {
            pulls.borrow_mut().push(since);
            Ok(Pulled {
                done: vec![(U256::from(42u8), vec![landed.clone()])],
                failed: Vec::new(),
            })
        };
        // Nothing heard: a whole grace time from the start, a warning at
        // half of it, once.
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            started + 299,
            &mut nothing,
            &mut pull,
        )
        .unwrap();
        assert!(said.is_empty());
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            started + 300,
            &mut nothing,
            &mut pull,
        )
        .unwrap();
        assert!(said[0].contains("no heartbeat"), "{said:?}");
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            started + 301,
            &mut nothing,
            &mut pull,
        )
        .unwrap();
        assert!(said.is_empty());
        // At the grace time: pulled, once, and saved.
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            started + 600,
            &mut nothing,
            &mut pull,
        )
        .unwrap();
        assert!(said[0].contains("Took out 1 position"), "{said:?}");
        tick(
            &guard,
            &shared,
            &state,
            started,
            started + 900,
            &mut nothing,
            &mut pull,
        )
        .unwrap();
        assert_eq!(*pulls.borrow(), vec![started]);
        assert_eq!(load_state(&state).unwrap().pulled_for, Some(started));
        assert_eq!(shared.lock().unwrap().outbox.len(), 2);
        // The beats come back: said, and a new silence starts from there.
        let at = started + 1_000;
        let (status, _) = answer_beat(&guard, &shared, &state, &body(&trader, 1, at), at, started);
        assert_eq!(status, 200);
        assert_eq!(shared.lock().unwrap().outbox.len(), 3);
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            at + 600,
            &mut nothing,
            &mut pull,
        )
        .unwrap();
        assert!(said[0].contains("Took out"), "{said:?}");
        assert_eq!(*pulls.borrow(), vec![started, at]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_or_empty_pull_is_said_and_tried_again() {
        let (guard, _, shared, dir) = setup("fail");
        let state = dir.join("state.json");
        let started = 1_000_000;
        let mut nothing = None;
        let mut tries = 0;
        let mut failing = |_: u64| -> Result<Pulled> {
            tries += 1;
            Err(anyhow!("the node did not answer"))
        };
        for at in [600, 615] {
            let said = tick(
                &guard,
                &shared,
                &state,
                started,
                started + at,
                &mut nothing,
                &mut failing,
            )
            .unwrap();
            assert!(said[0].contains("CRITICAL"), "{said:?}");
        }
        assert_eq!(tries, 2);
        assert_eq!(load_state(&state).unwrap_or_default().pulled_for, None);
        // Nothing open: said once, not marked, so a position opened later in
        // the silence is still taken out.
        let mut empty = |_: u64| -> Result<Pulled> { Ok(Pulled::default()) };
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            started + 630,
            &mut nothing,
            &mut empty,
        )
        .unwrap();
        assert!(said[0].contains("no position is open"), "{said:?}");
        let said = tick(
            &guard,
            &shared,
            &state,
            started,
            started + 645,
            &mut nothing,
            &mut empty,
        )
        .unwrap();
        assert!(said.is_empty());
        assert!(matches!(
            guard.due(&shared.lock().unwrap().heard, started, started + 660),
            Due::Pull { .. }
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
