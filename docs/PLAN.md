# Implementation plan: from forward runs to real positions

Written on 28 November 2026 at the owner's request. It covers phases 3 to 5 of the build plan in `docs/DESIGN.md` (simulation mode, custody and executor, live trials) and the selector that decides what trades. `docs/DESIGN.md` stays the source of truth for what the bot does; this file says in what order to build it, where each piece goes, and what must be shown before the next one starts. When a milestone lands, its behaviour moves into the design and its line here is marked done.

## Where it stands

What exists: the pool maths and replica, the stored history (now kept current by a nightly job), the replay engine, backtests, forward runs of frozen rules, the agent mode with panels and scoring, and `lpbot select` (walk-forward and the ladder). What does not: anything that touches funds. `crates/exec` is one empty trait, `crates/risk` holds two limits, and `lpbot run` refuses every mode but `backtest`.

What the research says, plainly: no rule and no agent has yet earned real positions. The one family whose order held up on months it was not chosen on (dollars placed after a fall, only while the month is up) made about a point a year over cash on five to fifteen campaigns a run. Choosing its gate month by month then failed over 38 months, and on 8 December 2026 no forward run passed the example ladder (`docs/AUDIT.md`). So this plan builds the path to real positions and the measurement that decides who gets on it. It does not assume anything will pass.

That is consistent with the design: the path to small live trials is short on purpose, because several things are settled only with real positions (what a fill really costs, how late an action lands, whether the fee share matches). The plan therefore has two tracks that run side by side: the plumbing (milestones M1 to M9) and the evidence (E1 to E10).

## The target

```text
candidates                selector                 allocator            trader (one process, always up)
  rules  (experiments/*.yml)  ladder: gates    ->   approved plan   ->   for each candidate: a sleeve of capital
  agents (decisions files)    standings, shares     (owner signs off)      engine: the same code as the backtest
                                                                            | actions
                                                                           risk engine: shrink or veto
                                                                            | allowed actions
                                                                           executor: plan, simulate, bound,
                                                                             sign, submit, track, reconcile
                                                                            |
                                                              signer -> roles module -> Safe -> Uniswap
                                                                            ^
                              watchdog (another machine) ------------------ +   exit paths: automatic, operator, watchdog
```

One sentence each:

- A **candidate** is a run: a frozen rule file or an agent of a panel. Nothing new here.
- The **selector** holds every forward run against the owner's gates and proposes shares. It exists; it gains a schedule, demotion and an approval step.
- The **allocator** turns an approved plan into sleeves: how much of the Safe's capital each candidate may use.
- The **trader** is the engine following the chain's head instead of replaying stored days. In paper mode its positions are virtual; in live mode the executor carries them out.
- The **risk engine** sits between the engine and the executor and can only shrink or refuse.
- The **executor** is the only code that builds transactions; the **signer** is the only process that holds the key.

## Rules this plan keeps

- **Same code in every mode.** The engine that decides is the one the backtests ran. Only the clock, the data source and the executor differ. A paper run and a forward replay of the same file must agree block for block; a difference is a bug, and that is M2's gate.
- **Integer maths for amounts.** Everything the executor puts in a transaction comes from the ported pool maths, never from a float.
- **The chain is the source of truth.** After every transaction, and at every start, positions and balances are read back. Local files are a journal, not a state.
- **No custom contract.** A Safe with the Zodiac Roles module; the one non-Rust piece is the TypeScript script that applies the roles policy.
- **No paid RPC.** The local node decides; public endpoints cross-check and serve the exit-only fallback; private submission uses a free relay.
- **Funds are the owner's.** Creating the Safe, applying the policy, making and funding keys, and every approval of capital are the owner's steps. A session writes the code, the fork tests and the runbook, and never holds a key, a password or a seed. "What the owner does" below lists them.
- **New tables need the owner's yes.** The viewer knows eighteen tables: the owner approved this plan's two, `standings` and `transactions`, on 29 November 2026.

## The pieces

### 1. The trader: paper mode first (`crates/sim`, `crates/cli`)

Today a forward run is replayed from stored days each time `lpbot run` is called. The trader is that loop made continuous: `lpbot paper <experiment>` (and later `lpbot live`) follows the head with `lpbot_data::live::Follower`, which already keeps a finalized base, a tail of blocks and a rebuild on a reorg, and hands each block to the engine.

What has to change in the engine:

- **Feed.** `Engine` takes its blocks from a slice of stored history. Give it a source trait with two implementations: stored days (today) and the follower. The catch-up in `agent_cmd::sync` already does the hard part for one pool.
- **Executor seam.** `Engine::execute` both decides amounts and books them. Split it: the engine emits an `Action` (the enum exists: open, close, flip, withdraw, recenter), an `Executor` returns a `Fill` (what went in and out, fees collected, gas paid, the block), and the engine books the fill. `SimExecutor` is today's code moved, so backtests do not change by a unit; M3's gate checks that.
- **Reorgs.** A decision made on a block that is later replaced is made again on the new one. In paper mode that is a rebuild from the finalized base, as the watcher does. In live mode an action already sent is tracked by its transaction, not by the block it was decided on.
- **Results.** The same six tables, written as the run goes, with the run's mode recorded. Agents in the trader read decisions exactly as a forward run does: the trader, not the agent's session, enforces stops, time limits and the loss limit between looks, so a session that fails to wake leaves a position guarded.

### 2. Sleeves: several candidates in one Safe (`crates/exec`, new `book` module)

One Safe holds every candidate's capital. Each candidate has a sleeve: a ledger entry of how much of each token is its own, and which position NFTs it opened. A position is attributed by the token id minted in the transaction the journal recorded for that candidate's campaign. Idle money is pooled in the Safe and split only in the ledger.

- The sum of the sleeves never exceeds what the Safe holds; reconciliation checks it at every start and after every transaction, and a shortfall halts new entries.
- An NFT in the Safe that no sleeve owns (the owner acting by hand) is reported and left alone.
- Resizing happens at campaign boundaries. An open campaign is never cut to rebalance; a demoted candidate's campaign is closed by its own exit rules or by the owner.

### 3. Selector to allocator (`crates/cli/src/select_cmd.rs`)

- `lpbot select list`: every candidate in one place, rule or agent: where it is defined, its rung, days forward, campaigns, result, what it still needs. This answers "what do we have that could be deployed" from one command.
- The ladder on a schedule: nightly after the history job, replay the frozen rules, then `lpbot select ladder`. Cron, as the history job is.
- **Approval.** `lpbot select ladder` writes a proposed plan. `lpbot select approve <plan>` records the owner's yes with the plan's hash; the trader reads only approved plans and refuses one whose hash does not match. A plan moves no money by itself.
- **Families and bets** (built on 8 December 2026, after the audit's actions 4 and 10). A track may name `families` in place of `results`: the runs of one rule are then one candidate, judged on the average of all its runs against its own gates and against its random-entry twins, dropped when it loses and parked when it never trades; families of one bet share one allocation; and the plan carries one joint equity line for the track and for each bet (`docs/DESIGN.md`, "Families"; `crates/cli/src/select_family.rs`). `selection/ladder.proposed.yml` holds the audit's numbers, which the owner has not confirmed. The `standings` table still holds runs: families in the viewer are not built.
- **Demotion.** A live candidate that falls back through a gate (drawdown, result, or live results that stop tracking its forward twin) returns to forward: no new entries, sleeve back to cash once its campaign ends.
- **Tracking.** Every live candidate keeps its forward run going on the same blocks. The gap between the two, campaign by campaign, is the measure of what the simulation misses, and it is a gate of its own (`max_tracking_gap_pct`, the owner's to set).

### 4. Risk engine (`crates/risk`)

The table in the design, in the order live-small needs it. Each check is a pure function with a test that trips it.

| First (before any real position) | Later |
| --- | --- |
| Notional caps: per pool, per candidate, in total | Inventory skew per token |
| Minimum range width | Depeg distance on correlated pairs |
| Pool price against its own time-weighted price and against a second pool of the pair | Exchange feed checks (no feed is stored yet) |
| Slippage bound on any swap leg | Event calendar |
| Gas cap; actions per pool per day | |
| Loss limit (exists) and the global pause flag | |
| Node behind the public head: exit-only | |
| Replica differs from the chain: halt the pool | |

**Which check runs on which action** (8 December 2026, after `docs/AUDIT.md` F7: three of these were written and tested but called by nothing). The trader's pre-trade path is `lpbot_exec::trader::check`. An entry is an action that mints. An exit is one that mints nothing: a close, a withdrawal, a flip or a recentre whose new range could not open, `exit-all` and the automatic exit.

| Check | On an entry | On an exit |
| --- | --- | --- |
| Pause flag | Held | Passes |
| Tolerance within `--max-slippage-ppm` | `--slippage-ppm` | `--exit-slippage-ppm` (default: `--slippage-ppm`) |
| Gas cap, actions per pool per day | Held | Passes |
| Minimum range width | Refused under it | Nothing to check |
| Swap against the pool's price | The engine's rate at most `--max-swap-impact-ppm` under it | The pool's fee and the exit tolerance together at most `--exit-max-swap-impact-ppm` |
| Pool price against its own average and its twin pool (`check_price`) | Held beyond `--max-price-gap-ppm` (1%) from either; held while an average that was asked for cannot be read | The floor (`check_exit_price`): its swap is put off beyond `--exit-max-deviation-ppm` (3%) from the twin pool, or with no twin from the pool's own average. Taking the liquidity out is never held |
| Node behind the public head (`node_mode`) | Held: exit-only | Passes |
| Replica differs from the chain (`check_replica`) | Refused | Passes: an exit is carried out on what the chain itself shows |

- An entry that is held or refused is given up, as before, and the engine's next decision is waited for. An exit that is put off stays open and is tried again at every step (piece 5).
- The average is the pool's own oracle over `--price-average-window` (5 minutes); the twin is the first pool of the pair, among `--twin-fees` (500, 3000), that is not the run's own and has at least a hundredth of its liquidity at the price, found through the factory. The public head needs `--public-rpc`. Whatever is not given is left out, and `lpbot live` says so for each run when it starts.
- The replica is compared with the node it follows (`--data-rpc`) at the block of the newest event it was fed, and the public head is read, only before an entry: an exit never waits on a public endpoint.
- Not wired: the caps per pool and in total (`fit_sleeves`), which wait for the sleeves of piece 2.

### 5. Executor (`crates/exec`)

Seven steps, as the design lists them, each its own module so each can be tested alone.

1. **Plan.** From an action and the chain's state to exact calls: position manager `mint`, `increaseLiquidity`, `decreaseLiquidity`, `collect`, `burn`; router single-pool swap; token approvals; batched through the Safe's MultiSend and sent as one call to the roles module. Calldata encoding is hand-written against the ABIs with test vectors, as the pool maths was.
2. **Simulate.** The whole transaction against the local node's latest state, then the balances and the position read in the same simulated block (`eth_simulateV1` on Reth; revm in-process if the node's version lacks it; check before building). Reject when the outcome differs from the plan.
3. **Bound.** Minimum amounts, a price limit on the swap, a deadline, so the transaction reverts when the pool moved.
4. **Sign.** Hand the unsigned transaction to the signer (piece 7).
5. **Submit.** Private relay on mainnet for everything; the local node's public mempool only for an exit when the relay does not include it in time.
6. **Track.** Journal the intent, the hash and the receipt; own the nonce; replace a stuck transaction with a higher fee up to the cap. Exits ignore the cap.
7. **Reconcile.** Read positions and balances back; the fill the engine books is what the chain shows, not what the plan hoped.

The journal is append-only, one JSON line a step, under `data/journal/` (local, never committed). A crash between any two steps is recovered by reading the journal's last intent and the chain: a mint that landed is adopted, one that did not is planned again.

**Exits** (8 December 2026, `docs/AUDIT.md` F7 and action 16; `docs/DESIGN.md`, "Execution", has it in full).

- **Bound.** An entry's swap is still held to the engine's own rate less the tolerance, so an entry the market has moved away from is refused. An exit's swap is held to the pool as it is when it is sent: at least the amount at the pool's price read from the chain, less the pool's fee, less the exit tolerance. The liquidity is taken out first, the chain is read again, and what the holder then has is sold.
- **Floor.** That price is not trusted alone: the swap is not sent while the pool is over `--exit-max-deviation-ppm` from the pair's other pool (with none, from its own average).
- **Tried again.** An exit that is refused by a check, would fail in simulation, reverts or stays pending is journaled as put off (`put_off`) and stays the journal's open action. `lpbot live` settles the open action first at every step (`Trader::settle`, `Trader::resume`), from the chain, so a step that landed is never sent again, and sends nothing else of the run meanwhile. After `--max-exit-failures` tries in a row (5) it sets the pause flag to exit and prints what to do; the exit goes on being tried. A try that gas over the exits' cap put off counts among them, and with `--exit-gas-wait` the exit is sent whatever gas costs once that long has passed since the first such try. Under that flag an engine's exit gives way to the exit-all, which takes out whatever the chain holds.
- **Not changed:** a close is still sent as separate calls, each through the roles module, not as one MultiSend batch. That is the owner's decision below.

New dependencies this needs: transaction encoding and secp256k1 signing (the workspace has `alloy-primitives` only). Choose between the rest of alloy and `k256` with hand-written RLP when M5 starts; prefer the smaller.

### 6. Custody: the Safe and its roles policy (`deploy/custody/`)

The design's roles table, written as code: a TypeScript script that builds the policy and prints the transactions for the owners to sign.

- **Keeper:** position manager mint, decrease, collect, burn; router single-pool swap; approvals to those two contracts. Recipient pinned to the Safe on every call that has one (`EqualToAvatar`, so the policy never names the Safe's address in a condition). Mints and swaps only in the pools the policy file lists, either way. Daily allowances on each token's mint amounts and swap input, sized to the run's capital. `increaseLiquidity` is left out: its parameters name no token, so no allowance could meter it, and the planner never sends it.
- **Watchdog:** decrease and collect only, recipient pinned to the Safe.
- **Not allowed, and tested as such:** the position manager's own `multicall` (it would carry calls past the conditions), transfers of tokens or NFTs, any other target, any other recipient, native ETH.

After the 2026 incidents (`docs/DESIGN.md`, "What 2026 taught about Roles"), M4's gate is stricter:

- The modifier is a proxy of Roles v2.1.1 (`0xF2964CE6…`), the Safe's only module, with plain accounts as members: `lpbot_exec::custody` checks it (built, with real mainnet proxies as test vectors), and the fork test runs that check on the Safe it builds.
- No delegate call is allowed by the policy: the keeper sends each call on its own, with operation `Call`.
- The fork test tries, with the keeper's key, every refused call in the design's list and every pinned parameter set to an attacker's address (mint's NFT recipient, collect's and the swap's recipient, an approval's spender, a swap's fee tier through a thin pool), and each must revert in the modifier. It also tries a delegate call to MultiSend and to an attacker contract.
- Allowances on swap amounts and mint amounts are set and a call over a day's allowance reverts.
- The policy script's dependencies are pinned to exact versions and installed without running their install scripts.

The Roles v2 entry point, `execTransactionWithRole(address,uint256,bytes,uint8,bytes32,bool)` (`0xc6fe8747`), is in the v2.1.1 mastercopy on mainnet. How allowances refill, read from the verified v2.1.1 source (`AllowanceTracker._accruedAllowance`): nothing until a whole `period` has passed since the allowance's `timestamp`; then `refill` is added once for each whole period passed, up to `maxRefill`, and `timestamp` moves on by those periods. A balance at or over `maxRefill` is left as it is. The policy sets `balance = maxRefill = refill` and a period of a day, so each day starts with the day's amount and nothing carries over. A consumption is booked before the call and given back if the call fails.

Built in `deploy/custody/` as `policy.ts` (run with Node's type stripping, `npm run policy`), tested by `policy.test.ts` (`npm test`) and on the fork by `crates/exec/tests/safe_fork.rs`.

### 7. Signer (`lpbot signer`, its own process)

Holds the keeper's encrypted keystore, listens on a local socket, and signs one kind of transaction: a call to the roles module's address on the configured chain, within a gas ceiling. Anything else is refused and logged. The keeper's wallet holds gas money only. The keystore's password is typed by the owner when the service starts; it is in no file and no environment a session can read.

### 8. Exit paths

- **Automatic:** a risk breach that says exit withdraws that candidate's positions.
- **Operator:** `lpbot exit-all` withdraws everything and sets the pause flag. From Telegram too, if the owner wants inbound commands (today the bot only sends).
- Both, and the engine's own closes, are exits as piece 5 has them: the swap held to the pool's price when it is sent less the pool's fee and the exit tolerance, a floor under it, and tried again at every step until done.
- **Watchdog:** `lpbot watchdog` on a small machine elsewhere, with its own key and a public endpoint. The trader pushes a signed heartbeat to it every minute; when none arrives for the configured time and positions are open, it withdraws them. It decreases and collects only: tokens stay in the Safe as they are, so it ends the liquidity position, not the price exposure of whatever token the position was in. The home connection was down for four days in November 2026; the grace time is the owner's choice between pulling ranges on a short outage and leaving them unattended on a long one.

### 9. What is seen (`crates/sim` tables, Grafana)

- Live and paper runs use the six result tables, so the existing dashboards show them.
- Two tables, built at the owner's request on 29 November 2026 (`lpbot_sim::plan_tables`): `standings` (the ladder's last result: every candidate, its rung, what it needs, its share; replaced each night by `lpbot select ladder --load`) and `transactions` (the journal's on-chain steps: run, campaign, hash, block, gas from the receipt, what moved; `lpbot load-transactions`), which is also the ledger export the design asks for. Both are on `Runs: ladder and transactions`, with alerts for a reverted transaction and a candidate through the owner's gates.
- Alerts, as Grafana rules like the others: a transaction stuck or reverted, a reconciliation difference, the heartbeat missed, an exit triggered, a candidate demoted; and, from the first funded day, any token leaving the Safe to an address other than the position manager, the router or a pool, and any change to the Safe's modules or owners or to the modifier's roles, scopes and members.

## Where the milestones stand

Updated 28 November 2026, on the branch `real-positions`.

| | State | What is built | What its gate still needs |
| --- | --- | --- | --- |
| M1 | Built | `lpbot select list` (every experiment file, forward or practice, with its agents and, given a plan, where its runs stand); `lpbot select approve` (the owner's yes, with the plan's SHA-256, beside the plan); `lpbot select check` and `select_ops::approved_plan`, which refuse a plan with no approval, changed since, or older than 36 hours; `deploy/selection/nightly.sh` (forward rules into `runs/forward-rules`, then the ladder, loaded into `standings`) | The cron line on the node, on the example's placeholder gates until the owner writes `selection/ladder.yml` |
| M2 | Built | `lpbot paper <experiment>`: the engine as a stream (`lpbot_sim::engine::Stream`), a base fed final blocks and a copy fed the rest at every step, the tables written as it goes, the final steps journaled under `data/paper/`, and every `--check-every` steps a replay of the whole history compared with it | Two weeks on the node with every check equal, a reorg and a restart in them |
| M3 | Done | The seam: the engine records every change to its position as `lpbot_core::StepRecord` (mint, burn, swap), with no change to any result; the planner (`lpbot_exec::planner`) turns one action's records into the calls, bounded, and `verify` reads them back. On a fork of mainnet the planner's calls did on the deployed contracts what the engine counted, to the unit (`crates/exec/tests/fork.rs`) | Passed: 104 runs (the 78 of `regime-usd-usdc-weth-005`, the 14 of `forward-regime-usdc`, 12 agent runs of `agent-wording-a` and `-c`) rerun with the binary from before the split and after it wrote all six tables byte for byte the same |
| M4 | Built, fork only | The policy as code (`deploy/custody/policy.ts`, Zodiac Roles SDK 4.1.5 and ethers 6.16.0 pinned, installed without install scripts; it prints the Safe transactions, or a Transaction Builder batch); on a fork (`crates/exec/tests/safe_fork.rs`) a Safe 1.4.1 from its factory, a Roles v2.1.1 proxy from Zodiac's module factory as its only module, the policy applied by the owner, the custody checks passing. With the keeper's key the modifier refused all 20 tries: an approval to an attacker, transfers of WETH and of the NFT, `multicall`, a mint to an attacker, in a pool not listed, with ether or over the day's allowance, a collect and a swap to an attacker, a swap through a pool not listed or over the allowance, delegate calls to MultiSend, to an attacker and of the manager's mint, ether out, a stranger's key and each role asked for by the other's member. A whole campaign ran through the Safe with the trader, signed through the signer's socket, each mint and swap metered, a call over what was left of the day refused and allowed again a day later. The watchdog's key decreased and collected to the Safe and was refused a collect elsewhere, burn, mint, swap and approve. The fork also showed that Anvil's public accounts carry EIP-7702 delegations on mainnet, which the member check refuses | The pool-maths differential fork test (Phase 1); the policy simulated against the owner's real Safe before funding (M7) |
| M5 | Built, fork only | The signer (`crates/signer`, `lpbot signer`): EIP-1559 signing matched byte for byte against `cast`, Web3 keystores, a policy that signs only calls to the roles module, a 0600 Unix socket; the journal (`lpbot_exec::journal`: append-and-sync before each step, the simulation journaled before each send, an action's transactions counted as its own); the submitter (`lpbot_exec::submit`: one nonce, replacement of a stuck transaction within the cap, an exit's own ceiling); reconciliation (`lpbot_exec::reconcile`); the restart (`Trader::resume`: what was sent waited for or found dropped, a nonce used by none of its hashes an alarm, what the action still has to do worked out from the chain, a position half taken out collected and burned). On the fork through the Safe: an entry and a close killed after every journaled step of every transaction, and while waiting for a receipt of one that had landed (11 and 26 places), each started again: one position after the entry every time, nothing left in a position after the close, the NFT burned and the other token sold. A transaction under the base fee was replaced on its nonce within the cap and the replacement landed. `lpbot live` settles an action left open before any new one, and refuses every chain but a local fork | Nothing on the fork; M7 runs it on mainnet |
| M6 | Built, shown on a fork with a test account | The checks (`lpbot_risk::checks`: width, price against its average and its twin pool, swap impact, slippage bound, gas, actions per pool per day, node behind the public head, replica against the chain, sleeve caps). Width, swap impact, the slippage bound, gas and the actions a day were wired into the trader from the start. The price against its average and its twin, the node behind the public head and the replica against the chain were called by nothing but their own tests until 8 December 2026 (`docs/AUDIT.md`, F7); they are wired now, and piece 4 says on which actions. The sleeve caps are not wired: they wait for the sleeves. The pause flag (`lpbot_risk::pause`) and `lpbot pause`, `lpbot exit-all`, `lpbot resume`. The three exit paths: automatic (`lpbot live` values the holder in the value token at every step; through the run's loss limit since live mode started, it sets the flag to exit and takes everything out, `lpbot_exec::trader::automatic_exit`), operator (`exit-all`), and the watchdog (`lpbot watchdog`, `lpbot_exec::watchdog`): its own process, key and RPC endpoint, a grace time with no default, the trader's heartbeat signed by a key of its own (EIP-191, matched against `cast`) and refused when for another chain or holder, stale or replayed; after the grace time it decreases and collects every position the holder owns, paid to the holder, nothing else, once per silence, journaled, and says so on Telegram. On a fork (`crates/exec/tests/exits.rs`) each path took a real position out: a 10% loss limit tripped, `exit-all` held an entry and closed, and the watchdog, from its own account, pulled after 1,800 s of silence with the WETH going to the holder and the NFT left with it; the binary did the same on a fork over HTTP | The watchdog through the Safe's roles modifier (its role: decrease and collect, recipient the Safe), once the policy and the Safe fork test exist; the owner's choice of where it runs and its grace time |
| Live loop | Built, fork only | `lpbot_exec::trader` carries out an engine's action on what the chain holds (amounts from the holder's balances, the position's real liquidity and the price now; an entry bounded by the engine's records, an exit by the pool as it is when it is sent), after the pause flag and the pre-trade checks, then plans, signs, submits, journals and reads back; `lpbot live` follows a forward run as paper mode does and carries out each new action once its block is confirmed, each once, never one decided before it started, and settles the action the journal holds open before any new one, at every step. On a fork it refused an entry while paused, entered, and closed under exit-all, each read back as planned (`crates/exec/tests/fork.rs`). Entries holding both tokens (around the price) are refused for now. Since 8 December 2026 an exit that fails is put off, stays open and is tried again at every step, and after five tries in a row the pause flag goes to exit (piece 5, "Exits"); shown against a small chain of the tests' own (`crates/exec/src/trader_exit_tests.rs`) | Runs only with a test account on a local fork until the Safe exists; the Safe path checks the custody first. `crates/exec/tests/exit_bounds.rs` (a close carried out after the price moved 2%, the same with its first try failing, `exit-all` on a 0.3% pool) is written and compiles but has not been run: it needs a fork of the node |
| Safe monitor | Built | `lpbot watch-safe` (`lpbot_exec::monitor`): any token leaving the Safe except into a pool it trades, any approval to anyone but the position manager or router, the position NFT leaving, any change to the Safe's owners, modules or guards, any change to the roles modifier. On fork logs it caught a transfer and an approval to a stranger and let a payment to a pool pass. Each alert goes to `logs/safe-alerts.jsonl` and, with `TELEGRAM_BOT_TOKEN` and `TELEGRAM_CHAT_ID` set (the variables Grafana's alerting uses), straight to Telegram, not through Grafana; a message that cannot be sent is tried again at the next step (tested against a stand-in for the Bot API) | Running on the node from the first funded day, with the two variables in its environment |
| M7 to M9 | Not started | | The owner's Safe, keys and funds |

## Milestones

Each has a gate; none starts before the one it depends on passes. "Cloud" means a session without chain access can do it; "laptop" needs the tunnel to the node; "owner" is a step only the owner takes.

| | Milestone | Where | Gate | Who | Size |
| --- | --- | --- | --- | --- | --- |
| M1 | `lpbot select list`; the ladder nightly; plan approval and its hash | `select_cmd.rs`, `deploy/` | Lists every rule and agent with its rung; the trader's reader refuses an unapproved or altered plan (unit tests) | Cloud | Small |
| M2 | Paper mode: the engine at the head, virtual positions, for rules and agents, as a service | `lpbot_sim::engine`, `lpbot_data::live`, new `paper_cmd.rs` | Two weeks on the node in which the paper run equals the forward replay of the same file, block for block; a reorg and a restart inside those weeks | Cloud to write, laptop to test, owner to start it on the node | Large |
| M3 | Executor seam and the planner: actions to exact calls, calldata, MultiSend | `lpbot_sim::engine`, `crates/exec` | Backtests unchanged to the unit after the split; over every campaign of the stored backtests the planner's amounts equal the engine's | Cloud | Large |
| M4 | Fork harness and the roles policy as code | `deploy/custody/`, `crates/exec/tests` | On a fork of mainnet from the local node: every call outside the allowlist is rejected; a full campaign runs through the Safe; the pool-maths fork test Phase 1 still lacks is written and passes | Laptop | Large |
| M5 | Signer, submitter, journal, reconcile | `crates/exec`, `lpbot signer` | On the fork: killed at each step and restarted, it never mints twice and never loses a position; a stuck transaction is replaced; the signer refuses everything but a roles call | Laptop | Large |
| M6 | Risk engine for live-small, pause flag, `exit-all`, watchdog | `crates/risk`, `crates/cli` | Every check has a test that trips it; all three exit paths shown on the fork | Cloud, then laptop | Medium |
| M7 | Real custody and the first transactions | The owner's Safe | On mainnet, simulated calls that must fail do fail; one campaign at dust size, every transaction confirmed by hand (`--confirm` prints the plan and waits), entered, collected and exited | Owner, with the runbook | Medium |
| M8 | Live, small: whatever passed the ladder gets the smallest share | Everything | Live results within the tracking gate of their forward twins; each exit path used once in production; one demotion carried out | Owner approves each plan | Medium |
| M9 | Shares by result; more tracks; `approve` mode over Telegram | `select_cmd.rs`, `crates/cli` | The owner's call, from M8's record | | |

M1, M2 and M3 do not depend on each other and can be built at the same time. M4 needs M3; M5 needs M4; M6 needs M2 and M3; M7 needs M5 and M6.

## The evidence track

The plumbing can be finished with nothing on the ladder's top rung. These decide whether anything gets there, and none waits for a milestone.

From 1 December 2026 the evidence track runs as a pipeline (`docs/PIPELINE.md`): rule and agent candidates, each with a card, taken through the same stages and the same scorecard, at the owner's capital of $2,000 to $6,000 and today's gas.

| | Work | Why |
| --- | --- | --- |
| E1 | Start the frozen rules and an agent panel forward on the node, and leave the files alone | Forward days are the only clean evidence, and they only accrue from the day they start |
| E2 | Finish the wording test; put the two or three wordings that models follow into the forward panel on all three models | A wording a model misreads wastes months of forward time |
| E3 | Backfill history before 2025. Done on 30 November 2026: the node's store and its gas prices start on 1 January 2023, and every pool replays from then to its state on the chain. Next, experiment windows from 2023 for the walk-forward scoring | Eighteen months give twelve scored periods; the regime gate trades five to fifteen times in them. More history is the only fast way to more campaigns |
| E4 | Condition the return odds on how far and how long price has been away (gap 1 of Phase 2). Built: `patience.conditioning` (`distance`, `distance_time`, fitted by `lpbot calibrate` unless a run pins it). Run on real history on 30 November 2026 (`docs/RESEARCH.md`): conditioning helped the adaptive decision, but it lost to always-wait out of sample in all six calibrations, so always-wait ships. Rerun from 2023 on 1 December 2026 (`conditioned-odds-eth-2023`, 88 two-week score windows, `docs/RESEARCH.md`): always-wait shipped in all six again, and conditioning did no better than counting every starting point (at 120 ticks, distance and time −221.1 against wait −144.3). Next, the long-horizon state in the conditioning, or drop the adaptive decision | The patience decision is the bot's core and still reads unconditional odds |
| E5 | Score each decision against the options not taken (gap 2). Built: `patience.score_horizon`, into the `decisions` table and a line per run. Run on real history on 30 November 2026: a day after each decision, the fixed rules had taken the best option 26% to 57% of the time, always-wait least often, though it is the best rule over the window. Rerun from 2023 on 1 December 2026 (`scored-rules-eth-2023`): a day later, always-wait's decision was the best 77% to 84% of the time in April 2023 to April 2025 and 31% to 42% from May 2025; flip and close spent half their capital on gas by May 2023. Next, scores over the decision's own horizon and to the campaign's end, fed to the calibrator | It is how the adaptive decision is told from luck, for rules as it already is for agents |
| E6 | Diagnostics from Panoptic's reading of a range as a short option (`docs/PANOPTIC.md`). Built (1 December 2026): every run's `campaigns` table records `price_result` (result − fees + gas), `theta_share` (fees / (fees + \|price_result\|)), `entry_vol_per_day` (the volatility `width_vol_multiple` sizes by, at entry), `campaign_vol_per_day` (realised over the campaign, at `signal_step`), `entry_zone_iv` (the zone map's fee-implied volatility of the range at entry), `tenor_days` (the first range's tenor at the entry volatility) and `delta_hedge_pnl` (a short of the other token sized to the position's exact holdings at each `signal_step`, no borrow or swap cost); time in range was there already (`seconds_in_range`). No decision reads them (`docs/DESIGN.md`, "The campaign diagnostics"). Rerun on the regime family from 2023 (1 December 2026, `e6-regime-usd-*`, 312 runs, `docs/RESEARCH.md`): in every regime fees beat what a hedged range loses before gas, and gas took it; the gates that did best won on direction (ETH came back after the dips they bought); implied against realised volatility at entry sorted nothing; picking a regime month by month did not hold up over 38 months. The fixed patience rules from 2023 (`scored-rules-eth-2023`, 1 December 2026): their 60- and 120-tick campaigns lost on gas, not price (+0.66% fees, −0.51% price, −4.63% gas a campaign at 30 to 56 gwei), and every tenor was under six hours | It tells a campaign that lost to price from one that earned too little fee, and answers the implied-against-realised question with our data |
| E7 | Week-to-month tenors: `width_vol_multiple` 3.2, 8.4 and 17.5 (a day, a week and a month), `vol_window: 7d`, one-sided in both value tokens, with and without the fast-move entry. Add one around-price arm at a month. Walk-forward from 2023. Needs `entry.place: nearest` (built with it), since the zone choice keeps ranges this wide out. Experiments `e7-*`, 112 runs. Run on 1 December 2026 (`docs/RESEARCH.md`). Longer tenors and 30-day rolls lost less, but almost everything lost in dollars and all of it in ETH. Around the price at a month lost 29% to 53%. Out of sample, no way of choosing a tenor, roll or entry across the pools held up. Nothing goes forward | Every width tested so far is a tenor under about four days; Panoptic's strategies run a week to a month |
| E8 | Selling a wing: `entry.place: wing` (`wing_delta`, `timescale`), placing a one-sided range at a delta from the price, and `exit.roll_every` for a calendar roll. Sweep 0.1/0.2/0.3 delta × 7d/30d × roll or wait, against the round-4 family | Panoptic's put-wing premium is gross; this scores it net, with gas |
| E9 | A delta hedge in simulation: `Intent::Hedge` in the engine, sized from the position's exact token amounts, rebalanced on a delta band, at a borrow rate. Hedged against unhedged, from 2023. No venue yet | It removes the trend, which moved results 15 to 20 points; Panoptic's own report says fees then fall short of the hedge's cost on ETH/USDC 0.3% |
| E10 | Agent look and actions from the same ideas: fee-implied volatility beside realised volatility, each range's tenor, the position's delta, fees against price P&L; `agent decide --template wing`; a `wing` mandate; an options wording for E2. Then a panel of template-only, free and frozen agents | Tests whether models choose better among sound shapes than they draw shapes, and whether options language helps or misleads them |

A choice for the owner follows from this (below): whether M7 and M8 wait for a candidate that passed the gates, or whether one candidate is run at dust size as a trial of the pipes, labelled as that and outside the ladder.

## What the owner does, and what a session never does

A session writes code, tests, the policy script, the runbook, and operates the node within `deploy/NODE.md`. These steps are the owner's alone:

1. Create the Safe and choose its signers and threshold.
2. Enable the roles module and sign the policy transactions the script prints, after reading them.
3. Create the keeper and watchdog keys, type their passwords, fund the keeper with gas money.
4. Rent and set up the watchdog's machine.
5. Fund the Safe.
6. Set the ladder's gates, each track's capital and each run's loss limit.
7. Approve each plan (`lpbot select approve`) and, in M7, each transaction.

No committed file carries a real address of the Safe, a key or a password; config keeps its `"0x..."` placeholders and the real values live in `deploy/.env` and `data/` on the node.

## Decisions the owner needs to make

Before the milestone named, not all at once.

| Decision | Needed by | Note |
| --- | --- | --- |
| The ladder's gates, including the new tracking gate | M1 | The example file's values are placeholders |
| Capital for the first real campaigns and its loss limit | M7 | The design says campaign-sized; this plan suggests the smallest amount for which gas stays under about 1% of a campaign |
| Dust trial of the pipes before any candidate passes, or wait | M7 | The trial settles fill costs and latency sooner; it also puts money on a strategy no evidence supports, so it should be sized as a cost |
| Whether agents may hold live sleeves on the same gates as rules | M8 | An agent needs a session that wakes; the trader guards its position when it does not, but a missed look is a missed decision |
| Watchdog: where it runs and its grace time | M6 | Short pulls ranges on any outage; long leaves them unattended |
| Batches through MultiSend (one transaction a close, but a delegate call from the Safe), or each call on its own with no delegate call at all (recommended since the 2026 incidents) | M4 | Still open, and not changed on 8 December 2026: a close is four or five separate calls, so its swap lands several blocks after its burn. The swap is bounded by the price read just before it is sent, which limits what that costs, but does not make the close one transaction. Separate calls also cost gas: a round trip measured 1,660,000 through the Safe, seven transactions, against the 930,000 the backtests charged until 9 December 2026, and a stop in a crash pays the spike on the close's five (`docs/RESEARCH.md`, 9 December 2026). What a batch would use was not measured |
| The exit tolerance (`--exit-slippage-ppm`, default the entries' 0.3%) | M7 | How far under the pool's price, beyond its fee, an exit's swap may land. Tight: in a fall of more than that a block, each try reverts and it sells only once the fall slows. Wide: it sells into the fall, and gives that much to whoever orders the block, until transactions are sent privately |
| The exits' floor (`--exit-max-deviation-ppm`, default 3%) and its reference (`--twin-fees`, `--price-average-window`) | M7 | Against the pair's other pool a real fall passes, since both pools fall. With no twin the reference is the pool's own five-minute average, and a fall of over 3% in five minutes holds the swap until the price has settled. With neither there is no floor |
| How often an exit may fail before the flag goes to exit (`--max-exit-failures`, default 5) | M7 | At a 30 s step, two and a half minutes. The flag then stays until the owner clears it |
| The longest an exit waits for gas (`--exit-gas-wait`, default none) | M7 | With none, an exit is put off for as long as the base fee is at or over five times `--max-gas-gwei`. With one, it is sent that long after gas first put it off, whatever gas costs. On the stored history the base fee was at or over 150 gwei for 44 hours in 44 months, once for more than four hours; short waits sent exits out inside the spike (`docs/RESEARCH.md`, 11 December 2026) |
| A public endpoint for the head check (`--public-rpc`) | M7 | None is configured, so the node-behind-the-head check is left out until one is given |
| Telegram commands in (`exit-all`, approvals), or outbound only | M6, M9 | Inbound commands are a second way to move the bot and need their own check of who is asking |
| Safe signers and threshold | M7 | One signer on a hardware wallet is the simplest; two of three survives a lost device |
| Whether implied against realised volatility may gate entries, and whether an agent's look may show both | E6, E10 | It is the fees-against-arbitrage-loss break-even, which the settled rule keeps out of decision logic (`docs/PANOPTIC.md`). On the regime family it sorted no campaigns, and the best regimes entered where it was low (`docs/RESEARCH.md`, 1 December 2026, later) |
| Panoptic as a venue (selling its options, buying puts below a range, loans for a hedge), or not | After E6 and E9 | A new protocol in the roles policy, with its own commission, exercise, lock-up and liquidation risks; the docs show no market on our pools yet |

## Risks of this plan itself

| Risk | What limits it |
| --- | --- |
| The pipes get built and nothing ever passes the gates | The evidence track runs from day one; M7's dust trial is optional and sized as a cost; nothing after M6 is built before there is a reason |
| The engine split (M3) quietly changes backtests | The gate is equality to the unit on every stored run, before and after |
| A policy written too broadly | Fork tests of everything that must fail, run again against the real Safe by simulation before funding |
| The simulation flatters fills | The tracking gate: a live candidate is measured against its own forward twin, campaign by campaign |
| One process holding too much | The signer is separate and signs one kind of call; the watchdog is on another machine with a narrower role; the owner can remove the keeper in one transaction |
| The box at home: heat, the drive, the connection | Already the suspects when the node falls behind; the watchdog exists for exactly this; `deploy/RUNBOOK.md` keeps what happened |
