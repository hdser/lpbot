//! The three exit paths on a local fork of mainnet (`docs/PLAN.md`, M6;
//! `docs/DESIGN.md`, "Risk"): automatic, operator and watchdog, each taking
//! a real position out of the deployed position manager. Ignored by
//! default: it needs an Anvil fork with chain id 31337, such as
//!
//!   anvil --fork-url http://127.0.0.1:18565 --port 18567 --chain-id 31337
//!   LPBOT_FORK_RPC=http://127.0.0.1:18567 cargo test -p lpbot-exec --test exits -- --ignored
//!
//! Anvil's development account #0 stands in for the Safe and holds the
//! positions; #1 is the watchdog's own account, which the holder approves
//! on the position manager (on the Safe, the watchdog's role does that);
//! #2 is the trader's heartbeat key. All three keys are public.

use alloy_primitives::{address, Address, Bytes, U256};
use lpbot_core::{Step, StepRecord};
use lpbot_exec::journal::Journal;
use lpbot_exec::reconcile;
use lpbot_exec::submit::{FeePolicy, Node, RpcNode};
use lpbot_exec::trader::{
    automatic_exit, Contracts, Custody, Limits, PoolInfo, Refusal, Trader, LOCAL_CHAIN_ID,
};
use lpbot_exec::watchdog::{Due, Guard, Heard, Heartbeat, Puller, WatchdogCustody};
use lpbot_risk::checks::ActionLog;
use lpbot_risk::pause::{PauseFlag, State};
use lpbot_risk::LossLimit;
use lpbot_signer::{Eip1559Tx, Key};

const POSITION_MANAGER: Address = address!("C36442b4a4522E871399CD717aBDD847Ab11FE88");
const ROUTER: Address = address!("E592427A0AEce92De3Edee1F18E0157C05861564");
const MULTISEND_CALL_ONLY: Address = address!("9641d764fc13c8B624c04430C7356C1C7C8102e2");
const POOL: Address = address!("88e6A0c2dDD26FEEb64F039a2c41296FcB3f5640");
const USDC: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const WETH: Address = address!("C02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2");
/// Anvil's development keys #0, #1 and #2: public test keys.
const HOLDER_KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const WATCHDOG_KEY: &str = "59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d";
const HEARTBEAT_KEY: &str = "5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a";
const ONE_ETH: u128 = 1_000_000_000_000_000_000;

fn key(secret: &str) -> Key {
    Key::from_secret(&hex::decode(secret).unwrap()).unwrap()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn fees() -> FeePolicy {
    FeePolicy {
        priority_wei: 1_000_000_000,
        cap_wei: 500_000_000_000,
        exit_cap_wei: 500_000_000_000,
        exit_wait: None,
        bump_ppm: 125_000,
        wait_blocks: 2,
        gas_margin_ppm: 300_000,
    }
}

/// Sends one plain transaction from `from` and waits for it.
fn send(node: &RpcNode<'_>, from: &Key, chain_id: u64, to: Address, value: U256, data: Vec<u8>) {
    let tx = Eip1559Tx {
        chain_id,
        nonce: node.next_nonce(from.address()).unwrap(),
        max_priority_fee_per_gas: 1_000_000_000,
        max_fee_per_gas: 500_000_000_000,
        gas_limit: 200_000,
        to,
        value,
        data: Bytes::from(data),
    };
    let hash = node.send_raw(&from.sign(&tx).unwrap().raw).unwrap();
    for _ in 0..50 {
        if let Some((_, ok)) = node.receipt(hash).unwrap() {
            assert!(ok, "{hash} reverted");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{hash} did not land");
}

fn call_data(sig: &str, args: &[U256]) -> Vec<u8> {
    let mut data = lpbot_exec::abi::selector(sig).to_vec();
    for a in args {
        data.extend_from_slice(&a.to_be_bytes::<32>());
    }
    data
}

fn word(a: Address) -> U256 {
    U256::from_be_slice(a.as_slice())
}

/// The engine's entry: one WETH in a range just below the price (WETH is
/// token1, so the range holds WETH only).
fn entry(trader: &Trader<'_>) -> Vec<StepRecord> {
    let market = trader.market().unwrap();
    let upper = market.tick.div_euclid(10) * 10 - 10;
    vec![StepRecord {
        block: 1,
        time: 1,
        campaign: 1,
        action: "open".into(),
        sqrt_price_x96: market.sqrt_price_x96,
        step: Step::Mint {
            tick_lower: upper - 600,
            tick_upper: upper,
            liquidity: 1,
            amount0: U256::ZERO,
            amount1: U256::from(ONE_ETH),
        },
    }]
}

fn enter(trader: &mut Trader<'_>, id: &str, holder: &Key) -> reconcile::Position {
    let mut sign = |tx: &Eip1559Tx| holder.sign(tx).map_err(anyhow::Error::from);
    let mut wait = || std::thread::sleep(std::time::Duration::from_millis(200));
    let records = entry(trader);
    let acted = trader
        .act(
            id,
            "run",
            "open",
            &records,
            &State::Running,
            now(),
            &mut sign,
            &mut wait,
        )
        .unwrap()
        .unwrap();
    let reconcile::Outcome::Adopt(Some(position)) = acted.outcome else {
        panic!("entry {id} not adopted: {:?}", acted.outcome)
    };
    position
}

#[test]
#[ignore = "needs an Anvil fork of mainnet with --chain-id 31337: LPBOT_FORK_RPC"]
fn the_three_exit_paths_each_take_the_position_out() {
    let url = std::env::var("LPBOT_FORK_RPC").expect("LPBOT_FORK_RPC");
    let client = lpbot_chain::RpcClient::new(url);
    let chain_id = {
        let id = client.call("eth_chainId", serde_json::json!([])).unwrap();
        u64::from_str_radix(id.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
    };
    assert_eq!(
        chain_id, LOCAL_CHAIN_ID,
        "start anvil with --chain-id 31337"
    );
    let node = RpcNode { client: &client };
    let holder = key(HOLDER_KEY);
    let me = holder.address();
    let dir = std::env::temp_dir().join(format!("lpbot-exits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut trader = Trader {
        node: &node,
        chain_id,
        custody: Custody::TestAccount { account: me },
        contracts: Contracts {
            position_manager: POSITION_MANAGER,
            router: ROUTER,
            multisend: MULTISEND_CALL_ONLY,
        },
        pool: PoolInfo {
            address: POOL,
            token0: USDC,
            token1: WETH,
            fee: 500,
            tick_spacing: 10,
            zero_first: Vec::new(),
        },
        limits: Limits {
            min_width_ticks: 60,
            slippage_ppm: 3_000,
            max_slippage_ppm: 10_000,
            price_limit_ppm: 10_000,
            max_swap_impact_ppm: 10_000,
            exit_max_swap_impact_ppm: 50_000,
            max_actions_per_day: 20,
            exit_slippage_ppm: 3_000,
            max_price_gap_ppm: 10_000,
            exit_max_deviation_ppm: 30_000,
        },
        fees: fees(),
        gas_cap: 500_000_000_000,
        journal: Journal::new(dir.join("journal.jsonl")),
        actions: ActionLog::new(),
        watch: lpbot_exec::trader::PriceWatch::default(),
        outside: lpbot_exec::trader::Outside::default(),
    };
    trader.check_custody().unwrap();
    let mut sign = |tx: &Eip1559Tx| holder.sign(tx).map_err(anyhow::Error::from);
    let mut wait = || std::thread::sleep(std::time::Duration::from_millis(200));
    // 3 WETH to work with; WETH is the value token (token1).
    send(
        &node,
        &holder,
        chain_id,
        WETH,
        U256::from(3 * ONE_ETH),
        lpbot_exec::abi::selector("deposit()").to_vec(),
    );

    // 1. Automatic: the loss limit is breached, every position comes out.
    let limit = LossLimit::new(10.0).unwrap();
    enter(&mut trader, "a1", &holder);
    let start = trader.value(false).unwrap();
    assert!(
        start >= U256::from(2_990_000_000_000_000_000u128),
        "{start}"
    );
    assert_eq!(
        automatic_exit(&limit, start, trader.value(false).unwrap()),
        None
    );
    // Half the holder's value leaves it (a stand-in for a fall in price).
    send(
        &node,
        &holder,
        chain_id,
        WETH,
        U256::ZERO,
        call_data(
            "transfer(address,uint256)",
            &[
                word(Address::repeat_byte(0xd0)),
                U256::from(3 * ONE_ETH / 2),
            ],
        ),
    );
    let after = trader.value(false).unwrap();
    let why = automatic_exit(&limit, start, after).expect("the loss limit is breached");
    println!("automatic: {why}");
    let weth_before = reconcile::balance(&node, WETH, me).unwrap();
    let out = trader
        .exit_all(
            "a-exit",
            "run",
            false,
            &State::Exiting(why),
            now(),
            &mut sign,
            &mut wait,
        )
        .unwrap()
        .unwrap();
    assert_eq!(out.outcome, reconcile::Outcome::Adopt(None));
    assert!(trader.book().unwrap().position.is_none());
    let back = reconcile::balance(&node, WETH, me).unwrap() - weth_before;
    assert!(
        back > U256::from(ONE_ETH - ONE_ETH / 1_000),
        "the WETH back: {back}"
    );
    println!("automatic: position out, {back} wei of WETH back");

    // 2. Operator: `lpbot exit-all` sets the flag; entries are held and the
    // position comes out.
    enter(&mut trader, "o1", &holder);
    let flag = PauseFlag::new(dir.join("pause.json"));
    flag.set(true, "fork test", "owner", now()).unwrap();
    let state = flag.state();
    assert!(matches!(state, State::Exiting(_)), "{state:?}");
    let refused = trader
        .act(
            "o2",
            "run",
            "open",
            &entry(&trader),
            &state,
            now(),
            &mut sign,
            &mut wait,
        )
        .unwrap();
    assert!(
        matches!(refused, Err(Refusal::Check(ref why)) if why.contains("pause")),
        "{refused:?}"
    );
    let out = trader
        .exit_all("o-exit", "run", false, &state, now(), &mut sign, &mut wait)
        .unwrap()
        .unwrap();
    assert_eq!(out.outcome, reconcile::Outcome::Adopt(None));
    assert!(trader.book().unwrap().position.is_none());
    flag.clear().unwrap();
    println!("operator: entry held, position out");

    // 3. Watchdog: the trader beats, goes silent, and after the grace time
    // the watchdog takes the position out with its own key.
    let position = enter(&mut trader, "w1", &holder);
    let watchdog = key(WATCHDOG_KEY);
    send(
        &node,
        &holder,
        chain_id,
        POSITION_MANAGER,
        U256::ZERO,
        call_data(
            "setApprovalForAll(address,bool)",
            &[word(watchdog.address()), U256::from(1u8)],
        ),
    );
    let beats = key(HEARTBEAT_KEY);
    let guard = Guard {
        chain_id,
        holder: me,
        trader: beats.address(),
        max_skew: 120,
        grace: 1_800,
    };
    let started = now();
    let mut heard = Heard::default();
    for (counter, at) in [(1u64, started + 1), (2, started + 60)] {
        let beat = Heartbeat {
            chain_id,
            holder: me,
            time: at,
            counter,
        }
        .sign(&beats)
        .unwrap();
        guard.accept(&mut heard, &beat, at, started).unwrap();
    }
    let since = started + 60;
    assert!(matches!(
        guard.due(&heard, started, since + 1_799),
        Due::Wait { .. }
    ));
    assert_eq!(
        guard.due(&heard, started, since + 1_800),
        Due::Pull {
            since,
            silent_for: 1_800
        }
    );
    let puller = Puller {
        node: &node,
        chain_id,
        custody: WatchdogCustody::Direct { holder: me },
        sender: watchdog.address(),
        position_manager: POSITION_MANAGER,
        slippage_ppm: 10_000,
        fees: fees(),
        journal: Journal::new(dir.join("watchdog.jsonl")),
    };
    assert_eq!(puller.open_positions().unwrap().len(), 1);
    let weth_before = reconcile::balance(&node, WETH, me).unwrap();
    let watchdog_weth = reconcile::balance(&node, WETH, watchdog.address()).unwrap();
    let mut watchdog_sign = |tx: &Eip1559Tx| watchdog.sign(tx).map_err(anyhow::Error::from);
    let pulled = puller
        .pull(since, now(), &mut watchdog_sign, &mut wait)
        .unwrap();
    assert!(pulled.complete(), "{pulled:?}");
    assert_eq!(pulled.done.len(), 1);
    assert_eq!(pulled.done[0].0, position.token_id);
    heard.pulled_for = Some(since);
    assert_eq!(
        guard.due(&heard, started, since + 1_900),
        Due::Pulled { since }
    );
    assert!(puller.open_positions().unwrap().is_empty());
    let left = reconcile::read_position(&node, POSITION_MANAGER, me, position.token_id).unwrap();
    assert_eq!(
        (left.liquidity, left.owed0, left.owed1),
        (0, 0, 0),
        "nothing left in it"
    );
    let back = reconcile::balance(&node, WETH, me).unwrap() - weth_before;
    assert!(
        back > U256::from(ONE_ETH - ONE_ETH / 1_000),
        "the WETH back to the holder: {back}"
    );
    assert_eq!(
        reconcile::balance(&node, WETH, watchdog.address()).unwrap(),
        watchdog_weth,
        "nothing to the watchdog"
    );
    // The NFT stays with the holder: the watchdog decreased and collected,
    // nothing else.
    assert_eq!(
        reconcile::tokens_of(&node, POSITION_MANAGER, me)
            .unwrap()
            .last(),
        Some(&position.token_id)
    );
    println!(
        "watchdog: silent {} s, position {} out in {} transaction(s), {back} wei of WETH to the \
         holder",
        1_800,
        position.token_id,
        pulled.done[0].1.len()
    );
    let _ = std::fs::remove_dir_all(dir);
}
