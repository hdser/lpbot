//! The watchdog (`docs/PLAN.md`, piece 8; `docs/DESIGN.md`, "Risk", the
//! three exit paths): a process on another machine that takes every
//! position out when the trader goes silent.
//!
//! The trader signs a [`Heartbeat`] at every step with a key of its own (not
//! the keeper's: it moves nothing) and sends it to the watchdog. The
//! watchdog accepts a beat only from that key, for its chain and holder,
//! within a clock skew, and with a counter above the last one it accepted
//! ([`Guard::accept`]). When no beat has been accepted for the grace time
//! ([`Guard::due`]), it decreases and collects every position the holder
//! owns, the tokens paid to the holder, and nothing else ([`Puller`]): no
//! swap, no transfer, no new range. The tokens stay where they are, so it
//! ends the liquidity position, not the exposure to whichever token the
//! position was in. It does that once per silence; a beat accepted again
//! ends the silence.
//!
//! The silence is counted from the last beat accepted, or from when the
//! watchdog started if that is later: a watchdog that was itself down does
//! not know whether beats were sent, so it gives the trader its whole grace
//! time again.
//!
//! How the calls reach the chain is a [`WatchdogCustody`]: through the
//! Safe's roles modifier with the watchdog's own role (decrease and collect
//! only, recipient the Safe; `docs/DESIGN.md`, "Roles"), or, on a local fork
//! only, straight to the position manager from an account the holder
//! approved.

use alloy_primitives::{Address, Bytes, B256, U256};
use lpbot_core::{Step, StepRecord};
use lpbot_signer::{recover_message, Eip1559Tx, Key, SignedTx};
use lpbot_venues::uniswap_v3::liquidity_amounts::get_amounts_for_liquidity;
use lpbot_venues::uniswap_v3::tick_math::get_sqrt_ratio_at_tick;
use serde::{Deserialize, Serialize};

use crate::abi::selector;
use crate::calls::{
    self, collect, decode_collect, decode_decrease_liquidity, decrease_liquidity,
    exec_transaction_with_role, Call, CollectParams, DecreaseParams, Operation,
};
use crate::journal::{Entry, Journal};
use crate::planner::less_slippage;
use crate::reconcile::{self, Position};
use crate::submit::{submit, FeePolicy, Landed, Node, Order};
use crate::trader::LOCAL_CHAIN_ID;

/// The first line of every heartbeat message; a change of format changes it.
pub const HEARTBEAT_VERSION: &str = "lpbot heartbeat v1";

/// What the trader says at every step: it is alive, for this chain and
/// this holder, at this time, and how many beats it has sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub chain_id: u64,
    pub holder: Address,
    /// Seconds since 1970, the trader's clock.
    pub time: u64,
    /// Above every counter the trader sent before.
    pub counter: u64,
}

impl Heartbeat {
    /// The text that is signed (`personal_sign`, EIP-191).
    pub fn message(&self) -> String {
        format!(
            "{HEARTBEAT_VERSION}\nchain {}\nholder {:#x}\ntime {}\ncounter {}",
            self.chain_id, self.holder, self.time, self.counter
        )
    }

    pub fn sign(self, key: &Key) -> anyhow::Result<SignedBeat> {
        let signature = key.sign_message(self.message().as_bytes())?;
        Ok(SignedBeat {
            beat: self,
            signature: format!("0x{}", hex::encode(signature)),
        })
    }
}

/// A heartbeat and its signature, as sent over HTTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedBeat {
    #[serde(flatten)]
    pub beat: Heartbeat,
    /// 65 bytes in hex, r, s and v.
    pub signature: String,
}

/// Why a beat is not accepted. Each says what it means.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BeatRefusal {
    #[error("the heartbeat is for chain {got}; this watchdog guards chain {want}")]
    Chain { got: u64, want: u64 },
    #[error("the heartbeat is for holder {got:#x}; this watchdog guards {want:#x}")]
    Holder { got: Address, want: Address },
    #[error(
        "the heartbeat is not signed by the trader's heartbeat key {want:#x} ({why}); check \
         --trader here and the trader's --heartbeat-keystore"
    )]
    Signature { want: Address, why: String },
    #[error(
        "the heartbeat's time {time} is {off} s from this watchdog's clock, more than the \
         {max} s allowed: an old beat, or a clock that is wrong"
    )]
    Stale { time: u64, off: u64, max: u64 },
    #[error("the heartbeat's counter {got} is not above the last one accepted, {last}: a replay")]
    Replay { got: u64, last: u64 },
}

/// What the watchdog has heard and done, kept on disk across restarts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heard {
    /// The counter of the last beat accepted.
    pub last_counter: Option<u64>,
    /// When the last beat was accepted, the watchdog's clock.
    pub last_beat_at: Option<u64>,
    /// The silence (by its start) whose positions were pulled.
    pub pulled_for: Option<u64>,
    /// The silence (by its start) the owner was told about.
    pub warned_for: Option<u64>,
}

/// What the watchdog guards and how long it waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guard {
    pub chain_id: u64,
    /// Whose positions: the Safe, or on a fork the test account.
    pub holder: Address,
    /// The trader's heartbeat key.
    pub trader: Address,
    /// How far a beat's time may be from the watchdog's clock, in seconds.
    pub max_skew: u64,
    /// How long the trader may be silent before every position is pulled,
    /// in seconds. The owner's choice; there is no default.
    pub grace: u64,
}

/// What a beat accepted ended, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepted {
    /// The silence it ended, when the owner had been told of it or its
    /// positions pulled: how long it lasted.
    pub ended_silence: Option<u64>,
}

/// What is due now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// Silent for `silent_for` seconds, under the grace time. `warn` is set
    /// once a silence reaches half the grace time and the owner has not been
    /// told of it.
    Wait {
        since: u64,
        silent_for: u64,
        warn: bool,
    },
    /// Past the grace time and not pulled for this silence yet.
    Pull { since: u64, silent_for: u64 },
    /// Pulled already for this silence.
    Pulled { since: u64 },
}

impl Guard {
    /// Accepts `signed` at `now` (the watchdog's clock) or says why not.
    /// Accepting moves the counter and ends a silence.
    pub fn accept(
        &self,
        heard: &mut Heard,
        signed: &SignedBeat,
        now: u64,
        started: u64,
    ) -> Result<Accepted, BeatRefusal> {
        let beat = &signed.beat;
        if beat.chain_id != self.chain_id {
            return Err(BeatRefusal::Chain {
                got: beat.chain_id,
                want: self.chain_id,
            });
        }
        if beat.holder != self.holder {
            return Err(BeatRefusal::Holder {
                got: beat.holder,
                want: self.holder,
            });
        }
        let signature = hex::decode(signed.signature.trim_start_matches("0x")).map_err(|e| {
            BeatRefusal::Signature {
                want: self.trader,
                why: format!("the signature is not hex: {e}"),
            }
        })?;
        match recover_message(beat.message().as_bytes(), &signature) {
            Ok(signer) if signer == self.trader => {}
            Ok(signer) => {
                return Err(BeatRefusal::Signature {
                    want: self.trader,
                    why: format!("signed by {signer:#x}"),
                })
            }
            Err(e) => {
                return Err(BeatRefusal::Signature {
                    want: self.trader,
                    why: e.to_string(),
                })
            }
        }
        let off = beat.time.abs_diff(now);
        if off > self.max_skew {
            return Err(BeatRefusal::Stale {
                time: beat.time,
                off,
                max: self.max_skew,
            });
        }
        if let Some(last) = heard.last_counter {
            if beat.counter <= last {
                return Err(BeatRefusal::Replay {
                    got: beat.counter,
                    last,
                });
            }
        }
        let since = silence_start(heard, started);
        let told = heard.warned_for == Some(since) || heard.pulled_for == Some(since);
        heard.last_counter = Some(beat.counter);
        heard.last_beat_at = Some(now);
        Ok(Accepted {
            ended_silence: told.then(|| now.saturating_sub(since)),
        })
    }

    /// What is due at `now`.
    pub fn due(&self, heard: &Heard, started: u64, now: u64) -> Due {
        let since = silence_start(heard, started);
        let silent_for = now.saturating_sub(since);
        if heard.pulled_for == Some(since) {
            Due::Pulled { since }
        } else if silent_for >= self.grace {
            Due::Pull { since, silent_for }
        } else {
            Due::Wait {
                since,
                silent_for,
                warn: silent_for >= self.grace / 2 && heard.warned_for != Some(since),
            }
        }
    }
}

/// When the current silence began: the last beat accepted, or the
/// watchdog's own start if that is later.
pub fn silence_start(heard: &Heard, started: u64) -> u64 {
    heard.last_beat_at.map_or(started, |at| at.max(started))
}

/// How the watchdog's calls reach the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchdogCustody {
    /// The Safe, through its roles modifier with the watchdog's role: each
    /// call on its own, operation `Call`.
    Roles {
        safe: Address,
        roles: Address,
        role_key: B256,
    },
    /// The holder's positions acted on directly by an account it approved
    /// (`setApprovalForAll` on the position manager). A local fork only
    /// (chain id 31337): what the fork tests use.
    Direct { holder: Address },
}

impl WatchdogCustody {
    pub fn holder(&self) -> Address {
        match self {
            WatchdogCustody::Roles { safe, .. } => *safe,
            WatchdogCustody::Direct { holder } => *holder,
        }
    }

    /// The transaction that carries `inner` out.
    pub fn wrap(&self, inner: &Call) -> Call {
        match self {
            WatchdogCustody::Roles {
                roles, role_key, ..
            } => exec_transaction_with_role(*roles, inner, *role_key, true),
            WatchdogCustody::Direct { .. } => inner.clone(),
        }
    }
}

/// Refuses anything but what a watchdog may send: `decreaseLiquidity` and
/// `collect` on the position manager, every collect paid to the holder, no
/// ether, no delegate call; under the roles modifier each wrapped once, as
/// a plain call, with the watchdog's role.
pub fn check_calls(
    sent: &[Call],
    custody: &WatchdogCustody,
    position_manager: Address,
) -> anyhow::Result<()> {
    let decrease = selector(calls::DECREASE_LIQUIDITY);
    let collect_selector = selector(calls::COLLECT);
    for call in sent {
        if !call.value.is_zero() || call.operation != Operation::Call {
            anyhow::bail!("a watchdog call sends no ether and is never a delegate call");
        }
        let inner = match custody {
            WatchdogCustody::Roles {
                roles, role_key, ..
            } => {
                if call.to != *roles {
                    anyhow::bail!(
                        "a watchdog transaction goes to the roles modifier {roles:#x}, not \
                         {:#x}",
                        call.to
                    );
                }
                let wrapped = calls::decode_exec_transaction_with_role(&call.data)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                if wrapped.role_key != *role_key || wrapped.inner.operation != Operation::Call {
                    anyhow::bail!("a watchdog call goes with its own role, as a plain call");
                }
                wrapped.inner
            }
            WatchdogCustody::Direct { .. } => call.clone(),
        };
        if inner.to != position_manager || !inner.value.is_zero() {
            anyhow::bail!(
                "a watchdog call goes to the position manager {position_manager:#x} only, with \
                 no ether"
            );
        }
        let head: [u8; 4] = inner
            .data
            .get(..4)
            .and_then(|s| s.try_into().ok())
            .unwrap_or_default();
        if head == decrease {
            decode_decrease_liquidity(&inner.data).map_err(|e| anyhow::anyhow!("{e}"))?;
        } else if head == collect_selector {
            let p = decode_collect(&inner.data).map_err(|e| anyhow::anyhow!("{e}"))?;
            if p.recipient != custody.holder() {
                anyhow::bail!(
                    "a watchdog collect pays the holder {:#x}, not {:#x}",
                    custody.holder(),
                    p.recipient
                );
            }
        } else {
            anyhow::bail!("a watchdog sends decreaseLiquidity and collect only");
        }
    }
    Ok(())
}

/// The calls that take position `p` out at the pool's price now: all its
/// liquidity out, each amount at least what the price now gives less
/// `slippage_ppm`, then everything owed collected to the holder.
pub fn pull_calls(
    p: &Position,
    sqrt_price_x96: U256,
    holder: Address,
    manager: Address,
    slippage_ppm: u32,
    deadline: u64,
) -> anyhow::Result<Vec<Call>> {
    let mut out = Vec::new();
    if p.liquidity > 0 {
        let sqrt_a = get_sqrt_ratio_at_tick(p.tick_lower).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let sqrt_b = get_sqrt_ratio_at_tick(p.tick_upper).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let (amount0, amount1) =
            get_amounts_for_liquidity(sqrt_price_x96, sqrt_a, sqrt_b, p.liquidity)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let least = |amount| {
            less_slippage(amount, slippage_ppm)
                .ok_or_else(|| anyhow::anyhow!("a slippage of {slippage_ppm} ppm is over 100%"))
        };
        out.push(decrease_liquidity(
            manager,
            &DecreaseParams {
                token_id: p.token_id,
                liquidity: p.liquidity,
                amount0_min: least(amount0)?,
                amount1_min: least(amount1)?,
                deadline: U256::from(deadline),
            },
        ));
    }
    out.push(collect(
        manager,
        &CollectParams {
            token_id: p.token_id,
            recipient: holder,
            amount0_max: u128::MAX,
            amount1_max: u128::MAX,
        },
    ));
    Ok(out)
}

/// What one pull came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pulled {
    /// Each position taken out, with its transactions.
    pub done: Vec<(U256, Vec<Landed>)>,
    /// Positions still holding liquidity, and why.
    pub failed: Vec<(U256, String)>,
}

impl Pulled {
    /// Whether every open position was taken out.
    pub fn complete(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Takes the holder's positions out.
pub struct Puller<'a> {
    pub node: &'a dyn Node,
    pub chain_id: u64,
    pub custody: WatchdogCustody,
    /// The watchdog's own account, which sends and pays the gas.
    pub sender: Address,
    pub position_manager: Address,
    pub slippage_ppm: u32,
    pub fees: FeePolicy,
    pub journal: Journal,
}

fn call_data(sig: &str, args: &[U256]) -> Vec<u8> {
    let mut data = selector(sig).to_vec();
    for a in args {
        data.extend_from_slice(&a.to_be_bytes::<32>());
    }
    data
}

fn address_word(a: Address) -> U256 {
    U256::from_be_slice(a.as_slice())
}

fn word(data: &[u8], i: usize) -> anyhow::Result<U256> {
    data.get(i * 32..(i + 1) * 32)
        .map(U256::from_be_slice)
        .ok_or_else(|| anyhow::anyhow!("the answer is too short for word {i}"))
}

impl Puller<'_> {
    /// Refuses a direct custody anywhere but a local fork.
    pub fn check_custody(&self) -> anyhow::Result<()> {
        if matches!(self.custody, WatchdogCustody::Direct { .. }) && self.chain_id != LOCAL_CHAIN_ID
        {
            anyhow::bail!(
                "the watchdog acts on positions directly only on a local fork (chain id \
                 {LOCAL_CHAIN_ID}); this node answers chain id {}. Real custody is the Safe's \
                 roles modifier: --safe, --roles and --role-key",
                self.chain_id
            );
        }
        Ok(())
    }

    /// Every position the holder owns that still holds liquidity.
    pub fn open_positions(&self) -> anyhow::Result<Vec<Position>> {
        let holder = self.custody.holder();
        let mut open = Vec::new();
        for token_id in reconcile::tokens_of(self.node, self.position_manager, holder)? {
            let p = reconcile::read_position(self.node, self.position_manager, holder, token_id)?;
            if p.liquidity > 0 {
                open.push(p);
            }
        }
        Ok(open)
    }

    /// The pool's square-root price now, from the position manager's
    /// factory.
    fn price(&self, p: &Position) -> anyhow::Result<U256> {
        let factory = word(
            &self
                .node
                .call(self.sender, self.position_manager, &selector("factory()"))?,
            0,
        )?;
        let factory = Address::from_slice(&factory.to_be_bytes::<32>()[12..]);
        let pool = word(
            &self.node.call(
                self.sender,
                factory,
                &call_data(
                    "getPool(address,address,uint24)",
                    &[
                        address_word(p.token0),
                        address_word(p.token1),
                        U256::from(p.fee),
                    ],
                ),
            )?,
            0,
        )?;
        let pool = Address::from_slice(&pool.to_be_bytes::<32>()[12..]);
        if pool == Address::ZERO {
            anyhow::bail!(
                "the factory has no pool for position {}'s tokens and fee",
                p.token_id
            );
        }
        word(&self.node.call(self.sender, pool, &selector("slot0()"))?, 0)
    }

    /// Takes out every open position: each journaled under
    /// `watchdog/<since>/<token id>` before it is sent, and read back. A
    /// position that fails is reported and left for the next try.
    pub fn pull(
        &self,
        since: u64,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Pulled> {
        self.check_custody()?;
        let holder = self.custody.holder();
        let mut pulled = Pulled::default();
        for p in self.open_positions()? {
            let id = format!("watchdog/{since}/{}", p.token_id);
            match self.pull_one(&id, &p, holder, now, sign, wait) {
                Ok(landed) => pulled.done.push((p.token_id, landed)),
                Err(e) => {
                    let _ = self.journal.append(&Entry::Abandoned {
                        id: id.clone(),
                        reason: format!("{e:#}"),
                    });
                    pulled.failed.push((p.token_id, format!("{e:#}")));
                }
            }
        }
        Ok(pulled)
    }

    fn pull_one(
        &self,
        id: &str,
        p: &Position,
        holder: Address,
        now: u64,
        sign: &mut dyn FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx>,
        wait: &mut dyn FnMut(),
    ) -> anyhow::Result<Vec<Landed>> {
        let price = self.price(p)?;
        let inner = pull_calls(
            p,
            price,
            holder,
            self.position_manager,
            self.slippage_ppm,
            now + 600,
        )?;
        let sent: Vec<Call> = inner.iter().map(|c| self.custody.wrap(c)).collect();
        check_calls(&sent, &self.custody, self.position_manager)?;
        self.journal.append(&Entry::Intent {
            id: id.into(),
            run: "watchdog".into(),
            campaign: 0,
            action: "watchdog-pull".into(),
            steps: vec![StepRecord {
                block: 0,
                time: now,
                campaign: 0,
                action: "watchdog-pull".into(),
                sqrt_price_x96: price,
                step: Step::Burn {
                    tick_lower: p.tick_lower,
                    tick_upper: p.tick_upper,
                    liquidity: p.liquidity,
                    amount0: U256::ZERO,
                    amount1: U256::ZERO,
                    fees0: U256::ZERO,
                    fees1: U256::ZERO,
                },
            }],
        })?;
        let mut landed = Vec::new();
        for (index, call) in sent.iter().enumerate() {
            self.journal.append(&Entry::Planned {
                id: format!("{id}/{index}"),
                to: format!("{:#x}", call.to),
                calldata_sha256: hex::encode(alloy_primitives::keccak256(&call.data)),
            })?;
            let order = Order {
                id: format!("{id}/{index}"),
                chain_id: self.chain_id,
                from: self.sender,
                to: call.to,
                data: Bytes::from(call.data.clone()),
                exit: true,
            };
            let done = submit(self.node, sign, &order, &self.fees, &self.journal, wait, 60)?;
            if !done.success {
                anyhow::bail!("transaction {index} reverted ({})", done.hash);
            }
            landed.push(done);
        }
        let after = reconcile::read_position(self.node, self.position_manager, holder, p.token_id)?;
        self.journal.append(&Entry::Reconciled {
            id: id.into(),
            token_id: Some(p.token_id),
            liquidity: after.liquidity,
            note: if after.liquidity == 0 {
                "taken out by the watchdog".into()
            } else {
                format!("{} liquidity left", after.liquidity)
            },
        })?;
        if after.liquidity > 0 {
            anyhow::bail!(
                "position {} still holds {} liquidity after the pull",
                p.token_id,
                after.liquidity
            );
        }
        Ok(landed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Anvil's development keys #0 and #2: public test keys.
    const DEV0: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
    const DEV2: &str = "5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a";

    fn key(secret: &str) -> Key {
        Key::from_secret(&hex::decode(secret).unwrap()).unwrap()
    }

    fn guard(trader: Address) -> Guard {
        Guard {
            chain_id: 31_337,
            holder: Address::repeat_byte(0x5a),
            trader,
            max_skew: 120,
            grace: 1_800,
        }
    }

    fn beat(counter: u64, time: u64) -> Heartbeat {
        Heartbeat {
            chain_id: 31_337,
            holder: Address::repeat_byte(0x5a),
            time,
            counter,
        }
    }

    #[test]
    fn a_beat_is_accepted_only_from_the_traders_key_for_its_chain_and_holder() {
        let trader = key(DEV2);
        let g = guard(trader.address());
        let mut heard = Heard::default();
        let now = 1_000_000;
        assert_eq!(
            g.accept(
                &mut heard,
                &beat(1, now).sign(&trader).unwrap(),
                now,
                now - 10
            ),
            Ok(Accepted {
                ended_silence: None
            })
        );
        assert_eq!(heard.last_counter, Some(1));
        assert_eq!(heard.last_beat_at, Some(now));

        // Another key, another chain, another holder: refused, nothing moved.
        let other = beat(2, now).sign(&key(DEV0)).unwrap();
        assert!(matches!(
            g.accept(&mut heard, &other, now, 0),
            Err(BeatRefusal::Signature { .. })
        ));
        let mut wrong_chain = beat(2, now);
        wrong_chain.chain_id = 1;
        assert!(matches!(
            g.accept(&mut heard, &wrong_chain.sign(&trader).unwrap(), now, 0),
            Err(BeatRefusal::Chain { .. })
        ));
        let mut wrong_holder = beat(2, now);
        wrong_holder.holder = Address::repeat_byte(0xee);
        assert!(matches!(
            g.accept(&mut heard, &wrong_holder.sign(&trader).unwrap(), now, 0),
            Err(BeatRefusal::Holder { .. })
        ));
        // A beat whose fields were changed after signing does not verify.
        let mut bent = beat(2, now).sign(&trader).unwrap();
        bent.beat.counter = 3;
        assert!(matches!(
            g.accept(&mut heard, &bent, now, 0),
            Err(BeatRefusal::Signature { .. })
        ));
        assert_eq!(heard.last_counter, Some(1));
    }

    #[test]
    fn an_old_or_replayed_beat_is_refused() {
        let trader = key(DEV2);
        let g = guard(trader.address());
        let mut heard = Heard::default();
        let now = 1_000_000;
        let first = beat(5, now).sign(&trader).unwrap();
        g.accept(&mut heard, &first, now, 0).unwrap();
        // The same beat again, or an older counter: a replay.
        assert_eq!(
            g.accept(&mut heard, &first, now + 1, 0),
            Err(BeatRefusal::Replay { got: 5, last: 5 })
        );
        assert!(matches!(
            g.accept(&mut heard, &beat(4, now).sign(&trader).unwrap(), now, 0),
            Err(BeatRefusal::Replay { .. })
        ));
        // Too far from the watchdog's clock, either way.
        assert!(matches!(
            g.accept(
                &mut heard,
                &beat(6, now - 121).sign(&trader).unwrap(),
                now,
                0
            ),
            Err(BeatRefusal::Stale { .. })
        ));
        assert!(matches!(
            g.accept(
                &mut heard,
                &beat(6, now + 121).sign(&trader).unwrap(),
                now,
                0
            ),
            Err(BeatRefusal::Stale { .. })
        ));
        assert!(g
            .accept(
                &mut heard,
                &beat(6, now + 120).sign(&trader).unwrap(),
                now,
                0
            )
            .is_ok());
    }

    #[test]
    fn a_silence_warns_at_half_the_grace_pulls_at_the_grace_and_only_once() {
        let trader = key(DEV2);
        let g = guard(trader.address());
        let mut heard = Heard::default();
        let start = 1_000_000;
        // Started, nothing heard: the trader gets the whole grace time.
        assert_eq!(
            g.due(&heard, start, start + 10),
            Due::Wait {
                since: start,
                silent_for: 10,
                warn: false
            }
        );
        g.accept(
            &mut heard,
            &beat(1, start + 60).sign(&trader).unwrap(),
            start + 60,
            start,
        )
        .unwrap();
        let since = start + 60;
        assert_eq!(
            g.due(&heard, start, since + 899),
            Due::Wait {
                since,
                silent_for: 899,
                warn: false
            }
        );
        assert_eq!(
            g.due(&heard, start, since + 900),
            Due::Wait {
                since,
                silent_for: 900,
                warn: true
            }
        );
        heard.warned_for = Some(since);
        assert!(matches!(
            g.due(&heard, start, since + 1_000),
            Due::Wait { warn: false, .. }
        ));
        assert_eq!(
            g.due(&heard, start, since + 1_800),
            Due::Pull {
                since,
                silent_for: 1_800
            }
        );
        heard.pulled_for = Some(since);
        assert_eq!(g.due(&heard, start, since + 5_000), Due::Pulled { since });
        // A beat ends the silence and says how long it was.
        let back = g
            .accept(
                &mut heard,
                &beat(2, since + 5_000).sign(&trader).unwrap(),
                since + 5_000,
                start,
            )
            .unwrap();
        assert_eq!(back.ended_silence, Some(5_000));
        assert!(matches!(
            g.due(&heard, start, since + 5_010),
            Due::Wait { warn: false, .. }
        ));
        // A watchdog restarted long after the last beat waits a whole grace
        // time from its own start.
        let restarted = since + 50_000;
        assert_eq!(
            g.due(&heard, restarted, restarted + 5),
            Due::Wait {
                since: restarted,
                silent_for: 5,
                warn: false
            }
        );
    }

    #[test]
    fn the_signed_beat_travels_as_flat_json() {
        let trader = key(DEV2);
        let signed = beat(9, 1_700_000_000).sign(&trader).unwrap();
        let text = serde_json::to_string(&signed).unwrap();
        assert!(text.contains("\"counter\":9"), "{text}");
        assert!(text.contains("\"signature\":\"0x"), "{text}");
        let back: SignedBeat = serde_json::from_str(&text).unwrap();
        assert_eq!(back, signed);
    }

    const MANAGER: Address = Address::repeat_byte(0xc3);

    fn position(liquidity: u128) -> Position {
        Position {
            token_id: U256::from(42u8),
            token0: Address::repeat_byte(0xa0),
            token1: Address::repeat_byte(0xc0),
            fee: 500,
            tick_lower: -600,
            tick_upper: 600,
            liquidity,
            owed0: 0,
            owed1: 0,
        }
    }

    #[test]
    fn a_pull_decreases_everything_and_collects_to_the_holder_with_bounded_amounts() {
        let holder = Address::repeat_byte(0x5a);
        let price = get_sqrt_ratio_at_tick(0).unwrap();
        let calls = pull_calls(&position(1_000_000), price, holder, MANAGER, 10_000, 99).unwrap();
        assert_eq!(calls.len(), 2);
        let d = decode_decrease_liquidity(&calls[0].data).unwrap();
        assert_eq!(d.liquidity, 1_000_000);
        let (a0, a1) = get_amounts_for_liquidity(
            price,
            get_sqrt_ratio_at_tick(-600).unwrap(),
            get_sqrt_ratio_at_tick(600).unwrap(),
            1_000_000,
        )
        .unwrap();
        assert_eq!(d.amount0_min, less_slippage(a0, 10_000).unwrap());
        assert_eq!(d.amount1_min, less_slippage(a1, 10_000).unwrap());
        assert!(d.amount0_min > U256::ZERO && d.amount0_min < a0);
        let c = decode_collect(&calls[1].data).unwrap();
        assert_eq!(c.recipient, holder);
        assert_eq!((c.amount0_max, c.amount1_max), (u128::MAX, u128::MAX));
        // Nothing left in it but what is owed: a collect only.
        let owed = pull_calls(&position(0), price, holder, MANAGER, 10_000, 99).unwrap();
        assert_eq!(owed.len(), 1);
        check_calls(&calls, &WatchdogCustody::Direct { holder }, MANAGER).unwrap();
    }

    #[test]
    fn only_decrease_and_collect_to_the_holder_through_the_watchdogs_role_pass() {
        let safe = Address::repeat_byte(0x5a);
        let roles = Address::repeat_byte(0x70);
        let role_key = B256::repeat_byte(0x0d);
        let custody = WatchdogCustody::Roles {
            safe,
            roles,
            role_key,
        };
        let price = get_sqrt_ratio_at_tick(0).unwrap();
        let inner = pull_calls(&position(5_000), price, safe, MANAGER, 10_000, 99).unwrap();
        let wrapped: Vec<Call> = inner.iter().map(|c| custody.wrap(c)).collect();
        assert!(wrapped.iter().all(|c| c.to == roles));
        check_calls(&wrapped, &custody, MANAGER).unwrap();
        // Unwrapped under the roles custody: refused.
        assert!(check_calls(&inner, &custody, MANAGER).is_err());
        // A collect to anyone else, a mint, a burn, another target, ether:
        // refused, whatever the custody.
        let direct = WatchdogCustody::Direct { holder: safe };
        let thief = Address::repeat_byte(0xee);
        let stolen = collect(
            MANAGER,
            &CollectParams {
                token_id: U256::from(42u8),
                recipient: thief,
                amount0_max: u128::MAX,
                amount1_max: u128::MAX,
            },
        );
        assert!(check_calls(std::slice::from_ref(&stolen), &direct, MANAGER).is_err());
        assert!(check_calls(&[custody.wrap(&stolen)], &custody, MANAGER).is_err());
        let burn = calls::burn(MANAGER, U256::from(42u8));
        assert!(check_calls(&[burn], &direct, MANAGER).is_err());
        let mut elsewhere = inner[0].clone();
        elsewhere.to = thief;
        assert!(check_calls(&[elsewhere], &direct, MANAGER).is_err());
        let mut paid = inner[0].clone();
        paid.value = U256::from(1u8);
        assert!(check_calls(&[paid], &direct, MANAGER).is_err());
        let mut other_role = custody.clone();
        if let WatchdogCustody::Roles { role_key, .. } = &mut other_role {
            *role_key = B256::repeat_byte(0x0e);
        }
        assert!(check_calls(&[other_role.wrap(&inner[0])], &custody, MANAGER).is_err());
    }

    /// A node that answers the position manager, the factory and a pool.
    struct FakeNode {
        answers: HashMap<(Address, Vec<u8>), Vec<u8>>,
        sent: RefCell<Vec<Vec<u8>>>,
    }

    impl Node for FakeNode {
        fn next_nonce(&self, _: Address) -> anyhow::Result<u64> {
            Ok(self.sent.borrow().len() as u64)
        }
        fn base_fee(&self) -> anyhow::Result<u128> {
            Ok(1_000_000_000)
        }
        fn block_number(&self) -> anyhow::Result<u64> {
            Ok(100)
        }
        fn send_raw(&self, raw: &[u8]) -> anyhow::Result<B256> {
            self.sent.borrow_mut().push(raw.to_vec());
            Ok(alloy_primitives::keccak256(raw))
        }
        fn receipt(&self, _: B256) -> anyhow::Result<Option<(u64, bool)>> {
            Ok(Some((101, true)))
        }
        // Every transaction sent is mined at once.
        fn transaction_known(&self, _: B256) -> anyhow::Result<bool> {
            Ok(true)
        }
        fn mined_nonce(&self, _: Address) -> anyhow::Result<u64> {
            Ok(self.sent.borrow().len() as u64)
        }
        fn estimate_gas(&self, _: Address, _: Address, _: &[u8]) -> anyhow::Result<u64> {
            Ok(200_000)
        }
        fn call(&self, _: Address, to: Address, data: &[u8]) -> anyhow::Result<Vec<u8>> {
            self.answers
                .get(&(to, data.to_vec()))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("no answer for {to:#x} {}", hex::encode(data)))
        }
    }

    fn words(ws: &[U256]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_be_bytes::<32>()).collect()
    }

    fn position_words(p: &Position) -> Vec<u8> {
        let tick = |t: i32| {
            if t >= 0 {
                U256::from(t as u64)
            } else {
                U256::MAX - U256::from((-(t as i64) - 1) as u64)
            }
        };
        words(&[
            U256::ZERO,
            U256::ZERO,
            address_word(p.token0),
            address_word(p.token1),
            U256::from(p.fee),
            tick(p.tick_lower),
            tick(p.tick_upper),
            U256::from(p.liquidity),
            U256::ZERO,
            U256::ZERO,
            U256::from(p.owed0),
            U256::from(p.owed1),
        ])
    }

    #[test]
    fn a_pull_sends_only_for_positions_with_liquidity_journals_and_reports_what_is_left() {
        let holder = Address::repeat_byte(0x5a);
        let factory = Address::repeat_byte(0xfa);
        let pool = Address::repeat_byte(0x88);
        let mut answers = HashMap::new();
        let open = position(1_000_000);
        let mut empty = position(0);
        empty.token_id = U256::from(41u8);
        answers.insert(
            (
                MANAGER,
                call_data("balanceOf(address)", &[address_word(holder)]),
            ),
            words(&[U256::from(2u8)]),
        );
        for (i, p) in [&empty, &open].iter().enumerate() {
            answers.insert(
                (
                    MANAGER,
                    call_data(
                        "tokenOfOwnerByIndex(address,uint256)",
                        &[address_word(holder), U256::from(i)],
                    ),
                ),
                words(&[p.token_id]),
            );
            // Read back after the pull: the fake still shows it as before.
            answers.insert(
                (MANAGER, call_data("positions(uint256)", &[p.token_id])),
                position_words(p),
            );
        }
        answers.insert(
            (MANAGER, selector("factory()").to_vec()),
            words(&[address_word(factory)]),
        );
        answers.insert(
            (
                factory,
                call_data(
                    "getPool(address,address,uint24)",
                    &[
                        address_word(open.token0),
                        address_word(open.token1),
                        U256::from(500u32),
                    ],
                ),
            ),
            words(&[address_word(pool)]),
        );
        answers.insert(
            (pool, selector("slot0()").to_vec()),
            words(&[get_sqrt_ratio_at_tick(0).unwrap(), U256::ZERO]),
        );
        let node = FakeNode {
            answers,
            sent: RefCell::new(Vec::new()),
        };
        let dir = std::env::temp_dir().join(format!("lpbot-watchdog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let journal = Journal::new(dir.join("journal.jsonl"));
        let sender = key(DEV2);
        let puller = Puller {
            node: &node,
            chain_id: 31_337,
            custody: WatchdogCustody::Direct { holder },
            sender: sender.address(),
            position_manager: MANAGER,
            slippage_ppm: 10_000,
            fees: FeePolicy {
                priority_wei: 1_000_000_000,
                cap_wei: 100_000_000_000,
                exit_cap_wei: 500_000_000_000,
                exit_wait: None,
                bump_ppm: 125_000,
                wait_blocks: 2,
                gas_margin_ppm: 300_000,
            },
            journal: journal.clone(),
        };
        assert_eq!(puller.open_positions().unwrap(), vec![open]);
        let mut sign = |tx: &Eip1559Tx| sender.sign(tx).map_err(anyhow::Error::from);
        let pulled = puller.pull(7, 1_000, &mut sign, &mut || {}).unwrap();
        // Two transactions for the open one, none for the empty one; the
        // fake still shows liquidity, so it is reported as left.
        assert_eq!(node.sent.borrow().len(), 2);
        assert!(!pulled.complete());
        assert_eq!(pulled.failed[0].0, open.token_id);
        assert!(pulled.failed[0].1.contains("still holds"), "{pulled:?}");
        let entries = journal.read().unwrap();
        assert!(entries
            .iter()
            .any(|e| matches!(e, Entry::Intent { id, .. } if id == "watchdog/7/42")));
        assert!(entries
            .iter()
            .any(|e| matches!(e, Entry::Abandoned { id, .. } if id == "watchdog/7/42")));
        // Acting directly is for a local fork only.
        let mainnet = Puller {
            chain_id: 1,
            journal: journal.clone(),
            ..puller
        };
        assert!(mainnet.pull(7, 1_000, &mut sign, &mut || {}).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
