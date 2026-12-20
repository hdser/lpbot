//! `lpbot live`: a forward experiment followed at the head, as paper mode
//! does, with each of the engine's actions carried out on the chain by the
//! trader (`lpbot_exec::trader`; `docs/PLAN.md`, M5 and M6).
//!
//! It acts only on actions decided after it started, once their block has
//! `confirmations` blocks on top, and each once: an action's id is its run,
//! block, campaign and name, and an id already in the journal is never
//! started again. The action the journal holds open is settled first, at
//! every step (`Trader::resume`: what was sent waited for, what remains
//! worked out from the chain), before any new one: one a stop left there,
//! or an exit that could not be carried out and is still to do.
//!
//! An entry that is refused is journaled as given up and not tried again.
//! An exit that is refused, would fail, reverts or stays pending stays
//! open and is tried again at every step until it is done; nothing else of
//! the run is sent meanwhile. After `max_exit_failures` tries in a row the
//! pause flag is set to exit, which holds entries, and the error says what
//! to do; the exit goes on being tried. The pause flag holds entries;
//! `exit-all` takes the open position out and swaps back, in the place of
//! an engine's exit still failing, and is itself tried again until it is
//! done. The simulated run is not changed by what happens on the chain:
//! paper mode's tables are its twin.
//!
//! Before an entry the trader is told the local node's head against a
//! public one (`--public-rpc`) and the pool's replica against the chain,
//! and reads the pool's own average and the pair's other pool
//! (`--price-average-window`, `--twin-fees`); what is not given is left
//! out, and said when the run starts.
//!
//! It sends to a local fork (chain id 31337) only, until M7 (`docs/PLAN.md`).
//! Custody is a test account there, or a Safe built on the fork; with a
//! Safe, the roles modifier, the Safe's modules and the members are checked
//! (`lpbot_exec::custody`) before anything runs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use alloy_primitives::{address, Address, B256, U256};
use anyhow::{anyhow, bail, Context, Result};
use lpbot_core::StepRecord;
use lpbot_exec::abi::selector;
use lpbot_exec::custody;
use lpbot_exec::journal::{open_entries, Entry, Journal};
use lpbot_exec::submit::{FeePolicy, Node, RpcNode};
use lpbot_exec::trader::{
    escalate, exit_bound_ppm, kind_of, Contracts, Custody, Heads, Limits, Outside, PoolInfo,
    PriceWatch, References, Refusal, Trader, AUTOMATIC, LOCAL_CHAIN_ID,
};
use lpbot_risk::checks::{ticks_of_ppm, ActionLog, Kind, PoolState};
use lpbot_risk::pause::{PauseFlag, State};
use lpbot_signer::{Eip1559Tx, Key, SignedTx};
use lpbot_sim::engine::Stream;

use crate::run_cmd::RunSetup;

/// The Uniswap v3 and Safe contracts on Ethereum mainnet (and on a fork of
/// it): the position manager, the v1 router, and MultiSendCallOnly 1.4.1,
/// each checked on a fork (`crates/exec/tests/fork.rs`).
pub const MAINNET: Contracts = Contracts {
    position_manager: address!("C36442b4a4522E871399CD717aBDD847Ab11FE88"),
    router: address!("E592427A0AEce92De3Edee1F18E0157C05861564"),
    multisend: address!("9641d764fc13c8B624c04430C7356C1C7C8102e2"),
};

/// Anvil's first development key: public, and accepted only on chain id
/// 31337, where it stands in for the Safe in tests on a fork.
const ANVIL_KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";

/// One action of the engine: its id and its steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub id: String,
    pub name: String,
    pub block: u64,
    pub steps: Vec<StepRecord>,
}

/// The engine's actions to carry out now: steps grouped by block, campaign
/// and action, after `after_block`, at or below `confirmed_to`, and not
/// already in `done`.
pub fn pending_actions(
    run: &str,
    steps: &[StepRecord],
    after_block: u64,
    confirmed_to: u64,
    done: &BTreeSet<String>,
) -> Vec<Action> {
    let mut actions: Vec<Action> = Vec::new();
    for record in steps {
        if record.block <= after_block || record.block > confirmed_to {
            continue;
        }
        let id = format!(
            "{run}/{}/{}/{}",
            record.block, record.campaign, record.action
        );
        match actions.last_mut() {
            Some(last) if last.id == id => last.steps.push(record.clone()),
            _ => actions.push(Action {
                id,
                name: record.action.clone(),
                block: record.block,
                steps: vec![record.clone()],
            }),
        }
    }
    actions.retain(|a| !done.contains(&a.id));
    actions
}

/// The ids of every action the journal holds an intent for.
pub fn done_ids(entries: &[Entry]) -> BTreeSet<String> {
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::Intent { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// The longest an exit waits for gas, given as `--exit-gas-wait`: a
/// duration above 0 such as `1h`, in seconds. Left out, there is none, and
/// an exit waits for as long as gas stays over its cap. Anything else is
/// refused: a wait read as none would leave an exit waiting where it was
/// told to go.
pub fn parse_exit_gas_wait(text: Option<&str>) -> Result<Option<u64>> {
    text.map(|wait| {
        crate::run_cmd::parse_duration(wait.trim())
            .filter(|seconds| *seconds > 0)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "--exit-gas-wait {wait}: give the longest an exit waits for gas as a \
                     duration above 0, such as 1h, or leave it out for no limit"
                )
            })
    })
    .transpose()
}

/// The fee tiers given as `--twin-fees`: parts per million separated by
/// commas, in the order they are tried. `none`, or nothing, is none.
pub fn parse_twin_fees(text: &str) -> Result<Vec<u32>> {
    let text = text.trim();
    if text.is_empty() || text == "none" {
        return Ok(Vec::new());
    }
    text.split(',')
        .map(|part| {
            part.trim()
                .parse::<u32>()
                .ok()
                .filter(|fee| (1..1_000_000).contains(fee))
                .ok_or_else(|| {
                    anyhow!(
                        "--twin-fees {text}: `{}` is not a fee tier; give them in parts per \
                         million, such as 500,3000, or `none`",
                        part.trim()
                    )
                })
        })
        .collect()
}

fn address_word(a: Address) -> U256 {
    U256::from_be_slice(a.as_slice())
}

fn word_of(data: &[u8], i: usize, what: &str) -> Result<U256> {
    data.get(i * 32..(i + 1) * 32)
        .map(U256::from_be_slice)
        .ok_or_else(|| anyhow!("{what} answered too few bytes for word {i}"))
}

/// A pair's other pool: its fee and where it is.
pub type Twin = Option<(u32, Address)>;

/// A twin must have at least this share of the run's own pool's liquidity
/// at the price: a hundredth.
pub const TWIN_MIN_SHARE: u32 = 100;

/// The pair's other pool, to hold this one's price against: the first of
/// `fees` that is not the pool's own fee and for which the factory has a
/// pool with a price and, at that price, at least a hundredth of this
/// pool's own liquidity (liquidity is the same measure in every pool of a
/// pair). With why each one before it was passed over. A pool with next to
/// no liquidity at its price is kept in line by no one, and a price nobody
/// trades at is no reference: held against it, an exit would wait for
/// good.
pub fn twin_pool(
    node: &dyn Node,
    from: Address,
    factory: Address,
    pool: &PoolInfo,
    fees: &[u32],
) -> Result<(Twin, Vec<String>)> {
    let mut passed_over = Vec::new();
    let liquidity_of = |at: Address| -> Result<U256> {
        word_of(
            &node.call(from, at, &selector("liquidity()"))?,
            0,
            "liquidity",
        )
    };
    for fee in fees.iter().copied().filter(|fee| *fee != pool.fee) {
        let mut data = selector("getPool(address,address,uint24)").to_vec();
        for w in [
            address_word(pool.token0),
            address_word(pool.token1),
            U256::from(fee),
        ] {
            data.extend_from_slice(&w.to_be_bytes::<32>());
        }
        let answer = node.call(from, factory, &data)?;
        let twin = Address::from_slice(&word_of(&answer, 0, "getPool")?.to_be_bytes::<32>()[12..]);
        if twin == Address::ZERO {
            passed_over.push(format!("the pair has no pool with a fee of {fee}"));
            continue;
        }
        let slot0 = node.call(from, twin, &selector("slot0()"))?;
        if word_of(&slot0, 0, "slot0")?.is_zero() {
            passed_over.push(format!("its {fee} pool {twin:#x} has no price"));
            continue;
        }
        let (theirs, ours) = (liquidity_of(twin)?, liquidity_of(pool.address)?);
        if theirs.is_zero() || theirs.saturating_mul(U256::from(TWIN_MIN_SHARE)) < ours {
            passed_over.push(format!(
                "its {fee} pool {twin:#x} has too little liquidity at its price to be held \
                 against ({theirs}, under a hundredth of this pool's {ours})"
            ));
            continue;
        }
        return Ok((Some((fee, twin)), passed_over));
    }
    Ok((None, passed_over))
}

/// What a run is told when it starts about the checks on its pool: which
/// run, which are left out for want of what they need, and what an exit is
/// held to.
#[allow(clippy::too_many_arguments)]
pub fn startup_lines(
    limits: &Limits,
    fee_pips: u32,
    max_exit_failures: u32,
    watch: &PriceWatch,
    twin: Option<(u32, Address)>,
    passed_over: &[String],
    references: &References,
    public_head: bool,
    max_head_lag_blocks: u64,
) -> Vec<String> {
    let mut lines = vec![format!(
        "exits: a swap is held to the pool's price when it is sent, less the pool's fee of \
         {fee_pips} ppm, less {} ppm (--exit-slippage-ppm): at most {} ppm under that price. \
         One that fails is tried again at every step; after {max_exit_failures} tries in a row \
         the pause flag goes to exit (--max-exit-failures)",
        limits.exit_slippage_ppm,
        exit_bound_ppm(fee_pips, limits.exit_slippage_ppm)
    )];
    let average = match (watch.average_seconds, &references.average_missing) {
        (None, _) => None,
        (Some(seconds), Some(why)) => {
            lines.push(format!(
                "price check: the pool's own {seconds} s average cannot be read ({why}). \
                 Entries wait while it cannot; raise the pool's observation cardinality, or \
                 start with --price-average-window 0s"
            ));
            None
        }
        (Some(seconds), None) => {
            lines.push(format!(
                "price check: the pool against its own {seconds} s average (tick {} now)",
                references.average_tick.unwrap_or_default()
            ));
            Some(seconds)
        }
    };
    if watch.average_seconds.is_none() {
        lines.push(
            "price check: the pool's own average is left out (--price-average-window 0s)".into(),
        );
    }
    for why in passed_over {
        lines.push(format!("price check: {why}"));
    }
    match twin {
        Some((fee, at)) => lines.push(format!(
            "price check: the pool against the pair's {fee} pool {at:#x} (tick {} now)",
            references.twin_tick.unwrap_or_default()
        )),
        None => lines.push(
            "price check: no other pool of the pair to compare with (--twin-fees): left out".into(),
        ),
    }
    let gap = ticks_of_ppm(limits.max_price_gap_ppm);
    let deviation = ticks_of_ppm(limits.exit_max_deviation_ppm);
    lines.push(match (twin, average) {
        (None, None) => "price check: there is nothing to hold the pool's price against, so an \
                         exit's swap has NO FLOOR: it sells at whatever the pool shows, less the \
                         fee and the tolerance. Give --twin-fees or --price-average-window"
            .to_string(),
        (Some(_), _) => format!(
            "an entry waits while the pool is over {gap} ticks ({} ppm, --max-price-gap-ppm) \
             from {}; an exit's swap is put off while it is over {deviation} ticks ({} ppm, \
             --exit-max-deviation-ppm) from the pair's other pool",
            limits.max_price_gap_ppm,
            if average.is_some() {
                "its average or the pair's other pool"
            } else {
                "the pair's other pool"
            },
            limits.exit_max_deviation_ppm
        ),
        (None, Some(_)) => format!(
            "an entry waits while the pool is over {gap} ticks ({} ppm, --max-price-gap-ppm) \
             from its average; an exit's swap is put off while it is over {deviation} ticks \
             ({} ppm, --exit-max-deviation-ppm) from it, which in a fast fall is until the \
             price has stayed where it is for about the averaging time",
            limits.max_price_gap_ppm, limits.exit_max_deviation_ppm
        ),
    });
    lines.push(if public_head {
        format!(
            "node check: the local node's head against the public endpoint's before an entry; \
             over {max_head_lag_blocks} block(s) behind, exit-only (--max-head-lag-blocks)"
        )
    } else {
        "node check: no public endpoint to compare the local node's head with (--public-rpc): \
         left out"
            .into()
    });
    lines.push(
        "replica check: the pool's replica against the chain at its newest event's block, \
         before an entry"
            .into(),
    );
    lines
}

/// A public endpoint asked for its head: short of patience, since it is a
/// cross-check and the loop must not wait on it.
pub struct PublicHead {
    url: String,
    agent: ureq::Agent,
}

/// The block number in a JSON-RPC reply to `eth_blockNumber`.
pub fn head_of(reply: &serde_json::Value) -> Option<u64> {
    let text = reply.get("result")?.as_str()?;
    u64::from_str_radix(text.strip_prefix("0x")?, 16).ok()
}

impl PublicHead {
    pub fn new(url: &str) -> Self {
        Self {
            url: url.to_string(),
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(5))
                .build(),
        }
    }

    /// The endpoint's head, or why it could not be read. One try.
    pub fn read(&self) -> Result<u64, String> {
        let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": []});
        let reply = match self
            .agent
            .post(&self.url)
            .set("Content-Type", "application/json")
            .send_string(&body.to_string())
        {
            Ok(response) => response.into_string().map_err(|e| e.to_string())?,
            Err(ureq::Error::Status(code, _)) => return Err(format!("it answered {code}")),
            Err(ureq::Error::Transport(t)) => return Err(format!("{}", t.kind())),
        };
        let value: serde_json::Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
        head_of(&value).ok_or_else(|| "its answer holds no block number".to_string())
    }
}

/// The pool's state from what its `slot0()` and `liquidity()` answer.
pub fn pool_state_of(slot0: &[u8], liquidity: &[u8]) -> Result<PoolState> {
    let sqrt_price_x96 = word_of(slot0, 0, "slot0")?.to_be_bytes::<32>();
    let tick_word = word_of(slot0, 1, "slot0")?.to_be_bytes::<32>();
    let tick = i32::from_be_bytes(tick_word[28..32].try_into().expect("four bytes"));
    let liquidity = word_of(liquidity, 0, "liquidity")?;
    Ok(PoolState {
        sqrt_price_x96,
        tick,
        liquidity: u128::try_from(liquidity)
            .map_err(|_| anyhow!("liquidity() answered more than a uint128"))?,
    })
}

/// The replica's pool in the shape the check compares.
pub fn replica_state(sqrt_price_x96: U256, tick: i32, liquidity: u128) -> PoolState {
    PoolState {
        sqrt_price_x96: sqrt_price_x96.to_be_bytes::<32>(),
        tick,
        liquidity,
    }
}

/// What the trader's checks are told from outside its own node, for one
/// run at one step: the local node's head against the public one, and the
/// run's replica against the chain at the block of the newest event it was
/// fed. What cannot be read is said (`unread`), and entries then wait: an
/// exit is never held by any of it, so nothing here stops the step.
fn read_outside(
    head: &Stream<'_>,
    pool: Address,
    data: &lpbot_chain::RpcClient,
    public: Option<&PublicHead>,
    max_head_lag_blocks: u64,
) -> Outside {
    let mut outside = Outside::default();
    let mut unread = Vec::new();
    if let Some(public) = public {
        match data.block_number() {
            Ok(local) => {
                let public = match public.read() {
                    Ok(head) => Some(head),
                    Err(why) => {
                        println!(
                            "the public head could not be read ({why}); the local node is not \
                             compared with it at this step"
                        );
                        None
                    }
                };
                outside.heads = Some(Heads {
                    local,
                    public,
                    max_lag_blocks: max_head_lag_blocks,
                });
            }
            Err(e) => unread.push(format!("the local node's head: {e}")),
        }
    }
    let (sqrt_price_x96, tick, liquidity) = head.pool_state();
    let (_, block) = head.last();
    if block > 0 {
        let chain = data
            .eth_call(pool, &selector("slot0()"), block)
            .map_err(anyhow::Error::from)
            .and_then(|slot0| {
                let liquidity = data.eth_call(pool, &selector("liquidity()"), block)?;
                pool_state_of(&slot0, &liquidity)
            });
        match chain {
            Ok(chain) => {
                outside.replica = Some((replica_state(sqrt_price_x96, tick, liquidity), chain));
            }
            Err(e) => unread.push(format!("the pool at block {block}: {e:#}")),
        }
    }
    if !unread.is_empty() {
        outside.unread = Some(unread.join("; "));
    }
    outside
}

/// Sets the pause flag to exit once an exit has failed often enough in a
/// row, and prints the error that says what to do. The exit goes on being
/// tried either way.
fn raise(
    pause: &PauseFlag,
    id: &str,
    attempt: u32,
    max_failures: u32,
    reason: &str,
    now: u64,
) -> Result<()> {
    let raised = escalate(pause, id, attempt, max_failures, reason, AUTOMATIC, now)
        .map_err(|e| anyhow!("setting the pause flag to exit: {e}"))?;
    if let Some(error) = raised {
        eprintln!("error: {error}");
    }
    Ok(())
}

/// The custody `lpbot live` sends through.
pub enum CustodyArg {
    /// Anvil's development account, on a local fork only.
    TestAccount,
    /// The Safe and its roles modifier, the keeper signing through the
    /// signer's socket.
    Roles {
        safe: Address,
        roles: Address,
        role_key: B256,
        keeper: Address,
        socket: PathBuf,
    },
}

pub struct LiveArgs<'a> {
    pub runs: &'a [lpbot_core::ResolvedRun],
    pub root: &'a Path,
    pub results: &'a Path,
    pub chain: &'a str,
    /// Where transactions go and the chain is read back: the node, or a
    /// local fork in tests.
    pub rpc: &'a str,
    /// Where the run's history is caught up from: the local node.
    pub data_rpc: Option<&'a str>,
    pub custody: CustodyArg,
    pub confirmations: u64,
    pub every: std::time::Duration,
    pub steps: Option<u32>,
    pub pause: &'a PauseFlag,
    pub state_dir: PathBuf,
    pub limits: Limits,
    pub gas_cap_wei: u128,
    /// The longest an exit waits for gas under its cap, in seconds
    /// (`--exit-gas-wait`); `None`: for as long as gas stays over it.
    pub exit_gas_wait: Option<u64>,
    /// The watchdog's endpoint and the heartbeat key; `None` runs without
    /// a watchdog.
    pub heartbeat: Option<HeartbeatArg>,
    /// How often in a row an exit may fail before the pause flag is set to
    /// exit. The exit goes on being tried.
    pub max_exit_failures: u32,
    /// The seconds the pool's own average price is taken over; `None`
    /// leaves that comparison out.
    pub price_average: Option<u32>,
    /// The fee tiers the pair's other pool is looked for in, in order;
    /// empty leaves that comparison out.
    pub twin_fees: &'a [u32],
    /// A public endpoint whose head the local node's is compared with;
    /// `None` leaves that check out.
    pub public_rpc: Option<&'a str>,
    /// How many blocks the local node may be behind the public head.
    pub max_head_lag_blocks: u64,
}

fn code_len(node: &RpcNode<'_>, at: Address) -> Result<usize> {
    let code = node
        .client
        .call("eth_getCode", serde_json::json!([at, "latest"]))?;
    let text = code.as_str().unwrap_or("0x");
    Ok(text.trim_start_matches("0x").len() / 2)
}

/// The Safe's enabled modules: `getModulesPaginated(sentinel, 10)`.
fn safe_modules(node: &RpcNode<'_>, safe: Address) -> Result<Vec<Address>> {
    let mut data = lpbot_exec::abi::selector("getModulesPaginated(address,uint256)").to_vec();
    data.extend_from_slice(&U256::from(1u8).to_be_bytes::<32>());
    data.extend_from_slice(&U256::from(10u8).to_be_bytes::<32>());
    let out = node.call(Address::ZERO, safe, &data)?;
    let word = |i: usize| -> Result<U256> {
        out.get(i * 32..(i + 1) * 32)
            .map(U256::from_be_slice)
            .ok_or_else(|| anyhow!("getModulesPaginated answered too few bytes"))
    };
    let offset = word(0)?.to::<usize>() / 32;
    let count = word(offset)?.to::<usize>();
    (0..count)
        .map(|i| {
            let w = word(offset + 1 + i)?;
            Ok(Address::from_slice(&w.to_be_bytes::<32>()[12..]))
        })
        .collect()
}

/// Refuses every chain but a local fork: nothing is sent to mainnet before
/// M7, where the owner's first campaign is confirmed by hand.
pub fn check_chain(chain_id: u64) -> Result<()> {
    if chain_id != LOCAL_CHAIN_ID {
        bail!(
            "lpbot live sends to a local fork only (chain id {LOCAL_CHAIN_ID}) until M7 \
             (docs/PLAN.md), whose first campaign the owner confirms by hand; this node answers \
             chain id {chain_id}. Point --rpc at `anvil --fork-url <the node> --chain-id 31337`"
        );
    }
    Ok(())
}

/// The Safe's custody checked before anything is sent through it: the
/// modifier runs Roles v2.1.1, is the Safe's only module, and `member` (the
/// keeper, or the watchdog) is a plain account.
pub(crate) fn check_roles_custody(
    node: &RpcNode<'_>,
    safe: Address,
    roles: Address,
    member: Address,
) -> Result<()> {
    let code = node
        .client
        .call("eth_getCode", serde_json::json!([roles, "latest"]))?;
    let code = hex::decode(code.as_str().unwrap_or("0x").trim_start_matches("0x"))?;
    custody::check_roles_modifier(roles, &code)?;
    custody::check_safe_modules(&safe_modules(node, safe)?, roles)?;
    custody::check_members(&[(member, code_len(node, member)?)])?;
    Ok(())
}

/// Checks the custody before anything is sent.
fn preflight(node: &RpcNode<'_>, chain_id: u64, custody: &CustodyArg) -> Result<()> {
    match custody {
        CustodyArg::TestAccount => {
            if chain_id != LOCAL_CHAIN_ID {
                bail!(
                    "--test-account is for a local fork only (chain id {LOCAL_CHAIN_ID}); this \
                     node answers {chain_id}. Real custody is the Safe: --safe, --roles, \
                     --role-key, --keeper and --signer"
                );
            }
        }
        CustodyArg::Roles {
            safe,
            roles,
            keeper,
            ..
        } => check_roles_custody(node, *safe, *roles, *keeper)?,
    }
    Ok(())
}

/// Anvil's development key #2: public, accepted on chain id 31337 only,
/// where it signs the test trader's heartbeats.
pub const TEST_HEARTBEAT_KEY: &str =
    "5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a";

/// Where `lpbot live` sends its heartbeat, and the key it signs it with
/// (its own, not the keeper's).
pub struct HeartbeatArg {
    pub url: String,
    pub key: Key,
}

/// The trader's side of the watchdog: a signed beat at every step, the
/// counter kept in `<state>/heartbeat.json` so it only ever rises.
pub struct Beater {
    url: String,
    key: Key,
    chain_id: u64,
    holder: Address,
    counter: u64,
    path: PathBuf,
    agent: ureq::Agent,
}

impl Beater {
    pub fn new(
        arg: HeartbeatArg,
        chain_id: u64,
        holder: Address,
        state_dir: &Path,
    ) -> Result<Self> {
        let path = state_dir.join("heartbeat.json");
        let counter = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<serde_json::Value>(&text)?["counter"]
                .as_u64()
                .ok_or_else(|| anyhow!("{} has no counter", path.display()))?,
            Err(_) => 0,
        };
        Ok(Self {
            url: arg.url,
            key: arg.key,
            chain_id,
            holder,
            counter,
            path,
            agent: ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(10))
                .build(),
        })
    }

    /// The next beat at `now`: its counter above every one before, and
    /// above the time in milliseconds, so a lost counter file still rises.
    pub fn next(&mut self, now: u64) -> Result<lpbot_exec::watchdog::SignedBeat> {
        self.counter = (self.counter + 1).max(now.saturating_mul(1_000));
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::json!({"counter": self.counter}).to_string(),
        )?;
        std::fs::rename(&tmp, &self.path)?;
        lpbot_exec::watchdog::Heartbeat {
            chain_id: self.chain_id,
            holder: self.holder,
            time: now,
            counter: self.counter,
        }
        .sign(&self.key)
    }

    /// Sends a beat. A watchdog that cannot be reached is reported, not a
    /// reason to stop trading: its own silence clock is what acts.
    pub fn beat(&mut self, now: u64) -> Result<()> {
        let beat = self.next(now)?;
        match self
            .agent
            .post(&self.url)
            .set("Content-Type", "application/json")
            .send_string(&serde_json::to_string(&beat)?)
        {
            Ok(_) => Ok(()),
            Err(ureq::Error::Status(code, response)) => Err(anyhow!(
                "the watchdog refused the heartbeat ({code}): {}",
                response.into_string().unwrap_or_default()
            )),
            Err(ureq::Error::Transport(t)) => {
                Err(anyhow!("the watchdog could not be reached: {}", t.kind()))
            }
        }
    }
}

/// What live mode keeps in `<state>/state.json`: the block it first started
/// at, and each run's value in its value token then, for the automatic exit.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct LiveState {
    start_block: u64,
    #[serde(default)]
    start_values: std::collections::BTreeMap<String, String>,
}

fn save_live_state(path: &Path, state: &LiveState) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(state)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Follows the runs and carries out their actions until stopped.
pub fn live(args: LiveArgs<'_>) -> Result<()> {
    let client = lpbot_chain::RpcClient::new(args.rpc);
    let node = RpcNode { client: &client };
    let chain_id = {
        let v = client.call("eth_chainId", serde_json::json!([]))?;
        u64::from_str_radix(v.as_str().unwrap_or("0x0").trim_start_matches("0x"), 16)?
    };
    check_chain(chain_id)?;
    preflight(&node, chain_id, &args.custody)?;
    let (custody, socket) = match &args.custody {
        CustodyArg::TestAccount => {
            let key = Key::from_secret(&hex::decode(ANVIL_KEY)?)?;
            (
                Custody::TestAccount {
                    account: key.address(),
                },
                None,
            )
        }
        CustodyArg::Roles {
            safe,
            roles,
            role_key,
            keeper,
            socket,
        } => (
            Custody::Roles {
                safe: *safe,
                roles: *roles,
                role_key: *role_key,
                keeper: *keeper,
            },
            Some(socket.clone()),
        ),
    };
    let key = Key::from_secret(&hex::decode(ANVIL_KEY)?)?;
    let mut sign = |tx: &Eip1559Tx| -> Result<SignedTx> {
        match &socket {
            None => Ok(key.sign(tx)?),
            Some(path) => Ok(lpbot_signer::sign(path, tx)?.tx),
        }
    };
    std::fs::create_dir_all(&args.state_dir)?;
    let journal = Journal::new(args.state_dir.join("journal.jsonl"));
    // The action the journal holds open (left by a stop, or an exit still
    // to do) is settled before anything else, by the run it belongs to, at
    // every step until it is done.
    let entries = journal.read()?;
    if let Some(Entry::Intent { id, run, .. }) = open_entries(&entries).map(|open| open[0].clone())
    {
        if !args.runs.iter().any(|r| r.run_id == run) {
            bail!(
                "the journal {} has action {id} of run {run} left open, and this experiment \
                 has no such run: start `lpbot live` with the experiment it belongs to, so it \
                 is settled first",
                journal.path().display()
            );
        }
        println!(
            "action {id} is open in the journal (left by a stop, or an exit still to do); it \
             is settled first"
        );
    }
    let mut done = done_ids(&entries);
    // Actions are carried out only from the block live mode first started.
    let state_path = args.state_dir.join("state.json");
    let mut live_state = match std::fs::read_to_string(&state_path) {
        Ok(text) => serde_json::from_str::<LiveState>(&text)
            .with_context(|| format!("{} is not live mode's state", state_path.display()))?,
        Err(_) => {
            let state = LiveState {
                start_block: node.block_number()?,
                ..LiveState::default()
            };
            save_live_state(&state_path, &state)?;
            state
        }
    };
    let start_block = live_state.start_block;
    let mut beater = match args.heartbeat {
        Some(arg) => {
            let beater = Beater::new(arg, chain_id, custody.holder(), &args.state_dir)?;
            println!(
                "heartbeat to {} every step, signed by {:#x}",
                beater.url,
                beater.key.address()
            );
            Some(beater)
        }
        None => None,
    };
    println!(
        "live from block {start_block} on chain {chain_id}, holder {:#x}, journal {}",
        custody.holder(),
        journal.path().display()
    );
    let fees = FeePolicy {
        priority_wei: 1_000_000_000,
        cap_wei: args.gas_cap_wei,
        exit_cap_wei: args.gas_cap_wei.saturating_mul(5),
        exit_wait: args.exit_gas_wait,
        bump_ppm: 125_000,
        wait_blocks: 3,
        gas_margin_ppm: 300_000,
    };
    let mut actions = ActionLog::new();
    // Whether the exit-all the flag asks for has been carried out.
    let mut exited = false;
    // What each run's pool is held against, worked out at its first step.
    let mut watches: BTreeMap<String, PriceWatch> = BTreeMap::new();
    let public = args.public_rpc.map(PublicHead::new);
    // The node the runs are followed from: what the replica is a replica
    // of, and the head that is compared with the public one.
    let mut data_node: Option<lpbot_chain::RpcClient> = None;
    let mut hook = |setup: &RunSetup, head: &Stream<'_>| -> Result<()> {
        let snapshot = &setup.history.snapshot;
        let (factory, tokens) = crate::chain_cmd::chain_addresses(&setup.config, args.chain)?;
        let usdt = tokens.get("USDT").map(|(a, _)| *a);
        let pool = PoolInfo {
            address: setup.pool,
            token0: snapshot.token0,
            token1: snapshot.token1,
            fee: snapshot.state.fee_pips,
            tick_spacing: snapshot.state.tick_spacing,
            zero_first: usdt
                .into_iter()
                .filter(|t| *t == snapshot.token0 || *t == snapshot.token1)
                .collect(),
        };
        let value = tokens
            .get(&setup.strategy.value_token)
            .map(|(a, _)| *a)
            .ok_or_else(|| {
                anyhow!(
                    "value token {} is not in the config",
                    setup.strategy.value_token
                )
            })?;
        let mut trader = Trader {
            node: &node,
            chain_id,
            custody: custody.clone(),
            contracts: MAINNET,
            pool,
            limits: args.limits,
            fees,
            gas_cap: args.gas_cap_wei,
            journal: journal.clone(),
            actions: std::mem::take(&mut actions),
            watch: PriceWatch::default(),
            outside: Outside::default(),
        };
        let run_id = &setup.info.run_id;
        // What the pool's price is held against: worked out once a run,
        // and said, with every check that is left out.
        trader.watch = match watches.get(run_id) {
            Some(watch) => *watch,
            None => {
                if let Some(problem) = args.limits.exit_problem(trader.pool.fee) {
                    bail!("{run_id}: {problem}");
                }
                let (twin, passed_over) = twin_pool(
                    &node,
                    custody.sender(),
                    factory,
                    &trader.pool,
                    args.twin_fees,
                )?;
                let watch = PriceWatch {
                    average_seconds: args.price_average,
                    twin_pool: twin.map(|(_, at)| at),
                };
                trader.watch = watch;
                let references = trader.references()?;
                for line in startup_lines(
                    &args.limits,
                    trader.pool.fee,
                    args.max_exit_failures,
                    &watch,
                    twin,
                    &passed_over,
                    &references,
                    public.is_some(),
                    args.max_head_lag_blocks,
                ) {
                    println!("{run_id}: {line}");
                }
                watches.insert(run_id.clone(), watch);
                watch
            }
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut wait = || std::thread::sleep(std::time::Duration::from_secs(4));
        let value_is_token0 = value == snapshot.token0;
        // The automatic exit: the holder's value through the run's loss
        // limit since live mode started sets the flag to exit.
        let worth = trader.value(value_is_token0)?;
        let start = match live_state.start_values.get(run_id) {
            Some(text) => text
                .parse::<U256>()
                .map_err(|e| anyhow!("{}: start value of {run_id}: {e}", state_path.display()))?,
            None => {
                live_state
                    .start_values
                    .insert(run_id.clone(), worth.to_string());
                save_live_state(&state_path, &live_state)?;
                worth
            }
        };
        if !matches!(args.pause.state(), State::Exiting(_)) {
            if let Some(why) =
                lpbot_exec::trader::automatic_exit(&setup.settings.loss_limit, start, worth)
            {
                args.pause
                    .set(true, &format!("{run_id}: {why}"), AUTOMATIC, now)
                    .map_err(|e| anyhow!("setting the pause flag to exit: {e}"))?;
                println!("automatic exit, {run_id}: {why}");
            }
        }
        let head_block = node.block_number()?;
        let pending = pending_actions(
            run_id,
            head.steps(),
            start_block,
            head_block.saturating_sub(args.confirmations),
            &done,
        );
        // Before an entry is checked, the trader is told what only this
        // loop can read: the heads, and the replica against the chain.
        // Read once a step, and not at all for an exit, which none of it
        // holds: an exit never waits on a public endpoint.
        let mut read: Option<Outside> = None;
        let mut outside = || -> Outside {
            read.get_or_insert_with(|| {
                let data = data_node.get_or_insert_with(|| {
                    let url = args.data_rpc.map(str::to_string).unwrap_or_else(|| {
                        setup
                            .config
                            .chains
                            .get(args.chain)
                            .map(|chain| chain.rpc.local.clone())
                            .unwrap_or_default()
                    });
                    lpbot_chain::RpcClient::new(url)
                });
                read_outside(
                    head,
                    setup.pool,
                    data,
                    public.as_ref(),
                    args.max_head_lag_blocks,
                )
            })
            .clone()
        };
        // The action the journal holds open is settled before anything
        // else, and then the exit-all the flag asks for. While an exit is
        // still to do, nothing else of this step is sent.
        let settled = trader.settle(
            run_id,
            args.pause,
            args.max_exit_failures,
            exited,
            value_is_token0,
            now,
            &mut outside,
            &mut sign,
            &mut wait,
            60,
        )?;
        for line in &settled.said {
            println!("{line}");
        }
        if let Some(error) = &settled.raised {
            eprintln!("error: {error}");
        }
        exited = settled.exited;
        // The flag as it is now: an exit that keeps failing may just have
        // set it.
        let state = args.pause.state();
        if !settled.waiting {
            for action in pending {
                if kind_of(&action.name, &action.steps) == Kind::Entry {
                    trader.outside = outside();
                }
                let result = trader.act(
                    &action.id,
                    run_id,
                    &action.name,
                    &action.steps,
                    &state,
                    now,
                    &mut sign,
                    &mut wait,
                );
                done.insert(action.id.clone());
                match result? {
                    Ok(acted) => println!(
                        "{run_id} {} at block {}: {} transaction(s), {:?}",
                        action.name,
                        action.block,
                        acted.landed.len(),
                        acted.outcome
                    ),
                    // An exit still to do: it is in the journal as the
                    // open action, and nothing after it is sent before it
                    // is done.
                    Err(Refusal::PutOff { attempt, reason }) => {
                        println!(
                            "{run_id} {} at block {}: put off (try {attempt} in a row), to be \
                             tried again at the next step: {reason}",
                            action.name, action.block
                        );
                        raise(
                            args.pause,
                            &action.id,
                            attempt,
                            args.max_exit_failures,
                            &reason,
                            now,
                        )?;
                        break;
                    }
                    Err(refusal) => {
                        // An entry, or an exit with nothing of it to do:
                        // kept in the journal, closed, so it is not tried
                        // again.
                        journal.append(&Entry::Intent {
                            id: action.id.clone(),
                            run: run_id.clone(),
                            campaign: action.steps.first().map_or(0, |r| r.campaign),
                            action: action.name.clone(),
                            steps: action.steps.clone(),
                        })?;
                        journal.append(&Entry::Abandoned {
                            id: action.id.clone(),
                            reason: refusal.to_string(),
                        })?;
                        println!(
                            "{run_id} {} at block {}: not carried out: {refusal}",
                            action.name, action.block
                        );
                    }
                }
            }
        }
        actions = std::mem::take(&mut trader.actions);
        // Alive and done with this step: tell the watchdog.
        if let Some(beater) = beater.as_mut() {
            if let Err(e) = beater.beat(now) {
                println!("heartbeat not delivered: {e:#}");
            }
        }
        Ok(())
    };
    let journal_dir = args.state_dir.join("paper");
    crate::paper_cmd::follow(&mut crate::paper_cmd::PaperArgs {
        runs: args.runs,
        root: args.root,
        results: args.results,
        journal: &journal_dir,
        chain: args.chain,
        rpc: args.data_rpc,
        every: args.every,
        check_every: u32::MAX,
        steps: args.steps,
        pause: args.pause,
        // A live run that cannot follow its node ends, as before: what it
        // does while blind is the watchdog's and the operator's.
        wait_for_node: false,
        on_head: Some(&mut hook),
    })
    .context("following the run")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lpbot_core::Step;

    fn record(block: u64, campaign: u32, action: &str) -> StepRecord {
        StepRecord {
            block,
            time: block * 12,
            campaign,
            action: action.into(),
            sqrt_price_x96: U256::from(1u8) << 96,
            step: Step::Swap {
                zero_for_one: true,
                amount_in: U256::from(1u8),
                amount_out: U256::from(1u8),
            },
        }
    }

    #[test]
    fn only_new_confirmed_actions_are_carried_out_and_each_once() {
        let steps = [
            record(100, 1, "open"),
            record(150, 1, "close"),
            record(150, 1, "close"),
            record(160, 2, "open"),
            record(170, 2, "withdraw"),
        ];
        let done = BTreeSet::new();
        // Started at block 120; the head is at 172 with 3 confirmations.
        let actions = pending_actions("r", &steps, 120, 169, &done);
        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["r/150/1/close", "r/160/2/open"]);
        assert_eq!(actions[0].steps.len(), 2, "one action, both its steps");
        // Once journaled, never again.
        let done: BTreeSet<String> = ["r/150/1/close".to_string()].into();
        let again = pending_actions("r", &steps, 120, 175, &done);
        let ids: Vec<&str> = again.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["r/160/2/open", "r/170/2/withdraw"]);
    }

    #[test]
    fn nothing_is_sent_but_to_a_local_fork_before_m7() {
        assert!(check_chain(LOCAL_CHAIN_ID).is_ok());
        let refused = check_chain(1).unwrap_err().to_string();
        assert!(
            refused.contains("until M7") && refused.contains("chain id 1"),
            "{refused}"
        );
        assert!(check_chain(100).is_err());
    }

    #[test]
    fn heartbeats_rise_across_restarts_and_verify_against_the_key() {
        let dir = std::env::temp_dir().join(format!("lpbot-beater-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = || Key::from_secret(&hex::decode(TEST_HEARTBEAT_KEY).unwrap()).unwrap();
        let holder = Address::repeat_byte(0x5a);
        let arg = || HeartbeatArg {
            url: "http://127.0.0.1:1/heartbeat".into(),
            key: key(),
        };
        let mut beater = Beater::new(arg(), 31_337, holder, &dir).unwrap();
        let first = beater.next(1_000).unwrap();
        let second = beater.next(1_000).unwrap();
        assert!(second.beat.counter > first.beat.counter);
        // Restarted: the counter carries on from the file.
        let mut again = Beater::new(arg(), 31_337, holder, &dir).unwrap();
        assert!(again.next(1_000).unwrap().beat.counter > second.beat.counter);
        // Lost: it still rises past the old one, with the clock.
        std::fs::remove_file(dir.join("heartbeat.json")).unwrap();
        let mut lost = Beater::new(arg(), 31_337, holder, &dir).unwrap();
        assert!(lost.next(1_001).unwrap().beat.counter > second.beat.counter);
        let guard = lpbot_exec::watchdog::Guard {
            chain_id: 31_337,
            holder,
            trader: key().address(),
            max_skew: 60,
            grace: 600,
        };
        let mut heard = lpbot_exec::watchdog::Heard::default();
        guard.accept(&mut heard, &first, 1_000, 0).unwrap();
        // Nothing listens on port 1: reported, not a panic.
        assert!(beater.beat(1_002).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_longest_an_exit_waits_for_gas_is_a_duration_or_left_out() {
        assert_eq!(parse_exit_gas_wait(None).unwrap(), None);
        assert_eq!(parse_exit_gas_wait(Some("1h")).unwrap(), Some(3_600));
        assert_eq!(parse_exit_gas_wait(Some(" 30m ")).unwrap(), Some(1_800));
        assert_eq!(parse_exit_gas_wait(Some("90s")).unwrap(), Some(90));
        // Never read as no limit when it cannot be read as one.
        for bad in ["", "0s", "none", "60", "-1h", "soon"] {
            let error = parse_exit_gas_wait(Some(bad)).unwrap_err().to_string();
            assert!(error.contains("--exit-gas-wait"), "{bad}: {error}");
        }
    }

    #[test]
    fn the_twin_fee_tiers_are_read_in_order_and_none_is_none() {
        assert_eq!(parse_twin_fees("500,3000").unwrap(), [500, 3_000]);
        assert_eq!(
            parse_twin_fees(" 3000 , 500,100 ").unwrap(),
            [3_000, 500, 100]
        );
        assert!(parse_twin_fees("none").unwrap().is_empty());
        assert!(parse_twin_fees("").unwrap().is_empty());
        for bad in ["0.3%", "500,", "0", "1000000", "500;3000"] {
            let error = parse_twin_fees(bad).unwrap_err().to_string();
            assert!(error.contains("--twin-fees"), "{bad}: {error}");
        }
    }

    /// A node that answers the calls it was given answers for.
    struct Answers(std::collections::HashMap<(Address, Vec<u8>), Vec<u8>>);

    impl Node for Answers {
        fn next_nonce(&self, _: Address) -> Result<u64> {
            unimplemented!()
        }
        fn base_fee(&self) -> Result<u128> {
            unimplemented!()
        }
        fn block_number(&self) -> Result<u64> {
            unimplemented!()
        }
        fn send_raw(&self, _: &[u8]) -> Result<B256> {
            unimplemented!()
        }
        fn receipt(&self, _: B256) -> Result<Option<(u64, bool)>> {
            unimplemented!()
        }
        fn transaction_known(&self, _: B256) -> Result<bool> {
            unimplemented!()
        }
        fn mined_nonce(&self, _: Address) -> Result<u64> {
            unimplemented!()
        }
        fn estimate_gas(&self, _: Address, _: Address, _: &[u8]) -> Result<u64> {
            unimplemented!()
        }
        fn call(&self, _: Address, to: Address, data: &[u8]) -> Result<Vec<u8>> {
            self.0
                .get(&(to, data.to_vec()))
                .cloned()
                .ok_or_else(|| anyhow!("no answer for {to:#x} {}", hex::encode(data)))
        }
    }

    fn words(ws: &[U256]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_be_bytes::<32>()).collect()
    }

    fn a_pool(fee: u32) -> PoolInfo {
        PoolInfo {
            address: Address::repeat_byte(0x88),
            token0: Address::repeat_byte(0x0a),
            token1: Address::repeat_byte(0x0c),
            fee,
            tick_spacing: 60,
            zero_first: Vec::new(),
        }
    }

    /// The pair's other pool is the first fee tier given that is not the
    /// run's own, exists, has a price and has at least a hundredth of the
    /// run's own pool's liquidity at it.
    #[test]
    fn the_twin_is_the_first_other_pool_of_the_pair_with_a_price_and_liquidity() {
        let factory = Address::repeat_byte(0xfa);
        let pool = a_pool(3_000);
        let get_pool = |fee: u32| {
            let mut data = selector("getPool(address,address,uint24)").to_vec();
            data.extend(words(&[
                address_word(pool.token0),
                address_word(pool.token1),
                U256::from(fee),
            ]));
            (factory, data)
        };
        let (dead, empty, thin, deep) = (
            Address::repeat_byte(0xd1),
            Address::repeat_byte(0xd2),
            Address::repeat_byte(0xd3),
            Address::repeat_byte(0xd4),
        );
        let mut answers = std::collections::HashMap::new();
        // 100: no such pool. 500: no price. 10000: a price, no liquidity.
        // 300: under a hundredth of the run's pool's 900. 200: a hundredth.
        answers.insert(get_pool(100), words(&[U256::ZERO]));
        answers.insert(get_pool(500), words(&[address_word(dead)]));
        answers.insert(get_pool(10_000), words(&[address_word(empty)]));
        answers.insert(get_pool(300), words(&[address_word(thin)]));
        answers.insert(get_pool(200), words(&[address_word(deep)]));
        let price = U256::from(1u8) << 96;
        for (at, sqrt, liquidity) in [
            (pool.address, price, 900u16),
            (dead, U256::ZERO, 0),
            (empty, price, 0),
            (thin, price, 8),
            (deep, price, 9),
        ] {
            answers.insert(
                (at, selector("slot0()").to_vec()),
                words(&[sqrt, U256::ZERO]),
            );
            answers.insert(
                (at, selector("liquidity()").to_vec()),
                words(&[U256::from(liquidity)]),
            );
        }
        let node = Answers(answers);
        let from = Address::repeat_byte(1);
        let (twin, passed_over) = twin_pool(
            &node,
            from,
            factory,
            &pool,
            &[3_000, 100, 500, 10_000, 300, 200],
        )
        .unwrap();
        assert_eq!(twin, Some((200, deep)));
        assert_eq!(passed_over.len(), 4, "{passed_over:?}");
        assert!(passed_over[0].contains("no pool with a fee of 100"));
        assert!(passed_over[1].contains("has no price"));
        assert!(passed_over[2].contains("too little liquidity") && passed_over[2].contains("(0,"));
        assert!(
            passed_over[3].contains("too little liquidity")
                && passed_over[3].contains("(8, under a hundredth of this pool's 900)"),
            "{passed_over:?}"
        );
        // The run's own fee tier is never its twin, and with nothing else
        // given there is none.
        let (twin, passed_over) = twin_pool(&node, from, factory, &pool, &[3_000]).unwrap();
        assert_eq!((twin, passed_over.len()), (None, 0));
        assert_eq!(twin_pool(&node, from, factory, &pool, &[]).unwrap().0, None);
        let (twin, passed_over) = twin_pool(&node, from, factory, &pool, &[100, 500]).unwrap();
        assert_eq!((twin, passed_over.len()), (None, 2));
        // A factory that does not answer is an error, not a missing twin.
        assert!(twin_pool(&node, from, factory, &pool, &[777]).is_err());
    }

    fn defaults() -> Limits {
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

    /// When a run starts it is told what an exit is held to, which checks
    /// run and which are left out for want of what they need.
    #[test]
    fn a_run_is_told_at_its_start_which_checks_run_and_which_are_left_out() {
        let twin = Some((500, Address::repeat_byte(0xd3)));
        let both = PriceWatch {
            average_seconds: Some(300),
            twin_pool: Some(Address::repeat_byte(0xd3)),
        };
        let read = References {
            average_tick: Some(-200_100),
            average_missing: None,
            twin_tick: Some(-200_090),
        };
        let lines = startup_lines(&defaults(), 3_000, 5, &both, twin, &[], &read, true, 2);
        let text = lines.join("\n");
        assert!(
            text.contains("less the pool's fee of 3000 ppm, less 3000 ppm")
                && text.contains("at most 5991 ppm under that price")
                && text.contains("after 5 tries in a row the pause flag goes to exit"),
            "{text}"
        );
        assert!(
            text.contains("its own 300 s average (tick -200100 now)"),
            "{text}"
        );
        assert!(text.contains("the pair's 500 pool"), "{text}");
        assert!(
            text.contains("over 99 ticks (10000 ppm")
                && text.contains("over 295 ticks (30000 ppm")
                && text.contains("from the pair's other pool"),
            "{text}"
        );
        assert!(text.contains("over 2 block(s) behind, exit-only"), "{text}");
        assert!(text.contains("replica check"), "{text}");
        assert!(
            !text.contains("left out") && !text.contains("NO FLOOR"),
            "{text}"
        );

        // Nothing given: every check that needs something is said to be
        // left out, and that an exit then has no floor.
        let nothing = PriceWatch::default();
        let lines = startup_lines(
            &defaults(),
            500,
            5,
            &nothing,
            None,
            &["the pair has no pool with a fee of 3000".to_string()],
            &References::default(),
            false,
            2,
        );
        let text = lines.join("\n");
        assert!(text.contains("at most 3499 ppm under that price"), "{text}");
        assert!(text.contains("average is left out"), "{text}");
        assert!(
            text.contains("the pair has no pool with a fee of 3000"),
            "{text}"
        );
        assert!(text.contains("no other pool of the pair"), "{text}");
        assert!(text.contains("NO FLOOR"), "{text}");
        assert!(text.contains("--public-rpc): left out"), "{text}");

        // No twin, the average alone: it is the exits' floor, and the run
        // is told what that means in a fast fall.
        let average = PriceWatch {
            average_seconds: Some(300),
            twin_pool: None,
        };
        let lines = startup_lines(&defaults(), 3_000, 5, &average, None, &[], &read, false, 2);
        let text = lines.join("\n");
        assert!(
            text.contains("from its average; an exit's swap is put off")
                && text.contains("about the averaging time"),
            "{text}"
        );
        // An average asked for that the pool cannot give, and no twin.
        let unread = References {
            average_missing: Some("execution reverted: OLD".into()),
            ..References::default()
        };
        let lines = startup_lines(
            &defaults(),
            3_000,
            5,
            &average,
            None,
            &[],
            &unread,
            false,
            2,
        );
        let text = lines.join("\n");
        assert!(
            text.contains("cannot be read (execution reverted: OLD)")
                && text.contains("Entries wait while it cannot")
                && text.contains("NO FLOOR"),
            "{text}"
        );
    }

    #[test]
    fn the_public_head_is_read_from_the_reply_or_not_at_all() {
        let reply = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        assert_eq!(
            head_of(&reply(r#"{"jsonrpc":"2.0","id":1,"result":"0x1954a84"}"#)),
            Some(26_561_156)
        );
        for bad in [
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32005,"message":"rate limited"}}"#,
            r#"{"result":26561156}"#,
            r#"{"result":"26561156"}"#,
            r#"{"result":"0xzz"}"#,
            r#"{}"#,
        ] {
            assert_eq!(head_of(&reply(bad)), None, "{bad}");
        }
        // Nothing listens on port 1: said, not waited for nor a panic.
        let unreachable = PublicHead::new("http://127.0.0.1:1");
        assert!(unreachable.read().is_err());
    }

    #[test]
    fn the_replica_and_the_chain_are_put_in_the_same_shape() {
        let sqrt = U256::from(0x1234_5678_9abc_def0u64) << 64;
        // slot0: the price, then the tick as an int24 in a word.
        let minus = U256::MAX - U256::from(200_099u32);
        let slot0 = words(&[sqrt, minus, U256::ZERO]);
        let liquidity = words(&[U256::from(77u8)]);
        let chain = pool_state_of(&slot0, &liquidity).unwrap();
        assert_eq!(chain.tick, -200_100);
        assert_eq!(chain.liquidity, 77);
        assert_eq!(chain, replica_state(sqrt, -200_100, 77));
        assert_ne!(chain, replica_state(sqrt, -200_100, 78));
        assert_ne!(chain, replica_state(sqrt + U256::from(1u8), -200_100, 77));
        // Short answers are refused, not read as zeros.
        assert!(pool_state_of(&slot0[..40], &liquidity).is_err());
        assert!(pool_state_of(&slot0, &[]).is_err());
        assert!(pool_state_of(&slot0, &words(&[U256::MAX])).is_err());
    }

    #[test]
    fn the_journals_intents_are_what_was_done() {
        let entries = [
            Entry::Intent {
                id: "r/150/1/close".into(),
                run: "r".into(),
                campaign: 1,
                action: "close".into(),
                steps: Vec::new(),
            },
            Entry::Abandoned {
                id: "r/150/1/close".into(),
                reason: "x".into(),
            },
        ];
        assert_eq!(done_ids(&entries), ["r/150/1/close".to_string()].into());
    }
}
