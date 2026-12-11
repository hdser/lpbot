//! Exits held to the pool as it is when they are sent, and tried again
//! when they fail, on a local fork of mainnet (`docs/AUDIT.md`, F7 and
//! action 16; `docs/DESIGN.md`, "Execution"). Ignored by default: it needs
//! an Anvil fork of the local node with chain id 31337, such as
//!
//!   anvil --fork-url http://127.0.0.1:18545 --port 18569 --chain-id 31337
//!   LPBOT_FORK_RPC=http://127.0.0.1:18569 cargo test -p lpbot-exec --test exit_bounds -- --ignored --test-threads 1 --nocapture
//!
//! The run is counted in USDC, as the forward rules are. Anvil's account
//! #0 stands in for the Safe: it buys USDC with 2 WETH, and the trader
//! places up to 2,000 USDC in a range 60 ticks wide just above the price
//! (USDC is token0, so a range above the price holds USDC only). Account
//! #1, given ether by the fork, is the market: it sells WETH into the pool
//! and into the pair's other pool until both stand a little past the
//! range, which leaves the position wholly in WETH. That is where the
//! engine decides its close. Then the traded pool alone is pushed 2%
//! further, and the close, decided at the old price, is carried out.
//!
//! Each test takes a snapshot of the fork and puts it back, and they take
//! turns, so they may run in any order; the keys are Anvil's public ones.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use alloy_primitives::{address, Address, Bytes, B256, U256};
use lpbot_core::{Step, StepRecord};
use lpbot_exec::calls::{approve, exact_input_single, ExactInputSingleParams};
use lpbot_exec::journal::{open_action, Entry, Journal};
use lpbot_exec::planner::less_slippage;
use lpbot_exec::reconcile;
use lpbot_exec::submit::{FeePolicy, Landed, Node, RpcNode};
use lpbot_exec::trader::{
    convert, exit_quote, Acted, Contracts, Custody, Limits, Market, Outside, PoolInfo, PriceWatch,
    Refusal, Resumed, Trader, LOCAL_CHAIN_ID,
};
use lpbot_risk::checks::ActionLog;
use lpbot_risk::pause::State;
use lpbot_signer::{Eip1559Tx, Key, SignedTx};
use lpbot_venues::uniswap_v3::liquidity_amounts::get_amounts_for_liquidity;
use lpbot_venues::uniswap_v3::tick_math::get_sqrt_ratio_at_tick;
use serde_json::{json, Value};

const POSITION_MANAGER: Address = address!("C36442b4a4522E871399CD717aBDD847Ab11FE88");
const ROUTER: Address = address!("E592427A0AEce92De3Edee1F18E0157C05861564");
const MULTISEND_CALL_ONLY: Address = address!("9641d764fc13c8B624c04430C7356C1C7C8102e2");
const FACTORY: Address = address!("1F98431c8aD98523631AE4a59f267346ea31F984");
const USDC: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const WETH: Address = address!("C02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2");
/// Anvil's development keys #0 and #1: public test keys.
const HOLDER_KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const MARKET_KEY: &str = "59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d";
const ONE_ETH: u128 = 1_000_000_000_000_000_000;
/// How far the traded pool moves between the engine's decision and the
/// close being sent: 200 ticks, 2%.
const MOVE_TICKS: i32 = 200;

/// The tests take turns on the one fork.
static TURN: Mutex<()> = Mutex::new(());

/// The fork, as it was when the test began: put back when the test ends,
/// however it ends.
struct Fork {
    client: lpbot_chain::RpcClient,
    snapshot: Value,
    _turn: MutexGuard<'static, ()>,
}

impl Fork {
    fn start() -> Self {
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let url = std::env::var("LPBOT_FORK_RPC").expect("LPBOT_FORK_RPC");
        let client = lpbot_chain::RpcClient::new(url);
        let id = client.call("eth_chainId", json!([])).unwrap();
        let chain_id =
            u64::from_str_radix(id.as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
        assert_eq!(
            chain_id, LOCAL_CHAIN_ID,
            "start anvil with --chain-id 31337"
        );
        let snapshot = client.call("evm_snapshot", json!([])).unwrap();
        Self {
            client,
            snapshot,
            _turn: turn,
        }
    }
}

impl Drop for Fork {
    fn drop(&mut self) {
        let _ = self.client.call("evm_revert", json!([self.snapshot]));
    }
}

fn key(secret: &str) -> Key {
    Key::from_secret(&hex::decode(secret).unwrap()).unwrap()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn temp(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "lpbot-exit-bounds-{label}-{}.jsonl",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    path
}

fn word(a: Address) -> U256 {
    U256::from_be_slice(a.as_slice())
}

fn call_data(signature: &str, args: &[U256]) -> Vec<u8> {
    let mut data = lpbot_exec::abi::selector(signature).to_vec();
    for a in args {
        data.extend_from_slice(&a.to_be_bytes::<32>());
    }
    data
}

/// Sends one plain transaction from `from` and waits for it to succeed.
fn send(node: &RpcNode<'_>, from: &Key, to: Address, value: U256, data: Vec<u8>, gas: u64) {
    let tx = Eip1559Tx {
        chain_id: LOCAL_CHAIN_ID,
        nonce: node.next_nonce(from.address()).unwrap(),
        max_priority_fee_per_gas: 1_000_000_000,
        max_fee_per_gas: 500_000_000_000,
        gas_limit: gas,
        to,
        value,
        data: Bytes::from(data),
    };
    let hash = node.send_raw(&from.sign(&tx).unwrap().raw).unwrap();
    for _ in 0..100 {
        if let Some((_, ok)) = node.receipt(hash).unwrap() {
            assert!(ok, "{hash} reverted");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{hash} did not land");
}

/// The pair's pool with this fee, from the factory.
fn pool_of(node: &RpcNode<'_>, fee: u32) -> Address {
    let answer = node
        .call(
            Address::ZERO,
            FACTORY,
            &call_data(
                "getPool(address,address,uint24)",
                &[word(USDC), word(WETH), U256::from(fee)],
            ),
        )
        .unwrap();
    let pool = Address::from_slice(&answer[12..32]);
    assert_ne!(pool, Address::ZERO, "no USDC/WETH pool with a fee of {fee}");
    pool
}

/// Wraps `amount` of the account's ether and lets the router take its
/// WETH.
fn wrap(node: &RpcNode<'_>, who: &Key, amount: U256) {
    send(
        node,
        who,
        WETH,
        amount,
        lpbot_exec::abi::selector("deposit()").to_vec(),
        100_000,
    );
    let allow = approve(WETH, ROUTER, U256::MAX);
    send(node, who, allow.to, U256::ZERO, allow.data, 100_000);
}

/// Sells up to `amount_in` WETH of `who`'s for USDC through the pool with
/// `fee`, the USDC paid to `to`, stopping at `limit` when one is given:
/// the price of WETH in USDC falls, which in the pool's terms (WETH a
/// USDC) is the tick going up.
fn sell_weth(
    node: &RpcNode<'_>,
    who: &Key,
    to: Address,
    fee: u32,
    amount_in: U256,
    limit: Option<U256>,
) {
    let call = exact_input_single(
        ROUTER,
        &ExactInputSingleParams {
            token_in: WETH,
            token_out: USDC,
            fee,
            recipient: to,
            deadline: U256::from(u64::MAX / 2),
            amount_in,
            amount_out_minimum: U256::ZERO,
            sqrt_price_limit_x96: limit.unwrap_or(U256::ZERO),
        },
    )
    .unwrap();
    send(node, who, call.to, U256::ZERO, call.data, 15_000_000);
}

/// Where the market's USDC goes: it is there to move the price, and what
/// it is paid is thrown away.
const NOWHERE: Address = address!("000000000000000000000000000000000000dEaD");

/// The market: sells WETH into the pool with `fee` until its price stands
/// on `tick`.
fn push_up(node: &RpcNode<'_>, market: &Key, fee: u32, tick: i32) {
    sell_weth(
        node,
        market,
        NOWHERE,
        fee,
        U256::from(100_000 * ONE_ETH),
        Some(get_sqrt_ratio_at_tick(tick).unwrap()),
    );
}

fn usdc(node: &RpcNode<'_>, who: Address) -> U256 {
    reconcile::balance(node, USDC, who).unwrap()
}

fn weth(node: &RpcNode<'_>, who: Address) -> U256 {
    reconcile::balance(node, WETH, who).unwrap()
}

/// The gas the transactions of one action used, from their receipts.
fn gas_used(client: &lpbot_chain::RpcClient, landed: &[Landed]) -> u128 {
    landed
        .iter()
        .map(|l| {
            let receipt = client
                .call("eth_getTransactionReceipt", json!([l.hash]))
                .unwrap();
            let text = receipt["gasUsed"].as_str().expect("gasUsed");
            u128::from_str_radix(text.trim_start_matches("0x"), 16).unwrap()
        })
        .sum()
}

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

/// The trader on the pair's pool with `fee`, held against its own five
/// minute average and against the pair's pool with `twin_fee`.
fn trader<'a>(
    node: &'a dyn Node,
    pools: &RpcNode<'_>,
    holder: Address,
    fee: u32,
    twin_fee: u32,
    journal: &Path,
) -> Trader<'a> {
    let mut trader = Trader {
        node,
        chain_id: LOCAL_CHAIN_ID,
        custody: Custody::TestAccount { account: holder },
        contracts: Contracts {
            position_manager: POSITION_MANAGER,
            router: ROUTER,
            multisend: MULTISEND_CALL_ONLY,
        },
        pool: PoolInfo {
            address: pool_of(pools, fee),
            token0: USDC,
            token1: WETH,
            fee,
            tick_spacing: if fee == 500 { 10 } else { 60 },
            zero_first: Vec::new(),
        },
        limits: limits(),
        fees: FeePolicy {
            priority_wei: 1_000_000_000,
            cap_wei: 500_000_000_000,
            exit_cap_wei: 500_000_000_000,
            exit_wait: None,
            bump_ppm: 125_000,
            wait_blocks: 2,
            gas_margin_ppm: 300_000,
        },
        gas_cap: 500_000_000_000,
        journal: Journal::new(journal),
        actions: ActionLog::new(),
        watch: PriceWatch {
            average_seconds: Some(300),
            twin_pool: Some(pool_of(pools, twin_fee)),
        },
        outside: Outside::default(),
    };
    leave_out_a_missing_average(&mut trader);
    trader
}

/// A pool whose oracle keeps less than five minutes of history is held
/// against its twin alone, as `--price-average-window 0s` would have it:
/// an entry would wait for an average that cannot be read.
fn leave_out_a_missing_average(trader: &mut Trader<'_>) {
    let references = trader.references().unwrap();
    if let Some(why) = &references.average_missing {
        println!(
            "the {} pool gives no five minute average ({why}): left out",
            trader.pool.fee
        );
        trader.watch.average_seconds = None;
    }
}

fn signer(key: &Key) -> impl FnMut(&Eip1559Tx) -> anyhow::Result<SignedTx> + '_ {
    move |tx: &Eip1559Tx| key.sign(tx).map_err(anyhow::Error::from)
}

fn pause() {
    std::thread::sleep(std::time::Duration::from_millis(200));
}

/// What the engine decided, and where.
struct Decided {
    lower: i32,
    upper: i32,
    /// The pool when the engine decided its close: the range behind it.
    market: Market,
    /// The WETH the engine's burn gave.
    weth: U256,
    /// The engine's close: the burn, and that WETH sold at the price it
    /// decided on, less the pool's fee.
    close: Vec<StepRecord>,
    /// The gas the entry used.
    entry_gas: u128,
}

/// The entry and the fall: the holder buys USDC, the trader enters with
/// it just above the price, and the market sells WETH into both pools of
/// the pair until they stand 60 ticks past the range. Returns the close
/// the engine decides there.
fn enter_and_fall(
    fork: &Fork,
    node: &RpcNode<'_>,
    trader: &mut Trader<'_>,
    holder: &Key,
    market: &Key,
    twin_fee: u32,
) -> Decided {
    let me = holder.address();
    let fee = trader.pool.fee;
    let spacing = trader.pool.tick_spacing;
    // The market has ether to sell, and the holder its USDC.
    fork.client
        .call(
            "anvil_setBalance",
            json!([
                market.address(),
                format!("0x{:x}", U256::from(200_000 * ONE_ETH))
            ]),
        )
        .unwrap();
    wrap(node, market, U256::from(150_000 * ONE_ETH));
    wrap(node, holder, U256::from(2 * ONE_ETH));
    // Everything it has of WETH, whatever the account held on mainnet.
    sell_weth(node, holder, me, fee, weth(node, me), None);
    assert!(
        weth(node, me).is_zero(),
        "the holder starts with USDC alone"
    );
    let bought = usdc(node, me);
    assert!(!bought.is_zero());

    // The engine's entry: up to 2,000 USDC in 60 ticks above the price.
    // The holder's own swap wrote the pool's newest observation: a pool
    // that keeps few may no longer give its average.
    leave_out_a_missing_average(trader);
    let start = trader.market().unwrap();
    let lower = (start.tick.div_euclid(spacing) + 2) * spacing;
    let upper = lower + 60;
    let record = |action: &str, at: &Market, step: Step| StepRecord {
        block: 1,
        time: 1,
        campaign: 1,
        action: action.into(),
        sqrt_price_x96: at.sqrt_price_x96,
        step,
    };
    let entry = [record(
        "open",
        &start,
        Step::Mint {
            tick_lower: lower,
            tick_upper: upper,
            liquidity: 1,
            amount0: U256::from(2_000_000_000u64),
            amount1: U256::ZERO,
        },
    )];
    let acted = trader
        .act(
            "entry",
            "run",
            "open",
            &entry,
            &State::Running,
            now(),
            &mut signer(holder),
            &mut pause,
        )
        .unwrap()
        .expect("the entry is made");
    let reconcile::Outcome::Adopt(Some(position)) = acted.outcome else {
        panic!("the entry was not adopted: {:?}", acted.outcome)
    };
    assert_eq!((position.tick_lower, position.tick_upper), (lower, upper));
    let entry_gas = gas_used(&fork.client, &acted.landed);

    // The fall: both pools to 60 ticks past the range.
    let decided_tick = upper + 60;
    push_up(node, market, fee, decided_tick);
    push_up(node, market, twin_fee, decided_tick);
    let decided = trader.market().unwrap();
    assert_eq!(
        decided.tick, decided_tick,
        "the pool stands where it was pushed"
    );
    let (none, all_weth) = get_amounts_for_liquidity(
        decided.sqrt_price_x96,
        get_sqrt_ratio_at_tick(lower).unwrap(),
        get_sqrt_ratio_at_tick(upper).unwrap(),
        position.liquidity,
    )
    .unwrap();
    assert!(none.is_zero() && !all_weth.is_zero(), "wholly in WETH");
    let close = vec![
        record(
            "close",
            &decided,
            Step::Burn {
                tick_lower: lower,
                tick_upper: upper,
                liquidity: position.liquidity,
                amount0: U256::ZERO,
                amount1: all_weth,
                fees0: U256::ZERO,
                fees1: U256::ZERO,
            },
        ),
        record(
            "close",
            &decided,
            Step::Swap {
                zero_for_one: false,
                amount_in: all_weth,
                amount_out: exit_quote(all_weth, false, decided.sqrt_price_x96, fee).unwrap(),
            },
        ),
    ];
    Decided {
        lower,
        upper,
        market: decided,
        weth: all_weth,
        close,
        entry_gas,
    }
}

fn sold(acted: &Acted) -> U256 {
    acted
        .live
        .iter()
        .find_map(|r| match r.step {
            Step::Swap { amount_in, .. } => Some(amount_in),
            _ => None,
        })
        .expect("the exit sold")
}

/// What an exit that sold `amount` of WETH for `got` USDC is held against:
/// the pool as it stood when it was sent (`sent_at`), and the price the
/// engine decided on (`decided`).
fn check_sale(fee: u32, amount: U256, got: U256, sent_at: &Market, decided: &Market) {
    // At least the amount at the price when it was sent, less the pool's
    // fee, less the tolerance; and no more than that price gives.
    let quote = exit_quote(amount, false, sent_at.sqrt_price_x96, fee).unwrap();
    let minimum = less_slippage(quote, limits().exit_slippage_ppm).unwrap();
    assert!(got >= minimum, "got {got}, under the minimum {minimum}");
    assert!(
        got <= convert(amount, false, sent_at.sqrt_price_x96).unwrap(),
        "got {got}, more than the price when it was sent gives"
    );
    // The bound it had before: the engine's rate less the tolerance. The
    // pool, 2% on, could not give that.
    let at_decision = exit_quote(amount, false, decided.sqrt_price_x96, fee).unwrap();
    let old_minimum = less_slippage(at_decision, limits().slippage_ppm).unwrap();
    assert!(
        got < old_minimum,
        "got {got}: the engine's rate less the tolerance ({old_minimum}) could have been met, \
         so the price did not move as the test means it to"
    );
    println!(
        "sold {amount} wei of WETH for {got} USDC units: {} ppm under the engine's own amount, \
         {} ppm under the price when it was sent",
        (at_decision - got) * U256::from(1_000_000u32) / at_decision,
        (convert(amount, false, sent_at.sqrt_price_x96).unwrap() - got) * U256::from(1_000_000u32)
            / convert(amount, false, sent_at.sqrt_price_x96).unwrap()
    );
}

/// The audit's case: the price moves 2% against the position between the
/// engine's decision and the close being sent, and the close sells at the
/// new price.
#[test]
#[ignore = "needs an Anvil fork of mainnet with --chain-id 31337: LPBOT_FORK_RPC"]
fn a_close_decided_before_a_two_percent_move_sells_at_the_price_when_it_is_sent() {
    let fork = Fork::start();
    let node = RpcNode {
        client: &fork.client,
    };
    let (holder, market) = (key(HOLDER_KEY), key(MARKET_KEY));
    let me = holder.address();
    let journal = temp("moved");
    let mut trader = trader(&node, &node, me, 500, 3_000, &journal);
    let decided = enter_and_fall(&fork, &node, &mut trader, &holder, &market, 3_000);

    // The traded pool goes on alone: 2% further against the position.
    push_up(&node, &market, 500, decided.market.tick + MOVE_TICKS);
    let sent_at = trader.market().unwrap();
    assert_eq!(sent_at.tick, decided.market.tick + MOVE_TICKS);
    let references = trader.references().unwrap();
    println!(
        "decided at tick {}, sent at tick {}; the pair's other pool at {:?}, the pool's own \
         average at {:?}",
        decided.market.tick, sent_at.tick, references.twin_tick, references.average_tick
    );

    let usdc_before = usdc(&node, me);
    let acted = trader
        .act(
            "close",
            "run",
            "close",
            &decided.close,
            &State::Running,
            now(),
            &mut signer(&holder),
            &mut pause,
        )
        .unwrap()
        .expect("the close is carried out at the price now");
    assert_eq!(acted.outcome, reconcile::Outcome::Adopt(None));
    assert!(trader.book().unwrap().position.is_none());
    assert!(weth(&node, me).is_zero(), "all the WETH sold");
    let amount = sold(&acted);
    assert!(
        amount >= decided.weth,
        "what the burn gave, and the fees the range earned as the price went through it"
    );
    let got = usdc(&node, me) - usdc_before;
    check_sale(500, amount, got, &sent_at, &decided.market);
    assert_eq!(open_action(&Journal::new(&journal).read().unwrap()), None);
    println!(
        "gas, test account (no Safe, no roles modifier): the open [{}, {}) used {} with its \
         approval; the close used {} in {} transaction(s), its swap and the swap's approval \
         included (the engine counts 450,000, and 300,000 with 180,000 for the swap)",
        decided.lower,
        decided.upper,
        decided.entry_gas,
        gas_used(&fork.client, &acted.landed),
        acted.landed.len()
    );
    let _ = std::fs::remove_file(&journal);
}

/// The node as the executor sees it, with the first simulation of a call
/// to the router failing: a swap that would not go through at the first
/// try.
struct RouterFailsOnce<'a> {
    inner: &'a RpcNode<'a>,
    left: std::cell::Cell<u32>,
}

impl Node for RouterFailsOnce<'_> {
    fn next_nonce(&self, a: Address) -> anyhow::Result<u64> {
        self.inner.next_nonce(a)
    }
    fn base_fee(&self) -> anyhow::Result<u128> {
        self.inner.base_fee()
    }
    fn block_number(&self) -> anyhow::Result<u64> {
        self.inner.block_number()
    }
    fn send_raw(&self, raw: &[u8]) -> anyhow::Result<B256> {
        self.inner.send_raw(raw)
    }
    fn receipt(&self, hash: B256) -> anyhow::Result<Option<(u64, bool)>> {
        self.inner.receipt(hash)
    }
    fn transaction_known(&self, hash: B256) -> anyhow::Result<bool> {
        self.inner.transaction_known(hash)
    }
    fn mined_nonce(&self, a: Address) -> anyhow::Result<u64> {
        self.inner.mined_nonce(a)
    }
    fn estimate_gas(&self, from: Address, to: Address, data: &[u8]) -> anyhow::Result<u64> {
        if to == ROUTER && self.left.get() > 0 {
            self.left.set(self.left.get() - 1);
            anyhow::bail!("execution reverted: Too little received (forced by the test)");
        }
        self.inner.estimate_gas(from, to, data)
    }
    fn call(&self, from: Address, to: Address, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.inner.call(from, to, data)
    }
}

/// The same close with its first try forced to fail at the swap: the exit
/// stays open in the journal, the liquidity out and the WETH unsold, and
/// the next step, by a trader started anew on the same journal, sells it.
/// Nothing that landed is sent again.
#[test]
#[ignore = "needs an Anvil fork of mainnet with --chain-id 31337: LPBOT_FORK_RPC"]
fn a_close_whose_first_try_fails_stays_open_and_sells_at_the_next_step() {
    let fork = Fork::start();
    let node = RpcNode {
        client: &fork.client,
    };
    let (holder, market) = (key(HOLDER_KEY), key(MARKET_KEY));
    let me = holder.address();
    let journal = temp("retried");
    let mut opener = trader(&node, &node, me, 500, 3_000, &journal);
    let decided = enter_and_fall(&fork, &node, &mut opener, &holder, &market, 3_000);
    push_up(&node, &market, 500, decided.market.tick + MOVE_TICKS);

    // The first try: the swap's simulation fails.
    let failing = RouterFailsOnce {
        inner: &node,
        left: std::cell::Cell::new(1),
    };
    let mut first = trader(&failing, &node, me, 500, 3_000, &journal);
    let usdc_before = usdc(&node, me);
    let refusal = first
        .act(
            "close",
            "run",
            "close",
            &decided.close,
            &State::Running,
            now(),
            &mut signer(&holder),
            &mut pause,
        )
        .unwrap()
        .expect_err("the first try is put off");
    let Refusal::PutOff { attempt, reason } = &refusal else {
        panic!("not put off: {refusal:?}")
    };
    assert_eq!(*attempt, 1);
    assert!(reason.contains("would fail"), "{reason}");
    assert!(
        first.book().unwrap().position.is_none(),
        "the liquidity is out"
    );
    let unsold = weth(&node, me);
    assert!(unsold >= decided.weth, "the WETH is held, unsold: {unsold}");
    assert_eq!(usdc(&node, me), usdc_before, "nothing was sold");
    let entries = Journal::new(&journal).read().unwrap();
    assert!(open_action(&entries).is_some(), "an exit still to do");
    assert!(
        matches!(entries.last(), Some(Entry::PutOff { attempt: 1, .. })),
        "the try is journaled: {:?}",
        entries.last()
    );
    let sent_before = entries
        .iter()
        .filter(|e| matches!(e, Entry::Sent { .. }))
        .count();

    // The next step, after a restart: the swap alone.
    let mut again = trader(&node, &node, me, 500, 3_000, &journal);
    let sent_at = again.market().unwrap();
    let resumed = again
        .resume(&State::Running, now(), &mut signer(&holder), &mut pause, 20)
        .unwrap();
    let Resumed::Finished(acted) = resumed else {
        panic!("not finished: {resumed:?}")
    };
    assert_eq!(acted.outcome, reconcile::Outcome::Adopt(None));
    assert_eq!(acted.landed.len(), 1, "the swap, and nothing sent twice");
    assert!(weth(&node, me).is_zero(), "all the WETH sold");
    assert_eq!(sold(&acted), unsold);
    let got = usdc(&node, me) - usdc_before;
    check_sale(500, unsold, got, &sent_at, &decided.market);
    let entries = Journal::new(&journal).read().unwrap();
    assert_eq!(open_action(&entries), None);
    assert_eq!(
        entries
            .iter()
            .filter(|e| matches!(e, Entry::Sent { .. }))
            .count(),
        sent_before + 1,
        "one more transaction sent: the swap"
    );
    // A third start finds nothing to do.
    assert_eq!(
        again
            .resume(&State::Running, now(), &mut signer(&holder), &mut pause, 20)
            .unwrap(),
        Resumed::Nothing
    );
    let _ = std::fs::remove_file(&journal);
}

/// `exit-all` on the 0.3% pool at the default tolerance of 0.3%. Held to
/// the price less 0.3%, as it was, the pool's own fee used the whole of it
/// and it could not sell; held to the price less the fee less 0.3%, it
/// does.
#[test]
#[ignore = "needs an Anvil fork of mainnet with --chain-id 31337: LPBOT_FORK_RPC"]
fn exit_all_sells_on_the_pool_whose_fee_is_the_whole_default_tolerance() {
    let fork = Fork::start();
    let node = RpcNode {
        client: &fork.client,
    };
    let (holder, market) = (key(HOLDER_KEY), key(MARKET_KEY));
    let me = holder.address();
    let journal = temp("exit-all");
    let mut trader = trader(&node, &node, me, 3_000, 500, &journal);
    assert_eq!(
        (trader.pool.fee, trader.limits.exit_slippage_ppm),
        (3_000, 3_000),
        "the fee is the whole tolerance"
    );
    let decided = enter_and_fall(&fork, &node, &mut trader, &holder, &market, 500);

    let sent_at = trader.market().unwrap();
    let usdc_before = usdc(&node, me);
    let acted = trader
        .exit_all(
            "exit-all",
            "run",
            true,
            &State::Exiting("the fork test".into()),
            now(),
            &mut signer(&holder),
            &mut pause,
        )
        .unwrap()
        .expect("exit-all takes the position out and sells");
    assert_eq!(acted.outcome, reconcile::Outcome::Adopt(None));
    assert!(trader.book().unwrap().position.is_none());
    assert!(weth(&node, me).is_zero(), "all the WETH sold");
    let amount = sold(&acted);
    assert!(amount >= decided.weth);
    let got = usdc(&node, me) - usdc_before;
    // The bound it has now: the price less the fee, less the tolerance.
    let quote = exit_quote(amount, false, sent_at.sqrt_price_x96, 3_000).unwrap();
    let minimum = less_slippage(quote, 3_000).unwrap();
    assert!(got >= minimum, "got {got}, under the minimum {minimum}");
    // The bound it had: the price less the tolerance alone. The pool
    // takes its 0.3% before anything else, so that could never be met.
    let at_price = convert(amount, false, sent_at.sqrt_price_x96).unwrap();
    let old_minimum = less_slippage(at_price, 3_000).unwrap();
    assert!(
        got < old_minimum,
        "got {got}: not under the old minimum {old_minimum}"
    );
    println!(
        "exit-all on the 0.3% pool: sold {amount} wei of WETH for {got} USDC units, {} ppm \
         under the price when it was sent; the old minimum was {old_minimum}, the minimum now \
         {minimum}",
        (at_price - got) * U256::from(1_000_000u32) / at_price
    );
    assert_eq!(open_action(&Journal::new(&journal).read().unwrap()), None);
    println!(
        "gas, test account, 0.3% pool: the open used {}, the exit-all {} in {} transaction(s)",
        decided.entry_gas,
        gas_used(&fork.client, &acted.landed),
        acted.landed.len()
    );
    let _ = std::fs::remove_file(&journal);
}
