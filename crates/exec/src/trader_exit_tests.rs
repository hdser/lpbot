//! The trader's exits against a small chain of its own: a pool's price,
//! the holder's two balances and its one position NFT, and the position
//! manager's and the router's calls as the planner encodes them, decoded
//! and applied. It shows without a fork what `crates/exec/tests` shows on
//! one: an exit sells at the pool's price when it is sent, one that fails
//! is tried again, and a step that landed is never sent twice.
//!
//! The chain's swap gives the amount at its price less the pool's fee and
//! less `swap_impact_ppm`, and reverts under the minimum, as the router
//! does. It can be told to fail a swap's simulation, to revert one, to
//! leave what is sent pending, and to drop it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use lpbot_signer::Key;

use super::*;
use crate::journal::open_action;

/// Anvil's first development key: public, a test key.
const DEV_KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
/// The pool's fee: 0.3%.
const FEE: u32 = 3_000;
const LIQUIDITY: u128 = 1_000_000_000_000_000;
const Q96: u128 = 1 << 96;

const TOKEN0: Address = Address::repeat_byte(0x0a);
const TOKEN1: Address = Address::repeat_byte(0x0c);
const POOL: Address = Address::repeat_byte(0x88);
const TWIN: Address = Address::repeat_byte(0x89);
const MANAGER: Address = Address::repeat_byte(0x10);
const ROUTER: Address = Address::repeat_byte(0x20);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Nft {
    id: u64,
    lower: i32,
    upper: i32,
    liquidity: u128,
    owed: [U256; 2],
}

/// The chain's state, and what it is told to do with what comes next.
#[derive(Debug, Clone)]
struct World {
    tick: i32,
    twin_tick: i32,
    /// The pool's average tick. `None`: its oracle keeps too little
    /// history, and `observe` reverts.
    average_tick: Option<i32>,
    balance: [U256; 2],
    to_manager: [U256; 2],
    to_router: [U256; 2],
    nft: Option<Nft>,
    nonce: u64,
    block: u64,
    /// Every transaction mined: its hash, what it was, whether it
    /// succeeded.
    mined: Vec<(B256, &'static str, bool)>,
    /// Sent and not mined, while `hold` is set.
    pending: Vec<(B256, Address, Vec<u8>)>,
    /// The next this many swaps fail when simulated.
    swaps_failing_simulation: u32,
    /// The next this many swaps sent revert on the chain.
    swaps_reverting: u32,
    /// What a swap gives less than the price less the fee: its own impact.
    swap_impact_ppm: u32,
    /// What is sent stays pending until `release`.
    hold: bool,
    /// The base fee the node reports, in wei a gas.
    base_fee: u128,
    /// What is sent is forgotten: it never reaches a block.
    drop: bool,
}

struct Chain {
    holder: Address,
    w: RefCell<World>,
}

fn sqrt_at(tick: i32) -> U256 {
    get_sqrt_ratio_at_tick(tick).unwrap()
}

fn signed(value: i64) -> U256 {
    if value >= 0 {
        U256::from(value as u64)
    } else {
        U256::MAX - U256::from((-(value + 1)) as u64)
    }
}

fn words(ws: &[U256]) -> Vec<u8> {
    ws.iter().flat_map(|w| w.to_be_bytes::<32>()).collect()
}

/// What a call is, by where it goes and its selector.
fn what(to: Address, data: &[u8]) -> &'static str {
    let is = |signature: &str| data.get(..4) == Some(&selector(signature)[..]);
    if to == TOKEN0 || to == TOKEN1 {
        "approve"
    } else if to == ROUTER {
        "swap"
    } else if is(call_data_of::MINT) {
        "mint"
    } else if is(call_data_of::DECREASE_LIQUIDITY) {
        "decrease"
    } else if is(call_data_of::COLLECT) {
        "collect"
    } else if is(call_data_of::BURN) {
        "burn"
    } else {
        "unknown"
    }
}

/// What `amount_in` gives at `tick` after the fee and the swap's own
/// impact: the chain's own sum, written apart from the trader's.
fn swap_gives(amount_in: U256, zero_for_one: bool, tick: i32, impact_ppm: u32) -> U256 {
    let (sqrt, q) = (sqrt_at(tick), U256::from(Q96));
    let at_price = if zero_for_one {
        amount_in * sqrt / q * sqrt / q
    } else {
        amount_in * q / sqrt * q / sqrt
    };
    let million = U256::from(1_000_000u32);
    at_price * U256::from(1_000_000 - FEE) / million * U256::from(1_000_000 - impact_ppm) / million
}

/// Applies a transaction to the world, or says why it reverts.
fn apply(w: &mut World, holder: Address, to: Address, data: &[u8]) -> Result<(), String> {
    let text = |e: crate::abi::AbiError| e.to_string();
    let sqrt = sqrt_at(w.tick);
    match what(to, data) {
        "approve" => {
            let token = usize::from(to == TOKEN1);
            let (spender, amount) = call_data_of::decode_approve(data).map_err(text)?;
            if spender == MANAGER {
                w.to_manager[token] = amount;
            } else if spender == ROUTER {
                w.to_router[token] = amount;
            } else {
                return Err("an approval for a stranger".into());
            }
        }
        "mint" => {
            let p = call_data_of::decode_mint(data).map_err(text)?;
            if w.nft.as_ref().is_some_and(|n| n.liquidity > 0) {
                return Err("this chain holds one position".into());
            }
            let (a, b) = (sqrt_at(p.tick_lower), sqrt_at(p.tick_upper));
            let token = if sqrt <= a {
                0
            } else if sqrt >= b {
                1
            } else {
                return Err("this chain mints one-sided ranges only".into());
            };
            let desired = [p.amount0_desired, p.amount1_desired][token];
            let liquidity = if token == 0 {
                get_liquidity_for_amount0(a, b, desired)
            } else {
                get_liquidity_for_amount1(a, b, desired)
            }
            .map_err(|e| format!("{e:?}"))?;
            let used = if token == 0 {
                get_amount0_delta(a, b, liquidity, true)
            } else {
                get_amount1_delta(a, b, liquidity, true)
            }
            .map_err(|e| format!("{e:?}"))?;
            if used < [p.amount0_min, p.amount1_min][token] {
                return Err("Price slippage check".into());
            }
            if used > w.balance[token] || used > w.to_manager[token] || p.recipient != holder {
                return Err("STF".into());
            }
            w.balance[token] -= used;
            w.to_manager[token] -= used;
            let id = w.nft.as_ref().map_or(7, |n| n.id + 1);
            w.nft = Some(Nft {
                id,
                lower: p.tick_lower,
                upper: p.tick_upper,
                liquidity,
                owed: [U256::ZERO; 2],
            });
        }
        "decrease" => {
            let p = call_data_of::decode_decrease_liquidity(data).map_err(text)?;
            let nft = w.nft.as_mut().ok_or("Invalid token ID")?;
            if U256::from(nft.id) != p.token_id || p.liquidity > nft.liquidity {
                return Err("not this position's liquidity".into());
            }
            let (amount0, amount1) = get_amounts_for_liquidity(
                sqrt,
                sqrt_at(nft.lower),
                sqrt_at(nft.upper),
                p.liquidity,
            )
            .map_err(|e| format!("{e:?}"))?;
            if amount0 < p.amount0_min || amount1 < p.amount1_min {
                return Err("Price slippage check".into());
            }
            nft.liquidity -= p.liquidity;
            nft.owed[0] += amount0;
            nft.owed[1] += amount1;
        }
        "collect" => {
            let p = call_data_of::decode_collect(data).map_err(text)?;
            let nft = w.nft.as_mut().ok_or("Invalid token ID")?;
            if U256::from(nft.id) != p.token_id || p.recipient != holder {
                return Err("not the holder's to collect".into());
            }
            let owed = std::mem::replace(&mut nft.owed, [U256::ZERO; 2]);
            w.balance[0] += owed[0];
            w.balance[1] += owed[1];
        }
        "burn" => {
            let id = call_data_of::decode_burn(data).map_err(text)?;
            let nft = w.nft.as_ref().ok_or("Invalid token ID")?;
            if U256::from(nft.id) != id || nft.liquidity > 0 || nft.owed != [U256::ZERO; 2] {
                return Err("Not cleared".into());
            }
            w.nft = None;
        }
        "swap" => {
            let p = call_data_of::decode_exact_input_single(data).map_err(text)?;
            let zero_for_one = p.token_in == TOKEN0;
            let (from, into) = if zero_for_one { (0, 1) } else { (1, 0) };
            if p.fee != FEE || p.recipient != holder {
                return Err("not this pool, or not to the holder".into());
            }
            if p.amount_in > w.balance[from] || p.amount_in > w.to_router[from] {
                return Err("STF".into());
            }
            let limit = p.sqrt_price_limit_x96;
            if (zero_for_one && limit >= sqrt) || (!zero_for_one && limit <= sqrt) {
                return Err("SPL".into());
            }
            let out = swap_gives(p.amount_in, zero_for_one, w.tick, w.swap_impact_ppm);
            if out < p.amount_out_minimum {
                return Err("Too little received".into());
            }
            w.balance[from] -= p.amount_in;
            w.to_router[from] -= p.amount_in;
            w.balance[into] += out;
        }
        other => return Err(format!("no such call ({other})")),
    }
    Ok(())
}

impl Chain {
    /// A holder whose range [600, 1200) the price has gone up through, to
    /// `tick`: the position is wholly token1, the token that fell, and the
    /// holder has nothing else. Token0 is the value token.
    fn fallen(tick: i32) -> Self {
        Self::new(World {
            tick,
            nft: Some(Nft {
                id: 7,
                lower: 600,
                upper: 1_200,
                liquidity: LIQUIDITY,
                owed: [U256::ZERO; 2],
            }),
            ..World::quiet()
        })
    }

    fn new(world: World) -> Self {
        let key = Key::from_secret(&hex::decode(DEV_KEY).unwrap()).unwrap();
        Self {
            holder: key.address(),
            w: RefCell::new(world),
        }
    }

    fn set(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.w.borrow_mut());
    }

    fn world(&self) -> World {
        self.w.borrow().clone()
    }

    /// What was mined, in order: `swap!` is one that reverted.
    fn mined(&self) -> Vec<String> {
        self.w
            .borrow()
            .mined
            .iter()
            .map(|(_, what, ok)| format!("{what}{}", if *ok { "" } else { "!" }))
            .collect()
    }

    fn mine(&self, hash: B256, to: Address, data: &[u8]) {
        let mut w = self.w.borrow_mut();
        let kind = what(to, data);
        let ok = if kind == "swap" && w.swaps_reverting > 0 {
            w.swaps_reverting -= 1;
            false
        } else {
            let mut after = w.clone();
            let applied = apply(&mut after, self.holder, to, data).is_ok();
            if applied {
                *w = after;
            }
            applied
        };
        w.nonce += 1;
        w.block += 1;
        w.mined.push((hash, kind, ok));
    }

    /// Mines what was held back, in the order it was sent.
    fn release(&self) {
        let pending = {
            let mut w = self.w.borrow_mut();
            w.hold = false;
            std::mem::take(&mut w.pending)
        };
        for (hash, to, data) in pending {
            self.mine(hash, to, &data);
        }
    }
}

impl World {
    /// A pool at tick 0 with nothing going on and a holder with nothing.
    fn quiet() -> Self {
        Self {
            tick: 0,
            twin_tick: 0,
            average_tick: None,
            balance: [U256::ZERO; 2],
            to_manager: [U256::ZERO; 2],
            to_router: [U256::ZERO; 2],
            nft: None,
            nonce: 0,
            block: 100,
            mined: Vec::new(),
            pending: Vec::new(),
            swaps_failing_simulation: 0,
            swaps_reverting: 0,
            swap_impact_ppm: 0,
            hold: false,
            base_fee: 1_000_000_000,
            drop: false,
        }
    }
}

impl Node for Chain {
    fn next_nonce(&self, _: Address) -> anyhow::Result<u64> {
        let w = self.w.borrow();
        Ok(w.nonce + w.pending.len() as u64)
    }
    fn base_fee(&self) -> anyhow::Result<u128> {
        Ok(self.w.borrow().base_fee)
    }
    fn block_number(&self) -> anyhow::Result<u64> {
        Ok(self.w.borrow().block)
    }
    fn send_raw(&self, raw: &[u8]) -> anyhow::Result<B256> {
        let (tx, from) = lpbot_signer::decode_signed(raw)?;
        anyhow::ensure!(from == self.holder, "not signed by the holder");
        let hash = alloy_primitives::keccak256(raw);
        let (hold, drop) = {
            let w = self.w.borrow();
            (w.hold, w.drop)
        };
        if drop {
            return Ok(hash);
        }
        if hold {
            self.w
                .borrow_mut()
                .pending
                .push((hash, tx.to, tx.data.to_vec()));
            return Ok(hash);
        }
        self.mine(hash, tx.to, &tx.data);
        Ok(hash)
    }
    fn receipt(&self, hash: B256) -> anyhow::Result<Option<(u64, bool)>> {
        let w = self.w.borrow();
        Ok(w.mined
            .iter()
            .find(|(h, _, _)| *h == hash)
            .map(|(_, _, ok)| (w.block, *ok)))
    }
    fn transaction_known(&self, hash: B256) -> anyhow::Result<bool> {
        let w = self.w.borrow();
        Ok(w.mined.iter().any(|(h, _, _)| *h == hash)
            || w.pending.iter().any(|(h, _, _)| *h == hash))
    }
    fn mined_nonce(&self, _: Address) -> anyhow::Result<u64> {
        Ok(self.w.borrow().nonce)
    }
    fn estimate_gas(&self, _: Address, to: Address, data: &[u8]) -> anyhow::Result<u64> {
        let mut w = self.w.borrow_mut();
        if what(to, data) == "swap" && w.swaps_failing_simulation > 0 {
            w.swaps_failing_simulation -= 1;
            anyhow::bail!("execution reverted: Too little received");
        }
        let mut after = w.clone();
        apply(&mut after, self.holder, to, data)
            .map_err(|e| anyhow::anyhow!("execution reverted: {e}"))?;
        Ok(200_000)
    }
    fn call(&self, _: Address, to: Address, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let w = self.w.borrow();
        let is = |signature: &str| data.get(..4) == Some(&selector(signature)[..]);
        let arg = |i: usize| {
            data.get(4 + 32 * i..36 + 32 * i)
                .map(U256::from_be_slice)
                .ok_or_else(|| anyhow::anyhow!("the call has no argument {i}"))
        };
        let zero = U256::ZERO;
        if (to == POOL || to == TWIN) && is("slot0()") {
            let tick = if to == POOL { w.tick } else { w.twin_tick };
            return Ok(words(&[
                sqrt_at(tick),
                signed(i64::from(tick)),
                zero,
                zero,
                zero,
                zero,
                U256::from(1u8),
            ]));
        }
        if to == POOL && is("observe(uint32[])") {
            let Some(tick) = w.average_tick else {
                anyhow::bail!("execution reverted: OLD");
            };
            let seconds = arg(2)?.to::<i64>();
            return Ok(words(&[
                U256::from(64u8),
                U256::from(160u8),
                U256::from(2u8),
                signed(-5),
                signed(-5 + i64::from(tick) * seconds),
                U256::from(2u8),
                zero,
                zero,
            ]));
        }
        if to == TOKEN0 || to == TOKEN1 {
            let token = usize::from(to == TOKEN1);
            let holder = U256::from_be_slice(self.holder.as_slice());
            if is("balanceOf(address)") {
                let balance = if arg(0)? == holder {
                    w.balance[token]
                } else {
                    zero
                };
                return Ok(words(&[balance]));
            }
            if is("allowance(address,address)") {
                let spender = arg(1)?;
                let allowed = if spender == U256::from_be_slice(MANAGER.as_slice()) {
                    w.to_manager[token]
                } else if spender == U256::from_be_slice(ROUTER.as_slice()) {
                    w.to_router[token]
                } else {
                    zero
                };
                return Ok(words(&[allowed]));
            }
        }
        if to == MANAGER {
            if is("balanceOf(address)") {
                return Ok(words(&[U256::from(u8::from(w.nft.is_some()))]));
            }
            let nft = w
                .nft
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("execution reverted: Invalid token ID"))?;
            if is("tokenOfOwnerByIndex(address,uint256)") {
                return Ok(words(&[U256::from(nft.id)]));
            }
            if is("positions(uint256)") {
                return Ok(words(&[
                    zero,
                    zero,
                    U256::from_be_slice(TOKEN0.as_slice()),
                    U256::from_be_slice(TOKEN1.as_slice()),
                    U256::from(FEE),
                    signed(i64::from(nft.lower)),
                    signed(i64::from(nft.upper)),
                    U256::from(nft.liquidity),
                    zero,
                    zero,
                    nft.owed[0],
                    nft.owed[1],
                ]));
            }
        }
        anyhow::bail!("no answer for {to:#x} {}", hex::encode(data))
    }
}

// ---------------------------------------------------------------- the trader

/// `lpbot live`'s own defaults.
fn limits() -> Limits {
    Limits {
        min_width_ticks: 60,
        slippage_ppm: 3_000,
        max_slippage_ppm: 10_000,
        price_limit_ppm: 10_000,
        max_swap_impact_ppm: 5_000,
        exit_max_swap_impact_ppm: 30_000,
        max_actions_per_day: 6,
        exit_slippage_ppm: 3_000,
        max_price_gap_ppm: 10_000,
        exit_max_deviation_ppm: 30_000,
    }
}

fn trader<'a>(chain: &'a Chain, journal: &Path) -> Trader<'a> {
    Trader {
        node: chain,
        chain_id: LOCAL_CHAIN_ID,
        custody: Custody::TestAccount {
            account: chain.holder,
        },
        contracts: Contracts {
            position_manager: MANAGER,
            router: ROUTER,
            multisend: Address::repeat_byte(0x30),
        },
        pool: PoolInfo {
            address: POOL,
            token0: TOKEN0,
            token1: TOKEN1,
            fee: FEE,
            tick_spacing: 60,
            zero_first: Vec::new(),
        },
        limits: limits(),
        fees: FeePolicy {
            priority_wei: 1_000_000_000,
            cap_wei: 30_000_000_000,
            exit_cap_wei: 150_000_000_000,
            exit_wait: None,
            bump_ppm: 125_000,
            wait_blocks: 3,
            gas_margin_ppm: 300_000,
        },
        gas_cap: 30_000_000_000,
        journal: Journal::new(journal),
        actions: ActionLog::new(),
        watch: PriceWatch::default(),
        outside: Outside::default(),
    }
}

fn temp(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "lpbot-exit-{label}-{}-{}.jsonl",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&path);
    path
}

fn signer() -> impl FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx> {
    let key = Key::from_secret(&hex::decode(DEV_KEY).unwrap()).unwrap();
    move |tx: &Eip1559Tx| key.sign(tx).map_err(anyhow::Error::from)
}

const CLOSE: &str = "run/150/1/close";
const NOW: u64 = 1_800_000_000;

/// The engine's close of [600, 1200), decided with the pool at `tick`:
/// the liquidity out, all token1, and that sold for token0 at the price
/// its replica had, less the fee.
fn engines_close(tick: i32) -> Vec<StepRecord> {
    let (_, amount1) =
        get_amounts_for_liquidity(sqrt_at(tick), sqrt_at(600), sqrt_at(1_200), LIQUIDITY).unwrap();
    let record = |step| StepRecord {
        block: 150,
        time: NOW - 60,
        campaign: 1,
        action: "close".into(),
        sqrt_price_x96: sqrt_at(tick),
        step,
    };
    vec![
        record(Step::Burn {
            tick_lower: 600,
            tick_upper: 1_200,
            liquidity: LIQUIDITY,
            amount0: U256::ZERO,
            amount1,
            fees0: U256::ZERO,
            fees1: U256::ZERO,
        }),
        record(Step::Swap {
            zero_for_one: false,
            amount_in: amount1,
            amount_out: swap_gives(amount1, false, tick, 0),
        }),
    ]
}

/// What the engine's close sold for: the rate the old bound demanded.
fn engines_out(close: &[StepRecord]) -> U256 {
    match close[1].step {
        Step::Swap { amount_out, .. } => amount_out,
        _ => panic!("the close's second step is its swap"),
    }
}

fn act_close(
    trader: &mut Trader<'_>,
    close: &[StepRecord],
    pause: &State,
) -> Result<Acted, Refusal> {
    trader
        .act(
            CLOSE,
            "run",
            "close",
            close,
            pause,
            NOW,
            &mut signer(),
            &mut || {},
        )
        .unwrap()
}

fn resume(trader: &mut Trader<'_>, pause: &State, rounds: usize) -> Resumed {
    trader
        .resume(pause, NOW + 30, &mut signer(), &mut || {}, rounds)
        .unwrap()
}

fn put_offs(journal: &Path) -> Vec<(u32, String)> {
    Journal::new(journal)
        .read()
        .unwrap()
        .into_iter()
        .filter_map(|e| match e {
            Entry::PutOff {
                attempt, reason, ..
            } => Some((attempt, reason)),
            _ => None,
        })
        .collect()
}

fn is_open(journal: &Path) -> bool {
    open_action(&Journal::new(journal).read().unwrap()).is_some()
}

// ---------------------------------------------------------------- tests

/// The audit's case (F7): the engine decided its close with the pool at
/// tick 1260; by the time it is carried out the price has moved 200 ticks,
/// 2%, further against the position. Held to the engine's rate the swap
/// could not be made. Held to the pool's price when it is sent, it sells.
#[test]
fn a_close_decided_at_an_old_price_sells_at_the_pools_price_when_it_is_sent() {
    let chain = Chain::fallen(1_460);
    let path = temp("moved");
    let mut t = trader(&chain, &path);
    let close = engines_close(1_260);
    let acted = act_close(&mut t, &close, &State::Running).expect("carried out");
    assert_eq!(acted.outcome, Outcome::Adopt(None));
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"]
    );
    let w = chain.world();
    assert_eq!(w.nft, None, "the position is out and its NFT burned");
    assert!(w.balance[1].is_zero(), "all of the other token sold");
    // What it sold: everything the burn gave, at the price now.
    let (
        Step::Burn { amount1: gave, .. },
        Step::Swap {
            amount_in,
            amount_out,
            ..
        },
    ) = (&acted.live[0].step, &acted.live[1].step)
    else {
        panic!("{:?}", acted.live)
    };
    assert_eq!(amount_in, gave);
    assert_eq!(*amount_out, swap_gives(*gave, false, 1_460, 0));
    assert_eq!(w.balance[0], *amount_out, "what the pool gave");
    // 2% under what the engine counted, and under the least the engine's
    // rate allowed (its amount less 0.3%): that bound could not be met.
    let engine = engines_out(&close);
    let old_minimum = less_slippage(engine, 3_000).unwrap();
    assert!(w.balance[0] < old_minimum, "{} {old_minimum}", w.balance[0]);
    let short = (engine - w.balance[0]) * U256::from(10_000u32) / engine;
    assert_eq!(short, U256::from(198u8), "1.98% under the engine's amount");
    // Read back and closed.
    assert!(!is_open(&path));
    assert!(put_offs(&path).is_empty());
    assert_eq!(resume(&mut t, &State::Running, 2), Resumed::Nothing);
    std::fs::remove_file(path).unwrap();
}

/// The first try fails at the swap's simulation. The exit stays open in
/// the journal, and the next step, after a restart, finishes it: only the
/// swap is sent. What landed is not sent again.
#[test]
fn a_failed_exit_stays_open_and_is_finished_at_the_next_step_after_a_restart() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.swaps_failing_simulation = 1);
    let path = temp("retry");
    let close = engines_close(1_260);
    let refusal = act_close(&mut trader(&chain, &path), &close, &State::Running).unwrap_err();
    let Refusal::PutOff { attempt, reason } = &refusal else {
        panic!("{refusal:?}")
    };
    assert_eq!(*attempt, 1);
    assert!(
        reason.contains("would fail") && reason.contains("Too little received"),
        "{reason}"
    );
    assert!(refusal.to_string().contains("tried again"), "{refusal}");
    // The liquidity is out; the other token is still held, unsold.
    assert_eq!(chain.mined(), ["decrease", "collect", "burn", "approve"]);
    assert!(!chain.world().balance[1].is_zero());
    assert!(is_open(&path), "an exit still to do");
    assert_eq!(put_offs(&path).len(), 1);
    // A new process on the same journal: the same exit, from the chain.
    let mut again = trader(&chain, &path);
    let Resumed::Finished(acted) = resume(&mut again, &State::Running, 2) else {
        panic!("not finished")
    };
    assert_eq!(acted.landed.len(), 1, "the swap, and nothing else");
    assert_eq!(acted.outcome, Outcome::Adopt(None));
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"],
        "each step once"
    );
    let w = chain.world();
    assert!(w.balance[1].is_zero());
    assert_eq!(w.balance[0], swap_gives(acted_in(&acted), false, 1_460, 0));
    assert!(!is_open(&path));
    // Its transactions are numbered on from the first try's.
    let ids: Vec<String> = Journal::new(&path)
        .read()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            Entry::Planned { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    let expected: Vec<String> = (0..6).map(|i| format!("{CLOSE}/{i}")).collect();
    assert_eq!(ids, expected, "the swap planned twice, as 4 and 5");
    assert_eq!(resume(&mut again, &State::Running, 2), Resumed::Nothing);
    std::fs::remove_file(path).unwrap();
}

fn acted_in(acted: &Acted) -> U256 {
    acted
        .live
        .iter()
        .find_map(|r| match r.step {
            Step::Swap { amount_in, .. } => Some(amount_in),
            _ => None,
        })
        .expect("the exit sold")
}

/// A swap that reverts on the chain does not end the exit, as it ends an
/// entry: nothing is journaled as given up, and the next step sells.
#[test]
fn an_exit_whose_swap_reverts_is_not_given_up() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.swaps_reverting = 1);
    let path = temp("revert");
    let mut t = trader(&chain, &path);
    let refusal = act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert!(
        matches!(&refusal, Refusal::PutOff { attempt: 1, reason } if reason.contains("reverted")),
        "{refusal:?}"
    );
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap!"]
    );
    let entries = Journal::new(&path).read().unwrap();
    assert!(
        !entries.iter().any(|e| matches!(e, Entry::Abandoned { .. })),
        "not given up"
    );
    assert!(is_open(&path));
    let Resumed::Finished(acted) = resume(&mut t, &State::Running, 2) else {
        panic!("not finished")
    };
    assert_eq!(acted.landed.len(), 1);
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap!", "swap"]
    );
    assert!(chain.world().balance[1].is_zero());
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}

/// Every try is journaled with its count. At the limit the pause flag goes
/// to exit, which holds entries, and the exit goes on being tried until it
/// is done.
#[test]
fn every_try_is_journaled_and_the_pause_flag_goes_to_exit_at_the_limit() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.swaps_failing_simulation = 3);
    let path = temp("limit");
    let flag = PauseFlag::new(path.with_extension("pause.json"));
    let max = 3;
    let mut t = trader(&chain, &path);
    let raise = |attempt: u32, reason: &str| {
        escalate(&flag, CLOSE, attempt, max, reason, "lpbot live", NOW).unwrap()
    };
    let Err(Refusal::PutOff { attempt, reason }) =
        act_close(&mut t, &engines_close(1_260), &flag.state())
    else {
        panic!("not put off")
    };
    assert_eq!(attempt, 1);
    assert_eq!(raise(attempt, &reason), None);
    let Resumed::PutOff { attempt, reason } = resume(&mut t, &flag.state(), 2) else {
        panic!("not put off")
    };
    assert_eq!(attempt, 2);
    assert_eq!(raise(attempt, &reason), None);
    assert_eq!(flag.state(), State::Running);
    let Resumed::PutOff { attempt, reason } = resume(&mut t, &flag.state(), 2) else {
        panic!("not put off")
    };
    assert_eq!(attempt, 3);
    let error = raise(attempt, &reason).expect("the flag is raised at the limit");
    assert!(
        error.contains(CLOSE) && error.contains("3 time(s)"),
        "{error}"
    );
    assert!(matches!(flag.state(), State::Exiting(why) if why.contains(CLOSE)));
    // The liquidity came out once, on the first try; every later try was
    // the swap alone.
    assert_eq!(chain.mined(), ["decrease", "collect", "burn", "approve"]);
    assert_eq!(
        put_offs(&path)
            .iter()
            .map(|(attempt, _)| *attempt)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    // Under the flag nothing new is entered.
    chain.set(|w| w.balance[0] = U256::from(5_000_000u64));
    let entry = [StepRecord {
        block: 160,
        time: NOW,
        campaign: 2,
        action: "open".into(),
        sqrt_price_x96: sqrt_at(1_460),
        step: Step::Mint {
            tick_lower: 1_800,
            tick_upper: 2_400,
            liquidity: 1,
            amount0: U256::from(1_000_000u64),
            amount1: U256::ZERO,
        },
    }];
    let mut other = trader(&chain, &temp("limit-entry"));
    let held = other
        .act(
            "run/160/2/open",
            "run",
            "open",
            &entry,
            &flag.state(),
            NOW,
            &mut signer(),
            &mut || {},
        )
        .unwrap();
    assert!(
        matches!(&held, Err(Refusal::Check(why)) if why.contains("pause flag holds entries")),
        "{held:?}"
    );
    // The exit is still tried, and done once the swap can be made.
    let Resumed::Finished(acted) = resume(&mut t, &flag.state(), 2) else {
        panic!("not finished")
    };
    assert_eq!(acted.outcome, Outcome::Adopt(None));
    assert!(chain.world().balance[1].is_zero());
    assert!(!is_open(&path));
    assert!(
        matches!(flag.state(), State::Exiting(_)),
        "the flag stays until the owner clears it"
    );
    flag.clear().unwrap();
    std::fs::remove_file(path).unwrap();
}

/// The floor: the pool 400 ticks (4%) from the pair's other pool is not
/// sold into. The liquidity comes out all the same; the swap waits, and
/// goes once the two pools agree. With no twin the pool's own average is
/// the floor, and with neither there is none.
#[test]
fn an_exit_is_not_sold_into_a_pool_far_from_its_reference_and_goes_once_it_is_back() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.twin_tick = 1_060);
    let path = temp("floor");
    let mut t = trader(&chain, &path);
    t.watch.twin_pool = Some(TWIN);
    let refusal = act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert!(
        matches!(&refusal, Refusal::PutOff { attempt: 1, reason }
            if reason.contains("other pool") && reason.contains("400 ticks")),
        "{refusal:?}"
    );
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn"],
        "the liquidity is out; nothing of the swap was sent"
    );
    // Still far: put off again, nothing sent.
    assert!(matches!(
        resume(&mut t, &State::Running, 2),
        Resumed::PutOff { attempt: 2, .. }
    ));
    assert_eq!(chain.mined().len(), 3);
    // The other pool catches up to within 3%.
    chain.set(|w| w.twin_tick = 1_200);
    assert!(matches!(
        resume(&mut t, &State::Running, 2),
        Resumed::Finished(_)
    ));
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"]
    );
    assert!(!is_open(&path));
    std::fs::remove_file(&path).unwrap();

    // No twin: the pool's own average over five minutes.
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.average_tick = Some(1_000));
    let mut t = trader(&chain, &path);
    t.watch.average_seconds = Some(300);
    assert_eq!(t.average_tick(300).unwrap(), 1_000);
    let refusal = act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert!(
        matches!(&refusal, Refusal::PutOff { reason, .. } if reason.contains("time-weighted")),
        "{refusal:?}"
    );
    chain.set(|w| w.average_tick = Some(1_300));
    assert!(matches!(
        resume(&mut t, &State::Running, 2),
        Resumed::Finished(_)
    ));
    std::fs::remove_file(&path).unwrap();

    // A pool whose oracle cannot give the average, and no twin: no
    // reference, so no floor. The exit is not left unsold for that.
    let chain = Chain::fallen(1_460);
    let mut t = trader(&chain, &path);
    t.watch.average_seconds = Some(300);
    let references = t.references().unwrap();
    assert!(references
        .average_missing
        .is_some_and(|why| why.contains("OLD")));
    assert!(act_close(&mut t, &engines_close(1_260), &State::Running).is_ok());
    std::fs::remove_file(&path).unwrap();
}

fn an_entry() -> Vec<StepRecord> {
    vec![StepRecord {
        block: 140,
        time: NOW - 600,
        campaign: 1,
        action: "open".into(),
        sqrt_price_x96: sqrt_at(0),
        step: Step::Mint {
            tick_lower: 600,
            tick_upper: 1_200,
            liquidity: 1,
            amount0: U256::from(1_000_000u64),
            amount1: U256::ZERO,
        },
    }]
}

fn open(trader: &mut Trader<'_>) -> Result<Acted, Refusal> {
    trader
        .act(
            "run/140/1/open",
            "run",
            "open",
            &an_entry(),
            &State::Running,
            NOW,
            &mut signer(),
            &mut || {},
        )
        .unwrap()
}

/// The three checks on an entry, through the trader: each refuses it,
/// nothing is sent or journaled, and nothing is tried again. Then the
/// entry is made, and an exit goes through under the very conditions that
/// held the entry.
#[test]
fn the_three_checks_hold_an_entry_and_none_of_them_holds_an_exit() {
    let chain = Chain::new(World {
        balance: [U256::from(5_000_000u64), U256::ZERO],
        twin_tick: 150,
        average_tick: Some(0),
        ..World::quiet()
    });
    let path = temp("checks");
    let mut t = trader(&chain, &path);
    t.watch = PriceWatch {
        average_seconds: Some(300),
        twin_pool: Some(TWIN),
    };
    let behind = Outside {
        heads: Some(Heads {
            local: 100,
            public: Some(105),
            max_lag_blocks: 2,
        }),
        ..Outside::default()
    };
    let replica = PoolState {
        sqrt_price_x96: sqrt_at(0).to_be_bytes::<32>(),
        tick: 0,
        liquidity: 9,
    };
    let differs = Outside {
        replica: Some((
            replica,
            PoolState {
                liquidity: 10,
                ..replica
            },
        )),
        ..Outside::default()
    };
    let refused = |t: &mut Trader<'_>, word: &str| {
        let refusal = open(t).unwrap_err();
        assert!(
            matches!(&refusal, Refusal::Check(why) if why.contains(word)),
            "{word}: {refusal:?}"
        );
    };
    // The pool 150 ticks from its twin, over the 1% an entry is allowed.
    refused(&mut t, "other pool of the pair");
    // 150 ticks from its own average.
    chain.set(|w| (w.twin_tick, w.average_tick) = (0, Some(-150)));
    refused(&mut t, "time-weighted");
    // An average that cannot be read.
    chain.set(|w| w.average_tick = None);
    refused(&mut t, "could not be read");
    chain.set(|w| w.average_tick = Some(20));
    // The node behind the public head.
    t.outside = behind.clone();
    refused(&mut t, "exit-only");
    // The replica differing from the chain.
    t.outside = differs.clone();
    refused(&mut t, "replica differs");
    // Either of them not read at all.
    t.outside = Outside {
        unread: Some("the node did not answer".into()),
        ..Outside::default()
    };
    refused(&mut t, "the node did not answer");
    // None of it sent anything, journaled anything, or left anything to
    // try again.
    assert!(chain.mined().is_empty());
    assert!(Journal::new(&path).read().unwrap().is_empty());
    assert_eq!(resume(&mut t, &State::Running, 2), Resumed::Nothing);

    // With every check passing the entry is made.
    t.outside = Outside::default();
    let acted = open(&mut t).expect("entered");
    assert!(matches!(acted.outcome, Outcome::Adopt(Some(_))));
    assert_eq!(chain.mined(), ["approve", "mint"]);

    // The price goes up through the range, 3% past its average, with the
    // twin agreeing; the node is behind and the replica differs. The exit
    // is carried out all the same.
    chain.set(|w| (w.tick, w.twin_tick, w.average_tick) = (1_460, 1_450, Some(1_100)));
    t.outside = Outside {
        heads: behind.heads,
        replica: differs.replica,
        unread: Some("the node did not answer".into()),
    };
    let liquidity = chain.world().nft.unwrap().liquidity;
    let (_, amount1) =
        get_amounts_for_liquidity(sqrt_at(1_260), sqrt_at(600), sqrt_at(1_200), liquidity).unwrap();
    let close: Vec<StepRecord> = engines_close(1_260)
        .into_iter()
        .map(|mut r| {
            match &mut r.step {
                Step::Burn {
                    liquidity: l,
                    amount1: a,
                    ..
                } => (*l, *a) = (liquidity, amount1),
                Step::Swap { amount_in, .. } => *amount_in = amount1,
                Step::Mint { .. } => {}
            }
            r
        })
        .collect();
    let acted = act_close(&mut t, &close, &State::Exiting("the test".into())).expect("out");
    assert_eq!(acted.outcome, Outcome::Adopt(None));
    let w = chain.world();
    assert_eq!(w.nft, None);
    assert!(w.balance[1].is_zero());
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}

/// `exit-all` on a 0.3% pool at the default tolerance. Its swap gives the
/// price less the pool's 0.3% and a little less for its own size. Held to
/// the price less 0.3%, as it was, it could never be made; held to the
/// price less the fee less 0.3%, it is.
#[test]
fn exit_all_sells_on_a_pool_whose_fee_is_the_whole_default_tolerance() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.swap_impact_ppm = 200);
    let path = temp("exit-all");
    let mut t = trader(&chain, &path);
    assert_eq!((t.pool.fee, t.limits.slippage_ppm), (3_000, 3_000));
    let acted = t
        .exit_all(
            "run/exit-all/1",
            "run",
            true,
            &State::Exiting("the owner".into()),
            NOW,
            &mut signer(),
            &mut || {},
        )
        .unwrap()
        .expect("out");
    assert_eq!(acted.outcome, Outcome::Adopt(None));
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"]
    );
    let w = chain.world();
    assert_eq!(w.nft, None);
    assert!(w.balance[1].is_zero());
    // What it was held to before: the amount at the price less 0.3%.
    let sold = acted_in(&acted);
    let at_price = convert(sold, false, sqrt_at(1_460)).unwrap();
    let old_minimum = less_slippage(at_price, 3_000).unwrap();
    assert!(
        w.balance[0] < old_minimum,
        "the pool gives less than the old minimum: {} {old_minimum}",
        w.balance[0]
    );
    // And now: that less the fee, less 0.3%.
    let minimum =
        less_slippage(exit_quote(sold, false, sqrt_at(1_460), FEE).unwrap(), 3_000).unwrap();
    assert!(w.balance[0] >= minimum);
    assert!(!is_open(&path));
    // Nothing left: another exit-all has nothing to do, and opens nothing.
    let again = t
        .exit_all(
            "run/exit-all/2",
            "run",
            true,
            &State::Exiting("the owner".into()),
            NOW,
            &mut signer(),
            &mut || {},
        )
        .unwrap();
    assert!(matches!(again, Err(Refusal::Nothing(_))), "{again:?}");
    // Nor does one unit of the other token, too little to hold to any
    // minimum: it is not sold for nothing.
    chain.set(|w| w.balance[1] = U256::from(1u8));
    let dust = t
        .exit_all(
            "run/exit-all/3",
            "run",
            true,
            &State::Exiting("the owner".into()),
            NOW,
            &mut signer(),
            &mut || {},
        )
        .unwrap();
    assert!(matches!(dust, Err(Refusal::Nothing(_))), "{dust:?}");
    assert_eq!(chain.mined().len(), 5);
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}

/// A transaction of an exit that is sent and does not land: the exit waits
/// for it at every step and sends nothing else, and cannot be superseded
/// meanwhile. Once it has landed the rest follows, from the chain.
#[test]
fn an_exit_waits_for_a_transaction_still_pending_and_goes_on_once_it_lands() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.hold = true);
    let path = temp("pending");
    let mut t = trader(&chain, &path);
    let refusal = act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert!(
        matches!(&refusal, Refusal::PutOff { attempt: 1, reason } if reason.contains("may still land")),
        "{refusal:?}"
    );
    assert_eq!(chain.world().pending.len(), 1, "the decrease, sent once");
    assert!(!t.supersede("exit-all").unwrap(), "it may still land");
    let waiting = resume(&mut t, &State::Running, 2);
    assert!(
        matches!(&waiting, Resumed::PutOff { attempt: 2, reason } if reason.contains("still pending")),
        "{waiting:?}"
    );
    assert_eq!(chain.world().pending.len(), 1, "nothing else was sent");
    assert!(chain.mined().is_empty());
    // It lands.
    chain.release();
    assert_eq!(chain.mined(), ["decrease"]);
    assert!(matches!(
        resume(&mut t, &State::Running, 2),
        Resumed::Finished(_)
    ));
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"],
        "the decrease once; the position drained by it collected and burned"
    );
    assert!(chain.world().balance[1].is_zero());
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}

/// A transaction of an exit that was dropped: its nonce is still free, so
/// it is sent anew, and only one can land.
#[test]
fn an_exit_whose_transaction_was_dropped_sends_it_anew() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.drop = true);
    let path = temp("dropped");
    let mut t = trader(&chain, &path);
    assert!(matches!(
        act_close(&mut t, &engines_close(1_260), &State::Running),
        Err(Refusal::PutOff { attempt: 1, .. })
    ));
    assert!(chain.mined().is_empty());
    chain.set(|w| w.drop = false);
    assert!(matches!(
        resume(&mut t, &State::Running, 2),
        Resumed::Finished(_)
    ));
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"]
    );
    assert_eq!(chain.world().nonce, 5, "five nonces, none used twice");
    let entries = Journal::new(&path).read().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| matches!(e, Entry::Abandoned { id, reason }
            if id == &format!("{CLOSE}/0") && reason.contains("still free"))),
        "the dropped transaction is journaled as such"
    );
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}

/// The exit-all takes the place of an engine's exit that keeps failing.
#[test]
fn an_exit_put_off_can_be_superseded_by_the_exit_all_and_an_entry_cannot() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.swaps_failing_simulation = 1);
    let path = temp("supersede");
    let mut t = trader(&chain, &path);
    assert!(!t.supersede("exit-all").unwrap(), "nothing is open");
    assert!(act_close(&mut t, &engines_close(1_260), &State::Running).is_err());
    assert!(is_open(&path));
    assert!(t.supersede("run/exit-all/9").unwrap());
    assert!(!is_open(&path));
    let entries = Journal::new(&path).read().unwrap();
    assert!(matches!(
        entries.last(),
        Some(Entry::Abandoned { id, reason }) if id == CLOSE && reason == "superseded by run/exit-all/9"
    ));
    // The exit-all, from the chain alone: the liquidity is out already, so
    // it sells what is held.
    let acted = t
        .exit_all(
            "run/exit-all/9",
            "run",
            true,
            &State::Exiting("x".into()),
            NOW,
            &mut signer(),
            &mut || {},
        )
        .unwrap()
        .expect("sold");
    assert_eq!(acted.landed.len(), 1);
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"]
    );
    assert!(chain.world().balance[1].is_zero());
    // An entry left open by a stop is not an exit to supersede.
    let journal = Journal::new(&path);
    journal
        .append(&Entry::Intent {
            id: "run/160/2/open".into(),
            run: "run".into(),
            campaign: 2,
            action: "open".into(),
            steps: an_entry(),
        })
        .unwrap();
    assert!(!t.supersede("exit-all").unwrap());
    assert!(is_open(&path));
    std::fs::remove_file(path).unwrap();
}

/// An exit of a position the holder does not have, or with nothing to do,
/// is refused as before and never opened: nothing is tried again.
#[test]
fn an_exit_with_nothing_of_it_on_the_chain_is_refused_and_not_opened() {
    let path = temp("nothing");
    // The entry was never made live: no position, nothing to sell.
    let chain = Chain::new(World {
        tick: 1_460,
        balance: [U256::from(5_000_000u64), U256::ZERO],
        ..World::quiet()
    });
    let mut t = trader(&chain, &path);
    let refusal = act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert!(
        matches!(refusal, Refusal::NoSuchPosition { .. }),
        "{refusal:?}"
    );
    // The holder's position is another range than the engine takes out.
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.nft.as_mut().unwrap().lower = 540);
    let mut t = trader(&chain, &path);
    let refusal = act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert!(
        matches!(refusal, Refusal::NoSuchPosition { .. }),
        "{refusal:?}"
    );
    assert!(chain.mined().is_empty());
    assert!(Journal::new(&path).read().unwrap().is_empty());
    assert_eq!(resume(&mut t, &State::Running, 2), Resumed::Nothing);
}

/// The swap stays in what is journaled though there is nothing to sell
/// when the exit is first anchored: what the burn gives is sold once it
/// has landed.
#[test]
fn an_exits_swap_is_looked_at_again_after_the_burn_has_landed() {
    // The price is under the range: the position is wholly token0, the
    // value token, and the engine's close, decided with the price above
    // it, has a swap of token1 the holder does not have.
    let chain = Chain::fallen(0);
    let path = temp("placeholder");
    let mut t = trader(&chain, &path);
    let acted = act_close(&mut t, &engines_close(1_260), &State::Running).expect("out");
    assert_eq!(chain.mined(), ["decrease", "collect", "burn"]);
    assert_eq!(acted.live.len(), 1, "nothing to sell: the burn alone");
    let entries = Journal::new(&path).read().unwrap();
    let Entry::Intent { steps, .. } = &entries[0] else {
        panic!("{:?}", entries[0])
    };
    assert!(
        matches!(
            steps.as_slice(),
            [
                StepRecord {
                    step: Step::Burn { .. },
                    ..
                },
                StepRecord {
                    step: Step::Swap {
                        zero_for_one: false,
                        ..
                    },
                    ..
                }
            ]
        ),
        "{steps:?}"
    );
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}

// ---------------------------------------------------------------- the loop's step

/// One step of the live loop for run `run`, before any new action. `asked`
/// counts how often it read what an entry is told from outside.
fn step(
    trader: &mut Trader<'_>,
    flag: &PauseFlag,
    max_exit_failures: u32,
    exited: bool,
    asked: &std::cell::Cell<u32>,
) -> Settled {
    trader
        .settle(
            "run",
            flag,
            max_exit_failures,
            exited,
            true,
            NOW + 30,
            &mut || {
                asked.set(asked.get() + 1);
                Outside::default()
            },
            &mut signer(),
            &mut || {},
            2,
        )
        .unwrap()
}

fn flag_beside(journal: &Path) -> PauseFlag {
    let flag = PauseFlag::new(journal.with_extension("pause.json"));
    flag.clear().unwrap();
    flag
}

fn open_id(journal: &Path) -> Option<String> {
    let entries = Journal::new(journal).read().unwrap();
    open_entries(&entries).map(|open| open[0].id().to_string())
}

/// The whole of it, step by step: an engine's exit that keeps failing is
/// tried at every step; at the limit the flag goes to exit, and under it
/// the exit gives way to the exit-all, which is tried at every step in
/// its turn until it is done. Once, and nothing landed is sent twice.
#[test]
fn the_loop_tries_an_exit_at_every_step_and_at_the_limit_the_exit_all_takes_its_place() {
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.swaps_failing_simulation = 1_000);
    let path = temp("loop");
    let flag = flag_beside(&path);
    let asked = std::cell::Cell::new(0);
    let mut t = trader(&chain, &path);
    // The loop's first sight of the close: put off, and open.
    assert!(matches!(
        act_close(&mut t, &engines_close(1_260), &flag.state()),
        Err(Refusal::PutOff { attempt: 1, .. })
    ));
    // The next step: tried again, the run waits, the flag is as it was.
    let second = step(&mut t, &flag, 3, false, &asked);
    assert!(second.waiting && !second.exited && second.raised.is_none());
    assert!(
        second.said.len() == 1 && second.said[0].contains("put off (try 2 in a row)"),
        "{:?}",
        second.said
    );
    assert_eq!(flag.state(), State::Running);
    assert_eq!(open_id(&path).as_deref(), Some(CLOSE));
    // The third try is the limit: the flag goes to exit, and under it the
    // engine's exit gives way to the exit-all, tried at once.
    let third = step(&mut t, &flag, 3, false, &asked);
    let error = third.raised.clone().expect("the flag is raised");
    assert!(
        error.contains(CLOSE) && error.contains("3 time(s)"),
        "{error}"
    );
    assert!(matches!(flag.state(), State::Exiting(_)));
    assert!(third.waiting && !third.exited, "{third:?}");
    assert!(
        third
            .said
            .iter()
            .any(|l| l.contains("gives way to the exit-all"))
            && third
                .said
                .iter()
                .any(|l| l.contains("exit-all") && l.contains("put off (try 1 in a row)")),
        "{:?}",
        third.said
    );
    let entries = Journal::new(&path).read().unwrap();
    assert!(entries
        .iter()
        .any(|e| matches!(e, Entry::Abandoned { id, reason }
        if id == CLOSE && reason == "superseded by the exit-all")));
    let exit_all = open_id(&path).expect("the exit-all is the open action");
    assert!(is_exit_all(&exit_all), "{exit_all}");
    // It is tried at every step in its turn; the flag is not raised twice.
    let fourth = step(&mut t, &flag, 3, false, &asked);
    assert!(fourth.waiting && !fourth.exited && fourth.raised.is_none());
    assert!(
        fourth.said[0].contains(&exit_all) && fourth.said[0].contains("put off (try 2 in a row)"),
        "{:?}",
        fourth.said
    );
    assert_eq!(open_id(&path), Some(exit_all.clone()));
    // The swap can be made: done, and the run is out.
    chain.set(|w| w.swaps_failing_simulation = 0);
    let fifth = step(&mut t, &flag, 3, false, &asked);
    assert!(!fifth.waiting && fifth.exited, "{fifth:?}");
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"],
        "each step once, over five tries and two actions"
    );
    let w = chain.world();
    assert!(w.nft.is_none() && w.balance[1].is_zero() && !w.balance[0].is_zero());
    assert!(!is_open(&path));
    // Out: the next steps do nothing more, and write nothing.
    let lines = Journal::new(&path).read().unwrap().len();
    let sixth = step(&mut t, &flag, 3, true, &asked);
    assert_eq!(
        sixth,
        Settled {
            waiting: false,
            exited: true,
            said: Vec::new(),
            raised: None
        }
    );
    assert_eq!(Journal::new(&path).read().unwrap().len(), lines);
    // The owner clears the flag: the run may enter again.
    flag.clear().unwrap();
    let seventh = step(&mut t, &flag, 3, true, &asked);
    assert!(!seventh.waiting && !seventh.exited);
    // Nothing of it was an entry: what entries are told was never read.
    assert_eq!(asked.get(), 0);
    std::fs::remove_file(path).unwrap();
}

/// The owner's `exit-all`: the position out and sold at the next step,
/// once. A process started again under the same flag finds nothing to do.
#[test]
fn the_owners_exit_all_is_carried_out_once() {
    let chain = Chain::fallen(1_460);
    let path = temp("owner");
    let flag = flag_beside(&path);
    flag.set(true, "the test", "owner", NOW).unwrap();
    let asked = std::cell::Cell::new(0);
    let mut t = trader(&chain, &path);
    let first = step(&mut t, &flag, 5, false, &asked);
    assert!(!first.waiting && first.exited, "{first:?}");
    assert!(
        first.said.len() == 1
            && first.said[0].contains("exit-all")
            && first.said[0].contains("5 transaction(s)"),
        "{:?}",
        first.said
    );
    assert_eq!(chain.mined().len(), 5);
    assert!(chain.world().nft.is_none() && chain.world().balance[1].is_zero());
    // Carried out: not again while the flag stays.
    assert!(step(&mut t, &flag, 5, true, &asked).said.is_empty());
    // Started again, the flag still set: it looks, and there is nothing.
    let again = step(&mut trader(&chain, &path), &flag, 5, false, &asked);
    assert!(!again.waiting && again.exited);
    assert!(again.said[0].contains("nothing to do"), "{:?}", again.said);
    assert_eq!(chain.mined().len(), 5);
    assert!(!is_open(&path));
    flag.clear().unwrap();
    std::fs::remove_file(path).unwrap();
}

/// An action of another run left open holds this one: nothing is written
/// after the journal's open action before it is settled. An entry of this
/// run left open by a stop is settled as before, and it, unlike an exit,
/// is told what the loop reads from outside.
#[test]
fn an_open_action_of_another_run_holds_this_one_and_an_open_entry_is_told_the_outside() {
    let chain = Chain::new(World {
        balance: [U256::from(5_000_000u64), U256::ZERO],
        ..World::quiet()
    });
    let path = temp("others");
    let flag = flag_beside(&path);
    let asked = std::cell::Cell::new(0);
    let left_open = |run: &str| Entry::Intent {
        id: format!("{run}/140/1/open"),
        run: run.into(),
        campaign: 1,
        action: "open".into(),
        steps: an_entry(),
    };
    let journal = Journal::new(&path);
    journal.append(&left_open("other")).unwrap();
    let mut t = trader(&chain, &path);
    let held = step(&mut t, &flag, 5, false, &asked);
    assert!(held.waiting && !held.exited, "{held:?}");
    assert!(held.said[0].contains("of run other"), "{:?}", held.said);
    // Not even the exit-all the flag asks for is started over it.
    flag.set(true, "the test", "owner", NOW).unwrap();
    let held = step(&mut t, &flag, 5, false, &asked);
    assert!(held.waiting && !held.exited, "{held:?}");
    flag.clear().unwrap();
    assert!(chain.mined().is_empty());
    assert_eq!(asked.get(), 0);
    assert_eq!(Journal::new(&path).read().unwrap().len(), 1);
    std::fs::remove_file(&path).unwrap();

    // This run's own entry, left open by a stop before anything was sent.
    journal.append(&left_open("run")).unwrap();
    let settled = step(&mut t, &flag, 5, false, &asked);
    assert!(!settled.waiting, "{settled:?}");
    assert_eq!(asked.get(), 1, "an entry is told the outside, once");
    assert!(
        settled.said[0].contains("the open action run/140/1/open"),
        "{:?}",
        settled.said
    );
    assert_eq!(chain.mined(), ["approve", "mint"]);
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}

/// Gas over the exits' cap puts an exit off at every try. With a longest
/// wait it is sent that long after gas first put it off, whatever gas
/// costs then; without one it waits for as long as gas stays dear.
#[test]
fn an_exit_that_gas_has_put_off_for_the_longest_it_waits_is_sent_whatever_gas_costs() {
    const GWEI: u128 = 1_000_000_000;
    let since =
        |path: &Path| gas_since(&open_entries(&Journal::new(path).read().unwrap()).unwrap());
    let at = |t: &mut Trader<'_>, now: u64| {
        t.resume(&State::Running, now, &mut signer(), &mut || {}, 2)
            .unwrap()
    };
    let chain = Chain::fallen(1_460);
    // The exits' cap is 150 gwei.
    chain.set(|w| w.base_fee = 200 * GWEI);
    let path = temp("gas-wait");
    let mut t = trader(&chain, &path);
    t.fees.exit_wait = Some(60);
    let refusal = act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    let Refusal::PutOff { attempt: 1, reason } = &refusal else {
        panic!("{refusal:?}")
    };
    assert!(over_cap(reason), "{reason}");
    assert!(chain.mined().is_empty(), "nothing was sent");
    assert_eq!(since(&path), Some(NOW));
    // Thirty seconds on gas is as dear: put off again, counted from the
    // first of the tries gas put off.
    assert!(matches!(
        at(&mut t, NOW + 30),
        Resumed::PutOff { attempt: 2, .. }
    ));
    assert_eq!(since(&path), Some(NOW));
    assert_eq!(t.exit_gas_waited(NOW + 59).unwrap(), None);
    assert_eq!(t.exit_gas_waited(NOW + 60).unwrap(), Some(60));
    // Without a longest wait nothing says it has waited, however long.
    let mut patient = trader(&chain, &path);
    assert_eq!(patient.exit_gas_waited(NOW + 86_400).unwrap(), None);
    assert!(matches!(
        at(&mut patient, NOW + 45),
        Resumed::PutOff { attempt: 3, .. }
    ));
    assert_eq!(since(&path), Some(NOW));
    assert!(chain.mined().is_empty());

    // A minute after the first try it goes, at twice the base fee and the
    // tip, and the policy is as it was for whatever comes next.
    let Resumed::Finished(acted) = at(&mut t, NOW + 60) else {
        panic!("not finished")
    };
    assert_eq!(acted.outcome, Outcome::Adopt(None));
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"]
    );
    assert_eq!(t.fees.exit_cap_wei, 150 * GWEI);
    let offered: Vec<u128> = Journal::new(&path)
        .read()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            Entry::Sent {
                max_fee_per_gas, ..
            } => Some(*max_fee_per_gas),
            _ => None,
        })
        .collect();
    assert!(!offered.is_empty());
    assert!(offered.iter().all(|fee| *fee == 401 * GWEI), "{offered:?}");
    assert!(!is_open(&path));
    std::fs::remove_file(&path).unwrap();

    // A try that something else stops does not start the count anew: gas
    // going over and under the cap while the price moves cannot keep an
    // exit waiting for longer than the wait.
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.base_fee = 200 * GWEI);
    let path = temp("gas-wait-on");
    let mut t = trader(&chain, &path);
    t.fees.exit_wait = Some(60);
    act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert_eq!(since(&path), Some(NOW));
    // Gas is back; the burn lands and the swap would fail.
    chain.set(|w| {
        w.base_fee = GWEI;
        w.swaps_failing_simulation = 1;
    });
    let Resumed::PutOff { reason, .. } = at(&mut t, NOW + 20) else {
        panic!("not put off")
    };
    assert!(!over_cap(&reason), "{reason}");
    assert_eq!(since(&path), Some(NOW), "carried on the line");
    assert_eq!(t.exit_gas_waited(NOW + 59).unwrap(), None);
    // Gas is dear again 70 seconds after the first try: the swap goes.
    chain.set(|w| w.base_fee = 200 * GWEI);
    assert_eq!(t.exit_gas_waited(NOW + 70).unwrap(), Some(70));
    assert!(matches!(at(&mut t, NOW + 70), Resumed::Finished(_)));
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();

    // An exit that something else put off first waits for gas from the
    // first try gas put off.
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.swaps_failing_simulation = 1);
    let path = temp("gas-wait-later");
    let mut t = trader(&chain, &path);
    t.fees.exit_wait = Some(60);
    act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert_eq!(since(&path), None);
    chain.set(|w| w.base_fee = 200 * GWEI);
    assert!(matches!(at(&mut t, NOW + 30), Resumed::PutOff { .. }));
    assert_eq!(since(&path), Some(NOW + 30));
    assert_eq!(t.exit_gas_waited(NOW + 89).unwrap(), None);
    assert!(matches!(at(&mut t, NOW + 90), Resumed::Finished(_)));
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();

    // The exit-all that takes the place of an exit gas had put off counts
    // from that exit's first such try, not from its own.
    let chain = Chain::fallen(1_460);
    chain.set(|w| w.base_fee = 200 * GWEI);
    let path = temp("gas-wait-exit-all");
    let mut t = trader(&chain, &path);
    t.fees.exit_wait = Some(60);
    act_close(&mut t, &engines_close(1_260), &State::Running).unwrap_err();
    assert!(matches!(at(&mut t, NOW + 10), Resumed::PutOff { .. }));
    assert!(t.supersede("run/exit-all/9").unwrap());
    let exiting = State::Exiting("x".into());
    let refusal = t
        .exit_all(
            "run/exit-all/9",
            "run",
            true,
            &exiting,
            NOW + 20,
            &mut signer(),
            &mut || {},
        )
        .unwrap()
        .unwrap_err();
    assert!(
        matches!(&refusal, Refusal::PutOff { attempt: 1, reason } if over_cap(reason)),
        "{refusal:?}"
    );
    assert_eq!(since(&path), Some(NOW), "handed on by the exit it replaced");
    assert_eq!(t.exit_gas_waited(NOW + 59).unwrap(), None);
    let done = t
        .resume(&exiting, NOW + 60, &mut signer(), &mut || {}, 2)
        .unwrap();
    assert!(matches!(done, Resumed::Finished(_)), "{done:?}");
    assert_eq!(
        chain.mined(),
        ["decrease", "collect", "burn", "approve", "swap"]
    );
    assert!(!is_open(&path));
    std::fs::remove_file(path).unwrap();
}
