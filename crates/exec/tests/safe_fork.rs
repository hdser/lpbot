//! The custody on a fork of mainnet (`docs/PLAN.md`, M4 and M5): a Safe,
//! a Roles v2.1.1 modifier as its only module, the policy that
//! `deploy/custody/policy.ts` prints applied by the Safe's owner, and then
//! everything the keeper's key must not be able to do, tried. Ignored by
//! default; it needs Node (for the policy script, its packages installed)
//! and an Anvil fork of the local node answering chain id 31337:
//!
//!   (cd deploy/custody && npm ci --ignore-scripts)
//!   anvil --fork-url http://127.0.0.1:18555 --port 18557 --chain-id 31337
//!   LPBOT_FORK_RPC=http://127.0.0.1:18557 cargo test -p lpbot-exec --test safe_fork -- --ignored --test-threads 1
//!
//! The accounts are Anvil's public development keys: the owner (#0), the
//! keeper (#1), the watchdog (#2) and an attacker (#3). Every test deploys
//! its own Safe and modifier, so they may run in any order.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use alloy_primitives::{address, Address, Bytes, B256, U256};
use lpbot_core::{Step, StepRecord};
use lpbot_exec::calls::{
    self, exec_transaction_with_role, Call, CollectParams, DecreaseParams, ExactInputSingleParams,
    MintParams, Operation,
};
use lpbot_exec::custody;
use lpbot_exec::journal::{open_action, Entry, Journal, STOPPED};
use lpbot_exec::reconcile;
use lpbot_exec::submit::{submit, FeePolicy, Node, Order, RpcNode};
use lpbot_exec::trader::{Contracts, Custody, Limits, PoolInfo, Resumed, Trader, LOCAL_CHAIN_ID};
use lpbot_risk::checks::ActionLog;
use lpbot_risk::pause::State;
use lpbot_signer::{Eip1559Tx, Key, SignedTx};
use serde_json::{json, Value};

const OWNER_KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const KEEPER_KEY: &str = "59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d";
const WATCHDOG_KEY: &str = "5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a";
const ATTACKER: Address = address!("90F79bf6EB2c4f870365E785982E1f101E93b906");

const SAFE_SINGLETON: Address = address!("41675C099F32341bf84BFc5382aF534df5C7461a");
const SAFE_PROXY_FACTORY: Address = address!("4e1DCf7AD4e460CfD30791CCC4F9c8a4f820ec67");
const SAFE_FALLBACK_HANDLER: Address = address!("fd0732Dc9E303f09fCEf3a7388Ad10A83459Ec99");
const MODULE_PROXY_FACTORY: Address = address!("000000000000aDdB49795b0f9bA5BC298cDda236");

const MANAGER: Address = address!("C36442b4a4522E871399CD717aBDD847Ab11FE88");
const ROUTER: Address = address!("E592427A0AEce92De3Edee1F18E0157C05861564");
const MULTISEND_CALL_ONLY: Address = address!("9641d764fc13c8B624c04430C7356C1C7C8102e2");
const POOL: Address = address!("88e6A0c2dDD26FEEb64F039a2c41296FcB3f5640");
const USDC: Address = address!("A0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const WETH: Address = address!("C02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2");

/// Roles v2's errors and the statuses of `ConditionViolation`.
const CONDITION_VIOLATION: [u8; 4] = [0xd0, 0xa9, 0xbf, 0x58];
const NO_MEMBERSHIP: [u8; 4] = [0xfd, 0x8e, 0x9f, 0x28];
/// `NotAuthorized(address)`: not an enabled module of the modifier at all.
const NOT_AUTHORIZED: [u8; 4] = [0x4a, 0x0b, 0xfe, 0xc1];
const DELEGATE_CALL_NOT_ALLOWED: u8 = 1;
const TARGET_ADDRESS_NOT_ALLOWED: u8 = 2;
const FUNCTION_NOT_ALLOWED: u8 = 3;
const SEND_NOT_ALLOWED: u8 = 4;
const OR_VIOLATION: u8 = 5;
const PARAMETER_NOT_ALLOWED: u8 = 7;

const ETHER: u128 = 1_000_000_000_000_000_000;

// ---------------------------------------------------------------- RPC

fn url() -> String {
    std::env::var("LPBOT_FORK_RPC").expect("LPBOT_FORK_RPC")
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// One JSON-RPC call as the node answers it, error object and its revert
/// data included (the client in `lpbot_chain` keeps the message only).
fn raw(method: &str, params: Value) -> Value {
    let url = url();
    let host = url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    let body = json!({"jsonrpc": "2.0", "id": NEXT_ID.fetch_add(1, Ordering::Relaxed), "method": method, "params": params})
        .to_string();
    let mut stream = std::net::TcpStream::connect(&host).expect("the fork answers");
    write!(
        stream,
        "POST / HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let text = String::from_utf8_lossy(&reply);
    let (head, rest) = text.split_once("\r\n\r\n").expect("an HTTP reply");
    let json_text = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        let mut out = String::new();
        let mut rest = rest;
        while let Some((size, after)) = rest.split_once("\r\n") {
            let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
            if n == 0 {
                break;
            }
            out.push_str(&after[..n]);
            rest = &after[n + 2..];
        }
        out
    } else {
        rest.to_string()
    };
    serde_json::from_str(&json_text).unwrap_or_else(|e| panic!("{method}: {e}: {json_text}"))
}

fn result(method: &str, params: Value) -> Value {
    let reply = raw(method, params);
    if let Some(error) = reply.get("error") {
        panic!("{method} failed: {error}");
    }
    reply["result"].clone()
}

fn hex0x(data: &[u8]) -> String {
    format!("0x{}", hex::encode(data))
}

fn quantity(v: &Value) -> u128 {
    u128::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().unwrap().trim_start_matches("0x")).unwrap()
}

/// What a call answers from `from`, or the revert data.
fn call(from: Address, to: Address, data: &[u8], value: U256) -> Result<Vec<u8>, Vec<u8>> {
    let reply = raw(
        "eth_call",
        json!([{"from": from, "to": to, "data": hex0x(data), "value": format!("{value:#x}")}, "latest"]),
    );
    match reply.get("error") {
        None => Ok(bytes(&reply["result"])),
        Some(error) => Err(error
            .get("data")
            .and_then(Value::as_str)
            .map(|d| hex::decode(d.trim_start_matches("0x")).unwrap_or_default())
            .unwrap_or_default()),
    }
}

/// Sends from an Anvil account (unlocked) and returns the receipt.
fn send(from: Address, to: Address, data: &[u8], value: U256) -> Value {
    let hash = result(
        "eth_sendTransaction",
        json!([{"from": from, "to": to, "data": hex0x(data), "value": format!("{value:#x}"), "gas": "0x1c9c380"}]),
    );
    for _ in 0..50 {
        let receipt = result("eth_getTransactionReceipt", json!([hash]));
        if !receipt.is_null() {
            return receipt;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{hash} did not land");
}

fn send_ok(from: Address, to: Address, data: &[u8], value: U256, what: &str) -> Value {
    let receipt = send(from, to, data, value);
    assert_eq!(receipt["status"], "0x1", "{what} reverted");
    receipt
}

fn chain_now() -> u64 {
    quantity(&result("eth_getBlockByNumber", json!(["latest", false]))["timestamp"]) as u64
}

// ---------------------------------------------------------------- ABI

/// A call argument: a word, dynamic bytes, or a dynamic array of words.
enum Arg {
    W(U256),
    A(Address),
    B(Vec<u8>),
    Words(Vec<U256>),
}

fn encode(signature: &str, args: &[Arg]) -> Vec<u8> {
    let mut out = lpbot_exec::abi::selector(signature).to_vec();
    out.extend(encode_args(args));
    out
}

fn encode_args(args: &[Arg]) -> Vec<u8> {
    let head_len = 32 * args.len();
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    let word = |v: U256| v.to_be_bytes::<32>();
    for arg in args {
        match arg {
            Arg::W(v) => head.extend(word(*v)),
            Arg::A(a) => head.extend(word(U256::from_be_slice(a.as_slice()))),
            Arg::B(data) => {
                head.extend(word(U256::from(head_len + tail.len())));
                tail.extend(word(U256::from(data.len())));
                tail.extend(data);
                tail.extend(std::iter::repeat_n(0u8, (32 - data.len() % 32) % 32));
            }
            Arg::Words(items) => {
                head.extend(word(U256::from(head_len + tail.len())));
                tail.extend(word(U256::from(items.len())));
                for item in items {
                    tail.extend(word(*item));
                }
            }
        }
    }
    head.extend(tail);
    head
}

fn address_word(a: Address) -> U256 {
    U256::from_be_slice(a.as_slice())
}

fn word_at(data: &[u8], i: usize) -> U256 {
    U256::from_be_slice(&data[i * 32..(i + 1) * 32])
}

fn address_at(data: &[u8], i: usize) -> Address {
    Address::from_slice(&data[i * 32 + 12..(i + 1) * 32])
}

fn balance(token: Address, of: Address) -> U256 {
    word_at(
        &call(
            of,
            token,
            &encode("balanceOf(address)", &[Arg::A(of)]),
            U256::ZERO,
        )
        .unwrap(),
        0,
    )
}

fn key(hex_key: &str) -> Key {
    Key::from_secret(&hex::decode(hex_key).unwrap()).unwrap()
}

// ---------------------------------------------------------------- the custody

struct Custodied {
    owner: Address,
    safe: Address,
    roles: Address,
    keeper: Address,
    watchdog: Address,
    keeper_role: B256,
    watchdog_role: B256,
    policy: Value,
}

/// The owner's Safe transaction, signed by its only owner as the sender
/// (a pre-validated signature).
fn exec_safe(owner: Address, safe: Address, to: Address, data: &[u8], what: &str) {
    let mut signature = address_word(owner).to_be_bytes::<32>().to_vec();
    signature.extend([0u8; 32]);
    signature.push(1);
    let tx = encode(
        "execTransaction(address,uint256,bytes,uint8,uint256,uint256,uint256,address,address,bytes)",
        &[
            Arg::A(to),
            Arg::W(U256::ZERO),
            Arg::B(data.to_vec()),
            Arg::W(U256::ZERO),
            Arg::W(U256::ZERO),
            Arg::W(U256::ZERO),
            Arg::W(U256::ZERO),
            Arg::A(Address::ZERO),
            Arg::A(Address::ZERO),
            Arg::B(signature),
        ],
    );
    send_ok(owner, safe, &tx, U256::ZERO, what);
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs the policy script on a policy file for this Safe.
fn policy_for(safe: Address, roles: Address, keeper: Address, watchdog: Address) -> Value {
    let dir = repo().join("deploy/custody");
    assert!(
        dir.join("node_modules/zodiac-roles-sdk").is_dir(),
        "install the policy script's packages first: (cd deploy/custody && npm ci --ignore-scripts)"
    );
    let file = std::env::temp_dir().join(format!(
        "lpbot-policy-{}-{}.json",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let config = json!({
        "chainId": 31337,
        "safe": safe, "roles": roles, "keeper": keeper, "watchdog": watchdog,
        "positionManager": MANAGER, "router": ROUTER,
        "tokens": {
            "USDC": {"address": USDC, "decimals": 6},
            "WETH": {"address": WETH, "decimals": 18},
            "USDT": {"address": "0xdAC17F958D2ee523a2206206994597C13D831ec7", "decimals": 6}
        },
        "pools": [
            {"pair": ["USDC", "WETH"], "fee": 500},
            {"pair": ["WETH", "USDT"], "fee": 3000}
        ],
        "daily": {
            "mint": {"USDC": "20000", "WETH": "3", "USDT": "1000"},
            "swap": {"USDC": "20000", "WETH": "3", "USDT": "1000"}
        }
    });
    std::fs::write(&file, config.to_string()).unwrap();
    let out = std::process::Command::new("node")
        .current_dir(&dir)
        .args([
            "--experimental-strip-types",
            "--no-warnings",
            "policy.ts",
            "--config",
        ])
        .arg(&file)
        .output()
        .expect("node runs the policy script");
    let _ = std::fs::remove_file(&file);
    assert!(
        out.status.success(),
        "policy.ts: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// A new Safe with one owner, a Roles v2.1.1 modifier through Zodiac's
/// factory as its only module, the policy applied, and 3 WETH and some
/// USDC in the Safe.
fn deploy() -> Custodied {
    assert_eq!(
        quantity(&result("eth_chainId", json!([]))) as u64,
        LOCAL_CHAIN_ID,
        "start anvil with --chain-id 31337"
    );
    let owner = key(OWNER_KEY).address();
    let keeper = key(KEEPER_KEY).address();
    let watchdog = key(WATCHDOG_KEY).address();
    // Anvil's keys are public, and on mainnet their accounts carry EIP-7702
    // delegations someone set: the custody check refuses such a member
    // (the first test shows it). On the fork the delegation is cleared, so
    // they stand for the plain accounts a real keeper and watchdog are.
    for member in [keeper, watchdog] {
        result("anvil_setCode", json!([member, "0x"]));
    }
    let salt = U256::from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    );

    // The Safe, 1.4.1, through its factory.
    let setup = encode(
        "setup(address[],uint256,address,bytes,address,address,uint256,address)",
        &[
            Arg::Words(vec![address_word(owner)]),
            Arg::W(U256::from(1u8)),
            Arg::A(Address::ZERO),
            Arg::B(Vec::new()),
            Arg::A(SAFE_FALLBACK_HANDLER),
            Arg::A(Address::ZERO),
            Arg::W(U256::ZERO),
            Arg::A(Address::ZERO),
        ],
    );
    let create = encode(
        "createProxyWithNonce(address,bytes,uint256)",
        &[Arg::A(SAFE_SINGLETON), Arg::B(setup), Arg::W(salt)],
    );
    let safe = address_at(
        &call(owner, SAFE_PROXY_FACTORY, &create, U256::ZERO).unwrap(),
        0,
    );
    send_ok(owner, SAFE_PROXY_FACTORY, &create, U256::ZERO, "the Safe");

    // The modifier: a minimal proxy of Roles v2.1.1, owned by the Safe,
    // acting for it.
    let mut init = encode_args(&[Arg::A(safe), Arg::A(safe), Arg::A(safe)]);
    init = encode("setUp(bytes)", &[Arg::B(std::mem::take(&mut init))]);
    let deploy_module = encode(
        "deployModule(address,bytes,uint256)",
        &[Arg::A(custody::ROLES_V2_1_1), Arg::B(init), Arg::W(salt)],
    );
    let roles = address_at(
        &call(owner, MODULE_PROXY_FACTORY, &deploy_module, U256::ZERO).unwrap(),
        0,
    );
    send_ok(
        owner,
        MODULE_PROXY_FACTORY,
        &deploy_module,
        U256::ZERO,
        "the modifier",
    );
    exec_safe(
        owner,
        safe,
        safe,
        &encode("enableModule(address)", &[Arg::A(roles)]),
        "enableModule",
    );

    // The policy, as the owners would sign it.
    let policy = policy_for(safe, roles, keeper, watchdog);
    for tx in policy["transactions"].as_array().unwrap() {
        assert_eq!(
            tx["to"].as_str().unwrap().parse::<Address>().unwrap(),
            roles
        );
        assert_eq!(tx["operation"], 0);
        exec_safe(
            owner,
            safe,
            roles,
            &bytes(&tx["data"]),
            tx["description"].as_str().unwrap(),
        );
    }
    let keeper_role: B256 = policy["roleKeys"]["keeper"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let watchdog_role: B256 = policy["roleKeys"]["watchdog"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // Money in the Safe: 3 WETH, and the USDC of 1 more.
    send_ok(
        owner,
        WETH,
        &encode("deposit()", &[]),
        U256::from(4 * ETHER),
        "wrap",
    );
    send_ok(
        owner,
        WETH,
        &encode(
            "transfer(address,uint256)",
            &[Arg::A(safe), Arg::W(U256::from(3 * ETHER))],
        ),
        U256::ZERO,
        "WETH to the Safe",
    );
    send_ok(
        owner,
        WETH,
        &encode(
            "approve(address,uint256)",
            &[Arg::A(ROUTER), Arg::W(U256::MAX)],
        ),
        U256::ZERO,
        "approve",
    );
    let swap = calls::exact_input_single(
        ROUTER,
        &ExactInputSingleParams {
            token_in: WETH,
            token_out: USDC,
            fee: 500,
            recipient: safe,
            deadline: U256::from(chain_now() + 3_600),
            amount_in: U256::from(ETHER),
            amount_out_minimum: U256::ZERO,
            sqrt_price_limit_x96: U256::ZERO,
        },
    )
    .unwrap();
    send_ok(owner, ROUTER, &swap.data, U256::ZERO, "USDC to the Safe");
    Custodied {
        owner,
        safe,
        roles,
        keeper,
        watchdog,
        keeper_role,
        watchdog_role,
        policy,
    }
}

/// What the modifier says to `from` asking `role` for `inner`: `Ok` when
/// it would be carried out, else the revert data.
fn through_roles(
    c: &Custodied,
    from: Address,
    role: B256,
    inner: &Call,
    value: U256,
) -> Result<Vec<u8>, Vec<u8>> {
    let inner = Call {
        value,
        ..inner.clone()
    };
    let outer = exec_transaction_with_role(c.roles, &inner, role, true);
    call(from, c.roles, &outer.data, U256::ZERO)
}

/// Asserts the modifier refused, for one of `statuses` (empty: any
/// condition violation).
fn refused(what: &str, answer: Result<Vec<u8>, Vec<u8>>, statuses: &[u8]) {
    let data = match answer {
        Ok(_) => panic!("{what}: the modifier let it through"),
        Err(data) => data,
    };
    assert!(
        data.len() >= 36 && data[..4] == CONDITION_VIOLATION,
        "{what}: reverted, but not with ConditionViolation: 0x{}",
        hex::encode(&data)
    );
    let status = data[35];
    assert!(
        statuses.is_empty() || statuses.contains(&status),
        "{what}: status {status}, expected one of {statuses:?}"
    );
    println!("refused as it must be: {what} (status {status})");
}

fn tick_now() -> (U256, i32) {
    let slot0 = call(
        Address::ZERO,
        POOL,
        &lpbot_exec::abi::selector("slot0()"),
        U256::ZERO,
    )
    .unwrap();
    (
        word_at(&slot0, 0),
        i32::from_be_bytes(slot0[60..64].try_into().unwrap()),
    )
}

fn mint_params(recipient: Address, fee: u32, amount1: U256) -> MintParams {
    let (_, tick) = tick_now();
    let upper = tick.div_euclid(60) * 60 - 60;
    MintParams {
        token0: USDC,
        token1: WETH,
        fee,
        tick_lower: upper - 600,
        tick_upper: upper,
        amount0_desired: U256::ZERO,
        amount1_desired: amount1,
        amount0_min: U256::ZERO,
        amount1_min: U256::ZERO,
        recipient,
        deadline: U256::from(chain_now() + 3_600),
    }
}

fn swap_params(
    recipient: Address,
    token_in: Address,
    token_out: Address,
    fee: u32,
    amount_in: U256,
) -> ExactInputSingleParams {
    ExactInputSingleParams {
        token_in,
        token_out,
        fee,
        recipient,
        deadline: U256::from(chain_now() + 3_600),
        amount_in,
        amount_out_minimum: U256::ZERO,
        sqrt_price_limit_x96: U256::ZERO,
    }
}

// ---------------------------------------------------------------- the trader

/// A signer process for the keeper on a socket, as `lpbot signer` runs it,
/// answering in a thread.
fn signer(roles: Address) -> PathBuf {
    let socket = std::env::temp_dir().join(format!(
        "lpbot-signer-{}-{}.sock",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let server = lpbot_signer::server::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let key = key(KEEPER_KEY);
        let policy = lpbot_signer::policy::Policy {
            chain_id: LOCAL_CHAIN_ID,
            roles_module: roles,
            max_gas_limit: 3_000_000,
            max_fee_per_gas: 1_000_000_000_000,
        };
        loop {
            if server
                .handle_next(&key, &policy, &mut std::io::sink())
                .is_err()
            {
                break;
            }
        }
    });
    socket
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

fn trader<'a>(c: &Custodied, node: &'a dyn Node, journal: Journal) -> Trader<'a> {
    Trader {
        node,
        chain_id: LOCAL_CHAIN_ID,
        custody: Custody::Roles {
            safe: c.safe,
            roles: c.roles,
            role_key: c.keeper_role,
            keeper: c.keeper,
        },
        contracts: Contracts {
            position_manager: MANAGER,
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
            max_actions_per_day: 10_000,
            exit_slippage_ppm: 3_000,
            max_price_gap_ppm: 10_000,
            exit_max_deviation_ppm: 30_000,
        },
        fees: fees(),
        gas_cap: 500_000_000_000,
        journal,
        actions: ActionLog::new(),
        watch: lpbot_exec::trader::PriceWatch::default(),
        outside: lpbot_exec::trader::Outside::default(),
    }
}

/// The node as the executor sees it, failing the `nth` receipt it asks
/// for: the process killed while it waited for a transaction already sent
/// (on Anvil, already mined).
struct KilledWaiting<'a> {
    inner: &'a RpcNode<'a>,
    nth: usize,
    seen: std::cell::Cell<usize>,
}

impl Node for KilledWaiting<'_> {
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
        self.seen.set(self.seen.get() + 1);
        if self.seen.get() >= self.nth {
            anyhow::bail!("{STOPPED}: killed while waiting for {hash}");
        }
        self.inner.receipt(hash)
    }
    fn transaction_known(&self, hash: B256) -> anyhow::Result<bool> {
        self.inner.transaction_known(hash)
    }
    fn mined_nonce(&self, a: Address) -> anyhow::Result<u64> {
        self.inner.mined_nonce(a)
    }
    fn estimate_gas(&self, from: Address, to: Address, data: &[u8]) -> anyhow::Result<u64> {
        self.inner.estimate_gas(from, to, data)
    }
    fn call(&self, from: Address, to: Address, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.inner.call(from, to, data)
    }
}

fn record(action: &str, sqrt_price: U256, step: Step) -> StepRecord {
    StepRecord {
        block: 1,
        time: 1,
        campaign: 1,
        action: action.into(),
        sqrt_price_x96: sqrt_price,
        step,
    }
}

/// The engine's entry: up to 1 WETH in a range just below the price.
fn entry() -> Vec<StepRecord> {
    let (sqrt_price, tick) = tick_now();
    let upper = tick.div_euclid(10) * 10 - 10;
    vec![record(
        "open",
        sqrt_price,
        Step::Mint {
            tick_lower: upper - 600,
            tick_upper: upper,
            liquidity: 1,
            amount0: U256::ZERO,
            amount1: U256::from(ETHER),
        },
    )]
}

fn temp_journal(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "lpbot-safe-journal-{label}-{}-{}.jsonl",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&path);
    path
}

/// The Safe's position NFTs in the pool: (token id, liquidity, owed0, owed1).
fn safe_positions(node: &RpcNode<'_>, safe: Address) -> Vec<(U256, u128, u128, u128)> {
    let count = word_at(
        &call(
            safe,
            MANAGER,
            &encode("balanceOf(address)", &[Arg::A(safe)]),
            U256::ZERO,
        )
        .unwrap(),
        0,
    )
    .to::<usize>();
    (0..count)
        .map(|i| {
            let id = word_at(
                &call(
                    safe,
                    MANAGER,
                    &encode(
                        "tokenOfOwnerByIndex(address,uint256)",
                        &[Arg::A(safe), Arg::W(U256::from(i))],
                    ),
                    U256::ZERO,
                )
                .unwrap(),
                0,
            );
            let p = reconcile::read_position(node, MANAGER, safe, id).unwrap();
            (id, p.liquidity, p.owed0, p.owed1)
        })
        .collect()
}

fn snapshot() -> Value {
    result("evm_snapshot", json!([]))
}

/// The gas the transactions of one action used, from their receipts: what
/// the engine's `costs.gas_units` (450,000 to open, 300,000 to close,
/// 180,000 a swap) are to be set against.
fn gas_used(landed: &[lpbot_exec::submit::Landed]) -> u128 {
    gas_each(landed).iter().sum()
}

/// The same, one figure a transaction in the order they were sent: the
/// engine charges a close and its swap apart, so the split is needed too.
fn gas_each(landed: &[lpbot_exec::submit::Landed]) -> Vec<u128> {
    landed
        .iter()
        .map(|l| quantity(&result("eth_getTransactionReceipt", json!([l.hash]))["gasUsed"]))
        .collect()
}

fn revert_to(id: &Value) {
    assert_eq!(result("evm_revert", json!([id])), json!(true));
}

// ---------------------------------------------------------------- tests

/// M4's gate: the custody checks pass on what was built, and with the
/// keeper's key everything outside the allowlist, and every pinned
/// parameter set to an attacker's address, is refused by the modifier.
#[test]
#[ignore = "needs an Anvil fork with --chain-id 31337 (LPBOT_FORK_RPC) and the policy script's packages"]
fn the_keeper_can_do_what_the_policy_lists_and_nothing_else() {
    // A member with code is refused before anything is built: Anvil's
    // public keeper account carries an EIP-7702 delegation on mainnet.
    let keeper = key(KEEPER_KEY).address();
    let delegated = bytes(&result("eth_getCode", json!([keeper, "latest"])));
    if !delegated.is_empty() {
        assert!(
            delegated.starts_with(&[0xef, 0x01, 0x00]),
            "an EIP-7702 delegation"
        );
        assert_eq!(
            custody::check_members(&[(keeper, delegated.len())]),
            Err(custody::CustodyError::ContractMember(keeper)),
        );
        println!("refused as it must be: a keeper with an EIP-7702 delegation");
    }
    let c = deploy();
    let client = lpbot_chain::RpcClient::new(url());
    let node = RpcNode { client: &client };

    // The checks `lpbot live` makes before anything is sent.
    let code = bytes(&result("eth_getCode", json!([c.roles, "latest"])));
    custody::check_roles_modifier(c.roles, &code).unwrap();
    let modules = call(
        Address::ZERO,
        c.safe,
        &encode(
            "getModulesPaginated(address,uint256)",
            &[
                Arg::A(address!("0000000000000000000000000000000000000001")),
                Arg::W(U256::from(10u8)),
            ],
        ),
        U256::ZERO,
    )
    .unwrap();
    let count = word_at(&modules, 2).to::<usize>();
    let enabled: Vec<Address> = (0..count).map(|i| address_at(&modules, 3 + i)).collect();
    custody::check_safe_modules(&enabled, c.roles).unwrap();
    let code_len = |a: Address| bytes(&result("eth_getCode", json!([a, "latest"]))).len();
    custody::check_members(&[
        (c.keeper, code_len(c.keeper)),
        (c.watchdog, code_len(c.watchdog)),
    ])
    .unwrap();
    // The modifier is owned by the Safe and acts for it.
    for (getter, expected) in [
        ("owner()", c.safe),
        ("avatar()", c.safe),
        ("target()", c.safe),
    ] {
        let got = address_at(
            &call(
                Address::ZERO,
                c.roles,
                &lpbot_exec::abi::selector(getter),
                U256::ZERO,
            )
            .unwrap(),
            0,
        );
        assert_eq!(got, expected, "{getter}");
    }

    let k = c.keeper;
    let role = c.keeper_role;
    let amount = U256::from(ETHER / 10);

    // What it may do passes the modifier (and the call itself works).
    let approve = calls::approve(WETH, MANAGER, U256::MAX);
    through_roles(&c, k, role, &approve, U256::ZERO).expect("approve to the manager");
    let approve_router = calls::approve(USDC, ROUTER, U256::MAX);
    through_roles(&c, k, role, &approve_router, U256::ZERO).expect("approve to the router");

    // Approvals to anyone else, on any token.
    refused(
        "an approval to the attacker",
        through_roles(
            &c,
            k,
            role,
            &calls::approve(WETH, ATTACKER, U256::MAX),
            U256::ZERO,
        ),
        &[OR_VIOLATION, PARAMETER_NOT_ALLOWED],
    );
    // Moving tokens or the NFT out.
    let transfer = Call {
        to: WETH,
        value: U256::ZERO,
        data: encode(
            "transfer(address,uint256)",
            &[Arg::A(ATTACKER), Arg::W(amount)],
        ),
        operation: Operation::Call,
    };
    refused(
        "a WETH transfer",
        through_roles(&c, k, role, &transfer, U256::ZERO),
        &[FUNCTION_NOT_ALLOWED],
    );
    let transfer_from = Call {
        data: encode(
            "transferFrom(address,address,uint256)",
            &[Arg::A(c.safe), Arg::A(ATTACKER), Arg::W(amount)],
        ),
        ..transfer.clone()
    };
    refused(
        "a WETH transferFrom",
        through_roles(&c, k, role, &transfer_from, U256::ZERO),
        &[FUNCTION_NOT_ALLOWED],
    );
    let nft_out = Call {
        to: MANAGER,
        value: U256::ZERO,
        data: encode(
            "safeTransferFrom(address,address,uint256)",
            &[Arg::A(c.safe), Arg::A(ATTACKER), Arg::W(U256::from(1u8))],
        ),
        operation: Operation::Call,
    };
    refused(
        "the position NFT sent out",
        through_roles(&c, k, role, &nft_out, U256::ZERO),
        &[FUNCTION_NOT_ALLOWED],
    );
    let multicall = Call {
        data: encode("multicall(bytes[])", &[Arg::Words(Vec::new())]),
        ..nft_out.clone()
    };
    refused(
        "the position manager's multicall",
        through_roles(&c, k, role, &multicall, U256::ZERO),
        &[FUNCTION_NOT_ALLOWED],
    );
    // Mint: the NFT to the attacker, a pool not listed, ether with it.
    let mint_to =
        |recipient, fee| calls::mint(MANAGER, &mint_params(recipient, fee, amount)).unwrap();
    refused(
        "a mint whose NFT goes to the attacker",
        through_roles(&c, k, role, &mint_to(ATTACKER, 500), U256::ZERO),
        &[OR_VIOLATION, PARAMETER_NOT_ALLOWED],
    );
    refused(
        "a mint in the 1% pool, not listed",
        through_roles(&c, k, role, &mint_to(c.safe, 10_000), U256::ZERO),
        &[OR_VIOLATION, PARAMETER_NOT_ALLOWED],
    );
    refused(
        "a mint carrying ether",
        through_roles(&c, k, role, &mint_to(c.safe, 500), U256::from(1u8)),
        &[SEND_NOT_ALLOWED],
    );
    refused(
        "a mint over the day's WETH allowance (3)",
        through_roles(
            &c,
            k,
            role,
            &calls::mint(MANAGER, &mint_params(c.safe, 500, U256::from(4 * ETHER))).unwrap(),
            U256::ZERO,
        ),
        &[],
    );
    // Collect to the attacker.
    let collect_to = |recipient| {
        calls::collect(
            MANAGER,
            &CollectParams {
                token_id: U256::from(1u8),
                recipient,
                amount0_max: u128::MAX,
                amount1_max: u128::MAX,
            },
        )
    };
    refused(
        "a collect to the attacker",
        through_roles(&c, k, role, &collect_to(ATTACKER), U256::ZERO),
        &[PARAMETER_NOT_ALLOWED],
    );
    // Swaps: out to the attacker, through a thin pool, over the allowance.
    let swap = |recipient, fee, amount_in| {
        calls::exact_input_single(ROUTER, &swap_params(recipient, WETH, USDC, fee, amount_in))
            .unwrap()
    };
    refused(
        "a swap whose output goes to the attacker",
        through_roles(&c, k, role, &swap(ATTACKER, 500, amount), U256::ZERO),
        &[OR_VIOLATION],
    );
    refused(
        "a swap through the 1% pool, not listed",
        through_roles(&c, k, role, &swap(c.safe, 10_000, amount), U256::ZERO),
        &[OR_VIOLATION],
    );
    refused(
        "a swap over the day's WETH allowance (3)",
        through_roles(
            &c,
            k,
            role,
            &swap(c.safe, 500, U256::from(4 * ETHER)),
            U256::ZERO,
        ),
        &[OR_VIOLATION],
    );
    // Delegate calls: to MultiSend, to an attacker's contract, to the
    // manager itself.
    let batch = calls::multi_send(MULTISEND_CALL_ONLY, std::slice::from_ref(&approve)).unwrap();
    refused(
        "a delegate call to MultiSend",
        through_roles(&c, k, role, &batch, U256::ZERO),
        &[TARGET_ADDRESS_NOT_ALLOWED],
    );
    let attacker_contract = Call {
        to: ATTACKER,
        value: U256::ZERO,
        data: vec![0xde, 0xad, 0xbe, 0xef],
        operation: Operation::DelegateCall,
    };
    refused(
        "a delegate call to the attacker",
        through_roles(&c, k, role, &attacker_contract, U256::ZERO),
        &[TARGET_ADDRESS_NOT_ALLOWED],
    );
    let delegate_mint = Call {
        operation: Operation::DelegateCall,
        ..mint_to(c.safe, 500)
    };
    refused(
        "a delegate call of the manager's mint",
        through_roles(&c, k, role, &delegate_mint, U256::ZERO),
        &[DELEGATE_CALL_NOT_ALLOWED],
    );
    // Ether out, and any other target.
    let ether = Call {
        to: ATTACKER,
        value: U256::ZERO,
        data: Vec::new(),
        operation: Operation::Call,
    };
    refused(
        "ether sent to the attacker",
        through_roles(&c, k, role, &ether, U256::from(ETHER)),
        &[TARGET_ADDRESS_NOT_ALLOWED],
    );
    // Someone the modifier does not know, and the watchdog asking for the
    // keeper's role.
    let answer = through_roles(&c, ATTACKER, role, &approve, U256::ZERO).unwrap_err();
    assert!(
        answer.starts_with(&NOT_AUTHORIZED),
        "the attacker: 0x{}",
        hex::encode(&answer)
    );
    println!("refused as it must be: the attacker's own key (not authorized)");
    let answer = through_roles(&c, c.watchdog, role, &approve, U256::ZERO).unwrap_err();
    assert!(
        answer.starts_with(&NO_MEMBERSHIP),
        "the watchdog: 0x{}",
        hex::encode(&answer)
    );
    println!("refused as it must be: the watchdog asking for the keeper's role (no membership)");
    // The keeper asking for the watchdog's role.
    let answer =
        through_roles(&c, k, c.watchdog_role, &collect_to(c.safe), U256::ZERO).unwrap_err();
    assert!(
        answer.starts_with(&NO_MEMBERSHIP),
        "0x{}",
        hex::encode(&answer)
    );
    println!("refused as it must be: the keeper asking for the watchdog's role (no membership)");
    let _ = node;
}

/// A whole campaign through the Safe with the trader, signed by the
/// signer's socket, the allowances counted down and refilled a day later;
/// and the watchdog's key ending a position and doing nothing else.
#[test]
#[ignore = "needs an Anvil fork with --chain-id 31337 (LPBOT_FORK_RPC) and the policy script's packages"]
fn a_campaign_runs_through_the_safe_and_the_watchdog_can_only_end_a_position() {
    let c = deploy();
    let client = lpbot_chain::RpcClient::new(url());
    let node = RpcNode { client: &client };
    let socket = signer(c.roles);
    let mut sign =
        |tx: &Eip1559Tx| -> anyhow::Result<SignedTx> { Ok(lpbot_signer::sign(&socket, tx)?.tx) };
    let mut wait = || std::thread::sleep(std::time::Duration::from_millis(100));
    let journal_path = temp_journal("campaign");
    let mut t = trader(&c, &node, Journal::new(&journal_path));
    t.check_custody().unwrap();
    let weth_start = balance(WETH, c.safe);
    let usdc_start = balance(USDC, c.safe);
    assert!(usdc_start > U256::ZERO);

    // The entry: through the modifier, one plain call at a time.
    let acted = t
        .act(
            "c1",
            "run",
            "open",
            &entry(),
            &State::Running,
            chain_now(),
            &mut sign,
            &mut wait,
        )
        .unwrap()
        .unwrap();
    let reconcile::Outcome::Adopt(Some(position)) = acted.outcome else {
        panic!("not adopted: {:?}", acted.outcome)
    };
    let Step::Mint {
        amount1: used,
        liquidity,
        ..
    } = acted.live[0].step
    else {
        panic!()
    };
    assert_eq!(position.liquidity, liquidity);
    assert_eq!(
        weth_start - balance(WETH, c.safe),
        used,
        "WETH the mint took"
    );
    println!(
        "gas through the Safe: the open used {} in {} transaction(s), its approval included \
         (the engine counts 450,000); one by one, the approval then the mint: {:?}",
        gas_used(&acted.landed),
        acted.landed.len(),
        gas_each(&acted.landed)
    );
    // Every transaction the keeper sent went to the modifier.
    for landed in &acted.landed {
        let tx = result("eth_getTransactionByHash", json!([landed.hash]));
        assert_eq!(
            tx["to"].as_str().unwrap().parse::<Address>().unwrap(),
            c.roles
        );
        assert_eq!(
            tx["from"].as_str().unwrap().parse::<Address>().unwrap(),
            c.keeper
        );
    }
    // The day's WETH mint allowance went down by what the mint asked.
    let allowance_of = |label: &str| -> U256 {
        let key = c.policy["allowances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["label"] == label)
            .unwrap()["key"]
            .as_str()
            .unwrap()
            .parse::<B256>()
            .unwrap();
        let out = call(
            Address::ZERO,
            c.roles,
            &encode("allowances(bytes32)", &[Arg::W(U256::from_be_bytes(key.0))]),
            U256::ZERO,
        )
        .unwrap();
        word_at(&out, 3)
    };
    assert_eq!(
        allowance_of("lpbot-mint-WETH"),
        U256::from(3 * ETHER) - used,
        "the mint was metered"
    );

    // The watchdog: may take the liquidity out and collect it to the Safe,
    // nothing else.
    let w = c.watchdog;
    let wr = c.watchdog_role;
    let decrease = calls::decrease_liquidity(
        MANAGER,
        &DecreaseParams {
            token_id: position.token_id,
            liquidity: position.liquidity / 2,
            amount0_min: U256::ZERO,
            amount1_min: U256::ZERO,
            deadline: U256::from(chain_now() + 3_600),
        },
    );
    through_roles(&c, w, wr, &decrease, U256::ZERO).expect("the watchdog may decrease");
    refused(
        "the watchdog collecting to the attacker",
        through_roles(
            &c,
            w,
            wr,
            &calls::collect(
                MANAGER,
                &CollectParams {
                    token_id: position.token_id,
                    recipient: ATTACKER,
                    amount0_max: u128::MAX,
                    amount1_max: u128::MAX,
                },
            ),
            U256::ZERO,
        ),
        &[PARAMETER_NOT_ALLOWED],
    );
    for (what, inner) in [
        ("burn", calls::burn(MANAGER, position.token_id)),
        (
            "mint",
            calls::mint(MANAGER, &mint_params(c.safe, 500, U256::from(1u8))).unwrap(),
        ),
        (
            "swap",
            calls::exact_input_single(
                ROUTER,
                &swap_params(c.safe, WETH, USDC, 500, U256::from(1u8)),
            )
            .unwrap(),
        ),
        ("approve", calls::approve(WETH, ROUTER, U256::MAX)),
    ] {
        refused(
            &format!("the watchdog's {what}"),
            through_roles(&c, w, wr, &inner, U256::ZERO),
            &[FUNCTION_NOT_ALLOWED, TARGET_ADDRESS_NOT_ALLOWED],
        );
    }
    // It sends the decrease and the collect for real.
    let outer = exec_transaction_with_role(c.roles, &decrease, wr, true);
    send_ok(
        w,
        c.roles,
        &outer.data,
        U256::ZERO,
        "the watchdog's decrease",
    );
    let collect = calls::collect(
        MANAGER,
        &CollectParams {
            token_id: position.token_id,
            recipient: c.safe,
            amount0_max: u128::MAX,
            amount1_max: u128::MAX,
        },
    );
    let before = balance(WETH, c.safe);
    let outer = exec_transaction_with_role(c.roles, &collect, wr, true);
    send_ok(
        w,
        c.roles,
        &outer.data,
        U256::ZERO,
        "the watchdog's collect",
    );
    assert!(balance(WETH, c.safe) > before, "collected into the Safe");

    // The close: the rest taken out, the USDC sold back for WETH.
    let close = t.exit_records(false, 1).unwrap();
    let acted = t
        .act(
            "c2",
            "run",
            "close",
            &close,
            &State::Running,
            chain_now(),
            &mut sign,
            &mut wait,
        )
        .unwrap()
        .unwrap();
    assert_eq!(acted.outcome, reconcile::Outcome::Adopt(None));
    assert!(t.book().unwrap().position.is_none());
    assert_eq!(balance(USDC, c.safe), U256::ZERO, "all the USDC sold");
    println!(
        "gas through the Safe: the close used {} in {} transaction(s), its swap and the swap's \
         approval included (the engine counts 300,000 and 180,000 for the swap); one by one, \
         the decrease, the collect, the burn, the swap's approval and the swap: {:?}",
        gas_used(&acted.landed),
        acted.landed.len(),
        gas_each(&acted.landed)
    );
    assert!(
        safe_positions(&node, c.safe)
            .iter()
            .all(|(_, l, o0, o1)| *l == 0 && *o0 == 0 && *o1 == 0),
        "nothing left in a position"
    );
    let swapped = acted
        .live
        .iter()
        .find_map(|r| match r.step {
            Step::Swap { amount_in, .. } => Some(amount_in),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        allowance_of("lpbot-swap-USDC"),
        U256::from(20_000_000_000u64) - swapped,
        "the swap was metered"
    );
    let entries = Journal::new(&journal_path).read().unwrap();
    assert_eq!(open_action(&entries), None);

    // The allowance runs out within the day and refills the next.
    let rest = allowance_of("lpbot-mint-WETH");
    let probe = |amount: U256| {
        through_roles(
            &c,
            c.keeper,
            c.keeper_role,
            &calls::mint(MANAGER, &mint_params(c.safe, 500, amount)).unwrap(),
            U256::ZERO,
        )
    };
    let over = probe(rest + U256::from(1u8));
    refused("a mint just over what is left of the day", over, &[]);
    // A day later, then back: the other tests' deadlines follow the clock.
    let before_the_day = snapshot();
    result("evm_increaseTime", json!([86_401]));
    result("evm_mine", json!([]));
    let answer = probe(rest + U256::from(1u8));
    revert_to(&before_the_day);
    assert!(
        answer
            .as_ref()
            .err()
            .is_none_or(|d| !d.starts_with(&CONDITION_VIOLATION)),
        "a day later the allowance is back: {:?}",
        answer.err().map(hex::encode)
    );
    println!("a day later the WETH mint allowance is back");
    let _ = std::fs::remove_file(&journal_path);
    let _ = std::fs::remove_file(&socket);
    let _ = c.owner;
}

/// M5's gate: the executor killed after each step it journals, at each of
/// its transactions, and started again: it never mints twice and never
/// loses a position, for an entry and for a close through the Safe.
#[test]
#[ignore = "needs an Anvil fork with --chain-id 31337 (LPBOT_FORK_RPC) and the policy script's packages"]
fn killed_after_any_step_and_started_again_it_never_mints_twice_nor_loses_a_position() {
    let c = deploy();
    let client = lpbot_chain::RpcClient::new(url());
    let node = RpcNode { client: &client };
    let keeper_key = key(KEEPER_KEY);
    let mut sign = |tx: &Eip1559Tx| -> anyhow::Result<SignedTx> { Ok(keeper_key.sign(tx)?) };
    let mut wait = || std::thread::sleep(std::time::Duration::from_millis(50));
    // The journal's steps, and `receipt`: killed while waiting for a
    // transaction that was sent and landed, before its receipt is journaled.
    let stages = [
        "intent",
        "planned",
        "simulated",
        "sent",
        "receipt",
        "confirmed",
    ];
    let nfts_before = safe_positions(&node, c.safe).len();
    let entry_steps = entry();

    // The entry, killed at every step of every transaction.
    // A revert uses its snapshot up: each run takes the next one.
    let mut clean = snapshot();
    let mut runs = 0;
    for stage in stages {
        for nth in 1.. {
            revert_to(&clean);
            clean = snapshot();
            let path = temp_journal("kill-entry");
            let waiting = KilledWaiting {
                inner: &node,
                nth: if stage == "receipt" { nth } else { usize::MAX },
                seen: std::cell::Cell::new(0),
            };
            let journal = match stage {
                "receipt" => Journal::new(&path),
                _ => Journal::new(&path).stopping_after(stage, nth),
            };
            let mut first = trader(&c, &waiting, journal);
            let killed = first.act(
                "k1",
                "run",
                "open",
                &entry_steps,
                &State::Running,
                chain_now(),
                &mut sign,
                &mut wait,
            );
            let error = match killed {
                Ok(_) => break, // fewer than `nth` of this step: done with it
                Err(e) => e.to_string(),
            };
            assert!(error.contains(STOPPED), "{stage} {nth}: {error}");
            // Started again with the same journal.
            let mut again = trader(&c, &node, Journal::new(&path));
            let resumed = again
                .resume(&State::Running, chain_now(), &mut sign, &mut wait, 20)
                .unwrap();
            let held: Vec<_> = safe_positions(&node, c.safe)
                .into_iter()
                .filter(|(_, l, _, _)| *l > 0)
                .collect();
            assert_eq!(
                held.len(),
                1,
                "entry killed after {stage} {nth}: {} positions with liquidity ({resumed:?})",
                held.len()
            );
            assert!(
                matches!(
                    resumed,
                    Resumed::ReadBack(reconcile::Outcome::Adopt(Some(_)))
                        | Resumed::Finished(lpbot_exec::trader::Acted {
                            outcome: reconcile::Outcome::Adopt(Some(_)),
                            ..
                        })
                ),
                "entry killed after {stage} {nth}: {resumed:?}"
            );
            assert_eq!(open_action(&Journal::new(&path).read().unwrap()), None);
            // A second start finds nothing to do.
            assert_eq!(
                again
                    .resume(&State::Running, chain_now(), &mut sign, &mut wait, 20)
                    .unwrap(),
                Resumed::Nothing
            );
            println!("entry killed after {stage} {nth}: {resumed:?}");
            runs += 1;
            let _ = std::fs::remove_file(&path);
        }
    }
    assert!(runs >= 10, "an entry has at least two transactions: {runs}");

    // The close of a position, killed the same way.
    revert_to(&clean);
    let path = temp_journal("open");
    let mut opener = trader(&c, &node, Journal::new(&path));
    opener
        .act(
            "o",
            "run",
            "open",
            &entry_steps,
            &State::Running,
            chain_now(),
            &mut sign,
            &mut wait,
        )
        .unwrap()
        .unwrap();
    let close = opener.exit_records(false, 1).unwrap();
    let mut opened = snapshot();
    let weth_open = balance(WETH, c.safe);
    let mut closes = 0;
    for stage in stages {
        for nth in 1.. {
            revert_to(&opened);
            opened = snapshot();
            let path = temp_journal("kill-close");
            let waiting = KilledWaiting {
                inner: &node,
                nth: if stage == "receipt" { nth } else { usize::MAX },
                seen: std::cell::Cell::new(0),
            };
            let journal = match stage {
                "receipt" => Journal::new(&path),
                _ => Journal::new(&path).stopping_after(stage, nth),
            };
            let mut first = trader(&c, &waiting, journal);
            let killed = first.act(
                "k2",
                "run",
                "close",
                &close,
                &State::Exiting("test".into()),
                chain_now(),
                &mut sign,
                &mut wait,
            );
            let error = match killed {
                Ok(_) => break,
                Err(e) => e.to_string(),
            };
            assert!(error.contains(STOPPED), "{stage} {nth}: {error}");
            let mut again = trader(&c, &node, Journal::new(&path));
            let resumed = again
                .resume(
                    &State::Exiting("test".into()),
                    chain_now(),
                    &mut sign,
                    &mut wait,
                    20,
                )
                .unwrap();
            let left = safe_positions(&node, c.safe);
            assert!(
                left.iter()
                    .all(|(_, l, o0, o1)| *l == 0 && *o0 == 0 && *o1 == 0),
                "close killed after {stage} {nth}: something left in a position: {left:?} ({resumed:?})"
            );
            assert_eq!(
                left.len(),
                nfts_before,
                "close killed after {stage} {nth}: the NFT is burned ({resumed:?})"
            );
            assert_eq!(
                balance(USDC, c.safe),
                U256::ZERO,
                "close killed after {stage} {nth}: the USDC sold ({resumed:?})"
            );
            assert!(balance(WETH, c.safe) > weth_open, "the WETH came back");
            assert_eq!(open_action(&Journal::new(&path).read().unwrap()), None);
            println!("close killed after {stage} {nth}: {resumed:?}");
            closes += 1;
            let _ = std::fs::remove_file(&path);
        }
    }
    assert!(
        closes >= 20,
        "a close has at least four transactions: {closes}"
    );
}

/// A transaction stuck under the base fee is replaced on the same nonce
/// with a higher fee, within the cap, and the replacement lands.
#[test]
#[ignore = "needs an Anvil fork with --chain-id 31337 (LPBOT_FORK_RPC) and the policy script's packages"]
fn a_stuck_transaction_is_replaced_within_the_cap_on_the_same_nonce() {
    let c = deploy();
    let client = lpbot_chain::RpcClient::new(url());
    let node = RpcNode { client: &client };
    let keeper_key = key(KEEPER_KEY);
    let mut sign = |tx: &Eip1559Tx| -> anyhow::Result<SignedTx> { Ok(keeper_key.sign(tx)?) };
    let journal = Journal::new(temp_journal("stuck"));
    let approve = calls::approve(WETH, MANAGER, U256::from(12_345u64));
    let outer = exec_transaction_with_role(c.roles, &approve, c.keeper_role, true);
    let order = Order {
        id: "stuck".into(),
        chain_id: LOCAL_CHAIN_ID,
        from: c.keeper,
        to: c.roles,
        data: Bytes::from(outer.data.clone()),
        exit: false,
    };
    let policy = FeePolicy {
        wait_blocks: 1,
        ..fees()
    };
    let nonce = node.next_nonce(c.keeper).unwrap();
    result("evm_setAutomine", json!([false]));
    let mut rounds = 0;
    let journal_for_wait = journal.clone();
    let mut wait = || {
        rounds += 1;
        // The first fee offered is under the next block's base fee, so the
        // first send cannot be included; the replacement can.
        let first_max = journal_for_wait
            .read()
            .unwrap()
            .iter()
            .find_map(|e| match e {
                Entry::Sent {
                    max_fee_per_gas, ..
                } => Some(*max_fee_per_gas),
                _ => None,
            })
            .unwrap();
        result(
            "anvil_setNextBlockBaseFeePerGas",
            json!([format!("{:#x}", first_max + 1)]),
        );
        result("evm_mine", json!([]));
    };
    let landed = submit(&node, &mut sign, &order, &policy, &journal, &mut wait, 10);
    result("evm_setAutomine", json!([true]));
    let landed = landed.unwrap();
    assert!(landed.success);
    assert_eq!(landed.nonce, nonce);
    assert_eq!(landed.sent, 2, "sent once, replaced once");
    let sent: Vec<(u64, u128)> = journal
        .read()
        .unwrap()
        .iter()
        .filter_map(|e| match e {
            Entry::Sent {
                nonce,
                max_fee_per_gas,
                ..
            } => Some((*nonce, *max_fee_per_gas)),
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|(n, _)| *n == nonce), "one nonce");
    assert!(sent[1].1 > sent[0].1 && sent[1].1 <= policy.cap_wei);
    let allowance = word_at(
        &call(
            c.safe,
            WETH,
            &encode(
                "allowance(address,address)",
                &[Arg::A(c.safe), Arg::A(MANAGER)],
            ),
            U256::ZERO,
        )
        .unwrap(),
        0,
    );
    assert_eq!(allowance, U256::from(12_345u64), "the replacement did it");
    assert!(rounds >= 2);
    let _ = std::fs::remove_file(journal.path());
}
