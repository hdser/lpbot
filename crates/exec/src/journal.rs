//! The executor's journal (`docs/DESIGN.md`, "Execution", step 6;
//! `docs/PLAN.md`, piece 5): one JSON line a step, appended and synced
//! before the step is taken, so a crash between any two steps is recovered
//! from the journal's last action and the chain. Local files under `data/`,
//! never committed.
//!
//! The chain is the source of truth: the journal says what was asked and
//! sent, the chain what happened. [`recovery`] works out what to do with an
//! action left open: plan it again (nothing was sent), wait for or replace
//! what was sent, or read back what landed.
//!
//! An exit that could not be carried out is not given up: it is journaled
//! as put off ([`Entry::PutOff`]) and stays the journal's open action, an
//! exit still to do, until it is read back. Every try is a line, and their
//! count ([`failures`]) is what the trader raises the pause flag on.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use alloy_primitives::{B256, U256};
use lpbot_core::StepRecord;
use serde::{Deserialize, Serialize};

/// One line of the journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "entry", rename_all = "snake_case")]
pub enum Entry {
    /// An action the engine decided, as the steps it takes.
    Intent {
        id: String,
        run: String,
        campaign: u32,
        action: String,
        steps: Vec<StepRecord>,
    },
    /// The transaction built for it: where it goes and the SHA-256 of its
    /// calldata.
    Planned {
        id: String,
        to: String,
        calldata_sha256: String,
    },
    /// The simulation against the node's latest state.
    Simulated { id: String, ok: bool, note: String },
    /// A signed transaction sent; a replacement is another `Sent` with the
    /// same nonce.
    Sent {
        id: String,
        nonce: u64,
        hash: B256,
        #[serde(with = "lpbot_core::steps::u128_text")]
        max_fee_per_gas: u128,
        #[serde(with = "lpbot_core::steps::u128_text")]
        max_priority_fee_per_gas: u128,
    },
    /// The receipt of one of the transactions sent.
    Confirmed {
        id: String,
        hash: B256,
        block: u64,
        success: bool,
    },
    /// The position and balances read back after it landed.
    Reconciled {
        id: String,
        token_id: Option<U256>,
        #[serde(with = "lpbot_core::steps::u128_text")]
        liquidity: u128,
        note: String,
    },
    /// Given up, with why: refused by a check, reverted, or superseded.
    Abandoned { id: String, reason: String },
    /// An exit that was not carried out this time, with why: refused by a
    /// check, failed in simulation, reverted, or still pending. It stays
    /// open and is tried again at the next step. `attempt` counts the
    /// tries that failed in a row, this one included. `gas_since` is set
    /// once gas over the exits' cap has put the exit off: the time, in unix
    /// seconds, of the first try gas put off, on that line and on every
    /// later one of the exit whatever put those off. It is what the longest
    /// wait for gas counts from (`FeePolicy::exit_wait`). Journals written
    /// before it existed read as without it.
    PutOff {
        id: String,
        attempt: u32,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gas_since: Option<u64>,
    },
}

impl Entry {
    /// The entry's name, as the journal's `entry` field writes it.
    pub fn kind(&self) -> &'static str {
        match self {
            Entry::Intent { .. } => "intent",
            Entry::Planned { .. } => "planned",
            Entry::Simulated { .. } => "simulated",
            Entry::Sent { .. } => "sent",
            Entry::Confirmed { .. } => "confirmed",
            Entry::Reconciled { .. } => "reconciled",
            Entry::Abandoned { .. } => "abandoned",
            Entry::PutOff { .. } => "put_off",
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Entry::Intent { id, .. }
            | Entry::Planned { id, .. }
            | Entry::Simulated { id, .. }
            | Entry::Sent { id, .. }
            | Entry::Confirmed { id, .. }
            | Entry::Reconciled { id, .. }
            | Entry::Abandoned { id, .. }
            | Entry::PutOff { id, .. } => id,
        }
    }
}

/// An append-only journal file.
#[derive(Debug, Clone)]
pub struct Journal {
    path: PathBuf,
    stop: Option<Arc<Stop>>,
}

/// Where a crash test stops the executor: right after the `after`-th entry
/// of a kind is written.
#[derive(Debug)]
struct Stop {
    kind: &'static str,
    after: usize,
    seen: AtomicUsize,
}

/// The error a journal stopped by [`Journal::stopping_after`] returns.
pub const STOPPED: &str = "stopped by the crash test";

impl Journal {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            stop: None,
        }
    }

    /// For crash tests: the journal writes and syncs its `after`-th entry
    /// of `kind` (`intent`, `planned`, `simulated`, `sent`, `confirmed`,
    /// counted from 1) and then fails, as a process killed right after that
    /// line leaves it. Every later append fails too.
    pub fn stopping_after(mut self, kind: &'static str, after: usize) -> Self {
        self.stop = Some(Arc::new(Stop {
            kind,
            after,
            seen: AtomicUsize::new(0),
        }));
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends an entry and syncs it to disk before returning.
    pub fn append(&self, entry: &Entry) -> std::io::Result<()> {
        if let Some(stop) = &self.stop {
            if stop.seen.load(Ordering::SeqCst) >= stop.after {
                return Err(std::io::Error::other(STOPPED));
            }
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let line = serde_json::to_string(entry).expect("an entry always serializes");
        writeln!(file, "{line}")?;
        file.sync_all()?;
        if let Some(stop) = &self.stop {
            if entry.kind() == stop.kind
                && stop.seen.fetch_add(1, Ordering::SeqCst) + 1 >= stop.after
            {
                return Err(std::io::Error::other(STOPPED));
            }
        }
        Ok(())
    }

    /// Every entry, in order. A last line cut short by a crash is left out;
    /// any other line that does not read is an error naming it.
    pub fn read(&self) -> std::io::Result<Vec<Entry>> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let mut entries = Vec::with_capacity(lines.len());
        for (i, line) in lines.iter().enumerate() {
            match serde_json::from_str(line) {
                Ok(entry) => entries.push(entry),
                Err(_) if i + 1 == lines.len() && !text.ends_with('\n') => break,
                Err(e) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!(
                            "{} line {}: {e}; the journal is the record of what was sent, so \
                             look at it before the executor starts again",
                            self.path.display(),
                            i + 1
                        ),
                    ))
                }
            }
        }
        Ok(entries)
    }
}

/// Where an action left open stands, from the journal alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// Decided, nothing sent: plan it again on the state now, or drop it.
    NotSent { id: String },
    /// Sent, with these hashes for one nonce, none known to have landed.
    Sent {
        id: String,
        nonce: u64,
        hashes: Vec<B256>,
    },
    /// Landed (or reverted) and not read back yet.
    Landed {
        id: String,
        hash: B256,
        success: bool,
    },
}

/// Whether an entry with `entry_id` is part of action `id`: the action's
/// own entries carry its id, those of each of its transactions
/// `<id>/<index>`.
pub fn belongs(entry_id: &str, id: &str) -> bool {
    entry_id == id
        || entry_id
            .strip_prefix(id)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The entries of the last action, from its intent on, if it is neither
/// read back nor given up.
pub fn open_entries(entries: &[Entry]) -> Option<Vec<&Entry>> {
    let last_intent = entries
        .iter()
        .rposition(|e| matches!(e, Entry::Intent { .. }))?;
    let id = entries[last_intent].id();
    let mine: Vec<&Entry> = entries[last_intent..]
        .iter()
        .filter(|e| belongs(e.id(), id))
        .collect();
    let closed = mine
        .iter()
        .any(|e| matches!(e, Entry::Reconciled { .. } | Entry::Abandoned { .. }) && e.id() == id);
    (!closed).then_some(mine)
}

/// How many times in a row the open action was put off: the `put_off`
/// lines since its intent. Nothing but its read-back or its being given up
/// ends the row, and either closes the action.
pub fn failures(open: &[&Entry]) -> u32 {
    let Some(id) = open.first().map(|e| e.id()) else {
        return 0;
    };
    open.iter()
        .filter(|e| matches!(e, Entry::PutOff { .. }) && e.id() == id)
        .count() as u32
}

/// The `gas_since` of the newest `put_off` line of the action `id` that
/// has one.
fn gas_since_of<'a>(entries: impl DoubleEndedIterator<Item = &'a Entry>, id: &str) -> Option<u64> {
    entries.rev().find_map(|e| match e {
        Entry::PutOff {
            id: of,
            gas_since: Some(since),
            ..
        } if of == id => Some(*since),
        _ => None,
    })
}

/// Since when gas over the exits' cap has been holding the open action:
/// the time of the first try gas put off. `None` while gas has never put
/// it off. What put it off since, gas or anything else, does not start the
/// count anew: nothing but the exit's being done ends it.
pub fn gas_since(open: &[&Entry]) -> Option<u64> {
    let id = open.first().map(|e| e.id())?;
    gas_since_of(open.iter().copied(), id)
}

/// How the reason of an exit given up for the one that takes its place
/// begins (`Trader::supersede`); what took its place follows.
pub const SUPERSEDED_BY: &str = "superseded by ";

/// Since when gas had been holding the exit that the journal's last action
/// took the place of ([`gas_since`] of that exit), when it was given up for
/// this one right before this one's intent. The exit-all that takes the
/// place of an exit gas had put off goes on counting from there: it is the
/// same position that has been waiting to get out.
pub fn gas_since_superseded(entries: &[Entry]) -> Option<u64> {
    let start = entries
        .iter()
        .rposition(|e| matches!(e, Entry::Intent { .. }))?;
    let Some(Entry::Abandoned { id, reason }) = entries[..start].last() else {
        return None;
    };
    if !reason.starts_with(SUPERSEDED_BY) {
        return None;
    }
    gas_since_of(entries[..start].iter(), id)
}

/// One transaction of an action that was sent and is not known to have
/// landed: its id, nonce and every hash sent for that nonce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unconfirmed {
    pub id: String,
    pub nonce: u64,
    pub hashes: Vec<B256>,
}

/// The transactions of `entries` sent and neither confirmed nor found
/// dropped, in order.
pub fn unconfirmed(entries: &[&Entry]) -> Vec<Unconfirmed> {
    let mut open: Vec<Unconfirmed> = Vec::new();
    for entry in entries {
        match entry {
            Entry::Sent {
                id, nonce, hash, ..
            } => match open.iter_mut().find(|u| u.id == *id && u.nonce == *nonce) {
                Some(u) => u.hashes.push(*hash),
                None => open.push(Unconfirmed {
                    id: id.clone(),
                    nonce: *nonce,
                    hashes: vec![*hash],
                }),
            },
            // Landed, or found dropped on a restart.
            Entry::Confirmed { id, .. } | Entry::Abandoned { id, .. } => {
                open.retain(|u| u.id != *id)
            }
            _ => {}
        }
    }
    open
}

/// The last action that was neither read back nor given up, if any: where
/// it stands by its newest transaction.
pub fn open_action(entries: &[Entry]) -> Option<Stage> {
    let mine = open_entries(entries)?;
    let id = mine[0].id().to_string();
    // The newest send or receipt says where it stands.
    match mine
        .iter()
        .rev()
        .find(|e| matches!(e, Entry::Sent { .. } | Entry::Confirmed { .. }))
    {
        None => Some(Stage::NotSent { id }),
        Some(Entry::Confirmed { hash, success, .. }) => Some(Stage::Landed {
            id,
            hash: *hash,
            success: *success,
        }),
        Some(Entry::Sent { id: sub, nonce, .. }) => Some(Stage::Sent {
            id,
            nonce: *nonce,
            hashes: mine
                .iter()
                .filter_map(|e| match e {
                    Entry::Sent {
                        id: i,
                        nonce: n,
                        hash,
                        ..
                    } if i == sub && n == nonce => Some(*hash),
                    _ => None,
                })
                .collect(),
        }),
        Some(_) => unreachable!("only sends and receipts are looked for"),
    }
}

/// What the chain says about an action that was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainView {
    /// The receipt of one of the hashes, if one landed: (hash, success).
    pub receipt: Option<(B256, bool)>,
    /// The keeper's nonce on the chain now: the next one it may use.
    pub next_nonce: u64,
}

/// What to do on start with an action left open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    Nothing,
    /// Nothing was sent: plan it again from the chain's state, or let the
    /// engine decide afresh.
    PlanAgain {
        id: String,
    },
    /// Keep waiting for, or replace, the transactions sent with this nonce.
    Wait {
        id: String,
        nonce: u64,
    },
    /// It landed: read the position and balances back, and book what the
    /// chain shows.
    ReadBack {
        id: String,
        hash: B256,
        success: bool,
    },
    /// The nonce was used, but by none of our hashes: something else sent
    /// with the keeper's key. Stop and tell the owner.
    Alarm {
        id: String,
        reason: String,
    },
}

/// Works out what to do from the journal's open action and the chain.
pub fn recovery(stage: Option<Stage>, chain: &ChainView) -> Recovery {
    match stage {
        None => Recovery::Nothing,
        Some(Stage::NotSent { id }) => Recovery::PlanAgain { id },
        Some(Stage::Landed { id, hash, success }) => Recovery::ReadBack { id, hash, success },
        Some(Stage::Sent { id, nonce, hashes }) => match chain.receipt {
            Some((hash, success)) if hashes.contains(&hash) => {
                Recovery::ReadBack { id, hash, success }
            }
            _ if chain.next_nonce > nonce => Recovery::Alarm {
                id,
                reason: format!(
                    "nonce {nonce} is used on the chain but by none of the {} transaction(s) \
                     the journal sent with it: the keeper's key signed something the \
                     executor did not. Pause (`lpbot pause`) and check the key",
                    hashes.len()
                ),
            },
            _ => Recovery::Wait { id, nonce },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lpbot_core::Step;

    fn temp(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "lpbot-journal-{label}-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn intent(id: &str) -> Entry {
        Entry::Intent {
            id: id.into(),
            run: "r".into(),
            campaign: 1,
            action: "open".into(),
            steps: vec![StepRecord {
                block: 1,
                time: 2,
                campaign: 1,
                action: "open".into(),
                sqrt_price_x96: U256::from(1u8) << 96,
                step: Step::Mint {
                    tick_lower: -60,
                    tick_upper: 0,
                    liquidity: 7,
                    amount0: U256::ZERO,
                    amount1: U256::from(9u8),
                },
            }],
        }
    }

    fn sent(id: &str, nonce: u64, hash: u8) -> Entry {
        Entry::Sent {
            id: id.into(),
            nonce,
            hash: B256::repeat_byte(hash),
            max_fee_per_gas: 2,
            max_priority_fee_per_gas: 1,
        }
    }

    #[test]
    fn the_journal_reads_back_what_was_appended_and_survives_a_cut_last_line() {
        let path = temp("rw");
        let journal = Journal::new(&path);
        assert!(journal.read().unwrap().is_empty());
        journal.append(&intent("a")).unwrap();
        journal.append(&sent("a", 4, 1)).unwrap();
        assert_eq!(journal.read().unwrap(), vec![intent("a"), sent("a", 4, 1)]);
        // A crash in the middle of a line: that line is left out.
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("{\"entry\":\"sent\",\"id\":\"a\",\"no");
        std::fs::write(&path, &text).unwrap();
        assert_eq!(journal.read().unwrap().len(), 2);
        // A bad line in the middle is an error that names it.
        std::fs::write(
            &path,
            format!(
                "not json\n{}\n",
                serde_json::to_string(&intent("a")).unwrap()
            ),
        )
        .unwrap();
        let error = journal.read().unwrap_err().to_string();
        assert!(error.contains("line 1"), "{error}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_open_action_is_the_last_one_neither_read_back_nor_given_up() {
        assert_eq!(open_action(&[]), None);
        let done = [
            intent("a"),
            sent("a", 4, 1),
            Entry::Confirmed {
                id: "a".into(),
                hash: B256::repeat_byte(1),
                block: 9,
                success: true,
            },
            Entry::Reconciled {
                id: "a".into(),
                token_id: Some(U256::from(5u8)),
                liquidity: 7,
                note: String::new(),
            },
        ];
        assert_eq!(open_action(&done), None);
        let mut entries = done.to_vec();
        entries.push(intent("b"));
        assert_eq!(
            open_action(&entries),
            Some(Stage::NotSent { id: "b".into() })
        );
        entries.push(sent("b", 5, 2));
        entries.push(sent("b", 5, 3));
        assert_eq!(
            open_action(&entries),
            Some(Stage::Sent {
                id: "b".into(),
                nonce: 5,
                hashes: vec![B256::repeat_byte(2), B256::repeat_byte(3)]
            })
        );
        entries.push(Entry::Confirmed {
            id: "b".into(),
            hash: B256::repeat_byte(3),
            block: 10,
            success: false,
        });
        assert_eq!(
            open_action(&entries),
            Some(Stage::Landed {
                id: "b".into(),
                hash: B256::repeat_byte(3),
                success: false
            })
        );
        entries.push(Entry::Abandoned {
            id: "b".into(),
            reason: "reverted".into(),
        });
        assert_eq!(open_action(&entries), None);
    }

    /// The trader journals an action's transactions under `<id>/<index>`:
    /// before this was read, an action killed after its mint was sent
    /// looked as if nothing had been sent, and would have been planned, and
    /// minted, again.
    #[test]
    fn an_actions_transactions_count_as_its_own_and_the_newest_says_where_it_stands() {
        let id = "run/150/1/open";
        let mut entries = vec![intent(id), sent(&format!("{id}/0"), 4, 1)];
        assert_eq!(
            open_action(&entries),
            Some(Stage::Sent {
                id: id.into(),
                nonce: 4,
                hashes: vec![B256::repeat_byte(1)]
            })
        );
        entries.push(Entry::Confirmed {
            id: format!("{id}/0"),
            hash: B256::repeat_byte(1),
            block: 9,
            success: true,
        });
        assert!(matches!(open_action(&entries), Some(Stage::Landed { .. })));
        // The second transaction sent after the first landed: sent again.
        entries.push(sent(&format!("{id}/1"), 5, 2));
        entries.push(sent(&format!("{id}/1"), 5, 3));
        assert_eq!(
            open_action(&entries),
            Some(Stage::Sent {
                id: id.into(),
                nonce: 5,
                hashes: vec![B256::repeat_byte(2), B256::repeat_byte(3)]
            })
        );
        let open = open_entries(&entries).unwrap();
        assert_eq!(
            unconfirmed(&open),
            vec![Unconfirmed {
                id: format!("{id}/1"),
                nonce: 5,
                hashes: vec![B256::repeat_byte(2), B256::repeat_byte(3)]
            }]
        );
        // Another action whose id starts the same is not this one's.
        assert!(belongs(&format!("{id}/1"), id));
        assert!(!belongs(&format!("{id}x/1"), id));
        assert!(!belongs("run/150/1", id));
        // Only the action's own read-back closes it, not a transaction's.
        entries.push(Entry::Reconciled {
            id: id.into(),
            token_id: None,
            liquidity: 0,
            note: String::new(),
        });
        assert_eq!(open_action(&entries), None);
    }

    /// A put-off for gas says since when; a line written before that
    /// existed reads as one that gas did not cause, and one that gas did
    /// not cause is written as before.
    #[test]
    fn a_put_off_for_gas_says_since_when_and_the_newest_one_decides() {
        let old = r#"{"entry":"put_off","id":"a","attempt":2,"reason":"x"}"#;
        let read: Entry = serde_json::from_str(old).unwrap();
        assert_eq!(
            read,
            Entry::PutOff {
                id: "a".into(),
                attempt: 2,
                reason: "x".into(),
                gas_since: None,
            }
        );
        assert!(!serde_json::to_string(&read).unwrap().contains("gas_since"));
        let put = |since: Option<u64>| Entry::PutOff {
            id: "run/150/1/close".into(),
            attempt: 1,
            reason: String::new(),
            gas_since: since,
        };
        let line = serde_json::to_string(&put(Some(1_700_000_000))).unwrap();
        assert!(line.contains(r#""gas_since":1700000000"#), "{line}");
        assert_eq!(
            serde_json::from_str::<Entry>(&line).unwrap(),
            put(Some(1_700_000_000))
        );

        let mut entries = vec![intent("run/150/1/close")];
        let since = |entries: &[Entry]| gas_since(&open_entries(entries).unwrap());
        assert_eq!(since(&entries), None);
        // Something else put it off first: gas has not held it yet.
        entries.push(put(None));
        assert_eq!(since(&entries), None);
        entries.push(put(Some(160)));
        entries.push(put(Some(160)));
        assert_eq!(since(&entries), Some(160));
        // A line without it after one with it, as a journal from before
        // could hold, does not start the count anew.
        entries.push(put(None));
        assert_eq!(since(&entries), Some(160));

        // Given up for the exit-all, which goes on from there; an exit
        // given up for another reason, or one that something else put off
        // last, hands nothing on.
        assert_eq!(gas_since_superseded(&entries), None, "nothing before it");
        let given_up = |reason: &str| Entry::Abandoned {
            id: "run/150/1/close".into(),
            reason: reason.into(),
        };
        for (reason, handed) in [
            ("superseded by the exit-all", Some(160)),
            ("given up by hand", None),
        ] {
            let mut entries = entries.clone();
            entries.push(given_up(reason));
            assert_eq!(gas_since_superseded(&entries), None, "no action after it");
            entries.push(intent("run/exit-all/200"));
            assert_eq!(since(&entries), None, "its own tries have not begun");
            assert_eq!(gas_since_superseded(&entries), handed, "{reason}");
            // An action after that one starts from nothing.
            entries.push(Entry::Abandoned {
                id: "run/exit-all/200".into(),
                reason: "given up".into(),
            });
            entries.push(intent("run/300/2/close"));
            assert_eq!(gas_since_superseded(&entries), None);
        }
        // An exit gas never put off hands nothing on.
        let mut plain = vec![intent("run/150/1/close"), put(None)];
        plain.push(given_up("superseded by the exit-all"));
        plain.push(intent("run/exit-all/200"));
        assert_eq!(gas_since_superseded(&plain), None);
    }

    /// An exit put off stays the open action, however often, with every
    /// try on its own line; only its read-back or its being given up closes
    /// it. Its transactions sent in between are counted as before.
    #[test]
    fn an_exit_put_off_stays_open_and_its_tries_are_counted() {
        let id = "run/150/1/close";
        let put_off = |attempt: u32| Entry::PutOff {
            id: id.into(),
            attempt,
            reason: "the transaction would fail".into(),
            gas_since: None,
        };
        let mut entries = vec![intent(id)];
        assert_eq!(failures(&open_entries(&entries).unwrap()), 0);
        entries.push(put_off(1));
        assert_eq!(
            open_action(&entries),
            Some(Stage::NotSent { id: id.into() }),
            "still open, nothing sent"
        );
        assert_eq!(failures(&open_entries(&entries).unwrap()), 1);
        // The second try got its first transaction in, then failed.
        entries.push(sent(&format!("{id}/0"), 4, 1));
        entries.push(Entry::Confirmed {
            id: format!("{id}/0"),
            hash: B256::repeat_byte(1),
            block: 9,
            success: true,
        });
        entries.push(put_off(2));
        let open = open_entries(&entries).unwrap();
        assert_eq!(failures(&open), 2);
        assert!(unconfirmed(&open).is_empty(), "what was sent landed");
        assert!(matches!(open_action(&entries), Some(Stage::Landed { .. })));
        // A line of another action does not count.
        entries.push(Entry::PutOff {
            id: "elsewhere".into(),
            attempt: 9,
            reason: String::new(),
            gas_since: Some(7),
        });
        // Nor does its gas say anything of this action's.
        assert_eq!(gas_since(&open_entries(&entries).unwrap()), None);
        assert_eq!(failures(&open_entries(&entries).unwrap()), 2);
        // Read back: closed, and the next action starts its own count.
        entries.push(Entry::Reconciled {
            id: id.into(),
            token_id: None,
            liquidity: 0,
            note: String::new(),
        });
        assert_eq!(open_action(&entries), None);
        entries.push(intent("run/160/2/close"));
        assert_eq!(failures(&open_entries(&entries).unwrap()), 0);
        // It reads back from its line as it was written.
        let line = serde_json::to_string(&put_off(3)).unwrap();
        assert!(line.contains("\"entry\":\"put_off\""), "{line}");
        assert_eq!(serde_json::from_str::<Entry>(&line).unwrap(), put_off(3));
        assert_eq!(put_off(3).kind(), "put_off");
        assert_eq!(put_off(3).id(), id);
    }

    #[test]
    fn a_stopped_journal_writes_the_line_it_stops_after_and_nothing_more() {
        let path = temp("stop");
        let journal = Journal::new(&path).stopping_after("sent", 2);
        journal.append(&intent("a")).unwrap();
        journal.append(&sent("a/0", 4, 1)).unwrap();
        let error = journal.append(&sent("a/1", 5, 2)).unwrap_err();
        assert_eq!(error.to_string(), STOPPED);
        assert!(journal.append(&intent("b")).is_err());
        let written = Journal::new(&path).read().unwrap();
        assert_eq!(
            written.len(),
            3,
            "the second send is on disk, nothing after it"
        );
        assert_eq!(written[2].kind(), "sent");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn recovery_never_sends_twice_and_raises_a_nonce_used_by_someone_else() {
        let quiet = ChainView {
            receipt: None,
            next_nonce: 5,
        };
        assert_eq!(recovery(None, &quiet), Recovery::Nothing);
        assert_eq!(
            recovery(Some(Stage::NotSent { id: "b".into() }), &quiet),
            Recovery::PlanAgain { id: "b".into() }
        );
        let sent = Stage::Sent {
            id: "b".into(),
            nonce: 5,
            hashes: vec![B256::repeat_byte(2), B256::repeat_byte(3)],
        };
        // Not landed and the nonce still free: wait or replace, never a new
        // nonce.
        assert_eq!(
            recovery(Some(sent.clone()), &quiet),
            Recovery::Wait {
                id: "b".into(),
                nonce: 5
            }
        );
        // The replacement landed while the executor was down.
        let landed = ChainView {
            receipt: Some((B256::repeat_byte(3), true)),
            next_nonce: 6,
        };
        assert_eq!(
            recovery(Some(sent.clone()), &landed),
            Recovery::ReadBack {
                id: "b".into(),
                hash: B256::repeat_byte(3),
                success: true
            }
        );
        // The nonce is gone, and not to any of our hashes.
        let stolen = ChainView {
            receipt: None,
            next_nonce: 6,
        };
        assert!(
            matches!(recovery(Some(sent), &stolen), Recovery::Alarm { reason, .. } if reason.contains("nonce 5"))
        );
    }
}
