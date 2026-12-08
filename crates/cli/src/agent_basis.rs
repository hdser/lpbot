//! What a stored score was computed from (`docs/DESIGN.md`, "Scoring
//! decisions"): the fingerprint `lpbot agent evaluate` compares before it
//! keeps a stored score instead of replaying it.
//!
//! A score is worked out by replays. A replay that stopped at a look, or
//! on a history cut where a look was seen, read the history up to a known
//! block and no further (`Stop::through` in `agent_eval`). So a score whose
//! replays all did is a function of this build of lpbot, the run's
//! settings, the pool's stored state, the events and the gas up to the
//! latest of those blocks (`through`), the decisions up to its own (and the
//! one after it, over `next`) and the band the agent expected. `inputs` is
//! a digest of exactly those. A stored score is kept only while the digest
//! worked out again from what is on disk now is the one it was stored with:
//! anything else replays it. A score one of whose replays ran to the end of
//! the stored history has no `through`, and is always replayed.

use std::collections::HashMap;
use std::fs::File;
use std::sync::OnceLock;

use lpbot_core::experiment::ResolvedRun;
use lpbot_data::gas::BlockFees;
use lpbot_data::lake::TimedEvent;
use lpbot_sim::agent::{AgentAction, AgentDecision};
use lpbot_venues::uniswap_v3::events::PoolEvent;
use sha2::{Digest, Sha256};

use crate::agent_eval::Horizon;
use crate::agent_log::{Expectation, Identity};
use crate::run_cmd::Prepared;

/// This build of lpbot: the first 16 hex digits of the SHA-256 of the
/// binary that is running. `None` when the binary cannot be read; then no
/// stored score is kept.
///
/// The crate's version never changes and the engine does, so the binary is
/// the only honest name for "the code that computed this": a score from
/// another build is replayed, at the price of one full scoring after every
/// rebuild.
pub fn build() -> Option<&'static str> {
    static BUILD: OnceLock<Option<String>> = OnceLock::new();
    BUILD.get_or_init(|| binary_digest().ok()).as_deref()
}

fn binary_digest() -> std::io::Result<String> {
    // On Linux this stays readable after a rebuild has put another file at
    // the binary's path.
    let mut file = match File::open("/proc/self/exe") {
        Ok(file) => file,
        Err(_) => File::open(std::env::current_exe()?)?,
    };
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(&hasher.finalize()[..8]))
}

/// A digest fed fixed-width numbers and length-prefixed texts, so that no
/// two different inputs give the same bytes.
struct Feed(Sha256);

impl Feed {
    fn new(domain: &str) -> Self {
        let mut feed = Feed(Sha256::new());
        feed.text(domain);
        feed
    }

    fn u64(&mut self, value: u64) {
        self.0.update(value.to_be_bytes());
    }

    fn f64(&mut self, value: f64) {
        self.u64(value.to_bits());
    }

    fn text(&mut self, text: &str) {
        self.u64(text.len() as u64);
        self.0.update(text.as_bytes());
    }

    fn some<T>(&mut self, value: Option<T>, feed: impl FnOnce(&mut Self, T)) {
        match value {
            Some(value) => {
                self.0.update([1]);
                feed(self, value);
            }
            None => self.0.update([0]),
        }
    }

    fn decision(&mut self, decision: &AgentDecision) {
        self.u64(decision.look);
        self.some(decision.at, Self::u64);
        match decision.action {
            AgentAction::StayOut => self.0.update([0]),
            AgentAction::Hold => self.0.update([1]),
            AgentAction::Exit => self.0.update([2]),
            AgentAction::Enter {
                lower_pct,
                upper_pct,
            } => {
                self.0.update([3]);
                self.f64(lower_pct);
                self.f64(upper_pct);
            }
        }
        self.u64(decision.next_look);
        self.text(&decision.note);
    }

    fn done(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

/// What every score of one agent run is computed from, whatever its
/// decision and horizon.
pub struct Basis {
    run: [u8; 32],
}

/// What one score is computed from, besides its run's [`Basis`].
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    /// The decision's place in the run, from 0.
    pub index: usize,
    pub horizon: &'a Horizon,
    /// The run's decisions up to the scored one, which is the last.
    pub decisions: &'a [AgentDecision],
    /// The decision after it, over `next`: the score ends where its look
    /// was seen, and is complete only once it exists.
    pub successor: Option<&'a AgentDecision>,
    /// The band the agent gave at the look, from its log.
    pub expectation: Option<&'a Expectation>,
    /// The time of the newest block a replay of the score reached.
    pub through: u64,
    /// [`history_through`] that time.
    pub history: &'a [u8; 32],
}

impl Basis {
    /// The basis of a run's scores, as `build` computes them. `None` for a
    /// run whose swaps go through other pools: their histories are not in
    /// the fingerprint, so its scores are never kept.
    pub fn of(
        build: &str,
        run: &ResolvedRun,
        who: &Identity,
        chain: &str,
        prepared: &Prepared,
    ) -> Option<Basis> {
        if !prepared.settings.routes.is_empty() {
            return None;
        }
        let mut feed = Feed::new("lpbot agent evaluate: run");
        for text in [
            build,
            &run.experiment,
            &run.run_id,
            &run.config_hash,
            chain,
            &who.name,
            &who.model,
        ] {
            feed.text(text);
        }
        // The settings as the engine gets them, less what is fingerprinted
        // piece by piece (the decisions, the gas, where the history ends)
        // and the dollar prices, which no score reads. A setting added
        // later is in here without anyone remembering to add it.
        let mut settings = prepared.settings.clone();
        settings.agent = None;
        settings.block_fees = None;
        settings.usd_reference = None;
        settings.trade_to = 0;
        feed.text(&format!("{settings:?}"));
        feed.text(&format!("{:?}", prepared.snapshot()));
        Some(Basis { run: feed.done() })
    }

    /// The digest a score is stored with, as hex.
    pub fn inputs(&self, score: &Inputs) -> String {
        let mut feed = Feed::new("lpbot agent evaluate: score");
        feed.0.update(self.run);
        feed.u64(score.index as u64);
        feed.text(&score.horizon.label);
        feed.some(score.horizon.seconds, Feed::u64);
        feed.u64(score.decisions.len() as u64);
        for decision in score.decisions {
            feed.decision(decision);
        }
        feed.some(score.successor, Feed::decision);
        feed.some(score.expectation, |feed, expect| {
            for number in [expect.low_pct, expect.high_pct, expect.confidence] {
                feed.some(number, Feed::f64);
            }
        });
        feed.u64(score.through);
        feed.0.update(score.history);
        hex::encode(&feed.done()[..16])
    }
}

/// One event, as a marker and fields of fixed width; a block's gas price
/// goes in under another marker, so the two cannot be taken for each other.
fn feed_event(hasher: &mut Sha256, event: &TimedEvent) {
    hasher.update([7]);
    hasher.update(event.block.to_be_bytes());
    hasher.update(event.time.to_be_bytes());
    hasher.update(event.log_index.to_be_bytes());
    match &event.event {
        PoolEvent::Initialize {
            sqrt_price_x96,
            tick,
        } => {
            hasher.update([0]);
            hasher.update(sqrt_price_x96.to_be_bytes::<32>());
            hasher.update(tick.to_be_bytes());
        }
        PoolEvent::Mint {
            tick_lower,
            tick_upper,
            amount,
            amount0,
            amount1,
        } => {
            hasher.update([1]);
            hasher.update(tick_lower.to_be_bytes());
            hasher.update(tick_upper.to_be_bytes());
            hasher.update(amount.to_be_bytes());
            hasher.update(amount0.to_be_bytes::<32>());
            hasher.update(amount1.to_be_bytes::<32>());
        }
        PoolEvent::Burn {
            tick_lower,
            tick_upper,
            amount,
            amount0,
            amount1,
        } => {
            hasher.update([2]);
            hasher.update(tick_lower.to_be_bytes());
            hasher.update(tick_upper.to_be_bytes());
            hasher.update(amount.to_be_bytes());
            hasher.update(amount0.to_be_bytes::<32>());
            hasher.update(amount1.to_be_bytes::<32>());
        }
        PoolEvent::Swap(swap) => {
            hasher.update([3]);
            hasher.update(swap.amount0.to_be_bytes::<32>());
            hasher.update(swap.amount1.to_be_bytes::<32>());
            hasher.update(swap.sqrt_price_x96.to_be_bytes::<32>());
            hasher.update(swap.liquidity.to_be_bytes());
            hasher.update(swap.tick.to_be_bytes());
        }
        PoolEvent::Flash { paid0, paid1 } => {
            hasher.update([4]);
            hasher.update(paid0.to_be_bytes::<32>());
            hasher.update(paid1.to_be_bytes::<32>());
        }
        PoolEvent::SetFeeProtocol {
            fee_protocol0,
            fee_protocol1,
        } => {
            hasher.update([5, *fee_protocol0, *fee_protocol1]);
        }
    }
}

/// For each of `times`, a digest of the history up to it: every event at
/// that time or earlier, in order, and before each event the gas price of
/// every block up to its own that `fees` covers. One pass, however many
/// times are asked for; a replay that stopped at a block of that time read
/// no more of the history than this.
pub fn history_through(
    events: &[TimedEvent],
    fees: Option<&BlockFees>,
    times: &[u64],
) -> HashMap<u64, [u8; 32]> {
    let mut wanted = times.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    let mut found = HashMap::with_capacity(wanted.len());
    let mut wanted = wanted.into_iter().peekable();
    let mut hasher = Sha256::new();
    let mut next_fee = fees.map(BlockFees::first);
    for event in events {
        while let Some(time) = wanted.next_if(|time| *time < event.time) {
            found.insert(time, hasher.clone().finalize().into());
        }
        if wanted.peek().is_none() {
            break;
        }
        if let (Some(fees), Some(next)) = (fees, next_fee.as_mut()) {
            while *next <= event.block {
                let Some((base, tip)) = fees.at(*next) else {
                    break;
                };
                hasher.update([6]);
                hasher.update(next.to_be_bytes());
                hasher.update(base.to_be_bytes());
                hasher.update(tip.to_be_bytes());
                *next += 1;
            }
        }
        feed_event(&mut hasher, event);
    }
    for time in wanted {
        found.insert(time, hasher.clone().finalize().into());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::{I256, U256};
    use lpbot_venues::uniswap_v3::pool::SwapEvent;

    fn swap(block: u64, tick: i32) -> TimedEvent {
        TimedEvent {
            block,
            time: 1_000 + block * 12,
            log_index: 0,
            event: PoolEvent::Swap(SwapEvent {
                amount0: I256::ZERO,
                amount1: I256::ZERO,
                sqrt_price_x96: U256::from(7),
                liquidity: 9,
                tick,
            }),
        }
    }

    fn gas(first: u64, base: &[u64]) -> BlockFees {
        BlockFees::new(first, base.to_vec(), vec![1; base.len()]).unwrap()
    }

    #[test]
    fn a_history_digest_changes_from_the_first_change_on_and_not_before() {
        let events: Vec<TimedEvent> = (1..=6).map(|b| swap(b, 100 + b as i32)).collect();
        let time = |block: u64| 1_000 + block * 12;
        let times = [time(2), time(4), time(6), time(9)];
        let fees = gas(2, &[10, 11, 12, 13, 14]);
        let was = history_through(&events, Some(&fees), &times);
        assert_eq!(was.len(), 4);
        // More history after a time changes nothing up to it.
        let mut longer = events.clone();
        longer.push(swap(7, 1));
        let grown = history_through(&longer, Some(&gas(2, &[10, 11, 12, 13, 14, 15])), &times);
        for at in [time(2), time(4), time(6)] {
            assert_eq!(grown[&at], was[&at], "up to {at}");
        }
        assert_ne!(grown[&time(9)], was[&time(9)], "the new block is in it");
        // An event replaced: every digest from its block on, none before.
        let mut replaced = events.clone();
        replaced[4] = swap(5, 999);
        let now = history_through(&replaced, Some(&fees), &times);
        assert_eq!(now[&time(2)], was[&time(2)]);
        assert_eq!(now[&time(4)], was[&time(4)]);
        assert_ne!(now[&time(6)], was[&time(6)]);
        // An event dropped from the end, as a history job may store less.
        let shorter = history_through(&events[..5], Some(&fees), &times);
        assert_eq!(shorter[&time(4)], was[&time(4)]);
        assert_ne!(shorter[&time(6)], was[&time(6)]);
        // The gas of a block: from that block on.
        let dearer = history_through(&events, Some(&gas(2, &[10, 11, 12, 99, 14])), &times);
        assert_eq!(dearer[&time(4)], was[&time(4)]);
        assert_ne!(dearer[&time(6)], was[&time(6)]);
        // Fixed gas is not the blocks' gas.
        let fixed = history_through(&events, None, &times);
        assert_ne!(fixed[&time(2)], was[&time(2)]);
        // A time between two blocks is the block before it; one before
        // the first event is the empty history; the order asked in and
        // repeats do not matter.
        let between = history_through(
            &events,
            Some(&fees),
            &[time(4) + 5, time(4), 5, time(4) + 5],
        );
        assert_eq!(between.len(), 3);
        assert_eq!(between[&(time(4) + 5)], was[&time(4)]);
        assert_eq!(between[&5], history_through(&[], None, &[5])[&5]);
    }

    fn decision(look: u64, action: AgentAction) -> AgentDecision {
        AgentDecision {
            look,
            at: Some(look + 5),
            action,
            next_look: 3_600,
            note: String::new(),
        }
    }

    #[test]
    fn a_score_digest_follows_everything_the_score_is_computed_from() {
        let basis = Basis { run: [7; 32] };
        let next = Horizon {
            label: "next".into(),
            seconds: None,
        };
        let decisions = vec![
            decision(100, AgentAction::StayOut),
            decision(4_000, AgentAction::Hold),
        ];
        let history = [3; 32];
        let expectation = Expectation {
            low_pct: Some(-1.0),
            high_pct: Some(1.0),
            confidence: Some(0.5),
            text: "words".into(),
        };
        let inputs = Inputs {
            index: 1,
            horizon: &next,
            decisions: &decisions,
            successor: None,
            expectation: Some(&expectation),
            through: 9_000,
            history: &history,
        };
        let was = basis.inputs(&inputs);
        assert_eq!(was.len(), 32);
        assert_eq!(
            was,
            basis.inputs(&inputs),
            "the same inputs, the same digest"
        );

        let differs = |changed: Inputs| assert_ne!(basis.inputs(&changed), was);
        differs(Inputs { index: 0, ..inputs });
        differs(Inputs {
            through: 9_001,
            ..inputs
        });
        differs(Inputs {
            history: &[4; 32],
            ..inputs
        });
        let day = Horizon {
            label: "1d".into(),
            seconds: Some(86_400),
        };
        differs(Inputs {
            horizon: &day,
            ..inputs
        });
        // The decision after it, once there is one, and where it was seen.
        let after = decision(8_000, AgentAction::Exit);
        differs(Inputs {
            successor: Some(&after),
            ..inputs
        });
        let seen_later = AgentDecision {
            at: Some(8_100),
            ..after.clone()
        };
        assert_ne!(
            basis.inputs(&Inputs {
                successor: Some(&seen_later),
                ..inputs
            }),
            basis.inputs(&Inputs {
                successor: Some(&after),
                ..inputs
            })
        );
        // The band; its words are not scored.
        differs(Inputs {
            expectation: None,
            ..inputs
        });
        let surer = Expectation {
            confidence: Some(0.6),
            ..expectation.clone()
        };
        differs(Inputs {
            expectation: Some(&surer),
            ..inputs
        });
        let reworded = Expectation {
            text: "other words".into(),
            ..expectation.clone()
        };
        assert_eq!(
            basis.inputs(&Inputs {
                expectation: Some(&reworded),
                ..inputs
            }),
            was
        );
        // Any field of any decision up to the scored one.
        let changes: [fn(&mut AgentDecision); 5] = [
            |d| d.look += 1,
            |d| d.at = None,
            |d| {
                d.action = AgentAction::Enter {
                    lower_pct: -1.0,
                    upper_pct: 1.0,
                }
            },
            |d| d.next_look += 1,
            |d| d.note.push('x'),
        ];
        for which in 0..decisions.len() {
            for change in changes {
                let mut changed = decisions.clone();
                change(&mut changed[which]);
                differs(Inputs {
                    decisions: &changed,
                    ..inputs
                });
            }
        }
        // Another run, or another build of it.
        assert_ne!(Basis { run: [8; 32] }.inputs(&inputs), was);
    }

    #[test]
    fn the_build_is_the_running_binary() {
        let build = build().expect("the test binary can be read");
        assert_eq!(build.len(), 16);
        assert!(build.chars().all(|c| c.is_ascii_hexdigit()));
        // Worked out once for the process.
        assert!(std::ptr::eq(build, super::build().unwrap()));
    }
}
