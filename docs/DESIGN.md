# Autonomous Uniswap v3 LP Bot — Full System Design

Exported from the design doc on 12 November 2026. When the design changes, change this file in the same pull request as the code.

## Summary

Build one Rust workspace with seven swappable modules that automates the play you already run by hand: place liquidity in price zones that get crossed often, enter in the token you value, and leave in that token with fees on top.

The decisions this design makes:

- **The core play is a round trip in your token.** Enter with ETH, or whichever token you value at the time, let the range trade it back and forth, and exit when the position is back in that token plus fees. All results and limits are counted in that token.
- **Blue-chip pools only, ranked by implied volatility.** The universe is WETH, WBTC, USDC and USDT. Pools are ranked by one number built from fee, volume and in-range liquidity.
- **Patience is an adaptive decision.** When price leaves the range, the bot does not recentre and lock in a loss. On each interval it weighs waiting, flipping and closing, using how price has behaved after similar exits on longer timeframes.
- **Every setting is adaptive.** Zone choice, width, fee tier and the patience decision are calibrated by walk-forward backtest, checked in simulation mode, and refined by small live positions.
- **Three run inputs.** Capital, a loss limit in the value token (required), and an autonomy mode: `auto` or `approve`.
- **Counted in one of the pool's two tokens.** Every run, on any pool, is counted in its value token, token A or token B of that pool, whichever the run names: USDC or ETH on USDC/WETH, ETH or BTC on WBTC/WETH. Its result, loss limit, benchmarks and every decision are in that token. Dollars can size a run and are reported beside the result, and they decide nothing (the owner, 2 December 2026).
- **Run a local node; treat public RPC as a cross-check.** One Ethereum node at home (Reth + a consensus client) covers the first phase and later anchors any L2 node. Public endpoints are rate-limited and cap log queries, so they serve as fallback and sanity check only.
- **Ethereum mainnet first.** Gas there is currently well under a dollar per action, the four tokens have their deepest pools there, and one local node is all it needs. L2s come later.
- **One strategy interface, three run modes.** The same strategy code runs in backtest, paper and live. Every run is defined by a YAML file and shown in one generic viewer.
- **Custody is a Safe with a roles module.** The Safe's owners control withdrawals, and the bot's hot key can only make allowlisted calls within quotas. No custom contract is deployed.
- **Venue-agnostic from day one.** Uniswap v3 is the first adapter. v4 and v3 forks (Aerodrome Slipstream, PancakeSwap v3) plug into the same interface.

This is an engineering design, not financial advice. Adaptive does not mean unbounded: a loss limit in the value token, given as an input to each run, sits under every adaptive decision as a hard backstop.

## The core play

The bot automates one move: put the token you value into a range that price crosses often, collect the fee on each crossing, and take the position out when it is back in that token.

The arbitrage-loss theory from the first draft is out of the decision logic. It remains only as an optional line in the results report.

**A round trip, step by step.** ETH is the value token here, in an ETH/USDC pool.

1. The zone finder picks a price zone that has been crossed often on long lookbacks.
2. The bot places ETH in a range inside that zone, above the current price. There the position is all ETH and needs no swap.
3. Price rises through the range. The pool sells your ETH for USDC and you earn the fee on that volume.
4. Price falls back through the range. The pool buys the ETH back and you earn the fee again.
5. Price is below the range. The position is all ETH again, the same amount as at entry, plus the fees. The bot withdraws, or leaves it in place for the next crossing.

For a different value token the picture mirrors: USDC goes into a range below the price.

**What a crossing pays.** A full pass of price through your range trades your whole position once, whatever other providers are doing. A round trip therefore pays about twice the fee tier on the position: 0.1% in a 0.05% pool, 0.6% in a 0.3% pool. Yield is that figure times round trips per day, which is why the choice of zone matters more than anything else.

Two trade-offs follow, and neither can be settled on paper:

- A narrower range is crossed in full more often, but price also spends more time beyond it.
- A higher fee tier pays more per pass, but its pool price typically moves in coarser steps and completes fewer passes.

**Two ways in.**

| Entry | How | Swap needed | Starts earning | Back in your token |
| --- | --- | --- | --- | --- |
| One-sided (default) | All of the value token in a range on the side price must travel into | No | When price enters the range | When price returns to the entry side |
| Around the price | Swap part into the other token and straddle the current price | Yes, at entry and usually at exit | Immediately | When price falls through the entry-side edge, or by a closing swap |

Both are built: `entry.shape` is `one_sided` (the default) or `around_price`. A range around the price is the one of the run's width, on the tick spacing, that holds the price and whose middle is nearest it. Measured in the value token it is not free of the trend: at entry it holds the other token in proportion to where the price sits in the range (half when centred), all of it once price runs past the range on the other token's side, none once price runs past on the value side. What it removes is the wait before the first fee, and with a time to move set (below) the stranding: the position is moved back around the price rather than waiting for price to return. A ladder of adjacent ranges on both sides of the price is not a third shape: in Uniswap v3, adjacent ranges with the same liquidity are one range, so it differs from a range around the price only in how liquidity is spread across it.

**The three outcomes of a one-sided ETH entry.**

| What price does | Position ends as | Counted in ETH | Bot's move |
| --- | --- | --- | --- |
| Crosses the range and returns | ETH | Entry amount plus fees | Withdraw, or stay for the next pass |
| Never reaches the range | ETH, untouched | Unchanged; nothing earned | Move closer when the zone map says so |
| Crosses and stays beyond | USDC, sold at about the middle of the range | Less ETH than at entry if bought back now | Patience policy |

**Patience decision (adaptive).** When price ends up beyond the range, nothing is fixed in advance: not the action and not the waiting time. On a set interval the bot compares three actions and takes the one with the best expected result in the value token. It never recentres by reflex.

| Action | What it does | Favoured when |
| --- | --- | --- |
| Wait | Leaves the position in place; it converts back and earns the fee again if price returns | Return odds are high for this distance and this time away |
| Flip | Moves the proceeds into a one-sided range next to the current price, on the side that buys the value token back | A return to the old range looks unlikely, but price is crossing a nearby zone |
| Close | Swaps back to the value token | Return odds are low and no nearby zone pays |

The comparison uses four inputs:

- **Return odds.** From the pool's own history: how often and how fast price came back after being this far beyond a range for this long, in a similar long-horizon state. This is where the longer time ranges enter a short-term position.
- **What a return pays.** The position back in the value token, plus the fee on the pass.
- **What waiting costs.** The yield the same capital would earn in the best zone available now.
- **What switching costs.** Gas, swap fee and price impact.

A switch needs a clear margin over the current course, so the bot does not flip back and forth. Every decision is scored afterwards against what the other two actions would have returned, and that score feeds the calibration below.

**How the first version computes it.** Each option becomes one figure: what it is expected to leave in the value token, looking ahead over a horizon.

| Option | If price makes the move in time | If it does not |
| --- | --- | --- |
| Wait | The position pays out its whole range in the value token, plus the fee on the pass | The swap back at the price history says it drifts to |
| Flip | The same amount sold through the range next to the price, plus the fee, less the gas of moving | The same swap back, less the gas of moving |
| Close | The swap back now, plus a share of what the freed capital would earn in the best range at hand | |

The odds of a move are counted, not modelled: over the lookback, from every ten-minute starting point, did price travel that many ticks in that direction within the horizon? The drift is the average change from the starting points that did not. Four settings govern the decision, and all four are fitted by the calibrator: the horizon, the lookback, the margin a switch must clear, and how much of the best range's yield is credited to closing.

**Conditioned odds** (`patience.conditioning`, `lpbot_data::odds::TickBuckets::move_odds_given`). The plain frequency counts every starting point, whatever price was doing there. Conditioned, only the starting points in the same state as now count:

- `off` (the default): every starting point, exactly as before conditioning existed.
- `distance`: price had moved as far away over the time it has now been away (`seconds_stranded`), measured in the lookback's volatility over that time and put in one of five bins: none or back towards the range, up to half a unit, up to one, up to two, more.
- `distance_time`: in addition, price had stayed beyond where it was that long before at every step since, as a stranded position's price has, or had not, matching now.
- `calibrated`: the calibrator chooses among the three; the run itself counts as `off`.

With fewer than `patience.min_samples` (default 30) matching starting points, or no volatility to measure the move in, the plain frequency is used and the decision row says `fallback`. The time away used is at most half the lookback, so starting points have that much history before them. The calibrator fits the conditioning with the other four settings when a run leaves it out or sets `calibrated`, and keeps it when the run sets it, so a sweep over the three tests each against the fixed rules out of sample. The long-horizon state of the market (the regime gates' trend) is not part of the conditioning yet.

**Scoring decisions** (`patience.score_horizon`, off unless set). Every patience decision, adaptive or fixed, is scored against the two options not taken. At the decision the engine makes a copy of itself for each option not taken, carries that option out on the copy, and feeds the copy the same blocks as the run, with the run's own rule deciding after it. At the horizon it records the change in what each held, marked at the pool price, in whole value tokens. The option taken is the run itself. This is a one-step deviation: over a horizon longer than the interval between decisions, a later decision can differ, so an option's score is not what always taking it would have done. Closing ends the campaign and is the exception. Flipping is scored only when there is a nearer range to go to. A decision whose horizon reaches past the history is left unscored. The copies share the run's price path and never score themselves, and the run is not changed by them: its six tables equal those of the same run unscored, apart from the scores. They make a run slower while positions are stranded, by up to twice the horizon over `decide_every` copies at once, so scoring is set per experiment. `lpbot run` prints how often the option taken was the best and the total given up against the best. That total is summed over decisions whose horizons overlap, so it counts the same blocks more than once. Agents get the same from `lpbot agent evaluate`.

Two things stay outside the adaptive part:

- A loss limit in the value token, given as an input to each run. It is the backstop when history stops being a guide, which is exactly when return odds mislead.
- Fixed-rule baselines: always wait, always flip, always close. If the adaptive decision does not beat the best of them out of sample, the bot runs that fixed rule instead.

**Finding the zones.** A high-volatility range becomes something the bot can measure. For each candidate range and each lookback (7, 30 and 90 days) it computes:

- Full passes through the range per day.
- Share of time price spent inside it.
- How long price took to come back after leaving, as a median and a 90th percentile.
- How long a full pass waited for the pass back, as a median and a 90th percentile. This is the wait a position faces once price has run through it.

A full pass is counted when price goes from one side of the range to the other, however long it lingers inside on the way; dipping in and leaving on the same side is a visit, not a pass. Stays outside that the lookback cuts off are kept apart from the ones that ended, so an unfinished wait is never counted as a return.

Inside the top-ranked pools, zones are ranked by passes per day and by the implied volatility of the zone's own liquidity, marked down for long return times. The long lookbacks decide where to stand. The short ones decide when to enter and how long to expect to stay. That is the bot's version of looking at longer price ranges even when going in for a short time.

**How every setting adapts.** No setting is picked by hand or copied from past trades. Zone ranking, width, fee tier, entry shape and the patience margins all go through the same loop:

1. **Backtest.** A calibrator sweeps the settings on history, walk-forward: fit on one window, score on the next, in the value token.
2. **Simulation mode.** Settings that win run on live data with virtual positions.
3. **Live.** Settings that hold up get small real positions side by side. An allocator shifts capital toward what earns most per day, keeping a minimum share on the alternatives so it keeps learning.
4. **Feedback.** Results from simulation and live flow back into the next calibration run, on a schedule.

You can still pin any setting, or freeze the loop.

## Pool universe and ranking

The bot trades only pools whose two tokens are both on a short blue-chip list, and ranks them by implied volatility computed from fee, volume and in-range liquidity.

**Universe.** Four tokens: WETH, WBTC, USDC and USDT. No other wrapped or staked versions count. A pool qualifies only if both of its tokens are on the list. That leaves six pair types: ETH/USDC, ETH/USDT, BTC/USDC, BTC/USDT, ETH/BTC and USDC/USDT, across every fee tier on every configured chain. Pools are discovered from the factory's creation events, so new fee tiers or chains are picked up without a config change. The value token of a campaign is always one of the four.

**Ranking metric.** Implied volatility puts the three things you named into one number:

```latex
IV = 2\sqrt{\frac{f \cdot V}{L\sqrt{P}}}\;\times\;\sqrt{365}
```

| Symbol | Meaning | Where the bot reads it |
| --- | --- | --- |
| f | Fee tier, as a fraction | Pool constant |
| V | Volume per day, in the quote token | Summed from the pool's swap events |
| L | In-range liquidity, not the pool's total | The pool's active `liquidity` at the current tick; per tick from the state replica |
| P | Price, in the quote token | Pool price |

L√P is the in-range liquidity expressed in the quote token. It is about 100 times the value sitting within 1% of the price. An illustration with made-up numbers: a 0.05% pool with 100 million a day of volume and 5 million within 1% of the price has an implied volatility of about 38% a year.

The square of this number is proportional to fees paid per day per unit of in-range liquidity. Ranking by implied volatility is therefore ranking by what the pool pays the liquidity that is actually in range.

**Two versions are computed.**

| Version | Liquidity used | Volume used | Ranks |
| --- | --- | --- | --- |
| At the price | Active liquidity at the current tick | Pool volume over the window | Pools against each other |
| Per zone | Average liquidity across the ticks of the candidate range | Volume traded while price was inside that range, per day inside | Zones inside a pool |

The per-zone version is the one that matches the play, because the position sits in a chosen price range and competes only with the liquidity there.

**Floors before ranking.** A thin pool with a handful of trades shows a huge implied volatility that no real position could collect. Pools must clear a minimum volume and a minimum in-range liquidity first, and the bot caps its own share of the in-range liquidity so its entry does not dilute the number it ranked on. Volume is taken over 7 days as well as 24 hours, so one unusual day does not reorder the list. Daily volume is the average over the days actually stored in the window, with a warning when that is fewer than the window has; a pool with no stored day there is not ranked.

**How it feeds the rest.** The ranking picks the pools. Inside the top pools, the zone map picks the ranges, using passes per day and the per-zone implied volatility together. The ranking table, with fee, volume, in-range liquidity and implied volatility side by side for every qualifying pool, is refreshed on a schedule and shown in `lpbot status`.

## Architecture

Seven modules sit in one Rust workspace and talk through a single event stream, so any one of them can be replaced without touching the others.

```mermaid
flowchart TD
    nodes["Own nodes<br/>Reth + consensus client"]
    public["Public RPC<br/>cross-check and fallback"]
    cex["Exchange websockets<br/>fair-price reference"]
    ingest["Ingestion and pool-state replica<br/>one event stream"]
    subgraph loop["Decision loop: identical code in backtest, paper and live"]
        signals["Signals"] --> strategy["Strategy"] --> risk["Risk engine<br/>shrinks or vetoes every intent"] --> exec["Executor"]
    end
    lake["Data lake and simulator"]
    monitor["Monitoring and watchdog"]
    safe["Safe + Roles module"]
    pools["Liquidity pools<br/>Uniswap v3; v4 and forks later"]

    nodes --> ingest
    public --> ingest
    cex --> ingest
    ingest --> loop
    loop <-->|record and replay| lake
    loop -->|metrics| monitor
    exec -->|batched call| safe
    monitor --> safe
    safe --> pools
```

Data flows down from the three sources into one normalized event stream. The decision loop is the same code in every run mode: in backtest it is fed from the data lake, in paper and live from the nodes. Only the executor differs, and only in live mode does it reach the Safe.

```text
lpbot/
  crates/
    core/        types, config, event bus
    chain/       RpcPool, ExEx and WebSocket ingestion, reorg handling
    venues/      uniswap_v3 (math, state replica, call encoder); later v4, slipstream
    data/        Parquet sinks, exchange feeds, backfill
    sim/         replay engine, cost models, P&L metrics
    strategy/    Strategy trait, signals, gates, range and rebalance policies
    risk/        limits, exit paths
    exec/        planner, simulator, signer client, submitter, journal
    cli/         the lpbot binary
  contracts/     roles policy as code, fork tests; optional vault later
  deploy/        docker-compose, Prometheus, Grafana
  config/        shared base configs (YAML)
  experiments/   one YAML file per experiment or sweep
  viewer/        Grafana dashboards over the result tables
```

Libraries this builds on: alloy for chain types and RPC, revm for local simulation, Reth's ExEx API for in-process ingestion, Polars and DuckDB for result tables, Grafana for viewing. Everything is Rust; there is no Python.

## Node and RPC layer

The first phase needs one machine at home running an Ethereum full node. L2 nodes are added only when the bot expands, and each of them needs this L1 node anyway.

**Why mainnet works as the first chain.** The base fee was about 0.05 gwei in early November 2026 with ETH near 2,300 dollars ([Dwellir](https://www.dwellir.com/blog/ethereum-gas-fees-explained)), and 0.445 gwei on 11 November with ETH at 2,076 dollars ([Etherscan](https://etherscan.io/gastracker)). At the higher of those, a position change of roughly 400,000 gas (my estimate) costs about 0.37 dollars. Gas does move: the daily average ran between 0.46 and 1.9 gwei from mid-August to mid-September 2026 ([CoinLaw](https://coinlaw.io/ethereum-gas-fees-statistics/)). The bot therefore prices gas before each action instead of assuming it stays low.

**Running it at home.** Plan a 4 TB NVMe drive, 32 GB of RAM, a wired connection and a small UPS. That is my sizing: it leaves room beyond Reth's stated full-node minimum for the consensus client, the data lake and growth. Forward only the peer-to-peer ports and never expose the RPC port. A power or internet cut at home leaves the bot blind, so the watchdog must run somewhere else and reach the chain through public endpoints.

| Chain | Client | Disk | RAM | Notes |
| --- | --- | --- | --- | --- |
| Ethereum | [Reth](https://reth.rs/run/system-requirements) + a consensus client | Full ≥ 1.2 TB, archive ≥ 2.8 TB (Reth docs, June 2025). A vendor measured a 2.31 TB archive on Storage V2 ([Dwellir](https://www.dwellir.com/blog/reth-explained)) | 8 GB+ full, 16 GB+ archive | Anchor for all L2 nodes |
| Arbitrum One | [Nitro](https://docs.arbitrum.io/run-arbitrum-node/run-full-node) | Pruned snapshot about 2.3 TB | Docs show a 64 GB machine as the example | Needs an L1 execution RPC and an L1 beacon URL. Has a sequencer feed |
| Base | [base-reth-node + base-consensus](https://github.com/base/node) | Full ≥ 2 TB, archive ≥ 4.1 TB (Reth docs, June 2025) | 32 GB minimum, 64 GB recommended ([Base docs](https://docs.base.org/base-chain/node-operators/performance-tuning)); Reth docs say 128 GB+ | Needs an L1 RPC and an L1 beacon endpoint. Heaviest of the three |

Sizes grow, so check current snapshot sizes before buying disks. Locally attached NVMe is required in practice; network storage falls behind.

**Full or archive.** A pruned full node keeps only recent receipts by default, so it cannot serve years of pool events. Two ways around that:

- Run Ethereum as an archive node and extract history locally with cryo or your reth-db-indexer (MDBX to Parquet). This is the fastest and cleanest backfill.
- Keep full nodes and backfill selected pools once with chunked `eth_getLogs` against public endpoints. It is slow but free, and the result is a static Parquet set you never fetch again.

**In-process ingestion.** Reth Execution Extensions (ExEx) run inside the node binary and receive committed, reverted and reorged chain notifications with receipts and state changes ([Paradigm](https://www.paradigm.xyz/2024/05/reth-exex)). That removes RPC from the hot read path on Ethereum and on Reth-based L2 clients. On Nitro, use the local WebSocket RPC plus the sequencer feed.

**The RPC pool.** All chain access goes through one `RpcPool` component with three tiers:

| Tier | Endpoint | Used for |
| --- | --- | --- |
| 0 | Local node: ExEx, IPC or WebSocket | Every read that feeds a decision; transaction simulation |
| 1 | Second own node, if you add one | Failover |
| 2 | Public endpoints (PublicNode, LlamaRPC, the chains' official RPCs) | Cross-check of head hash and pool price before each transaction; exit-only fallback; one-time backfill |

Rules the pool enforces:

- No decision is made on tier-2 data alone. Public endpoints rate-limit hard, cap `eth_getLogs` block ranges and often disable trace methods ([Chainstack](https://chainstack.com/learn/how-to/how-to-get-ethereum-rpc-endpoint-ai-agents-2026/)). One provider's keyless endpoint allows 2 requests per second per IP ([NodeFlare](https://nodeflare.app/chains)).
- If the local head lags a public head by more than a set number of blocks, the bot enters exit-only mode.
- If tier 0 is down, tier 2 may be used only to withdraw liquidity, with two endpoints agreeing on state.
- A rate limit (HTTP 429 or 5xx, or an error that says so) is retried with a doubling wait up to 30 seconds, honouring `Retry-After`. Only an answer that says the block range is too wide halves an `eth_getLogs` chunk.

**Sending transactions.** On Ethereum, submit through a private RPC. Flashbots Protect is permissionless and needs no API key ([benchmark study](https://arxiv.org/html/2505.19708v1)). On L2s, the local node forwards to the sequencer.

**You can defer the hardware.** The research phase runs on public endpoints and free exchange data alone. Buy or rent the node server only after a strategy passes the research gate.

## Data ingestion and storage

Three free streams feed everything: pool events from your node, reference prices from exchange websockets, and block gas data. They land in Parquet for research and Postgres for bot state.

| Stream | Source | Live method | Backfill method | Used for |
| --- | --- | --- | --- | --- |
| Pool events: Initialize, Mint, Burn, Swap, Collect, Flash, protocol-fee changes | Own node | ExEx notifications or `eth_subscribe` logs | cryo, reth-db-indexer, or chunked `eth_getLogs` | Pool state, fee accrual, flow analysis |
| Pool discovery: factory `PoolCreated` | Own node | Same | Same | Pool universe and screening |
| Block headers: base fee, timestamp, L2 data-fee parameters | Own node | New-head subscription | Same extract | Gas cost model |
| Trades and best bid/offer for the same pairs | Binance, Coinbase, OKX public websockets (no key) | Websocket | Exchange bulk history files | Fair price, realized volatility, markouts |
| Own transactions and receipts | Own node | Executor journal | n/a | P&L attribution, reconciliation |

**Pool-state replica.** For each watched pool the ingester keeps an exact in-memory copy of the contract state: `sqrtPriceX96`, tick, active liquidity, net liquidity per initialized tick, global and per-tick fee growth, and the protocol-fee setting. Mint and Burn events update the tick map. Each Swap is replayed through a port of the pool's integer math, which reproduces fee growth across tick crossings exactly. Three safeguards keep it honest:

- A snapshot to disk every few thousand blocks, so restart does not replay from genesis.
- A periodic checksum against on-chain `slot0`, `liquidity` and `ticks()`. A mismatch halts trading on that pool.
- A way back from reorgs near the head. What is stored is read at or behind the finalized block, where no reorg reaches. What follows the head (`lpbot watch-pools`, below) keeps two states: one at the newest finalized block, and one at the head, with the blocks between kept with their hashes and logs. Each step checks that the block it stands on is still the node's; when it is not, the head state is rebuilt from the finalized one and the kept blocks still on the chain, and the rest is fetched again. On L2s, track unsafe, safe and finalized heads separately.

Every change to the replica is all-or-nothing: a mint, burn, flash or swap that fails leaves the state as it was, and the step observer sees a swap's steps only once it has succeeded. A virtual position's bounds are *watched* ticks: swap steps split there so the position's share of each step is exact, but the contract has no such tick. Watched ticks keep their own fee growth outside, apart from the contract's, and every swap ends at the tick the contract would hold, in both directions.

Read the protocol-fee setting per pool. Uniswap's fee switch now applies to v2 and select v3 pools, which lowers the LP share there ([The Defiant](https://thedefiant.io/news/defi/uniswap-protocol-revenue-nearly-triples-after-v4-fee-switch-as-uni-tops-usd4)).

**Storage layout.**

| Layer | Technology | Contents |
| --- | --- | --- |
| Raw lake | Parquet, partitioned by chain, pool and day | `events`, `blocks`, `cex_trades`, `cex_bbo` |
| Derived | DuckDB views (ClickHouse and dbt if it outgrows one machine) | `zone_map`, `pool_minute_bars`, `tick_liquidity_snapshots`, `return_times`, `realized_vol` |
| Operational | Postgres | `positions`, `intents`, `tx_journal`, `risk_events`, `strategy_state`, `config_versions` |
| Event bus | In-process channels first; NATS only if modules split into separate processes | Normalized `Event` stream consumed by signals, strategies, risk and monitoring |

**How the raw lake is laid out.** Pool logs are stored raw, with their topics and data and the time of their block, so the replica replays exactly what the chain emitted and a new event type needs no new backfill:

```text
<data>/events/chain=<chain>/pool=<address>/day=<YYYY-MM-DD>/events.parquet
<data>/snapshots/chain=<chain>/pool=<address>/day=<YYYY-MM-DD>.json
<data>/manager/events/chain=<chain>/pool=<position manager>/day=<YYYY-MM-DD>/events.parquet
<data>/live/checkpoint-<chain>.json
<data>/lending/chain=<chain>/venue=<venue>/token=<symbol>.parquet
```

The `manager` folder holds the position manager's own logs (`IncreaseLiquidity`, `DecreaseLiquidity`, `Collect`, `Transfer`), which following position NFTs needs; `lpbot watch-pools` stores the days it needs the first time, four at a time. `live` holds its checkpoint. `lending` holds what a lending market paid on each token of the universe: the market's supply index after one block in every 7,200, about one a day, kept to the last digit (`lpbot lending-history`, `lpbot_data::lending`). No run reads it; the scorecard does, to count the idle capital as lent ("From a backtest to real positions").

A day is a UTC day. A finished day is written once and never touched again; the day in progress is kept as `events.partial.parquet` and rewritten by the next backfill, so a re-run fetches only what is new. A day counts as finished only once its last block is at or behind the node's finalized block (a few blocks behind the head, with a warning, on a node that does not serve the `finalized` tag). The catch-up before a look of a forward run in the agent mode stores the day in progress further, up to the head; such a day still counts as finished only once its last block is final, and until then every catch-up reads it again whole. One backfill run reads one head and stores every pool up to it. It goes day by day, not pool by pool: each day's logs of every pool that still needs the day come from one `eth_getLogs` request per chunk, naming all those pools, and are split by pool on our side. The node reads a block's receipts once however many pools a request names, so a first backfill of the 24-pool universe costs about what its busiest pool alone does; one pool at a time took about 7 hours on the owner's node in November 2026, most of it the node reading the same blocks again for each pool. A pool that cannot start (its state unreadable) fails alone and the others go on; a failure of the node stops the run, and a re-run carries on from what is stored. The snapshot for a day is the pool's full state right before that day's first block, the point every replay starts from; a re-run reuses the newest stored snapshot when every day from it on is stored, instead of taking a new one each day. A pool created after the start asked for is stored from its first whole day. Reading a range of days fails on a missing day, so a gap is never mistaken for a quiet day.

Keeping it current is a job on a schedule, not a service: `deploy/history/daily.sh`, from cron on the node, runs `lpbot backfill --resume` and `lpbot gas-history` every night, then `lpbot lending-history` for each lending market already stored, and adds `--verify` once a week. `--resume` starts from the store itself, at the earliest of the pools' newest stored days, so a run that was missed leaves no gap; without a first day `gas-history` carries on from the newest chunk stored. The watcher still follows the pools live without storing days.

Writes survive a power cut: each file goes to a temporary name of its own, is synced, renamed into place, and its folder synced. A file found empty or cut short (no Parquet footer, or JSON that does not parse) counts as missing, so the next backfill fetches it again; it is renamed to `<name>.damaged` and named on the error output.

**Following the pools live.** `lpbot watch-pools`, run as the watcher service, keeps every stored pool current from the local node. It starts from its checkpoint, or the first time from the stored history: each pool's snapshot and stored days and the position manager's days, merged in chain order and replayed day by day. Then it polls the node every two seconds over HTTP: the newest header, the finalized block, the headers of the new blocks, and in one `eth_getLogs` every log of the pools and the position manager in them, each log checked against its block's hash. New blocks are applied to the head state; blocks at or behind the finalized one move into the finalized state, which is saved as the checkpoint every ten minutes. A reorg is handled as above. Catching up after a stop goes 500 blocks per step. Polling HTTP stands in for ExEx or WebSocket notifications for now: a block comes every 12 seconds, and the cost is three small requests per poll.

**Positions.** The watcher follows every position of the followed pools, as the contracts account for them:

- *Pool positions*, by owner and range, from the pool's `Mint`, `Burn` and `Collect`: liquidity, the fee growth inside the range when last touched, and what the pool owes. Fees are credited exactly as the pool does before every change, with the fee growth read after a mint sets up its ticks and before a burn clears them.
- *Position NFTs*, from the position manager's `IncreaseLiquidity`, `DecreaseLiquidity`, `Collect` and `Transfer`. An NFT event names only its token; the manager's pool event just before it in the same transaction (same liquidity for an increase or decrease) says which pool and range. Each NFT's fees are credited at the fee growth the manager reads, its own pool position's. The manager's pool positions are the NFTs added up and are not shown.

A position the book meets for the first time may have held something before the history began. Unless it is minting into a range no one holds (then it starts from nothing), it is read from the node after the block before its first event: `positions(key)` from the pool, `positions(tokenId)` and `ownerOf` from the manager. From then on it is followed exactly. A position emptied and collected leaves the book and starts from nothing when used again, as on the chain. What the book cannot see is a position that held liquidity before the history began and that nobody has touched since: its liquidity stays unattributed, and each pool reports the share of its active liquidity that the book attributes. Something that does not add up (a burn of more than the book knew of) is counted and shown, never a reason to stop.

**The table that matters most: the zone map.** For each pool it holds a grid of candidate ranges by lookback, with full passes per day, share of time in range, and the spread of return times after price leaves. It is updated incrementally from pool prices and drives zone choice and the patience policy. Markouts and arbitrage-loss figures can be added later as diagnostics; nothing depends on them.

## Simulation and backtesting

The backtester replays real pool events through the same pool math and the same strategy code that run live, and inserts your position as a virtual one. If the simulator is wrong, everything downstream is wrong, so it is validated against real positions before any strategy result is trusted.

How a run works:

1. Load the pool snapshot at the start block and the event stream for the window.
2. Apply each block's events in log order. After each block, pass the state to the strategy. Everything that matters is decided and counted block by block, at the time of the block: stops, the loss limit and the campaign exits are checked after every block; the time a position spends in its range is counted from one block to the next (`seconds_in_range` on each campaign, and the run's seconds in range, out of range and flat), not from the sampled series; fees accrue swap by swap. What runs on a clock is the strategy's own pace, each setting a duration down to one block (12 seconds): `entry.check_every` (how often a flat run looks for an entry, an hour by default), `patience.decide_every`, and the signals. The signals count on the price thinned into steps of `signal_step` (ten minutes by default, down to one block); the volatility looks back `entry.vol_window` (a day by default) and is per day whatever the window; zone lookbacks are durations, such as `[1h, 1d]` for intraday ranges, and each is measured again every twelfth of its length (at least every minute, at most once a day). The series table is a sample for the charts, every `sim.series_every` (an hour by default); an experiment sets it shorter with its `set` block. A duration, here and on the command line (`--next`, `--wait` and the others), is a whole number with a unit, `s`, `m`, `h` or `d`, or several such from the largest unit down, each unit once: `90s`, `4h30m`, `1d12h`.
3. Execute any action the strategy returns in a later block. A decision is taken at the end of a block, on the pool as that block left it, and lands in the first block with an event of the pool that is at least `sim.latency_blocks` later (1 by default, never less): no signal reads that block or anything after it, and nothing is decided and filled in the same block. The block's number, its time and its gas price are the landing block's. Which state of the pool the action is filled on in that block is `sim.fill`:
   - `block_start` (the default, and every run before 8 December 2026): before that block's events. When the pool had no event between the decision and that block, which with a latency of one block is always, this is the very state the decision was taken on. A stop is then filled at the price it was decided at, less the swap's fee and its own impact, however far the next block gaps; and a longer latency moves the price only when the pool had events in between. An entry is in place before that block's swaps and earns their fees.
   - `block_end`: after all of that block's events and before the block's own decisions, as a transaction that lands behind the block's swaps does. The action gets the price the block ended at: a stop decided at one price is filled at the price the next block ends at, however far that is, and with `sim.latency_blocks` at 2 or 12 at the end of the block that many later (the next one with an event of the pool when that block has none). An entry lands behind the block's swaps: it earns nothing from them, and a one-sided entry whose range the block ended in or beyond is not made; the run looks again from there. What is decided on the state a fill leaves lands in a later block again.

   The engine sees a block only through the pool's events. When the due block has none, a transaction landing in it would still get the price the pool was left at, which is the `block_start` fill; `block_end` waits for the next block that has an event of the pool and fills after it. On a pool that does not trade in every block the two are the early and the late side of what a transaction in the due block gets, and `block_end` is exact only where the due block has events.

   `sim.fill` is left out of the base config, so a run that does not set it keeps its identity and its results; an experiment sets it with `set: { sim.fill: block_end }`. It applies alike to a backtest, an agent's run, a calibration and paper mode (a paper run fills when the follower knows the block is complete, a replay when the next block's first event arrives, on the same state). A real transaction lands in the due block at best, and the live executor some blocks later (`docs/AUDIT.md`, F7): `block_end` with the latency at 2 and at 12 is the honest range, `block_start` the best case.
4. Accrue fees to the virtual position from the change in fee growth inside its range, times its liquidity. In practice the position takes its pro-rata share of each swap step's fee, which is the same quantity, with its own liquidity counted in the step's active liquidity: `fee × L_pos / (L_pool + L_pos)`, so it can never earn more than the pool paid. A flash loan paid while the price is inside the range pays the position its share the same way, after the protocol's cut.
5. Charge costs: gas for each action (plus the L1 data fee on L2s), swap fee and price impact for rebalance swaps, and the pool's protocol fee. Swaps are run against a copy of the pool, so fee and impact are exact. By default a swap goes through the pool the run trades (`costs.swap_route: own`). With `costs.swap_route: best` each swap is quoted on that pool and on every other stored pool of the pair (the same two tokens, any fee tier), each as it stands at the same moment as the run's own pool (before the events of the block the swap lands in, or after all of them with `sim.fill: block_end`), and goes through the one that gives most, as a router would without splitting: an exit from USDC/WETH 0.3% swaps through 0.05% when that pays more, and a spike in a thin pool is passed over. The other pools are replayed alongside the run from their stored snapshots, exactly as the run's own pool is, so a routed run reads and holds their whole history (about 4 GB of memory for USDC/WETH 0.05% from April 2023) and runs about three times slower. It is built for backtests only: a paper, agent or calibration run with it is refused, because those follow one pool, and the live executor swaps through the run's pool. An action is charged a count of gas times a price. The counts are `costs.gas_units` (`open`, `close`, `swap`): the base config's 450,000, 300,000 and 180,000 are a plain account's. Through the Safe and its roles module every call is a transaction of its own, and a campaign measured 780,000 to open (the approval and the mint), 425,000 to close (the decrease, the collect and the burn) and 455,000 for a swap with its approval (`crates/exec/tests/safe_fork.rs` on a fork of mainnet, 8 and 9 December 2026; the higher of the two days, rounded up): 1,660,000 a round trip with one swap, against 930,000. A scoring file sets the measured counts in its `set` block (`experiments/r1safe-*.yml`); the base config keeps its own, because changing them would change the identity of every run on it, the forward ones too. `entry.min_gas_multiple` counts a round trip in the same units, so dearer actions also keep more entries out. Gas is charged at the price of the block the action lands in (`costs.gas: chain`, the default): that block's base fee plus a priority fee: by default (`costs.priority_fee_gwei: median`) the median of the median tips of that block and the 19 before it, as a wallet sets it (a block with a handful of transactions can show a median tip of thousands of gwei, which no sender would pay), or one of the config's own. `lpbot gas-history --from <day>` reads both from the node's fee history, 1,024 blocks a request, into `gas/chain=<chain>/blocks=<first>.parquet` files of 100,000 blocks, up to the finalized block; the chunk at the head is `.partial` until it is whole. A forward run's catch-up stores the head chunk up to the head itself: a partial chunk then records the last of its blocks that was final, the next fetch keeps those and reads only the rest, and a chunk is written whole only once its last block is final. A run whose blocks are not all stored refuses to start and says so. In a pool that holds WETH the ETH the gas costs is turned into the value token at the pool's price at that moment; elsewhere at `costs.eth_price_usd`. `costs.gas: fixed` charges `costs.gas_price_gwei` on every block, as runs before 20 November 2026 did, at 1 gwei. That was neither high nor low throughout: the median block paid about 1.3 to 1.8 gwei with its tip from May to July 2025, with spikes of several gwei at the busiest hours, and 0.05 to 0.3 gwei from December 2025 on, so the fixed price undercharged the first months of the long window and overcharged the last year three to ten times. The runs table says which (`gas_prices`) and the average price paid (`gas_gwei`).
6. Mark the position each block and write the P&L breakdown. The mark is the pool's own price after its swap fee for now; the exchange mid-price replaces it when the exchange feeds exist.

**Two fill models.** *Passive* assumes your liquidity is small against active liquidity, so historical swaps are unchanged and you take a pro-rata fee share. *Impact* re-runs swaps with your liquidity added and regenerates arbitrage flow from the exchange price path. Use passive first. Switch to impact once your size exceeds a few percent of active liquidity in the range. Until the impact model exists, an entry is shrunk to `universe.max_share_of_in_range_liquidity` of the thinnest active liquidity anywhere in its range, read from the replica's tick map; the rest stays as cash, and the run's summary counts the capped entries. The cap applies to entries, not to flip legs, and a range with a gap in liquidity gets no entry.

**What the first version trades.** The zone round trip, with the adaptive patience decision or one of the three fixed rules, on one pool per run:

- *Pool.* The stored pool holding the value token that ranks highest by implied volatility over the week before the window, unless the strategy names a `pool`. The floors are enforced: when no stored pool clears them, the run is refused with each pool's reason and what to do. A named pool is traded even below the floors, with a warning. Sweeping `pool` compares fee tiers; each run trades the pool it names.
- *Entry.* One-sided in the value token (`entry.shape: one_sided`), in a range of the run's width within `entry.max_gap_ticks` of the price (one width by default). Among those ranges it takes the one crossed most on the longest lookback, provided it was also crossed on the shortest and at least `entry.min_passes_per_day` times a day on the longest (0 by default, which lets any range crossed lately qualify). Without enough history, a day of it or the whole longest lookback when that is shorter, it takes the nearest. The minimum exists because of what the first real backtests showed: on 6 June 2026 ETH wicked to about $1,520 for an hour, the wick itself counted as a crossing on the 7-day lookback, every run that was flat then entered a range just above the wick, and price never came back; one such campaign held its capital in dollars for 148 days and cost more than all the round trips earned.
- *Entry around the price* (`entry.shape: around_price`). The range of the run's width centred on the price, provided it was crossed at least `entry.min_passes_per_day` times a day on the longest lookback. The entry swaps the share of the value token the range holds in the other token at the pool price, against a copy of the pool so the fee and impact are the real ones, and adds the liquidity both amounts then buy; the swap fee leaves a little of the value token over, which stays as cash. The amounts are integer math throughout. The cap on the share of the liquidity in the range applies before the swap, so what it holds back is not swapped. Gas is an open and a swap. Leaving the middle of the range for the first time is half a pass; passes are counted from one side of the range to the other as before. Once price has left the range the position is one-sided and follows the rules below: back in the value token it waits within the gap and is otherwise withdrawn and entered again around the price (another range is never counted busier, as reaching it would take a swap); in the other token it goes to the patience decision.
  - `exit.recenter_after`: an around-price position wholly in one token for this long (0: at once) is moved to the range around the price at the next `patience.decide_every`, swapping only what the new range needs: close, open and one swap of gas. The campaign goes on (its `recentres` counts the moves) and the move is recorded as a `recenter` decision with the range it went to; a move whose new range cannot open closes the campaign as `recenter_failed`. While it is set, a resting position is not moved by the gap rule, and the patience rule still answers until the time is up. It needs `entry.shape: around_price`; a run that sets it on a one-sided shape is refused.
- *When to be in.* Optional gates, all off by default, decide whether a campaign starts at all, so the bot is in only while conditions favour the range and back in once they do again:
  - `entry.max_vol_to_width`: the day's realized volatility, in ticks, at most this many times the range width. The volatility is the engine's own: the standard deviation of the price's change from one `signal_step` bucket to the next over `entry.vol_window`, scaled to a day, from the events it has replayed, so backtest and live measure it alike. A gate with less than an hour of history keeps the bot out.
  - `entry.max_daily_vol_pct`: the same volatility at most this many percent.
  - `entry.min_gas_multiple`: an entry must put in at least this many times the gas of its open, close and one swap, or it is not made. The cap on the share of the liquidity in the range can shrink an entry to a few dollars in a thin pool, where gas then eats it.
  - `entry.max_gas_gwei` (optional; no cap when left out): the gas cap on entries, in backtests and paper runs as live. At a look where the run would start a campaign while the gas price of that block is above the cap, no entry is made, and the next look tries again. The price is the one the run would be charged in that block: its base fee plus the priority fee (`costs.priority_fee_gwei`), or `costs.gas_price_gwei` with `costs.gas: fixed`; a price exactly at the cap passes. It holds what opens a range, the actions the live trader's gas check holds (`lpbot_exec::trader::kind_of`): a campaign's entry (the strategy's own, a followed provider's position, which is looked at again each block while it can still be joined, and an agent's `enter`), a flip (the position waits, the decision's row says `wait`, and the next `patience.decide_every` decides again), a move to the range around the price (`exit.recenter_after`: no decision is recorded until one is made) and an agent's move to another range (the position stays where it is). A resting range that is repositioned is withdrawn whatever gas costs, and its new entry waits. It never holds a close, a stop, a withdrawal or the loss limit (what an exit may pay is `exit.max_gas_pct`, below), and an action already decided is carried out whatever gas costs in the block it lands in: the cap is asked once, when the entry is decided. Set it to `risk.max_gas_gwei`, the live trader's cap (`lpbot live --max-gas-gwei`, 30 gwei unless given), so a backtest waits as the live trader would; without it a backtest enters at gas prices a live run refuses, and the fast-move entries act just when gas spikes (`docs/AUDIT.md`, action 9). One difference remains: the live check holds an entry once twice the block's base fee, the most its transaction offers to pay, is over the cap (`lpbot_exec::trader::check`), while the engine holds it once the price it charges is; at the same figure the live trader therefore waits from about half the gas price. The setting stays out of the base config so runs that do not set it keep their identity; an experiment sweeps it (`entry.max_gas_gwei: [30]`).
  - `exit.max_vol_to_width`: a resting position (wholly back in the value token) steps aside to cash when the day's volatility exceeds this many range widths; the campaign ends as `stepped_aside`. Alone it churns: the bot steps back in at the next look. Paired with an entry gate at or below it, it stays out until the day calms down.

  - `entry.after_move_pct`, `entry.move_window` (4 hours by default) and `entry.move_direction` (`any`, `up` or `down`, as the volatile token's dollar price): a campaign starts only after price has moved at least that much over the window, measured close to close on the engine's `signal_step` buckets that have ended. It is the signal for providing liquidity where volume gathers after a fast move, near a possible top or bottom, usually with a stop and a time limit below.
  - `entry.cooldown`: after a campaign ends, no new one starts for this long. Looking often (`entry.check_every` of minutes), the move signal stays true for hours after it first fires, and without a wait the run enters the same move again after every exit, taking the same stop each time: one entry per move.
  - `entry.reposition` (`true` by default): a resting range price has moved away from (farther than the gap) or that a much busier range has outranked is withdrawn and entered again where the zone choice now says (`repositioned`). With `false` a range stays where it was placed until an exit takes it out: an order that did not fill waits for its time limit instead of following the price. In the first selective grid (20 November 2026) 57% to 65% of all campaigns ended by being moved, each paying gas and entering closer to a price that was still running.
  - `entry.min_gap_ticks` (optional; next to the price when left out): the nearest a one-sided entry may sit to the price, in ticks on the entry side, so 300 is about 3% below the price for a range that provides dollars. The range is placed ahead of a move instead of after it: it holds the value token and earns nothing until price reaches it, and from there it behaves like any other range. `entry.place` chooses among the ranges from that distance on (`nearest` takes the first, `zone` the one crossed most), `entry.max_gap_ticks` counts from it, and a resting range moves only once price is farther from it than both together. With `entry.reposition: false` it stays where it was placed until an exit takes it out, and `exit.max_hold` is then how long an order that price never reached is left. It is refused with `entry.shape: around_price`, which has no side to place it on.
  - `entry.place` (optional; `zone` when left out): where a one-sided entry goes.
    - `zone` is the zone choice: the range on the entry side crossed most on the long lookback, of those crossed on the short one. Before there is a day of history to rank on, it takes the range next to the price.
    - `nearest` takes the range next to the price whether or not price has crossed it, the way an option seller places a strike.
  - `entry.random` (optional; off when left out): the random-entry twin, `{ seed, rate }`. At each look where a flat run has a range to enter and its other gates are open, it starts a campaign only if a draw fixed by the seed and the look's slot (its time over `entry.check_every`) falls under `rate`. Set with `regime` off, it makes a strategy's twin: the same placement and exits, entered at random looks, as often as `rate` makes it, so the scorecard can tell what the strategy's own entry signal adds over simply being in the pool as often (`docs/PIPELINE.md`, B2). The draws do not depend on where a replay starts, so a twin gives the same entries in every window and in paper mode.

    Ranges a week or a month of volatility wide are seldom crossed within a week, so the zone choice all but keeps them out. A week-wide range on USDC/WETH 0.05% made three campaigns in 3.7 years. `docs/PANOPTIC.md`, E7, needs `nearest`.
  - `entry.width_vol_multiple`: a new range is this many times the day's realized volatility wide, rounded up to the tick spacing, instead of `entry.width_ticks`, which is used until there is a day's history to measure. A position keeps the width it opened with; every rule that compares a position to a width uses its own.

  - `regime.*`: the long timeframe a campaign may start in, measured on the volatile token's dollar price over windows of days to months, while the entry itself is timed on minutes to hours by the gates above. Three gates, each off unless set, each on a window of its own, and each keeping the bot out while there is not yet a window's history to measure:
    - *Trend:* the price changed at least `regime.trend_min_pct` and at most `regime.trend_max_pct` over `regime.trend_window` (30 days by default), close to close on the `signal_step` buckets that have ended. Either may be negative: `trend_min_pct: -10` allows a fall of up to 10%. A range in dollars below the price buys the volatile token as it falls, so it is paid while the long timeframe rises or holds and left holding the wrong token while it falls; a range in the volatile token above the price is the mirror image.
    - *Chop:* how straight price went over `regime.chop_window` (7 days by default) is between `regime.min_efficiency` and `regime.max_efficiency`. The window is cut into 24 equal steps; the move from its first close to its last is divided by the sum of the steps' moves, each counted as positive. 1 is a price that only went one way, 0 one that came back to where it started, and a random walk measures about 0.2. `max_efficiency: 0.2` asks for a market going sideways.
    - *Band:* where price sits between the lowest (0) and the highest (1) it traded at over `regime.band_window` (30 days by default) is between `regime.band_min` and `regime.band_max`.

    A sweep takes whole regimes, one map each (`regime: [{}, { trend_window: 30d, trend_min_pct: 10 }]`), so each run is one named long timeframe and none is repeated. A run loads the history its longest gate needs before its window.

  These follow what the first scan of real history showed (19 November 2026, 168,000 campaigns): a campaign's result depended most on the day's volatility at entry against the range width. Ranges whose width was small against the day's volatility lost; wide ones in calm days earned. The worst losses started where volatility was 90 to 130 widths, and the instant ones were positions of a few dollars that gas consumed.
- *Staying.* A position that is back in the value token stays for the next pass. It moves only when price has drifted further than the gap allows, or when another range is crossed `entry.move_margin` times as often (1.5 by default). Zone scores are kept for a day, so within the first day of history a range scored before it was crossed still counts as never crossed.
- *Beyond the range.* Every `patience.decide_every` the policy answers: wait, flip into the range next to the price, or close. With `patience.max_wait` set, a position wholly in the other token that long is closed whatever the policy says, recorded as a `close` decision and ending the campaign as `patience_timeout`; it caps how long a wait can strand the capital. A price exactly on the far bound counts as beyond, as the position's holdings do. A flipped position that price leaves behind by a full width gets the same question again. The decision row records the range the flip actually went to. A flip whose new leg cannot open ends the campaign as `flip_failed`. What the new range cannot take stays in the other token and goes back with the campaign's closing swap, which is charged.
- *Each campaign's own exits.* Checked on every block before anything else the campaign might do, all off by default. Each closes the campaign back to the value token, at a loss if need be, and the bot looks for its next entry at the next check:
  - `exit.max_hold`: open this long (`max_hold`), for positions from minutes to weeks.
  - `exit.max_loss_pct`: the campaign has fallen this many percent below what went in (`stop_loss`). Its value is the run's equity, marked at the pool price after the swap fee and net of gas, less what stayed outside it.
  - `exit.max_drawdown_pct`: it has fallen by this many percent of what went in from its best since entry (`trailing_stop`).
  - `exit.exit_on_return_pct`: once price has run this far past the range on the other token's side, the campaign is closed as soon as price is back in the range (`return_exit`), taking what the return gives back rather than waiting for a full pass.
  - `exit.after_round_trips`: the campaign is closed once it has come back wholly into the value token after being wholly in the other one this many times (`round_trip_exit`; 1 is the first round trip): the value token back, the fees of two passes on top.
  - `exit.trend_min_pct`, `exit.trend_max_pct`: the campaign is closed once the price change over `regime.trend_window` has fallen below the first or risen above the second (`trend_exit`): the long timeframe turned against it. Alone it churns like every exit: the run enters again at the next look. Paired with the same trend gate on entry, it stays out until the trend is back.
  - `exit.max_gas_pct` (optional; no bound when left out): the most an exit may pay in gas, in percent of what went into the campaign. It is not an exit but a bound on the ones above: at the end of a block where one of those rules is met, the engine works out what ending the campaign there would be charged at that block's gas price (the close, and the swap back when the position or its fees hold any of the other token, in the run's `costs.gas_units`), and when that is more than the bound the rule is not followed. The campaign stays open and the next block asks again, so the rule must still be met there: a stop that price has come back from is dropped, not carried out late. A cost exactly at the bound passes. Everything else the run decides at that block goes on as with the rule not met. It holds only these rules: never the loss limit, a close the patience rule decides (`patience_close`, `patience_timeout`), a step aside, a reposition, a followed provider's exit or an agent's own. The bound is asked when the exit is decided; an exit already decided is carried out whatever gas costs in the block it lands in, so with a long `sim.latency_blocks` it can still land in a dearer block. With `entry.min_gas_multiple` at N, an entry's whole round trip costs at most 100/N percent of what goes in at the gas price it entered at; the close and the swap are 53% of a round trip at the Safe's figures, so a bound of about 53/N percent (0.95% at 56) lets a campaign out only at gas as cheap as it went in at, and twice that at twice the price. It is the engine's, so it holds in a backtest, a paper run and the run a live trader follows alike. The live trader has a bound of its own on top, which the engine models only where `exit.max_gas_gwei` is set (below): an exit's transaction is sent only while the base fee is under five times `--max-gas-gwei` (150 gwei unless given; `lpbot_exec::submit::FeePolicy`), and is put off and tried again at every step above it, so a backtest without either setting pays for exits at gas prices the live trader would wait out. That one is a gas price and not a share: at 150 gwei and $3,000 an ether, a close and its swap through the Safe (880,000 gas) cost about $400, 7% of a $6,000 position and 20% of a $2,000 one. The setting stays out of the base config so runs that do not set it keep their identity; an experiment sweeps it (`exit.max_gas_pct: [2]`). How long a held exit waits is for `exit.max_gas_wait` to bound (below); without it nothing does, and behind a held exit there is only the run's loss limit. Measured on R1 and R18 on 9 December 2026 (`docs/RESEARCH.md`, "a bound on what an exit pays in gas"): a 2% bound saved the gas of the two dear days of 44 months and was otherwise idle, and a 1% bound, which is about the gas the entry accepted, sat through a fall for eleven hours.
  - `exit.max_gas_gwei` (optional; no cap when left out): the cap on the gas price an exit's transaction pays, which is the live trader's own cap on exits, in a backtest and a paper run. A close or a withdrawal that is due in a block whose gas price is above the cap is not carried out there. It stays decided, the position stays open and goes on earning and moving with the price, nothing else is decided, and the next block tries again. The price is the one the run would be charged in that block (its base fee plus the priority fee, or `costs.gas_price_gwei` with `costs.gas: fixed`); a price exactly at the cap passes. It differs from `exit.max_gas_pct` in three ways. It is asked where the exit lands, not where it is decided. It holds every exit, the loss limit's, the patience rule's, a followed provider's and an agent's included, as the live trader's does. And an exit it holds is never dropped, since it was decided before it was held. An entry is never held by it (`entry.max_gas_gwei` is the entries'). Set it to five times `risk.max_gas_gwei`, 150 with the default 30, so a backtest or a paper run waits where the live trader would. A run that `lpbot live` follows leaves it out: there the trader's own cap acts, on the transaction, and an engine that had also waited would hand the exit over late. One difference remains: the live trader holds an exit while the base fee alone is at or over the cap, the engine while the base fee plus the tip is over it, so at the same figure they part by the tip.
  - `exit.max_gas_wait` (optional; no longest wait when left out): the longest an exit waits for gas, a duration such as `1h`. Under `exit.max_gas_pct`, the bound holds the exits of one campaign for at most this long in all. A rule held at one block end is withheld until the next, and those times are added up over the campaign; once the sum is the wait or more, a rule that asks is followed whatever ending the campaign costs. A rule that stops asking for a while, as a stop does when price goes back over its level, does not start the count anew; only a new campaign does. So gas cannot keep a campaign under its stop, or past its hold limit, for longer than the wait, however price moves around the level. (The first version counted one unbroken stretch: on 2 February 2025 a 15-minute wait then let a stop out 44 minutes after it first asked, because price crossed the stop's level back and forth.) Under `exit.max_gas_gwei`, an exit that has been put off for this long since the first block it was due in is carried out at the next block whatever gas costs. An exit that waited the longest under the bound is not put off a second time by the cap. The engine counts at the blocks it sees, those with events of the pool, so on a quiet pool a wait can run over by the gap to the next one. It does nothing without one of the two settings. The live trader's counterpart is `lpbot live --exit-gas-wait`, and in a live run the two add up: the trader carries out an exit once the engine has, and does not know how long the engine's bound held it. Both settings stay out of the base config, as `exit.max_gas_pct` does. Measured on R1 and R18 on 11 December 2026 (`docs/RESEARCH.md`, "the longest an exit waits for gas").
- *The agent mode* (`strategy.agent.decisions`). Entries and exits are decided look by look by someone looking at the pool, a person or a Claude Code session working in the repository, not by a rule and not through a model's API. `lpbot agent next <experiment>` replays the run from its decisions up to the first look that has none and shows the pool there: for 15 minutes, an hour, four hours, a day, a week, 30 and 90 days, how far the volatile token's price moved, its highest and lowest price, the realized volatility per day, the swaps and the volume against the 30-day pace; the fee, the tick spacing, the gas and what entering and leaving cost; the run's result so far; and the open position with its range, state, time held, result and fees. Prices are in percent from the price at the look, with no dates and no price levels. `lpbot agent decide <experiment> --action stay_out|hold|exit|enter [--lower <pct> --upper <pct>] --next <duration> --note "why" --reasoning "..."` writes the decision for that look to the decisions file, one JSON object a line keyed by the look's time, and shows the next look, named by its number and day in the run, never its time. An entry is the range between two prices in percent from now: wholly on the value token's side it is one-sided, anywhere else the value token is swapped into its mix; entering another range while a position is open moves it (closed, then opened). The engine carries the decisions out with its own sizing, gas, latency and share cap, and the campaign exits and the loss limit still apply between looks. The run is replayed from the file every time, so a finished session is an ordinary run: `lpbot run` on the experiment writes the six tables, and a decision that no longer answers the look asked (the settings or the history changed) is left out and reported. The decisions file lives under `data/agent/` and is not committed. Next to it, `decide` keeps the run's reasoning log (`my-run.jsonl` keeps it in `my-run.log.md`): for each decision, in Markdown, the look as it was shown, the decision, the one-line note and the reasoning given with `--reasoning`, as long as it needs to be. The run never reads the log, and it stays local with the decisions; it is there so whoever decides keeps the thread across looks, and so the run can be read afterwards decision by decision. A session deciding over a stretch of history its model may have seen in training, or results of which it has read, is not a clean test: the clean one is forward, at the head of the chain.
- *Forward runs in the agent mode* (`window: { from: <day>, to: open }`, such as `experiments/agent-usdc-weth-forward.yml`). The window is open at the end: the run goes as far as the stored history does, and stays `mode: backtest`, replayed from its decisions every time, so `lpbot run` writes its six tables up to the newest stored block. Before each look, `agent next` and `agent decide` bring the run's pool and the gas prices up to the node's head (`agent_cmd::sync`; `--no-sync` replays what is stored): the days of its history not yet stored complete, then the day in progress up to five blocks behind the head, and while the node is still syncing no further than the block it has executed (Reth's block number runs ahead with its headers). A day of events, or a chunk of gas prices, is closed only once its last block is final; what is past the finalized block is read again by the next catch-up, the day whole and the gas chunk from the last block it records as final. A look that is due and not yet decided is shown at the newest stored block (`Settings::agent_forward`) rather than at the first block at or after its time, so a session that comes back late sees the pool as it is now. Its decision records the time of that block (`at`) beside the look's time, and the wall-clock time it was written (`decided`, kept for the record); the replay carries it out from the first block at or after `at`, never at a price from before the look was seen. The decision's latency is not charged: it acts at the block of its look, as in a backtest, however long the session took to decide. A look is shown only while the newest block is at most `--max-lag` old by the wall clock (5 minutes): a node behind the chain, as after the internet outage of November 2026, gives no look, only the refusal and what to check. When no look is due yet, `agent next` says by the wall clock when it is (`Next look due: <time>Z`), and `agent next --wait <duration>` waits for it, brings the store up again and shows it. A forward run names its pool (`pool:`), which is what the catch-up stores. `lpbot agent evaluate` scores a forward run from where each look was seen: a decision and its alternatives start at the block of its `at`, the span to the next look ends where that look was seen, a fixed horizon ends when it is due, and nothing ends past the newest stored block. Where it runs and how the deciding session comes back at each look are in `deploy/RUNBOOK.md`, "A forward run in the agent mode".
- *Following a provider* (`strategy.follow`). Instead of choosing its own ranges, a run can copy a real liquidity provider's: `lpbot lp-positions --nft <id>` or `--account <address>` reads from the node, through the Uniswap v3 position manager, every NFT the owner received since a day (minted or sent to it), when it arrived and left, its pool and range (`positions(tokenId)` at its first event), and every change of its liquidity and every collection, one row per stretch with liquidity in place, for the stored pools (a CSV under `data/follow/`, not committed). Each NFT's events are read over its own lifetime, so a provider that opens a new position every day is read a few days at a time. With `strategy.follow.file` (and `owner` to pick one provider), the run enters each of the provider's positions on its pool in the same range, swapping the value token into the range's mix wherever the price is, when the provider opens it, provided it is joined within `strategy.follow.join_within` (an hour by default) of that, and closes it back to the value token when the provider takes the last of the liquidity out (`leader_exit`). One position is copied at a time, and those opened while one is copied are missed. Patience and moves do not apply; the campaign exits do. The run's capital, latency, gas and share cap are its own, so the result answers what copying the provider would have earned at this size, not what the provider earned.
- *Loss limit.* Checked on every block against the run's starting capital, position marked at the pool price, net of any gas still owed. When hit, everything is closed and the run stops. `risk.loss_window` in the config is not read yet.

All of these are the fixed starting point the calibrator has to beat, not tuned choices.

**Outputs per run.** Per campaign and in total, counted in the value token: amount in, amount out, fees, days held, passes completed, time spent beyond the range, gas and swap cost. Each run is compared with simply holding the value token. Every run is also counted in dollars, beside its result in the value token, with the pool's dollar stable at one dollar: its capital at the pool price when trading starts and when it ends, the result in dollars, and what simply holding the value token did in dollars (the price change for ETH, nothing for a stable); the series carries the value and the hold line in dollars hour by hour. A pool without a dollar stable (WBTC/WETH) takes the value token's dollar price from the stored pool that pairs it with one, preferred as `lpbot pool-stats` prefers them (the 0.05% tier first, then 0.3%, 0.01% and 1%, then USDC before USDT): the last swap of each minute, from the day before the window to its end. Without such a pool its dollar figures are empty (NaN). On such a pool "up" and "down", the move signals and the regime gates read the other token's price in the value token: BTC in ETH when ETH is the value token.

**Capital.** A run gives its capital once: `run.capital_usd` in dollars, turned into the value token at the price as trading starts (the pool's own when it holds a dollar stable, the value token's dollar pool otherwise), or `run.capital` in whole value tokens (`capital: 1` is one WETH on a run counted in ETH). Both, or neither, and the run refuses to start. The runs table's `capital_usd` is the dollars the capital was worth as trading started either way, NaN when nothing prices the value token in dollars. Each campaign's result is split into fees and what price did, with the volatilities, the range's tenor and a delta-hedged counterfactual beside it ("The campaign diagnostics", below). What price took from the hedged position, `price_result + delta_hedge_pnl`, is the arbitrage-loss figure (with the swaps' costs in it), as a diagnostic only.

**Calibration, not hand-tuning.** A calibrator reruns the simulator on a schedule across the search space of settings: zone ranking weights, width, fee tier, entry shape and patience margins. It fits on one window and scores on the next. A setting is promoted to simulation mode only if it beats both the one currently running and the fixed-rule baselines on the scoring window. The first version calibrates the patience decision only: 18 combinations of horizon, margin and credit per fold, the adaptive decision shipping only if its out-of-sample results, summed over the folds, beat every fixed rule. Width and fee tier are compared by sweeping them in the experiment file. Each window of a fold, fit and score, is a run of its own: it starts with a fresh capital at the pool price on its first day, and replays from a fixed warm-up before that day, from the pool as the stored history stands then. The warm-up is the longest stretch the engine reads back from a block (the zone lookbacks, the regime windows, the volatility and move windows, and the patience odds' lookback with the half lookback before it that their conditioning compares against), plus a day so each of them finds the price standing as it opens. A fold's result therefore depends on its own days and not on where the experiment's window begins, and a calibration costs in proportion to the window's length; until 1 December 2026 every fold replayed from the experiment's start and priced its capital on the experiment's first day. Running it on a schedule and promoting into simulation mode come with paper mode. Simulation mode (`paper` in the config) then runs it on live data before any capital follows.

**Validation, in order of importance.**

- Reproduce the fees actually collected by at least 20 real historical positions in the pool, to within 0.1%. `lpbot verify-fees` does this from the stored logs and the node: it follows every position that the pool's `positions()` shows empty and owing nothing at the start of the history, adds up what the replica's fee growth says the pool owed it, and checks that what it collected plus what the pool still owes it at the end equals that. Without a node the agreements it finds are counted as unverified, never as confirmations.
- Differential-test the math port against the deployed pool on a local fork (revm or anvil) with randomized swaps and mints. Not built yet: the reference vectors and `lpbot verify-pool` against the node are the independent checks so far.
- Compare one stored day of a pool, log for log, with a public endpoint: the newest complete day that has logs, so the check cannot pass on an empty day. Replaying the stored events to the pool's state on the chain cannot see a missing event that changes no state, such as a `Collect`; this can. It is the one use of a public endpoint in the research pipeline, and nothing is decided on its data: it only confirms or contradicts what the local node gave.
- Walk-forward only: fit parameters on one window, score on the next. Never report in-sample results.
- Choose pools by a rule fixed in advance, not by looking at which pools did well.

**Paper mode.** The same engine runs on the live event stream with virtual positions and real gas quotes. Its P&L is the yardstick for the live bot later: live results that drift from paper results mean an execution or modeling fault.

**Paper mode.** `lpbot paper <experiment>` follows a forward experiment at the chain's head with virtual positions. The engine is the same one, fed one event at a time (`Stream`): a replay is a stream fed the stored history, a block ends when the next block's first event arrives or when the follower knows it is complete, and a copy can be fed blocks that may still be replaced while the original keeps final ones. At each step (`--every`, a minute) each pool the runs trade and the gas are brought to the head once, under the store's lock, the base is fed what became final and a copy of it the rest, and the tables are written from the copy, as a forward replay shows them. A step waits while another job holds that lock: a history job for as long as it runs, a scoring or `lpbot run` only while it reads the history ("What a scoring holds", below). A step waits for the node as well: when its catch-up fails because the node cannot be reached, refuses a request or gives answers that do not fit together, as Reth does while it catches up after an outage or restarts, the step gives the lock back, says so and tries again every `--every` until the node can be followed. The run sees no new block meanwhile and, being a replay, its result does not depend on when a block was seen. Only the node's failures are waited for, and never at the first catch-up of a start, where a wrong endpoint is said at once; a failure of the store or of the replay ends the run. `lpbot live` follows the same loop and does not wait: it ends, as before, and what happens while it is blind is the watchdog's. A step reads the store from the day of the base's newest event to the newest stored day, never from the window's first day, so a run can start before its window opens: it follows the pool and trades from the window's first day, and its tables show the window from that day. Every `--check-every` steps it replays the whole history it has seen and prints whether the two are equal: a paper run that differs from the replay of the same blocks is a bug. The changes it made on final blocks go to `data/paper/<experiment>/<run>.steps.jsonl`, which is what a live run would have sent. An agent's run is set up again when its decisions file changes. The pause flag is reported and changes nothing in paper: holding entries is the executor's.

### Why a run entered, did not enter and left

`lpbot explain <experiment> --run <run id or index> [--from <day>] [--to <day>] [--json]` replays one run of an experiment from the stored history and says, in the order things happened, what the rule looked at and what it did. It takes the experiment, the run inputs and the data folder as `lpbot run` does, and reads only: it writes no result table, journal or decisions file, asks no node, and holds the store's lock while it reads the history, not while it replays it. A run whose window is open at the end is explained up to the newest stored block, so a forward or paper run can be asked about beside the process that follows it. `--run` may be left out when the experiment has one run; `--from` and `--to` cut what is printed to those days, the run being replayed whole either way. It prints dates and prices, so it is not for a session deciding an agent's run: it sits outside `lpbot agent`, which is all such a session may run.

The engine keeps a trace when asked (`lpbot_sim::trace`, `engine::run_traced`, `Stream::traced`), and only then. Nothing in the engine reads it, and a test holds a run's output with a trace against the same run without one, under every rule, both fills, an agent and a followed provider. It records two things:

- **Each look of a flat run that made no entry** (`entry.check_every`), with the first condition that stopped it, in the order the engine checks them: the cooldown; the volatility gates, with the day's volatility against the limit; the move signal, with the move measured over `entry.move_window` against the one asked; the regime's trend, chop or band gate, with what it measured against its limits; no range to enter, with every range within reach of the price, whether it was crossed within the shortest lookback and its passes a day on the longest; the random-entry draw; the gas cap (`entry.max_gas_gwei`), with the block's gas price. An entry that was decided and not made when it landed counts as a look that made none, for what it met there: too small for its gas (`entry.min_gas_multiple`, with what it would have put in against the least asked), price on or past its range, no liquidity in part of the range, gas above the free capital. Consecutive looks stopped by the same condition are one span: its first and last look, how many there were, and the lowest and the highest the condition measured over them, with when (the largest fall while the move signal kept the run out).
- **Each block end at which an exit was held for its gas** (`exit.max_gas_pct`), as a span of the same kind: the rule that asked for the campaign to end, the first and the last block end it was held at and how many there were, and the least and the most ending the campaign would have cost, in percent of what went in, against the bound. A span is one rule's: a stop held and then, price having come back, a round trip held are two. The spans sit between the campaign's entry and whatever ended it, so a stop that was held and then dropped shows as a span with no stop after it.
- **Each block an exit was put off by the cap on its gas price** (`exit.max_gas_gwei`), as a span too: the reason of the exit that was decided and due, the first and the last block it was put off in and how many, and the lowest and the highest gas price there against the cap. It is printed before the exit it belongs to, which follows with the block it was decided at and the one it landed in.
- An exit that went because it had waited the longest (`exit.max_gas_wait`) says so among what its decision measured: how long it had waited, and the longest an exit waits.
- **Each action**: an entry with what its gates read when it was decided, the range, what went in and whether the share cap shrank it; a close or a withdrawal with its exit reason and the values behind it (the loss against the stop, the fall from the best against the trailing stop, the time held against the longest hold, the round trips made against those asked, the run's loss against the loss limit, how long it was stranded, the day's volatility, how far price was from a resting range); a flip; a move to the range around the price. Each with the block it was decided at and the pool price then, the block it landed in and the pool price it was filled on (`sim.fill`), that block's gas price, the price its swap got, and how the campaign ended when it ended one. An action that landed and did nothing says why; one still waiting for its block when the history ends says so.

Printed, a span or an action is one line in plain sentences: times in UTC, prices as the volatile token's (the other token's in the value token; for a run that holds ETH against a dollar, ETH in dollars), moves in percent. The move signal's falls are given as the rise that undoes them, as its setting counts them: 392 ticks are 4% either way. `--json` prints one JSON object a line instead: the run first, then each span and action with its numbers. An agent's or a follower's entries are not a rule's, so only their actions are explained. The patience decisions are not repeated: they are the rows of the `decisions` table. A flip, a move or an agent's entry held back by the gas cap leaves no line of its own.

## Several agents in the agent mode

In the agent mode one person or session decides a run. A panel puts several deciders on the same run, each in a run of its own: Claude Code sessions of different models, or people. Each publishes its reasoning for every look in a form the others and the tools can read. Every decision is scored afterwards against what happened and against the actions not taken. An agent can read the others' reasoning and decide its own way, and in forward and live runs it can ask them before it decides. One rule about time keeps this a test and not a leak, and the tools enforce it.

**Server Codex coordinator.** `lpbot agent-runner <local-config.yml>` schedules an
authorized virtual forward panel without a laptop wake-up. It pins both the
experiment bytes and the resolved inputs, preserves the existing identities
and decisions paths, and records the runtime/context transition. Each model
call is a fresh Codex exec session outside the repository with only its
generated brief and exact permitted look output. A separately pinned host
inserts an unconditional empty startup tool policy; stock CLI feature flags
alone do not establish that boundary. The coordinator verifies the host's
binary checksum and build marker before inference. This panel uses
passive peer records, without board advice. A persistent ownership fence
excludes another writer; individual CLI mutations and finite history jobs use
shared process locks, released before waiting for a future look. Old CLI jobs
must drain naturally before those locks can protect a deployment. The
coordinator itself exits once a rebuild replaces the binary it started from,
and the service starts it again on the new one; a process left on the old
binary cannot start jobs. A resource gate that is not met (load, disk, CPU
temperature, the store's lock, an old job still running) puts work off and is
never an error: at start the coordinator waits it out holding its lock,
instead of exiting and leaving its agents without a scheduler, and at a due
look it records why it puts the look off (`deferred` in its state), which the
supervisor shows beside `due` or `late`.

The coordinator records unchanged structured fields through `agent decide`,
checking the exact pending look, its information boundary and freshness under
the mutation lock. Decisions and pending/log replacements are durable atomic
writes. An interrupted recording is reconciled against canonical decisions,
the matching reasoning record and the decide job the attempt named before it
started; a committed action without its audit stops the identity for
inspection instead of being submitted again. Long operations run in uniquely
named owned tmux jobs with exact output and exit status, each in a slot of
its own: one for each agent's commands, one for its model calls and one for
the panel's daily work. New jobs use a private tmux socket, and stopping the
user service stops only the coordinator so those jobs can finish and be
reconciled. A restart waits for a retained command before rotating its owner
token, preserving delayed children and their normal reconciliation.
Inspection stops retain their errors; a successful nonterminal
recovery clears a transient error.
Blind-first review follows the manual two-stage workflow after submission so
review latency does not age the action. Its independent assessment is sealed
before disclosure of the author; no outcome or review enters an active
decider. A failed review remains queued before that identity decides again.
Daily reporting stays separate from inference and does not turn incomplete
horizons into completed observations. See [CODEX_RUNNER.md](CODEX_RUNNER.md).

**Roles.**

| Role | Who | Does | Reads |
| --- | --- | --- | --- |
| Owner | A person | Sets up the panel (the experiment, the agents, their models, who reads whom), starts each agent with its brief (`lpbot agent brief`), compares the runs | Everything |
| Decider | A session of a named model, or a person | Decides one run look by look | Only what `lpbot agent` prints for its run |
| Reader | A decider whose panel entry names peers | Reads its peers' records at its looks, and says how its decision relates to them | Its peers' records, handed over up to its look |
| Advisor | Any agent of a forward or live panel | Answers the questions others ask at a look | The question and the asker's look; the chain head, as anyone does |
| Reviewer | A session or a person, once a run is over | Evaluates another agent's log, blind first | The finished log and its scores, a step at a time |
| Scorer | `lpbot agent evaluate` | Scores every decision against what happened and the actions not taken, the same way for every agent | The decisions and the pool history |

**A panel is one experiment.** Each agent's run is one run of the experiment, swept over whole `agent` entries, so the pool, window, capital, loss limit and costs are the same for all and only the decider differs:

```yaml
sweep:
  agent:
    - { name: a, model: claude-haiku-5-5, decisions: data/agent/panel-x/a.jsonl }
    - { name: b, model: claude-sonnet-5-5, decisions: data/agent/panel-x/b.jsonl, peers: [a] }
```

`--agent b` picks b's run for every `lpbot agent` command. `name` is the agent's handle and names its decisions file (`b.jsonl` for `b`). `model` is the Claude model id of the session, or `person`. `peers` are the agents whose records it is handed: by name, in the same folder, or by path (`data/agent/panel-w/a`) for an agent of an earlier panel. `lpbot run` on the experiment writes the six tables for every agent's run, so the runs dashboards compare them like any runs. A panel's files share one folder under `data/agent/`, which is never committed:

| File | Written by | Holds |
| --- | --- | --- |
| `<name>.jsonl` | `agent decide` | The decisions: the run itself |
| `<name>.log.md` | `agent decide` | The reasoning log, for people |
| `<name>.log.jsonl` | `agent decide` | The same, one JSON record a look, for agents and tools |
| `<name>.eval.jsonl` | `agent evaluate` | One score per decision and horizon |
| `<name>.review-<reviewer>.jsonl` | `agent review` (not built) | Another agent's evaluation of the log |
| `board.jsonl` | `agent ask`, `agent answer` (forward and live panels) | Questions and answers, shared by the panel's agents |

**The record of a look.** `agent decide` appends one JSON object a line to `<name>.log.jsonl`, next to the Markdown entry. Every record names its schema (`"schema": "lpbot.agent/1"`) and its kind (`"kind": "look"`), and holds:

- who wrote it: `agent`, `model`, `experiment`, `run_id`, `pool`, `value_token`;
- when: `look` (the look's time, the key of the decisions file), `number` and `day` in the run, `block`, and `as_of` (below);
- what it saw: `seen`, the observation as numbers (every time scale, the fee, gas, the run so far, the position), and `seen_text`, as it was printed;
- what it decided: `decision` (`action`, `lower_pct` and `upper_pct` for an entry, `next`), the `note` and the `reasoning`;
- what it expected: `expect`, a band of prices (`low_pct` to `high_pct`, in percent from the price at the look) it expects price to stay within until its next look, how sure it is (`confidence`, 0 to 1), and the expectation in words (`text`). `decide` takes them as `--expect-low`, `--expect-high`, `--expect-confidence` and `--expect`;
- what it read: `shown`, the peers' records handed to it at this look, and `stance`: `own` (decided without regard to them), `copy`, `adapt` or `depart`, `toward` a peer (`--stance`, `--toward`). A look that handed over peers' records refuses a decision without a stance. The reasoning says why. `agent decide` refuses `--toward` with `own`; the Codex runner drops a peer its decider names beside `own` rather than refusing the response, since the schema makes it fill the field.

Other kinds share the schema and the rule below: `eval`, from the scorer; `ask` and `answer`, on a forward or live panel's board; and once built, `strategy` (the rules an agent says it follows, rewritten when it changes them) and `review`.

**The rule about time.** Every record carries `as_of`: the latest moment whose market its author could have seen. A look's record is as of the block the look was shown at; in a forward run, where showing the look again moves it to the newer head, the block it was last shown at before it was decided. A score is as of the end of the stretch it scores. A review, a strategy note, a question or an answer is as of its author's look when it was written (in forward runs, the chain head then). An agent at a look shown at time *t* is handed only records as of *t* or earlier, and only by the tools:

- `agent next` prints, after the look, the peers' records as of *t* or earlier that its earlier looks were not handed, among them the scores of the peers' earlier decisions whose horizon has passed, and records a peer that was behind has written since;
- `agent peers` prints all of them again, up to the look waiting for a decision.

Scores must also be complete before handover: a fixed horizon covers its full
requested duration, and `next` has a committed successor decision at the exact
scored endpoint. A pending successor, truncated terminal window, malformed
maturity metadata or unterminated record is not evidence of completion.
Re-evaluation records actual elapsed seconds and an explicit completion flag;
the handover independently verifies these against its time boundary and the
peer's committed log. Legacy provisional handover references cannot suppress
a later mature replacement. Partial rows may remain in reporting files and
unfiltered dashboard aggregates, where they must be labelled separately.

Records are shown by look number, day in the run and how long before the current look, never by time or block. Their prices stay in percent from the price at their own look. A handover therefore tells no more about the date than the agent's own look does. A peer that is behind (a backtest run at the same time, or a run not yet finished) shows fewer records, never later ones. A run can read an agent of an earlier panel by the same rule: it is handed that agent's records as of before each look, which is all of them once the earlier window ended before the new one began.

The tools enforce the rule for what they hand over. The rest is in the brief. A deciding agent reads only what `lpbot agent` prints for its run. It does not open the experiment file (it names the window), `config/`, the files under `data/` or `runs/`, `docs/RESEARCH.md`, the result tables or the price history of its window, and it does not look up prices or news. `lpbot agent brief <experiment> --agent <name>` prints the role, the commands and these rules for a session, and names no dates. A backtest over months the model may have seen in training is still not a clean test. Forward, at the chain head, is.

**Scoring decisions.** The `decisions` table holds what a rule expected, not what came of it. `lpbot agent evaluate <experiment> [--agent <name>] [--horizons next,1d] [--full]` scores every decision of an agent run the same way for every agent, from the decisions and the pool history alone. It needs no log, so runs from before the log existed can be scored too. For each decision it replays the run to that look. From that state it runs each action the agent could have taken, left alone for the horizon: the decision as made; cash (stay out, or exit what is open); and, with a position open, holding it as it is. The same engine carries them out, with the same gas, latency, share cap, stops and loss limit. A horizon is `next` (until the agent's own next look) or a duration. One that runs past the window ends with it, everything closed. Each score gives:

- the change of the run's equity over the horizon for each alternative, in percent of the capital, in the value token;
- which alternative was best, the regret (the best less the decision), and the decision's edge over cash and over holding;
- what price did over the horizon: its change, highest and lowest, in percent from the price at the look;
- for `next`, whether the expected band held, and the Brier score of the confidence given for it.

The scores go to `<name>.eval.jsonl` (kind `eval`, as of the end of the horizon), each with what it was computed from (`scored_with`, below). The command prints each agent's summary: the run's result against holding the value token and in dollars, campaigns, fees and gas, and for each horizon the mean edge over cash and over holding, the total regret, the share of decisions that were the best, the band's hit rate and the mean Brier score. With several agents it prints them side by side.

A score values one decision left alone. The run's own result is what the decisions did together. An entry pays its gas at once and earns over time, so a short horizon is hard on it: score `next` and at least a day. Ranges the agent did not choose are not searched; in hindsight every entry would lose to the best range. Each alternative is a replay from the start of the stored history: the history is read once and the replays run on every core, about three a decision and horizon. Forking the engine at the look would make it one pass. It is not built.

**A score that cannot change is kept, not replayed** (8 December 2026; `docs/AUDIT.md`, F10). A replay that stopped at a look, or on a history cut where a look was seen, read the history up to a known block and no further, so more history cannot change what it found. A score whose replays all did is therefore final for as long as what it was computed from stays as it is, and the next scoring keeps it as stored. Each score says what that was, in `scored_with`:

- `build`: the build of lpbot that computed it, as the first 16 hex digits of the SHA-256 of the binary. The crate's version never changes and the engine does, so the binary is the only honest name for the code.
- `through`: the time of the newest block any of its replays read.
- `inputs`: a digest of the build; the run (experiment, run id, config hash, chain, agent and model); the engine's settings as resolved for the run; the pool's stored snapshot; every stored event up to `through`, and the gas price of every block up to there; the decisions up to the scored one, notes included, and over `next` the decision after it, or that there is none; the horizon; and the band the agent gave at the look.

A scoring works `inputs` out again from what is on disk now and keeps a stored score only if it comes to the same. Anything else replays it: a decision changed or reworded, another build, another run identity or setting, a band changed in the log, a stored day or a gas price rewritten under it (a history job may store less past the finalized block than a catch-up did). A score with a replay that ran to the end of the stored history has no `through` and is never kept: the last decision's score over `next` in a forward run, a fixed horizon the history does not cover yet, a score with an alternative that never came to its look because the loss limit stopped it (over `next` in a forward run the history is cut where the next look was seen, so that one is kept), and every score of a forward decision recorded without `at`. Scores written by a build from before this have no `scored_with` and are replayed once. Each score depends on its own horizon only, so a horizon added to `--horizons` is replayed, one left out is dropped, and the others are kept. `--full` replays everything.

The file written is, byte for byte, the file a scoring that replays everything writes, `scored_unix` included: every score carries the time of the scoring that wrote the file, kept or not. The summaries are the same too: the tallies add the same numbers in the same order, and a number read back from JSON is the number that was written (`float_roundtrip` on `serde_json`, for the whole workspace; without it one computed value in ten comes back a unit in the last place off). A scoring therefore costs the run itself once, and the replays of the decisions that are new or not yet final: for an hourly scoring over `next,1d`, the decisions of the last day, however long the run has been going. The scoring after a rebuild of the binary replays everything once. The command says how many scores it replayed and how many it kept.

**What a scoring holds.** The store's lock (`.lpbot-operations.lock` in the lake) is what a catch-up, a history job and a paper run's step take before they write the store or read its history. `lpbot agent evaluate` holds it only while it reads: the agents of a panel share one read of their pool's history and gas, and the lock is released before the first replay. The replays and the scores file need nothing from the store. `lpbot run` does the same: it reads every run's history and settings first, releases the lock, then replays and writes. Both print how long the reading held the lock. Until 8 December 2026 each held it for as long as it ran, and the hourly scoring of one forward panel, replaying every score, by 7 December stopped every paper run for 17 minutes of every hour. The other commands that take the lock (`agent next` and `agent decide` for the catch-up and one replay, `backfill`, `gas-history`, `pool-stats`, `verify-fees`, `calibrate`, `gates`) still hold it for as long as they run. Each agent has a scoring lock of its own (`<name>.eval.jsonl.scoring.lock`), taken before the store's lock and held until its scores are written: two scorings of one agent would each keep from the same stored scores, and the slower would write over the newer. A scoring that waits for another holds nothing meanwhile.

**Reviews, blind first (not built).** An agent evaluating another's log must form its own view before it sees the first agent's. `agent review next <experiment> --agent <reviewer> --of <name>` shows the reviewer the next look of the log as its author saw it, with the decision, but without the note, reasoning, expectation or score. The reviewer writes what it would have done and why (`agent review write --would <action> --own "..."`). Only then does the tool show the author's reasoning and the scores, and the reviewer writes its verdict (`--verdict agree|disagree|unclear --why "..."`). The record keeps both parts, as of the end of the scored horizon, so a decider is handed a review of a peer's look only once it could have known the outcome itself. In a backtest, an agent that decides the same window reviews only after its own run is over.

**Learning from each other.** A reader decides its own way. At every look that handed it peers' records it says whether it copies, adapts or departs from them, or decides on its own, and why. An agent keeps the strategy it follows in words (`kind: strategy`, not built; until then it is in the reasoning and the agent's final report), and peers are handed it like any record. Whether reading helps is measured, not assumed: run each model alone and as a reader on the same window, two by two, and compare each reader with the same model alone.

**Advice in forward and live runs.** Questions and answers go through one append-only board, `board.jsonl` in the panel's folder (a table once the owner agrees to one). Sessions and people use the same board, so the record of who asked what, and who answered in time, is the same for both. Each record is one line in the shared log's schema, of kind `ask` or `answer`. Several sessions write at once: each record goes in as one line, in one write, under an exclusive lock on the file, and readers take a shared lock. A line without its final newline is uncommitted, even if its JSON parses: readers and append callbacks ignore it, and the next writer trims it. While a look waits, answering an older question carries forward the newest `as_of` of all board records already read at that look, as well as the agent's own look and earlier recorded knowledge.

- `agent ask <experiment> --agent <name> --to <peer,...|all> --question "..." [--wait 10m]` writes an `ask` record at the waiting look. It holds its id (`<agent>-<look number>-<n>`), the asker and its model, the addressees, the question, the look as the asker saw it, and a deadline on the wall clock, `--wait` after the time the look was shown (its `at`). The addressees are the experiment's other agents that decide in the same folder. A deadline already past is refused: `agent next` again shows the look at the head. The record is as of the asker's look.
- `agent inbox <experiment> --agent <name>` lists the open questions to the agent, each with the asker's look as the asker saw it. It also lists those whose deadline passed without its answer, and its answers so far. With `--wait <duration>` it waits for a question to arrive and returns as soon as one does, the way `agent next --wait` returns when a look comes due. In a forward or live run it also returns as soon as the agent's own next look is due (the canonical due time the supervisor uses: the last decision's `at` or look plus its `next`, or the window's start before the first decision), and then says to run `agent next`, so a session that waits on its inbox in the foreground rather than in the background never sits on a look it should decide. On 1 December 2026 one did: a three-hour inbox wait held a look about two hours past its due time. A session runs it in the background between its looks, and Claude Code wakes the session when it exits. A message between Claude Code sessions can nudge a peer to look, but only the board counts.
- `agent answer <experiment> --agent <name> --ask <id> --answer "..." [--would stay_out|hold|exit|enter [--lower <pct> --upper <pct>]] [--confidence <p>]` writes an `answer` record. It is as of the answerer's latest look, or of the question when that is later: the latest market it could have seen through the tools. An answer after the deadline is kept and marked late. An answer is not changed once written.
- `agent answers <experiment> --agent <name> [--wait]` shows the answers to the agent's questions at the waiting look. With `--wait` it returns once every addressee has answered or the last deadline has passed.
- `agent board <experiment>` counts every agent's questions and answers so far: asked, answered on time, late, missed and open.
- `decide` records in the look's record (`advice`) and in the Markdown log the questions the look asked, the answers there were (on time or late, read before deciding or not, and what they said), and the addressees that did not answer. `lpbot run` writes them to `agent_looks` (`questions`, `answers`, `unanswered`), and the `Agents` dashboard shows them beside each look's reasoning.

When no one answers in time, the asker decides alone. Late answers are shown once, at its next look, marked late. Asking takes time, and an answer can carry a later market than the look it answers. A decision therefore acts no earlier than the newest board record it read while its look waited (questions shown by the inbox, answers shown by `answers`, late answers shown at the look). Its `at` in the decisions file and its record's `as_of` move to that time when it is later than where the look was shown. A look itself has no deadline in a forward run: one left undecided stays open, the position is held as it is and the stops and the loss limit apply, until the agent decides it, at the head as it is then. No `hold` is written for it, since that would schedule a next look at an interval no one chose.

Advice in a backtest would leak, because an answerer at a later look knows what comes. `ask` and `answer` refuse a run whose window has a last day. It would be allowed only in a lockstep panel, where every agent looks at the same times and the panel's clock moves on once all have decided; `answer` would refuse a question asked at a look earlier than the answerer's own. Lockstep panels are not built.

**Agent setups.** What is compared in a panel is a setup: a model, and optionally a mandate, a way of trading the agent is told to follow in its brief (`agent.mandate`). The same model on different mandates measures the mandates; different models on one mandate measure the models.

| Mandate | The agent is told to |
| --- | --- |
| `open`, or none | Trade as it sees fit |
| `trend` | Read the look from the longest timeframe down: the 30- and 90-day lines say whether its side of the pool is favoured, the day and week whether price goes back and forth or runs, the 15-minute to 4-hour lines only time the entry. Stay out against a clear long trend, which is a test a day's move cannot meet: the 90-day change against its side, or the 30-day change against it by more than three times that line's daily volatility. A range at least three days of volatility wide; one that price has moved into is held through the pullback and given up only on that test; out on the round trip; a resting range is not moved after the price |
| `trend-v1`, `trend-stop`, `trend-steps`, `trend-why` | Wordings of the same idea, kept to be compared (`docs/RESEARCH.md`): the first text; the rewrite with a way out of a filled range that price has left by more than its width; the rewrite as a numbered procedure; and the reasons a range earns and loses, with the agent naming its own two exit conditions before each entry |
| `range` | Provide only while the week and the month go sideways, inside the band the month held; out when price leaves it |
| `fade` | Stay out by default; one entry after a fast move, on the side that bets on it stalling; out after about a day or on the round trip |
| `patient` | Few, wide and slow: ranges several days of volatility wide where price has turned before, left for days |

Each text is a file in `crates/cli/mandates/`, `<name>.md`, read and changed without reading code; the binary carries the text it was built with, so a run's wording cannot change under it. Words in braces (`{value}`, `{one_sided}`, `{favoured}`, `{against}`, `{beyond_zero}`, `{entry_move}`, `{side}`) are written for the side the value token trades (ranges below the price for dollars, above it for the volatile token); the text speaks in terms of what a look shows, with no dates. A new wording is a new file and a line in `agent_brief.rs`. A mandate that is not one of these is refused before any look is shown. Staying out is always allowed under a mandate; trading another way is not, and the brief says the mandate is part of what is measured. Agents that are compared decide alone: each in a folder of its own, so none is handed another's records and there is no board (`experiments/agent-mandates-practice.yml`, `experiments/agent-mandates-forward.yml`). The run id is in the brief, so a practice panel's experiment name carries no date.

**Comparing runs by different models.**

- Like for like: one panel per comparison, so only the decider differs. Runs on different windows are not ranked against each other.
- What is compared: each run's result against holding the value token and in dollars, its campaigns, fees, gas and looks (the runs table), and its scores by horizon (`agent evaluate`). A difference of a few decisions in a run of tens is noise, so every figure comes with the number of decisions behind it.
- Baselines: staying in cash (zero), holding, and the fixed-rule runs on the same window.
- Clean or not: a backtest before a model's training cutoff counts as practice and is labelled so in any comparison. Forward runs are the test.
- Where it goes: the panel's files under `data/agent/<panel>/` (local, never committed). `lpbot run` on the experiment writes each agent's run as the six tables, plus two agent tables keyed by run, built from those files: `agent_looks`, one row a look (what it saw, decided, expected and why, its stance and the peers' records it was handed), and `agent_scores`, one row a decision and horizon (the decision, cash and holding, the best, the regret, what price did, whether the band held). Score with `agent evaluate` before `lpbot run`, then `lpbot load-results` (`make load`). Grafana reads only Postgres, so a forward panel is loaded on a schedule: `lpbot load-looks <experiment>` puts each agent's decided looks, with their reasoning, from its log into `agent_looks` without any replay, and only when they differ from what is loaded, so it runs every minute; the results and scores, which need the replays, follow hourly (`deploy/agents/refresh.sh`, `deploy/RUNBOOK.md`). The log files stay the record: the database is a copy for the viewer, and no agent session writes to it or reads it. The `Agents` dashboard shows the agents of an experiment side by side: their results and drawdowns, their scores by horizon, their equity and ranges over the price, each decision against cash, their stances toward their peers, and every look with its reasoning, scored over the agent's next look. Entries and exits are marked on the charts.

### A forward run keeps its identity

A run's id ends with a hash of its fully resolved settings, and the Codex runner refuses to decide a forward run whose resolved settings changed. On 28 November 2026 the regime and mandate settings were added to the base config with null defaults; that changed the resolved settings, and so the identity, of every experiment on that strategy, and the runner stopped at its next look until the node's base config was put back. Settings the code reads with a default are therefore kept out of the base config (`lpbot_core::experiment::OPTIONAL_SETTINGS`, documented there as comments) and a sweep may set them all the same; a group of them is checked against its known keys, so a misspelt key is still refused. A test pins the identities of the forward runs live on the node: changing it is a decision to restart those runs.

### How the channels between agents stay whole

Agents exchange nothing but files: each agent's shared log (`<name>.log.jsonl`) and scores (`<name>.eval.jsonl`), which its peers read, and the panel's board. On the node they are written by Claude sessions and by the Codex runner at once, so each is held to the same rules (28 November 2026, at the owner's request):

- **The board** takes one line per record, written in one write under an exclusive lock and synced; readers take a shared lock; a last line a dying writer left cut short is ignored by readers and trimmed by the next writer, and the lock dies with its holder.
- **The shared log and the scores** are replaced whole (written aside, synced, renamed), under an exclusive lock on `<file>.lock`: a peer reads the records before a write or after it, never part of one, never none, and two writers never lose each other's records. Scores used to be deleted and written again, which left a moment in which a peer read none.
- **One scoring of an agent at a time.** A scoring keeps the stored scores that still stand, so it reads the scores file at its start and replaces it at its end. It holds the agent's scoring lock (`<name>.eval.jsonl.scoring.lock`) from before it reads the history until it has written, and the store's lock only while it reads the history ("What a scoring holds", above).
- **A decision is never committed without its records.** `decide` saves what the reasoning log and the shared log will get (`<decisions>.committing.json`) before it commits the decision; if it dies in between, the next `agent next` or `decide` writes whatever is missing, once, and the look stops waiting. Before this, a crash between the commit and the shared log left a decision that peers never saw. The Codex runner still stops on such a decision (`committed_without_complete_audit`) and waits for someone to look; `agent next` now finishes it.
- **Peers read only what is final:** a record is handed over only once its line is complete and only if it is as of the reader's look or earlier.

The tests run real separate processes of the binary: six writers on one board while it is read (nothing lost, nothing interleaved, numbering unique), a writer killed while it holds the board's lock mid-line, five writers on one shared log while it is read, scores replaced 300 times while a peer reads, and a crash on each side of a decision's commit. With the old code back, the last three fail.

Claude and Codex agents do not exchange anything with each other today: each is in a panel of its own model (`agent-panel-forward`, `agent-codex-panel-forward`), and the Codex agents are told to use peer records only and never the board. Agents that are compared decide alone; reading the other model's records would make them one panel and end the comparison.

### Watching the agents

Agents run in different ways: an interactive session in tmux that keeps its own `agent next --wait` between looks, a session on another machine, `lpbot agent-runner`. `lpbot supervisor status` shows every forward agent on the machine in one table, whatever runs it, from what is on disk and what runs: the decisions (the canonical due time of the next look, `at` or the look plus `next`, or the window's start before the first decision), the pending look, the ownership fence, the runner's state file, the agent processes in `/proc` (`agent next --wait`, `agent inbox --wait`, `agent answers --wait`, any other agent command), and the agent list.

- **Activity is not health.** A waiting process, a fence or a saved runner state shows that something ran, not that a scheduler works; fences outlive a crash on purpose. So the scheduler has its own column (a session's process, or the runner's process and when it last saved its state), and an agent held by a fence whose runner is not running is `scheduler down`. An agent run from elsewhere with nothing here to show its waker is `unverified`.
- **Lateness counts from the due time.** Showing a look again rewrites its pending file and its `at`; neither resets how late it is. The status remembers when it first saw each look shown (`logs/.agent-status-state.json`) and reports it beside.
- **States:** `waiting`, `unverified`, `deciding` (shown, or waiting for answers until the questions' deadline, which the board holds), `due` (within the grace, 10 minutes by default), `late`, `no waiter` (a session here with no `agent next --wait` lasting until its look), `stopped` (the runner's `stopped`, with its phase), `failing`, `scheduler down`, `paused`, `ended`. `waiting`, `unverified`, `deciding`, `due`, `paused` and `ended` need no one; the others need someone, and the dashboard shows them in red.
- **The agent list,** `data/agents/agents.yml` (local; example `deploy/agents/agents.example.yml`), adds what the files cannot tell: agents that have not decided yet (so a panel that never starts still shows), what runs each one and where, `waits_here` for a session on this machine, the board on or off, the runner's state file, and agents `paused` or `ended` with a reason. Keys it does not use are kept for the supervisor.
- **What to do:** for a state that needs someone (and for `unverified`), a sentence with the commands to type on the node machine: read a session's tmux window without attaching, send it the owner's go-ahead if its last reply asks whether to go on, or start it again with `start-agent.sh`, resume an agent run from elsewhere or mark it paused, read the runner's `--status`, start or release the runner. It is in `make agents`, in `agent_status.what_to_do`, on the Agents dashboard and in the Overview's Needs attention.
- **Where it goes:** `--load` replaces every row of `agent_status` in one transaction under an advisory lock; `deploy/agents/refresh.sh --looks` does it every minute and logs each change of state. The fence's token is never read into any output.
- It sits outside `lpbot agent`, like `load-looks`, so a decider allowed only the agent commands cannot see every agent's state now, outside the rule about time.

The supervisor that comes next runs every agent the same way, one fresh tool-less model call a look with every job recorded, generalising `lpbot agent-runner`; until it exists, the status watches the agents however they run.

## From a backtest to real positions

One ladder for everything that could trade, whether a rule's settings or an agent: a candidate is a run, or, on a track of families, all the runs of one rule taken as one ("Families" below), and what separates the rungs is what kind of evidence the run is. `lpbot select` works it out; it sends nothing.

| Rung | Evidence | Gate to the next |
| --- | --- | --- |
| Practice | A backtest on stored history | For a rule: its way of being chosen holds up walk-forward (`lpbot select walk-forward`). For an agent: none. A backtest never earns real positions, however good |
| Forward | A run whose window is open at the end (`to: open`): virtual positions on blocks nothing was chosen on | The ladder's gates (`lpbot select ladder`) |
| Live, small | Real positions at the track's smallest share | The same gates on the live results, and live results that track the forward run (not built: executor, Safe) |
| Live | A share of the track's capital, by result | |

**Walk-forward, for rules.** `lpbot select walk-forward --results-dir <runs> [--experiment <prefix>] [--fold 30d] [--fit 3,6,all] [--by <setting>] [--across-pools]` reads the runs of a results folder and their equity curves. Runs are compared like for like: the same pool, value token and window. The window is cut into periods (`--fold`). For each period, each way of picking (`--fit`: the best of the last 3 periods, of the last 6, of everything so far) takes what made most over the periods before it, or cash when even that lost, and is scored on what its pick then made in the period it had not seen. Every way of picking is scored on the same periods, those after the longest fit, and set against cash, against the average of everything it could have picked, and against the best chosen with hindsight. A pick holds up when it made money on those periods and more than the average. `--by regime` picks among the values of one swept setting, each judged on the average of the runs that share it, instead of among single runs; `--across-pools` judges them on every pool at once. A handful of campaigns a run is noise, and a setting is a family of runs: choosing among families is the comparison that can hold. A pick changes at a period's end at no cost and takes over the new runs as they stand, which flatters it a little. The report ends with what each way of picking would trade next: the candidates for the forward rung.

**The scorecard, for any family.** `lpbot select scorecard <family> --results-dir <runs> [--experiment <prefix>] [--where <setting>=<value>] [--split <day>] [--benchmark "<name>=<percent>[,<percent of each period>]"] [--twins <prefix>] [--lend <market>]` puts a family's runs on the table every family is read with (`docs/PIPELINE.md`, "How every candidate is scored"; `crates/cli/src/select_scorecard.rs`). `<family>` is only the heading; the runs are those of the folders whose experiment name starts with one of the prefixes and whose sweep holds every setting asked for (`--where exit.max_loss_pct=5`). They are grouped by capital and by the gas they were charged (`as paid` for each block's price, or the fixed price), and each group is one line, in percent of the starting capital, averaged over its runs. Under its first line the card says what the runs charge an action (`costs.gas_units`, from each run's stored config). Where the runs and twins on a card do not all charge the same, each line's gas also carries its round trip (`0.9 gwei, 1,660,000 a round trip`: an open, a close and one swap), so runs that pay differently for the same campaign are never averaged into one line, and twins are held only against the family's line at their own gas. The columns:

| Column | What it holds |
| --- | --- |
| Result, above zero | The average result, and how many of the runs ended above zero |
| Fees, gas cost | From the runs table |
| Price | What price and swaps did: the result without fees and gas |
| Direction, hedged | The part of price a short of the other token the position held would have offset (the campaigns' `delta_hedge_pnl` with its sign turned), and the result without it, the hedge costing nothing. Empty when a run was written before that column. A family whose result is mostly direction is a bet on the other token, not on fees |
| Campaigns, best three, worst campaign | Campaigns a run; what each run's three best campaigns made, which says how concentrated the result is; the worst single campaign of any run |
| Drawdown, worst drawdown | The runs' average, and the worst of any |

With `--split`, each day given starts a new period, and a second table has each line's result by period: the change of each run's equity line between two cuts, on the equity it began the period with, averaged over the runs that cover the period. A campaign open across a cut is split at its mark. A third table has the benchmarks over the same days: holding the other token (from the price in the runs' series, one line a pool and window, averaged) and half of each, both worked out, and any the result tables do not hold, given by hand (lending, read from the node: `--benchmark "Lending USDC=19.2,12.4,1.3,4.7"`). Holding the value token is zero by definition. With `--twins`, a last table holds the family's random-entry twins, run by run, by the same capital and gas: how many there are, their average, median and best, and how many made at least the family's result. A twin is one run and the family's result an average, so this is the loose reading; the strict one, by sets of twins over the same days, is the ladder's (`family_gates.beat_twins`). The command reads the stored result tables and writes nothing.

**Lending the idle capital, counted.** A rule that waits holds its capital idle most of the time (the dip buyer is in a pool 6% to 9% of the days), and a lending market would pay on it meanwhile. `--lend aave_v3`, or `aave_v2` for the years before Aave v3 opened, adds to the card what that would have made. Nothing is run again: the campaigns are those of the stored runs, as they were (`crates/cli/src/select_lending.rs`). The rules of the count:

- **What is lent.** A run's free capital is its starting capital and what its closed campaigns made. It is supplied once it has been idle for `--lend-after` (an hour unless said, so a campaign that closes to open again at once is not lent in between) and withdrawn in the block the next campaign opens. What lending has made, less its gas, is lent again with the capital and never enters a campaign. A run its loss limit halted has idle capital, and it counts as lent.
- **What it pays.** The growth of the market's stored index of the run's value token between the supply and the withdrawal, on what was supplied. The index is the market's own figure for what one unit supplied has become (`getReserveNormalizedIncome`), read at about one block a day and taken as a straight line between two samples.
- **What it costs.** Lending pays its own gas: a supply at the gas price of the block the campaign closed in (the run's first block, for the first), a withdrawal at that of the block the next opens in. They are priced as the run prices its own gas, from its stored config: its one price, or each block's base fee and tip, and the ETH turned into the value token at the pool's price then. `--lend-gas <supply>,<withdraw>` gives the gas of each; unless said they are 350,000 and 250,000, an estimate of what they cost through the Safe and not a measurement (a direct supply used about 175,000 on the chain in December 2026 and a withdrawal 185,000; the Safe's approval before a supply cost 110,000 on a fork; 65,000 a transaction is allowed for the Safe and its roles module).
- **What the card shows.** A line for each capital and gas: the share of the days the capital was lent, the interest, lending's gas, the result with lending, and lending alone (the starting capital supplied in the first block and left, less that one supply), with how many runs ended ahead of lending alone. With `--split`, the result with lending and lending alone by period. The benchmarks gain the market's own line, before gas: `Lending USDC on Aave v3`.
- **What it leaves out.** A withdrawal is one more transaction before an entry, and the count takes it as done in the entry's block. Nothing waits for cheap gas: at the gas of November 2021 one supply of $2,000 through the Safe would have cost about 12% of it, and the count charges it. The market is taken to honour every withdrawal at once, and its risk is not priced.

It refuses, saying what to run, when the market's index is not stored or does not cover the runs' days (`lpbot lending-history`), when a run charged each block's gas and a block it needs is not stored (`lpbot gas-history`), and when a campaigns table has no times. `deploy/selection/nightly.sh` writes each paper run's card with lending to `data/selection/lending.md` once the index is stored. This is a count for reading. The engine, the result tables, the ladder and the plan do not know of it, and no funds move: lending for real enters the Safe's roles policy first and is the owner's decision (`docs/AUDIT.md`, decision 8).

**Forward, for rules.** A rule cannot see ahead, so a rule frozen on one day and replayed over the days after it is a clean test. Its experiment file fixes the settings and opens the window the day after the history they were chosen on (`experiments/forward-regime-usdc.yml`); each `lpbot run` replays it up to the newest stored block. The file is not changed once it runs, and the commit that added it shows when it was frozen. Agents are forward as before (`window: { to: open }`, decided at the head).

**The ladder file** (`selection/ladder.example.yml`) names tracks, gates and how capital is shared. A track is what is compared and funded together: one value token, or several dollars, and the result folders whose forward runs are its candidates. The gates are the owner's risk limits, and the four without a default must be given, as capital and the loss limit must for a run:

| Gate | Asks |
| --- | --- |
| `min_days` | Days the run has been forward |
| `min_campaigns` | Campaigns it has opened |
| `min_result_pct` | Its result over holding the value token |
| `max_drawdown_pct` | Its worst fall from a peak; a run its loss limit stopped never passes |
| `min_decisions`, `min_edge_vs_cash_pct`, `horizon` | For an agent: decisions scored over the whole horizon by `lpbot agent evaluate`, and their mean edge over cash. Scores cut short by the end of the history do not count |

`lpbot select ladder <file>` prints where every candidate stands: a backtest is practice; a forward run either passed or is listed with what it still needs ("12 more days forward; 3 more campaigns"). Among those that passed, a track's capital is shared in proportion to each one's result per day, none below `allocation.min_share`, so every one keeps being measured with real positions, and none above `allocation.max_share`; what the caps leave over stays in cash, and so does a track where nothing passed. Forward runs began on different days, so a share follows each one's result per day, not a ranking over the same market. The plan is written to `data/selection/<ladder>.json` (local): each candidate's standing, share and capital, as of when it was worked out. It is what a live run would take and what the owner approves; until the executor exists it moves nothing. A results folder that holds no runs yet is named and left out. `lpbot select approve <plan> --by <name>` records the owner's yes beside it (`<plan>.approved.json`, with the plan's SHA-256 and `as_of`); the trader takes only a plan whose bytes are those approved and that is at most 36 hours old (`lpbot select check` says whether it would). `lpbot select list` lists every experiment file, forward first, with its agents and, given a plan, where its runs stand. `deploy/selection/nightly.sh` replays every frozen forward rule into `runs/forward-rules` and runs the ladder, nightly from cron; it replays a rule only when the ladder file reads that replay, not when the file reads the rule's paper run (`runs/paper/<experiment>`, which `lpbot paper` keeps current) and not when it does not name `runs/forward-rules`.

**Families.** The runs of one rule are neighbouring settings on pools that share one ETH price. Sixty of them forward are not sixty candidates: some end above zero by chance, nothing says what to do when the runs of a rule disagree, and three rules that all place dollars below the ETH price are one position held three times (`docs/AUDIT.md`, 8 December 2026, findings F1 and F6). So a track may name `families` in place of `results`, and is then judged family by family (the numbers below are examples: the owner sets them):

```yaml
family_gates:                            # what every family must show; a family's own `gates` go over them
  min_days: 90
  min_campaigns: 10
  min_result_pct: 0
  max_drawdown_pct: 10
  beat_twins: median
  drop_below_pct: -15
  drop_negative_after_campaigns: 10
  park_after_days: 180
  park_below_campaigns: 5
tracks:
  - name: dollars
    value_tokens: [USDC, USDT]
    capital_usd: 6000
    families:
      - name: dip-buyer
        bet: dollars-below-eth          # families with the same bet share one allocation
        since: 2026-12-02               # optional: count days, campaigns and results only from this day
        results: [runs/paper/forward-dip-usdc, runs/paper/forward-dip-usdt]
        twins: [runs/forward-twins/dip] # optional: result folders of its random-entry twin runs
        gates:                          # optional: this family's own gates
          max_drawdown_pct: 10
```

A family's runs are the forward runs in the track's value tokens under its `results`; a backtest there stays practice. A track has `results` or `families`, not both, and a folder belongs to one family. `since` is the day the family's files were frozen: a window that opened before the files were committed is forward only from that day. An agent panel stays on a track of runs: a family has no gates for decisions.

Every figure is worked out from the runs' `series` and `campaigns` tables each time the ladder runs:

| Figure | How it is worked out |
| --- | --- |
| Days | From the later of `since` (its first second, UTC) and the earliest window start of the family's runs, to the newest row of its runs' `series` |
| A run's base | Its starting capital. For a run whose series begins before the family's first day, its equity at the first row at or after that day's start: the engine writes a row at the first block after each boundary of `sim.series_every`, so that row is the day's first |
| Equity line | The equal-weight average of its runs' equity in percent of each run's base, at every time any of them has a row. A run with no row yet at a time counts as flat, at 100. Positions are marked at the pool price, as `series` holds them |
| Result | The last point of the equity line less 100: the equal-weight average of the results of all its runs over its days, the runs that never traded included, as zero. A run's own `result_pct` in `runs` closes an open position at the last block and so differs from this while a campaign is open |
| Drawdown | The worst fall of the equity line from a peak before it, in percent of the peak. It is read on the rows of `series` (one an hour by default), so a fall and a recovery between two rows do not show |
| Campaigns | The days (UTC) on or after its first day on which any of its runs opened a campaign. Its runs are neighbouring settings on pools that share one price and enter together, so a day's entries are one decision of the family however many runs made them: on 3 December 2026 band farming opened on eight pools within 90 minutes. A run traded if it opened one |
| Twins | The forward runs in the track's value tokens under `twins`: ordinary forward experiment files whose runs set `entry.random`, the same exits entered at random looks. The family and each twin run are measured the same way over the same days: from the later of the family's first day and the twins' earliest window start, to the earlier of the two newest rows |

The family gates are the owner's too, and only `beat_twins` may be left out: every other one must be given under `family_gates` or under the family's own `gates`, and a ladder that leaves one out is refused with its name.

| Family gate | Asks |
| --- | --- |
| `min_days`, `min_campaigns`, `min_result_pct`, `max_drawdown_pct` | What the run gates ask, of the family's days, campaigns, result and drawdown |
| `beat_twins: median` | Its result above the median result of its twin runs over the same days. Asked of a family that names no `twins`, or whose twin folders hold no run, it cannot be passed, and the standing says which folder is missing |
| `drop_below_pct` | Dropped once its result was below this at any time: the lowest point of its equity line |
| `drop_negative_after_campaigns` | Dropped while its result is below zero with this many campaigns or more |
| `park_after_days`, `park_below_campaigns` | Parked as untestable at this pace while it has fewer campaigns than the second after as many days as the first |

A family stands as `passed`, `needs ...` with each gate it is short of and the figure, `dropped: ...` or `parked: ...` with the rule that fired and its figures. The drop rules are read first, then the park rule, then the gates. A dropped or parked family gets no share. The ladder keeps no memory: a family is dropped or parked on a later night only because the rule still holds when it is worked out again. The lowest point of the equity line stays in the tables, so a family below `drop_below_pct` once stays dropped for as long as `since` stands; one dropped for a result below zero is a candidate again the night its result is back above it.

Only families get shares. The families that passed are grouped by `bet`. Each bet gets one share by the rule that gives a run its share on a track of runs: in proportion to a result per day, here the equal-weight average of its passed families' results per day, none below `allocation.min_share` and none above `allocation.max_share`, which are now a bet's bounds. A bet's share is split equally among its passed families, and a family's share equally among its runs that traded (a family that passed without a trade, possible only with `min_campaigns: 0`, holds its share idle). What the caps leave over stays in cash. Three families of one bet through their gates therefore hold one share between them, not three.

The joint view is what the families have done together. For the track it is one equity line at the plan's shares: each family's equity line weighted by its share, the unallocated part held flat as cash, a family counted as flat before its first day. For each bet it is the same of its passed families, at their parts of the bet's share. A line is printed and written once a day from its first day, and at its newest row, with its result and its worst drawdown, which is read on every row and can be deeper than the daily points show. Where nothing holds a share, on the track or in a bet, the line is that of every family with runs at an equal share instead, and says so: "if every family held an equal share".

The runs of a track of families are still listed one by one, under their family and in the plan's `lines`, held against the run gates for information, with no share of their own; the track's cash is what no family takes. A run through the run gates is not listed as passed while its family has not passed, so nothing reports a candidate through the owner's gates that is not one. The plan file keeps every field it had and gains `family_tracks`, one entry a track of families: each family (its days, campaigns, result, drawdown, lowest point, twins, gates, standing, share, and its runs with each one's part of the share), each bet (its families, those that passed, its share and its joint line) and the track's cash share and joint line. A reader of the plan alone reads the same file. The `standings` table holds the runs' rows as before: families are not in the viewer yet.

`selection/ladder.proposed.yml` is the audit's proposal for the three forward rule families, which are one bet, read from their paper runs. The owner has not confirmed its numbers, so its rows are marked as placeholder gates, as the example's are, for as long as the ladder is called `proposed`.

Not built: the live rungs; demotion (a live candidate that falls back through a gate); families in the viewer (the `standings` table and its dashboard hold runs); a nightly replay of twin runs into their folders.

## Strategy framework

A strategy only declares the positions it wants; sizing limits, transaction building and safety live outside it. That separation is what makes strategies small, testable and swappable from config.

```rust
pub trait Strategy: Send {
    fn id(&self) -> &str;
    fn subscriptions(&self) -> Vec<Feed>;                  // pools, exchange symbols, timers
    fn on_event(&mut self, ctx: &Ctx, ev: &Event) -> Vec<Intent>;
}

pub enum Intent {
    SetPositions { pool: PoolId, targets: Vec<RangeTarget> },   // desired end state
    Exit { pool: PoolId, reason: ExitReason },
    Hedge { venue: VenueId, symbol: Symbol, target_delta: f64 },
}

pub struct RangeTarget { pub tick_lower: i32, pub tick_upper: i32, pub weight: f64 }
```

Intents are declarative. The strategy says "these ranges with these weights"; the planner diffs that against on-chain positions and produces the minimal set of actions. A restart therefore needs no memory: read the chain, ask the strategy, diff.

**Campaigns.** The unit the bot manages is a campaign: one entry, the fees it collects and its exit, all valued in one token. Each campaign records its zone, width, fee tier and entry shape. That record is what the live allocator learns from.

**The patience decision is its own plug-in.** The adaptive version and the fixed rules implement the same small interface, so they can be compared like for like in backtest and swapped in config.

```rust
pub trait PatiencePolicy: Send {
    fn decide(&self, campaign: &Campaign, market: &MarketView) -> PatienceAction;
}

pub enum PatienceAction { Wait, Flip { target: RangeTarget }, Close }
```

**Building blocks.** Most strategies are a composition of five small parts, each selectable in config:

| Block | Decides | Examples |
| --- | --- | --- |
| Signal | A number from data | Passes per day through a zone, return odds, long-horizon band |
| Gate | Whether to open a campaign now | Zone still active on the long lookback; no event window |
| Range policy | Where and how wide | One-sided range in the top-ranked zone; a ladder of ranges |
| Patience policy | What to do when price is beyond the range | Adaptive choice between wait, flip and close; the three fixed rules as baselines |
| Sizer | How much capital | Share set by the live allocator; fixed campaign size |

**Signals to build first.**

| Signal | Computed from | Drives |
| --- | --- | --- |
| Zone map: full passes per day through each candidate range, on 7, 30 and 90 day lookbacks | Pool price history | Where to place ranges |
| Return odds: chance and speed of return, given distance beyond the range and time already away | Pool price history | The patience decision |
| Long-horizon band: the price range that has held over the long lookback | Exchange or pool price | Which slice of history the return odds are read from |
| Where price sits relative to the zone right now | Live price | Entry timing and side |
| Best available zone yield | Zone map | Cost of waiting; flip target |
| Value-token yield per day of each campaign | Own positions | Live allocation; calibration feedback |
| Exchange-to-pool price gap | Pool price against exchange mid | Pause entries while the pool is stale |
| Entry and exit cost | Gas, swap fee, price impact | Cost of switching; minimum campaign size |
| Event calendar | A static file of macro releases and token unlocks | Hold off new entries |
| Implied volatility, at the price and per zone | Fee tier, volume, in-range liquidity | Pool ranking; zone ranking |

**Strategy catalogue.**

| Strategy | Idea | Pays when | Main risk |
| --- | --- | --- | --- |
| Zone round trip (primary) | One-sided range in a high-crossing zone; in and out in the value token; patience policy when price runs beyond | Price keeps crossing the zone | Price leaves and does not return |
| Zone ladder | Several adjacent narrow one-sided ranges across the zone | Partial moves still complete passes on the nearer rungs | More transactions |
| Around-price range | Straddle the current price after a partial swap | Price chops around the entry | Swap costs; ends in the other token on a trend |
| Correlated-pair tight range | Very tight range on USDC/USDT | Price barely moves | Depeg |
| Wide static | One wide range, never moved | Baseline for comparison | Low fees per day |
| Hedged variant | Any of the above plus a perp position | You want the value token's exposure held constant | Hedge cost, exchange risk |

The rule common to all of them: a position that is out of range is left alone unless its patience policy says otherwise. The bot never recentres just because price moved.

## Risk engine and limits

Every intent passes through a risk engine that can only shrink or veto it, and three independent paths can pull all liquidity. Full autonomy is acceptable only because of this layer.

| Layer | Check | Action on breach |
| --- | --- | --- |
| Pre-trade | Notional per pool, per chain and in total | Shrink to the cap |
| Pre-trade | Minimum range width in ticks | Veto |
| Pre-trade | Pool price within a set distance of exchange mid and of the pool's own time-weighted price | Veto; retry next block |
| Pre-trade | Slippage bound on the swap leg | Veto |
| Pre-trade | Gas cost below a set share of expected fees over the horizon | Defer |
| Pre-trade | Rebalances per pool per day | Veto until the window resets |
| Portfolio | Loss counted in the value token over a rolling window | Exit and pause the strategy |
| Portfolio | Inventory skew per token | Block actions that add to the skew |
| Market | Price breaks the long-horizon band | Force a fresh patience decision at once |
| Market | Depeg distance on correlated pairs | Exit and pause the pool |
| Market | Exchange feed stale | No new entries |
| Infrastructure | Local node behind public head | Exit-only mode |
| Infrastructure | Pool-state checksum mismatch | Halt the pool |
| Infrastructure | Transaction pending too long | Replace with higher fee, up to the gas cap |

The three exit paths:

1. **Automatic.** Any breach above marked exit withdraws that pool's positions.
2. **Operator.** One CLI command or chat command runs `exit-all` and sets the global pause flag.
3. **Watchdog.** A second small process on a different machine and provider holds a key that can call only `exitAll()`. It fires when the bot's heartbeat stops. A narrow range left unattended is the worst case of this system, and this path covers it.

What is built of them (29 November 2026), each shown on a fork with a test account (`crates/exec/tests/exits.rs`):

- **Automatic** is the loss limit on the chain: at every step `lpbot live` values what the holder has of the pool's two tokens, its position at the price now and what the position is owed, in the value token (`Trader::value`). Once that has fallen through the run's loss limit since live mode first started (`trader::automatic_exit`), it sets the pause flag to exit, as `exit-all` would, and takes every position out. The flag stays until the owner clears it. The other breaches marked exit above are not wired to it yet.
- **Operator** is `lpbot exit-all`: the flag, read at the next step, takes the position out and swaps back, and holds entries. It is carried out once; if it cannot be, it is tried again at every step until it is done ("Execution", "Exits").
- **Watchdog** is `lpbot watchdog` (`lpbot_exec::watchdog`). There is no `exitAll()` contract, since custody is the Safe with no contract of its own. The watchdog's role allows `decreaseLiquidity` and `collect` on the position manager, recipient the Safe (the roles table below). The trader signs a heartbeat at every step with a key of its own, not the keeper's: chain, holder, time and a counter that only rises, as an EIP-191 message. The watchdog accepts a beat only from that key, for its chain and holder, within a clock skew and with a counter above the last. Once none has been accepted for the grace time, it decreases and collects every position the holder owns, the minimum amounts those of the price now less a tolerance, the tokens paid to the holder. It sends nothing else: no swap, no transfer. So it ends the liquidity position, not the exposure to whichever token the position was in. It does this once per silence; a watchdog that was itself down counts the silence from its own start. It journals every step and tells the owner on Telegram at half the grace time, when it pulls, when a pull fails and when the beats come back. Through the Safe it wraps each call in `execTransactionWithRole` with its own role. That path waits for the roles policy and is not yet shown on a fork.

The grace time has no default. A short one pulls ranges on any outage of the home connection; a long one leaves them unattended (the connection was down for four days in November 2026).

**Which pre-trade checks are built, and on what they run** (8 December 2026; `lpbot_exec::trader::check`, the checks themselves in `lpbot_risk::checks`). An entry is an action that mints. An exit is one that mints nothing: a close, a withdrawal, a flip or a recentre whose new range could not open, `exit-all` and the automatic exit. An exit passes every check that would only keep the position open; what holds it is its own bound and its floor, and, once it is sent, the fee policy: an exit's transaction offers at most five times the gas cap, so while the base fee is at or over that it is not sent, the exit is put off and the next step tries again (`lpbot_exec::submit::FeePolicy`; the runbook's "gas is over the cap"). There is no longest wait unless `lpbot live --exit-gas-wait` gives one (11 December 2026). With one, the first try of an exit that gas puts off is journaled with its time (`gas_since`), which every later put-off line of the exit carries, and once that is the wait ago or more the exit's tries are sent with no cap on their fee, until it is done. It is a hard bound: a try that something else stops in between (the floor, a simulation that fails) does not start the count anew, so gas going over and under the cap while the price moves cannot hold an exit for longer than the wait. The exit-all that takes the place of an exit gas had put off (after `--max-exit-failures` tries, or at the owner's `lpbot exit-all`) goes on counting from that exit's first such try; its own first try is still under the cap, so it can come one step late.

| Check | On an entry | On an exit |
| --- | --- | --- |
| Pause flag | Held | Passes |
| Tolerance within `--max-slippage-ppm` (1%) | `--slippage-ppm` (0.3%) | `--exit-slippage-ppm` (default: `--slippage-ppm`) |
| Gas over the cap; actions per pool per day | Held | Passes |
| Range narrower than `--min-width-ticks` | Refused | Nothing to check |
| Swap against the pool's price now | The engine's rate at most `--max-swap-impact-ppm` (0.5%) under it | The pool's fee and the exit tolerance together at most `--exit-max-swap-impact-ppm` (3%) |
| Pool price against its own average and against the pair's other pool | Held beyond `--max-price-gap-ppm` (1%, 99 ticks) from either; held while an average that was asked for cannot be read | The floor: the swap is put off beyond `--exit-max-deviation-ppm` (3%, 295 ticks) from the other pool, or with no other pool from the average. Taking the liquidity out is never held |
| Local node behind the public head by more than `--max-head-lag-blocks` (2) | Held: exit-only | Passes |
| Replica differs from the chain | Refused | Passes: an exit is carried out on what the chain itself shows |

- **What they read.** The average is the pool's own oracle (`observe`) over `--price-average-window` (5 minutes), rounded down as Uniswap's `OracleLibrary` does. The other pool is the first of the pair, among the fee tiers of `--twin-fees` (500, 3000), that is not the run's own and has a price and, at it, at least a hundredth of the run's pool's liquidity, found through the factory. Both are read from the node the transactions go to, with the pool's price. The public head is read from `--public-rpc`, in one try of five seconds; with no answer the heads are not compared at that step. The replica is the engine's own pool, compared with the node it follows (`--data-rpc`) at the block of the newest event it was fed: price, tick and in-range liquidity.
- **What is left out is said.** A check whose input is not given (`--public-rpc`, `--twin-fees none`, `--price-average-window 0s`) is left out, and `lpbot live` says so for each run when it starts, with what an exit is then held to.
- **Only before an entry** are the public head and the replica read. An exit never waits on a public endpoint.
- **What a refusal does.** An entry that is held or refused is journaled as given up and not tried again; the engine's next decision is waited for. An exit that is put off stays open and is tried again ("Execution", "Exits").
- **Not built:** the notional caps (`fit_sleeves` is written, and waits for sleeves), the exchange-mid comparison (no feed is stored), gas against expected fees, and everything under Portfolio and Market but the loss limit.

Thresholds are config values, calibrated from the backtest per pool, and versioned so every live decision can be traced to the limits in force.

The loss limit is the exception. It is a required input to every run, with no default, and the autonomy mode given with it decides whether flips and closes need your approval.

One limit no software fixes: if an L2 sequencer is down, nobody can move. Size positions on each chain with that in mind.

## Execution

The executor turns the difference between target and current positions into one batched Safe transaction per pool, and gets it included privately and within a gas budget.

**What is built (28 November 2026; `docs/PLAN.md` has the milestones).** The engine records every change it makes to its position (`lpbot_core::StepRecord`: a mint, a burn with its fees, a swap, with the block, the campaign and the action), which a backtest keeps and the executor carries out; recording changed no result. The planner (`lpbot_exec::planner`) turns one action's records into the calls: approvals where an allowance is short (USDT set to zero first), `decreaseLiquidity`, `collect` and `burn` for a burn, `exactInputSingle` on the v1 router for a swap, `mint` for a mint, every recipient the Safe, minimum amounts the recorded ones less the slippage tolerance, rounded down, and a price limit on swaps; then each call on its own through the roles module's `execTransactionWithRole` as a plain call, which is what the keeper sends (no delegate call ever; "What 2026 taught about Roles"), and, for comparison, the batch as one `multiSend` delegate call through MultiSendCallOnly 1.4.1. Before anything is sent, `lpbot_exec::custody` checks that the modifier runs Roles v2.1.1, is the Safe's only module, and has only plain accounts as members. `verify` reads the plan back and refuses one that pays anyone but the Safe, calls anything but the position manager, the router and the pool's tokens, or sends ether. On a fork of mainnet the calls minted the engine's liquidity for the WETH the engine counted, gave back what the engine counted to the unit, and swapped for exactly what the simulation said. The journal (`lpbot_exec::journal`) syncs each step to disk before it is taken; the submitter (`lpbot_exec::submit`) owns the nonce and replaces a stuck transaction with fees at least 10% higher, an entry's never past the gas cap, an exit's up to its own ceiling. The signer is its own crate and process (`lpbot signer`): it opens the keystore with a password typed at its terminal, holds the key in memory only, and over a 0600 Unix socket signs EIP-1559 transactions only to the roles module, on the configured chain, with no value, within a gas and fee ceiling. Reconciliation (`lpbot_exec::reconcile`) reads the position back from the position manager after a transaction and adopts it only if it is the range the plan made with at least the liquidity it bounded; anything else holds entries and is reported. `lpbot live` (`lpbot_exec::trader`) follows a forward run at the head and carries out each of the engine's actions on what the chain holds: a mint puts in what the holder has of the token, at most what the engine put in; a burn takes out the position's real liquidity at the price now; a swap sells what the holder has, an entry's bounded by the engine's own rate and an exit's by the pool's price when it is sent ("Exits", below). It acts once a block is confirmed, each action once, never on one decided before it started, and the simulated run is left as it is, so the gap between the two is measured. Entries that hold both tokens are refused for now. It takes data from the local node (`--data-rpc`) and sends to `--rpc`, which in tests is a local fork with a test account (chain id 31337 only). `lpbot watch-safe` (`lpbot_exec::monitor`) reads the Safe's logs from the node and raises an alert on any token leaving it except into a pool it trades, any approval to a stranger, the position NFT leaving, and any change to the Safe or its roles modifier; it writes them to `logs/safe-alerts.jsonl` and sends them to Telegram. The roles policy is code (`deploy/custody/policy.ts`) and was attacked on a fork (`docs/PLAN.md`, M4); an action a crash left open is settled on the next start from the chain (`Trader::resume`, M5). `lpbot live` refuses every chain but a local fork until M7. The watchdog and the three exit paths are under "Risk". Not built: the owner's Safe.

**Exits (8 December 2026; `docs/AUDIT.md`, F7).** Until then an exit's swap was held to the engine's own rate less the tolerance. The live loop acts two confirmations and up to one step after the engine, so in a fall the pool was already further down than that, the swap could not be made, and the liquidity was left out with the other token unsold. An exit is now held to the pool as it is when it is sent, and is tried again until it is done.

- **What an exit is.** An action whose steps mint nothing (`trader::kind_of`): a close for any reason, a withdrawal, a flip or a recentre whose new range could not open (the engine ends those as a close), `exit-all` and the automatic exit. Anything that mints is an entry and is bounded as before: an entry the market has moved away from should be refused. The watchdog's pull sells nothing and is as it was.
- **The order.** The liquidity is taken out first (`decreaseLiquidity`, `collect`, `burn`), each amount at least what the pool's price gives less the exit tolerance. Then the chain is read again, and everything the holder has of the other token is sold: what the burn gave and the fees with it, to the unit.
- **The bound.** With `P` the pool's price read from the chain (`slot0`) when the swap is planned, `f` the pool's fee and `t` the exit tolerance (`--exit-slippage-ppm`, by default `--slippage-ppm`, 0.3%), the swap's minimum output is `amount in at P × (1 − f) × (1 − t)`, each step in integers and rounded down (`trader::exit_quote`, then the planner's minimum). On a 0.05% pool that is at most 0.35% under the pool's price, on a 0.3% pool 0.6%. The swap's price limit is `P` moved by `--price-limit-ppm` (1%). The engine's recorded rate plays no part. A swap too small for that minimum to be above zero is not sent: nothing is ever sold with no minimum.
- **The floor.** `P` comes from the pool alone, and a pool can be pushed. So the swap is not sent while the pool's tick is over `--exit-max-deviation-ppm` (3%, 295 ticks) from a reference: the pair's other pool when there is one, else the pool's own five-minute average ("Risk engine and limits" has how they are read). The other pool alone is taken when there is one, since in a real fall the pool is far under its own average while the two pools agree, and that is when an exit must go through. The worst an exit sells at is therefore the reference less 3%, less the fee, less the tolerance. With neither reference there is no floor, and the run is told so when it starts.
- **Tried again.** An exit is journaled as the open action before its first check. Whatever stops it leaves it open, with a `put_off` line saying which try in a row it was and why: a check that refuses (the floor, the limits), a plan that cannot be made, a transaction that would fail in simulation, one that reverts, one still pending, gas over the exits' ceiling. At every step `lpbot live` settles the open action before anything else (`Trader::settle`, `Trader::resume`): what was sent is waited for or found dropped, and what the exit still has to do is read from the chain. A range the holder has no liquidity in is taken out; a position drained but not burned is collected and burned; a token it has none of is sold. So a step that landed is never sent again, and a restart in the middle goes on with the same exit. While an exit is open nothing else of the run is sent. Errors that are not one of those (the journal, the node, the signer, a nonce used by a transaction that is not ours) stop the process as before, with the exit open for the next start.
- **At the limit.** After `--max-exit-failures` tries in a row (5) the pause flag is set to exit, with the exit's id and the reason, so nothing new is entered, and an error says what to do. The exit goes on being tried. Under a flag that says exit, whoever set it, an engine's exit still failing gives way to the exit-all (journaled as superseded, never while a transaction of it may still land), which takes out whatever position the chain holds and sells; the exit-all is tried at every step in its turn.
- **Read back.** An exit is closed in the journal only once nothing of it is left to do; a position still holding liquidity in the pool is said in its read-back.
- **What is not changed.** A close is still several calls, each on its own through the roles module, so its swap lands blocks after its burn; whether it becomes one MultiSend batch is the owner's decision (`docs/PLAN.md`). An exit of a position the holder does not have is still refused and given up. A flip or a recentre whose burn landed and whose mint failed still leaves the other token unsold until a later exit or the loss limit. An entry whose transaction would fail or reverts still stops the process.
- **Shown.** Against a small chain of the tests' own (`crates/exec/src/trader_exit_tests.rs`): a close decided 2% before it is sent sells at the pool's price, where the old bound could not be met; a first try that fails is finished at the next step after a restart, each step sent once; a revert, a pending and a dropped transaction; the floor; the flag at the limit; `exit-all` on a 0.3% pool. The same on a fork of mainnet (`crates/exec/tests/exit_bounds.rs`) is written and compiles, and has not been run.

1. **Plan.** Diff target ranges against on-chain positions. Compute exact token amounts with integer math. If the token ratio is wrong for the new ranges, solve for the swap size by simulating the swap on the state replica.
2. **Simulate.** Run the full call with revm or `eth_call` against the local node's latest state. Reject it if resulting balances differ from the plan.
3. **Bound.** Encode the expected tick, a price limit for the swap, minimum amounts and a deadline into the call, so the contract reverts if the pool moved.
4. **Sign.** A separate signer process holds the keeper key and signs only calls that go through the roles module.
5. **Submit.** Ethereum: private RPC. L2: local node to sequencer.
6. **Track.** Journal intent, transaction hash and receipt. Manage nonces. Escalate the fee on a stuck transaction up to the risk engine's cap.
7. **Reconcile.** After confirmation, read positions back from the chain and compare with the plan. On restart, the chain is the source of truth, never local memory.

**Gas policy.** EIP-1559 fees with a cap set by the risk engine. On L2s the estimate includes the L1 data fee. Routine recentring waits for cheap blocks; exits ignore the cap.

**MEV exposure and what covers it.**

| Chain | Exposure | Mitigation |
| --- | --- | --- |
| Ethereum | The swap leg can be sandwiched from the public mempool. A mint at a manipulated price can be exploited | Private submission ([Flashbots Protect](https://docs.flashbots.net/flashbots-protect/overview) hides transactions from the public mempool); on-chain tick and price bounds |
| Arbitrum | No public mempool. Non-express transactions are delayed 200 ms under [Timeboost](https://docs.arbitrum.io/launch-arbitrum-chain/features/common/mev/choose-timeboost), and two firms have won over 90% of express-lane rounds ([Messias and Torres](https://arxiv.org/html/2509.22143v1)) | Nothing needed for safety; accept that arbitrageurs are faster and price it in through the gate |
| Base and other OP Stack chains | No public mempool; sequencer orders by priority fee | On-chain bounds only |

The bot never needs to be fast. Its decisions run on a seconds-to-minutes horizon, so being one block late costs little if the on-chain bounds are tight.

## Smart contracts

Custody is a Safe with the Zodiac Roles module, and no custom contract is deployed. The executor still reaches it through a `Custody` interface, so a vault could be added later without touching strategy code.

**Safe or vault.**

| Aspect | Safe + Roles module | Custom vault |
| --- | --- | --- |
| Code you write | None on-chain; a permissions policy kept as code | A few hundred lines of Solidity |
| Review status | Safe is long-established; Roles v2 was audited by G0 Group and Omniscia ([Balancer forum](https://forum.balancer.fi/t/bip-xxx-roles-v2-migration-new-treasury-permissions/5742)) | Yours to test and have reviewed |
| What the hot key can do | Only allowlisted calls: target, function, conditions on arguments, and quotas ([Roles docs](https://zodiac-roles-docs-2ovnznd37-gnosis-guild.vercel.app/general/conditions)) | Only `rebalance`, `exit` and `collect` |
| Can a leaked hot key take funds out | No, if every recipient is pinned to the Safe | No |
| Can a leaked hot key lose money through bad trades | Yes, up to the quotas. Checks are on call arguments, not on the pool price or the outcome | Bounded on every call: tick against time-weighted tick, swap cap, value-after check |
| Atomic position change | A MultiSend batch, each inner call checked on its own ([Roles docs](https://zodiac-roles-docs-a5t7pw8sh-gnosis-guild.vercel.app/general/unwrapping)) | One call, checked as a whole |
| Gas per action | Higher: Safe and Roles overhead, plus the position manager's NFT | Lower: direct pool calls, no NFT |
| Stepping in by hand | Easy: Safe app, positions show in the Uniswap interface | CLI or block explorer |
| Changing the rules | Owner edits the policy | Deploy a new vault and move funds |
| Adding venues (v4, forks) | Add permissions | New vault or adapter |
| Main way it goes wrong | A permission written too broadly | A bug in your own contract |
| Time to first live run | Days | Weeks, plus review |

**Decision: Safe.** The core play is mostly mint, burn and collect with no swap, which is the case where argument-level permissions come closest to being enough. Mainnet gas is low enough that the overhead does not matter. There is no contract to write or review, and you can take over by hand from the Safe app at any time.

**Covering the Safe's weak row.** A leaked hot key cannot withdraw, but it can trade badly until a quota stops it. With no on-chain price check, the cover is layered:

- **Tight quotas.** Daily caps on swap volume and on the number of position changes, sized to the run's capital. Swaps are needed only for a close or an around-price entry, so the swap quota can be small.
- **Narrow scope.** Only the four universe tokens, only the two Uniswap contracts, recipient always the Safe.
- **Key handling.** The keeper key sits in a separate signer process and its wallet holds gas money only.
- **Fast revocation.** The Safe's owners can remove the keeper role in one transaction, and the watchdog can pull liquidity without the keeper.
- **Private submission.** Anything containing a swap goes through a private RPC.
- **Bot-side checks.** The executor still simulates every transaction and compares the pool price with the reference price. These stop the bot's own mistakes, not a thief holding the key.

**What 2026 taught about Roles (added 28 November 2026, at the owner's request).** Two incidents went through Zodiac modules on Safes. In June a bug in Zodiac's shared `SignatureChecker` let attackers act through Delay v1.1.0 and Roles v2.1.0 modules: `_isValidContractSignature` did not check that its EIP-1271 call succeeded, so a contract signer made to revert with the magic value passed as a valid signature ([Gnosis post-mortem](https://www.gnosis.io/blog/post-mortem-gnosis-pay-vulnerability-exploit); the audit of the fix, 12 June 2026, in `zodiaceco/zodiac-deployments/audits/ZodiacJune2026.pdf`). Gnosis Pay lost about $1.5M across 5,281 card Safes and covered it. The patched mastercopies are Roles v2.1.1 (`0xF2964CE6161ce0e75964Fe7927cE114cb0B283D5`) and Delay v1.1.1. On 28 November 2026 the node's logs showed new modules still being deployed on v2.1.0. In November about $6.45M left a Safe through its Roles module in one transaction with no owner signing: a role member's key was most likely compromised, and the policy allowed a transfer its owners had not meant to allow; Zodiac found no flaw in the contract ([CryptoTicker](https://cryptoticker.io/en/safe-multisig-zodiac-roles-theft-6-45-million/)). The first is a bug in code the bot relies on; the second is the failure this design already names as its main way of going wrong, "a permission written too broadly", with a stolen key. What the bot does about them:

- **Patched code only, checked every time.** The roles modifier must be a proxy of Roles v2.1.1 and nothing else; the Safe has exactly one module, that modifier (no Delay, nothing installed elsewhere); every member of the modifier is a plain account with no code, so no contract signature can speak for it, which is the path the June bug took. `lpbot_exec::custody` checks all three before anything is sent and at every start, and refuses with what to do.
- **No delegate calls.** A batch through MultiSend is a delegate call from the Safe, and a policy that allows delegate calls at all is one condition away from handing over the Safe. Each call goes as its own `execTransactionWithRole` with operation `Call`; a close is then four or five transactions instead of one, which costs a few cents of gas and loses only atomicity, which the journal covers. The planner's MultiSend output is kept for the owner to choose otherwise (see `docs/PLAN.md`, decisions).
- **Every parameter that can send value elsewhere is pinned or refused.** On the position manager `mint`'s `recipient` (the NFT's owner) and `collect`'s `recipient` are the Safe; `multicall`, `sweepToken`, `unwrapWETH9`, `refundETH`, `permit`, `approve`, `setApprovalForAll`, `transferFrom` and `safeTransferFrom` are refused. On the router only `exactInputSingle` is allowed, `recipient` the Safe, `tokenIn` and `tokenOut` two universe tokens and `fee` the tiers of the followed pools only (a swap through a thin pool is how a stolen key would sell at a price an attacker sets); `exactInput`, `exactOutput`, `multicall` and the payment helpers are refused. On the tokens only `approve`, with `spender` the position manager or the router; `transfer`, `transferFrom`, `increaseAllowance` and `permit` are refused. No native ETH. Nothing else is a target.
- **Allowances on amounts, not only counts.** Roles v2 allowances cap, per day, the amount in of swaps and the amounts desired of mints, sized to the run's capital, so a stolen key loses at most a day's quota to bad trades.
- **Every outflow is watched.** An alert on any token leaving the Safe to an address that is not the position manager, the router or a pool, on any change to the Safe's modules or owners, and on any change to the modifier's roles, scopes or members.
- **Keys.** The keeper and watchdog keys are used for nothing else, rotated when anything about them is in doubt, and removed from the modifier when not in use; the owner's keys stay on hardware wallets.

These are requirements on the policy and its fork test (`docs/PLAN.md`, M4): each refused call, and each pinned parameter set to another address, is a test that must fail on the fork before funds go in.

**Roles on the Safe.**

| Role | Held by | Allowed calls | Limits |
| --- | --- | --- | --- |
| Owner | The Safe's signers, on hardware wallets | Everything, including withdrawals and policy changes | Signature threshold |
| Keeper | Bot hot key | Position manager: mint, decrease, collect, burn. Router: single-pool swap. Token approvals to those two contracts | Recipient fixed to the Safe (the modifier's avatar); mints and swaps only in the listed pools; daily allowances on each token's mint amounts and swap input |
| Watchdog | Machine outside your home | Position manager: decrease and collect | Recipient fixed to the Safe |

`increaseLiquidity` is not the keeper's: its parameters name no token, so no allowance could meter it, and the planner never sends it.

The policy is kept as code in the repository (`deploy/custody/policy.ts`, built with the Zodiac Roles SDK, every dependency pinned and installed without install scripts) and applied by the owners: it prints the transactions they sign, each a plain call from the Safe to the modifier, the allowances first and the members last, so nobody can act on a half-applied policy. Fork tests (`crates/exec/tests/safe_fork.rs`) build a Safe and a Roles v2.1.1 modifier with it and assert that every call outside the allowlist, and every pinned parameter set to an attacker's address, is rejected by the modifier; that a whole campaign runs through it; and that the executor, killed after any step and started again, never mints twice nor loses a position. On that fork the member check also refused Anvil's public test accounts, which carry EIP-7702 delegations on mainnet: an address anyone has ever held the key of cannot be a member.

**Vault, for reference only.** Nothing in the build plan depends on a vault. The specification below is kept in case position size later makes on-chain price checks worth a custom contract.

**Roles.**

| Role | Held by | Can do |
| --- | --- | --- |
| Owner | Hardware wallet or Safe multisig | Deposit, withdraw, set keeper and watchdog, set guards, allowlist pools, pause |
| Keeper | Bot hot key | `rebalance`, `exit`, `collect` |
| Watchdog | Second machine | `exitAll` only |

**Interface sketch.**

```solidity
struct Range { int24 lower; int24 upper; uint128 liquidity; }

struct RebalanceParams {
    address pool;
    Range[] burn;               // positions to remove; fees are collected with them
    bool zeroForOne;            // swap direction; swapAmountIn = 0 skips the swap
    uint256 swapAmountIn;
    uint160 sqrtPriceLimitX96;
    Range[] mint;               // positions to add
    int24 expectedTick;         // revert if the pool tick is further away than the tolerance
    uint256 deadline;
}

interface ILPVault {
    function rebalance(RebalanceParams calldata p) external;                 // keeper
    function exit(address pool) external;                                    // keeper
    function exitAll() external;                                             // keeper or watchdog
    function withdraw(address token, uint256 amount, address to) external;   // owner
    function setGuards(address pool, Guards calldata g) external;            // owner
    function setPaused(bool paused) external;                                // owner
}
```

**Guards the vault enforces on every rebalance.**

- The pool is on the owner's allowlist, and callbacks are accepted only from that pool.
- The pool tick is within tolerance of both the keeper's `expectedTick` and the pool's own time-weighted tick.
- The swap is capped as a share of vault value and bounded by the price limit.
- Vault value after the call, priced at the time-weighted tick, is no lower than before minus a small allowance.
- A minimum interval has passed since the last rebalance, and the deadline has not.

**Design rules.**

- Call the pool's `mint`, `burn`, `collect` and `swap` directly and implement the two callbacks. This is cheaper than the position manager and creates no NFT.
- No upgradeability, no delegatecall, no arbitrary external calls. To change logic, deploy a new vault and have the owner move funds.
- Plain ERC-20 tokens only. No fee-on-transfer or rebasing tokens.
- One small vault per venue type (v3-style pools, v4 pool manager) sharing a guard library, not one large adapter contract.

**Testing before funds.** Foundry unit, fuzz and invariant tests, with two invariants above all: only the owner can move tokens out, and no keeper call can reduce vault value by more than the allowance. Then fork tests on each chain, an independent review, and a deposit cap in the first weeks.

A caveat on the time-weighted guard: on thin pools it can be manipulated and may need more oracle observations enabled. The keeper's `expectedTick` plus private submission is the second line of defence, not a redundancy.

## Configuration and setup

One YAML file declares chains, pools, strategies and limits. Adding a pool or changing a strategy is a config edit; adding a new strategy type or venue is one trait implementation.

The numbers below are placeholders to show the shape, not recommended values.

```yaml
mode: paper            # backtest | paper (simulation on live data) | live

run:                   # inputs to each run; flags on the command line override these
  capital_usd: null    # required: what this run may deploy
  loss_limit_pct: null # required, no default: the run refuses to start without it
  autonomy: approve    # auto | approve

chains:
  arbitrum:              # added later; Ethereum mainnet runs first
    rpc:
      local: ws://127.0.0.1:8548
      feed: wss://arb1.arbitrum.io/feed
      public: [https://arb1.arbitrum.io/rpc]
      max_head_lag_blocks: 20
    submit: sequencer
    custody: { kind: safe_roles, safe: "0x...", roles: "0x..." }
  ethereum:
    rpc:
      local: /data/reth/reth.ipc
      public: [https://ethereum-rpc.publicnode.com, https://eth.llamarpc.com]
      max_head_lag_blocks: 2
    submit: https://rpc.flashbots.net/fast
    custody: { kind: safe_roles, safe: "0x...", roles: "0x..." }

universe:
  tokens: [WETH, WBTC, USDC, USDT]          # blue chips only; both tokens of a pool must be listed
  venues: [uniswap_v3]
  fee_tiers: all
  floors:
    volume_usd_per_day: 5000000             # 7-day average
    in_range_liquidity_usd: 1000000         # within 1% of the price
  max_share_of_in_range_liquidity: 0.05

ranking:
  metric: implied_vol          # from fee, volume and in-range liquidity
  liquidity: in_range          # at the current tick, and per candidate zone
  volume_windows: [24h, 7d]
  refresh: 1h
  top_pools: 4

reference_prices:
  ETH-USD: [binance:ETHUSDC, coinbase:ETH-USD]
  BTC-USD: [binance:BTCUSDC, coinbase:BTC-USD]

strategies:
  - id: eth-zone-roundtrip
    kind: zone_round_trip
    value_token: WETH                 # one of the universe tokens; change it any time
    pools: ranked                     # top pools holding the value token; fee tier follows the ranking
    capital_share: 0.25
    zone:
      lookbacks: [7d, 30d, 90d]
      rank_by: [passes_per_day, zone_implied_vol]
    entry:
      shapes: [one_sided, around_price]
      width_ticks: { min: 10, max: 80 }          # search space, not a choice
    patience:
      mode: adaptive                  # or a fixed rule: wait | flip | close
      decide_every: 1h
      switch_margin: calibrated       # or a fixed percentage
    allocator:
      campaign_size_usd: 500
      min_explore_share: 0.2          # capital kept on non-leading settings

calibration:
  method: walk_forward
  fit_window: 90d
  score_window: 14d
  rerun: weekly
  promote: beats_current_and_fixed_rules   # otherwise keep what is running
  pinned: {}                               # settings you fix by hand, if any

risk:
  max_notional_usd: { per_pool: 20000, per_chain: 50000, total: 80000 }
  max_actions_per_day: 12
  max_swap_slippage_bps: 8
  max_pool_vs_reference_bps: 15
  loss_window: 30d                    # window over which run.loss_limit_pct is measured
  heartbeat_timeout: 90s
```

**Commands.**

| Command | Does |
| --- | --- |
| `lpbot backfill --pool <address> --from <date>` | Pulls history into the Parquet lake: one file per pool and day, plus a snapshot of the pool before the first day. `--verify` replays what is stored and compares it with the pool on the chain |
| `lpbot verify-fees <address>` | Compares the replica's fees with what real positions in the stored history collected |
| `lpbot gates <experiment.yml>` | Once the node is synced, runs every check against real chain data in order: node synced, pool discovery, the replica against every pool over recent blocks, the backfill with its replay, the fee check. Then the backtest, the load into Postgres and the calibration. Stops at the first step that fails and ends with a summary |
| `lpbot rank` | Ranks the stored pools by implied volatility (`--node` reads the node instead) |
| `lpbot zones <address>` | Shows a pool's zone map from the stored history (`--node` reads the node instead) |
| `lpbot demo-data` | Writes a simulated pool history into its own folder, to try the pipeline before the node is synced |
| `lpbot calibrate <experiment.yml>` | Fits the adaptive decision's settings on one window and scores them on the next against the three fixed rules, fold after fold, each window replayed from its own warm-up. Says which ships and writes it to `<results>/calibration/` |
| `lpbot load-results` | Loads the result tables into Postgres for the viewer. Tables are created from the files, and a run loaded twice replaces itself |
| `lpbot load-looks <experiment.yml>` | Loads each agent's decided looks from its log into `agent_looks`, without replays, when they differ from what is loaded: the agents dashboard every minute |
| `lpbot supervisor status [--load] [--brief] [--json]` | Every forward agent on the machine: its state, its next look's due time, what waits for it and what schedules it; `--load` replaces `agent_status`, `--changes` prints only the agents whose state changed ("Watching the agents") |
| `lpbot watch-pools` | Follows the stored pools from the node block by block and keeps the live tables current; the watcher service runs it. `--from <date>` follows positions from a later snapshot, `--rebuild` replays the stored history again, `--once` stops at the head |
| `lpbot select walk-forward` / `lpbot select ladder <file>` | Chooses what trades: scores a rule's settings, or the values of one swept setting, period by period on what they made after being picked; and holds every forward run, rules and agents alike, against a ladder file's gates, sharing each track's capital among those that pass. Writes the plan under `data/selection/`; sends nothing |
| `lpbot select scorecard <family>` | A family's runs on one table, by capital and gas: the result, fees, gas, price, direction and the hedged result, how concentrated it is, its parts by period, the benchmarks over the same days and its random-entry twins; with `--lend <market>`, what lending the capital while no campaign is open would have added. Reads the result tables; writes nothing |
| `lpbot lending-history [--venue aave_v3] [--from <day>]` | Stores what a lending market paid on each token of the universe, one sample a day, from the node's archive: the supply index of Aave v3 or v2. A token carries on from its newest sample; the first run needs `--from`. Asked ten blocks at a time with a pause (`--pause-ms`), since a first fetch of years at full speed loaded the node's machine. `lpbot select scorecard --lend` reads it; no run does |
| `lpbot run <experiment.yml>` | Runs one experiment file, or every run of its sweep, on the stored history and writes the result tables. Backtests run today, with the adaptive decision or a fixed rule |
| `lpbot explain <experiment.yml> --run <id or index>` | Replays one run and says why it entered, did not enter and left: each stretch of looks with the condition that stopped an entry and how near it came, each action with what was measured, the blocks it was decided and filled in and the prices it got. Reads only; `--from`, `--to`, `--json` ("Why a run entered, did not enter and left") |
| `lpbot paper` --loss-limit \<pct> --autonomy \<mode> | Runs on live data with virtual positions |
| `lpbot live` --loss-limit \<pct> --autonomy \<mode> | Runs with real funds through the Safe |
| `lpbot status` | Positions, P&L breakdown, limits, node health |
| `lpbot exit-all` | Withdraws all liquidity and pauses |

**Run inputs.** Two things are given per run, on the command line or in the `run` block, and are recorded with the run's results.

- `--loss-limit <pct>`: the most the run may lose, counted in the value token over the loss window. It is required and has no default. When it is hit, the bot exits everything and pauses. It applies in backtest, simulation and live alike, so a limit can be tried on history before it is used with funds.
- `--autonomy <auto|approve>`: how much the bot does without you.

| Mode | Bot does alone | Needs your OK | If you do not answer |
| --- | --- | --- | --- |
| `auto` | Everything | Nothing | Not applicable |
| `approve` | Opens campaigns, waits, collects fees | Any flip or close chosen by the patience decision | Keeps waiting and asks again at the next decision |

In `approve` mode the request arrives in the chat channel with the three options and their expected results, and one reply settles it. Safety exits never ask in either mode: the loss limit, the watchdog and the infrastructure checks act at once. Backtests always run as `auto`; simulation mode honours `approve`, so you can see what the bot would ask before it holds funds.

**Capital is the third run input.** `--capital <amount>` sets what the run may deploy; the bot splits it into campaigns. At current mainnet gas the smallest sensible campaign is small, so capital mainly decides how many campaigns run side by side. The one place size changes behaviour is the cap on the bot's share of in-range liquidity.

**First-time setup.**

1. `docker compose up` for the nodes, Postgres, Prometheus and Grafana; wait for sync.
2. Backfill the candidate pools and exchange history.
3. Backtest, then run paper mode.
4. Create the Safe, enable the roles module, apply the policy, and assign the keeper and watchdog roles.
5. Deposit a capped amount and switch `mode` to `live`.

**Extension points.**

- New strategy: implement `Strategy`, or compose existing gate, range and patience blocks in YAML.
- New venue (v4, Slipstream): implement the `Venue` trait, which supplies the state replica, the math and the action encoder.
- New chain: one config block plus a Safe with the same policy.

## Experiments and results

Every run, whether backtest, simulation or live, is defined by one YAML file and writes the same result tables, so a single viewer shows all of them. There are no notebooks and no Python anywhere in the system.

**An experiment file.** It points at a shared base config and states only what this experiment changes. An optional `sweep` block expands into one run per combination.

```yaml
experiment: width-and-patience-eth
base: config/mainnet.yml            # chains, universe, ranking, risk
mode: backtest                      # backtest | paper | live
window: { from: 2026-05-01, to: 2026-10-31 }
run: { capital_usd: 10000, loss_limit_pct: 5, autonomy: auto }
strategy: eth-zone-roundtrip
sweep:
  entry.width_ticks: [10, 20, 40, 80]
  patience.mode: [adaptive, wait, flip, close]
```

A sweep may only set a setting the strategy already has in the base config; a misspelt or new path is refused with the nearest names, so a sweep can never label identical runs differently. To sweep a setting that has no value yet, such as `pool`, give it one in the base (`pool: null` means "ranked"). The `run` block is the one part of the config not read tolerantly: an unknown key there is refused, since a misspelt `autonomy` would otherwise fall back to its default. A `set` block sets base settings outside the strategy for every run of the file, by dotted path, such as `sim.series_every: 15m` for intraday runs or `costs.gas: fixed`; a path whose top-level block the base lacks is refused, and `run`, `mode`, `window` and strategy settings keep their own blocks.

`lpbot run experiments/width-and-patience-eth.yml` executes it. Each run stores its fully resolved config, a hash of it, and the code version. The same file, data and code version give the same result.

**What every run writes.**

| Table | One row per | Holds |
| --- | --- | --- |
| `runs` | Run | Config hash, code version, mode, window, run inputs, entry shape, headline results in the value token and in dollars, start and end price |
| `campaigns` | Campaign | Pool, zone, width, fee tier, entry shape, entry and exit, amount in and out, fees, days held, passes, flips, moves around the price, time beyond the range and in it; and the diagnostics that read it as a short option (below) |
| `decisions` | Patience decision | The three options with their expected results, the choice, the odds of a return waiting was counted with (`wait_odds`, `odds_samples`, `odds_basis`), and, with `patience.score_horizon`, what each option did over it (`score_horizon`, `result_wait`, `result_flip`, `result_close`) |
| `series` | Run and time step | Price, the range as prices, position value and value if held in the value token and in dollars, cumulative fees, in or out of range |
| `pool_rank` | Pool and refresh | Fee, volume, in-range liquidity, implied volatility |
| `zone_map` | Pool, zone and lookback | Passes per day, time in range, return odds |

**The campaign diagnostics.** Each campaign also carries how Panoptic would read it, as a short option (`docs/PANOPTIC.md`, E6 in `docs/PLAN.md`). They are figures for the results only: no strategy, gate or decision reads them, in any mode. Amounts are in whole value tokens; volatilities are standard deviations of the log price (a volatility per day times √365 is one a year).

| Column | What it holds |
| --- | --- |
| `price_result` | `result - fees + gas`: what price and swaps did to the campaign against holding the value token, so `price_result + fees - gas = result` |
| `theta_share` | Theta dominance, `fees / (fees + abs(price_result))`; empty when both are zero |
| `entry_vol_per_day` | The realized volatility per day when it opened, the one `entry.width_vol_multiple` sizes ranges by: the same function, over `entry.vol_window` in steps of `signal_step`; empty without the history to measure it |
| `campaign_vol_per_day` | The realized volatility per day of the pool price from open to close, in steps of `signal_step`; empty with fewer than two changes from one step to the next |
| `entry_zone_iv` | The fee-implied volatility, a year, of the range it opened in, when it opened: the zone map's per-zone figure over the longest zone lookback; empty when price was never inside the range then |
| `tenor_days` | The tenor of the option its first range matches, `T = (2π / σ²) · ((√r − 1) / (√r + 1))²` with `r = 1.0001^(width / 2)` and `σ = entry_vol_per_day` (`lpbot_core::metrics::tenor_days`); empty without `σ` |
| `delta_hedge_pnl` | The delta-hedged counterfactual: what a short of the other token as large as the position holds of it made, sized from the position's liquidity at the pool price (exact v3 amounts) when it opens and again at each `signal_step`, with no borrowing or swap cost; `result + delta_hedge_pnl` is what a perfectly hedged campaign would have made. With a dollar value token it is a short of ETH (it gains when ETH falls); with ETH as the value token, a short of the dollars the position holds (it gains when ETH rises). Uncollected fees and the few units held outside the range are not hedged |

The cost of hedging a range's delta is the arbitrage loss in other units, and the fee-implied against the realized volatility is the same break-even: both stay out of decision logic (`CLAUDE.md`) and appear here as diagnostics. The time a campaign spent in its range is `seconds_in_range`.

Tables are written as Parquet per run, as `<results>/<table>/<run id>.parquet` with a `run_id` column in every table, and loaded into Postgres for viewing, with the time series thinned for display. Full resolution stays in Parquet. A load adds any column a table has gained (`ALTER TABLE ... ADD COLUMN IF NOT EXISTS`) before it copies the rows, so a database holding runs from before a column existed takes the new runs, its older rows empty there; `deploy/postgres/schema.sql` does the same for a database without runs.

**What every pool writes.** Two more tables describe the pools themselves rather than a run: `lpbot pool-stats` replays each pool's stored history through the replica and samples it on a fixed clock. They are keyed by pool, written as `<results>/<table>/<pool address>.parquet`, and loaded with the run tables; loading a pool again replaces its rows.

| Table | One row per | Holds |
| --- | --- | --- |
| `pool_series` | Pool and hour | Price, active liquidity, what every position holds at the price (in each token and in dollars), and the volume, fees and swaps since the previous row |
| `pool_liquidity` | Pool, day and bucket of prices | The liquidity in fixed buckets of ticks around the price (20% either side in 0.5% buckets by default; stablecoin pairs closer), with what the positions hold in each, in each token and in dollars, split by the token held |

A pool without a dollar stable, such as WBTC/WETH, is priced in dollars through the preferred stored pool that pairs one of its tokens with a stable, hour by hour: its quote token first (WETH, through USDC/WETH 0.05%), else its base token; the busiest fee tiers first (0.05%, 0.3%, 0.01%, 1%), then the config's order of stables. `lpbot pool-stats` samples that pool first, adding it when it was not asked for. In the liquidity table the two dollar columns split what positions hold into the base token (the one priced) and the quote token (the one it is priced in).

The value held by positions leaves out fees earned but not collected, which a pool's token balances include, so it reads somewhat below a TVL taken from balances: on 19 November 2026 the USDC/WETH 0.05% pool held $61.8M in positions against $71.7M on revert.finance a day later, while volume and fees agreed within the difference between the two days.

**What became of every position (a file for study, not a table).** `lpbot position-outcomes` replays every stored pool from its snapshot with the position manager's logs beside it, block by block, and writes one row per position emptied (no liquidity and nothing owed) and one per position still in a pool at the end of the history (`lpbot_data::outcomes`). It is how the pipeline's study C1 gets its data: what every position on the followed pools did, not a handful of providers or our own grids. The rows go to `<out>/position_outcomes/<YYYY-MM>.parquet`, by the month a position was emptied, and `open.parquet` for what was left; `--out` is `data/research` unless given. Nothing loads them into the database and no dashboard reads them: the viewer keeps its sixteen tables.

| A row holds | How it is counted |
| --- | --- |
| The pool, the position (an NFT's token, or a pool position's owner), its range, whether it was emptied, left uncollected or still open | From the position book, the same one the watcher keeps |
| What it deposited, withdrew, collected and earned in fees, and what it still held at the end | Whole tokens. For a position emptied and followed whole, collected is withdrawn plus fees, to the unit |
| What went in and what came out, counted three ways: all as token0, all as token1, in dollars | Each deposit and each payout at the pool's price after its own block; what is left, at the last price. Dollars as the pool tables have them |
| `against_holding` | What it took out, and still has, over what it put in, both at the price when its liquidity last went to none (the last price for one still open), less one: the same in either token, fees included |
| `return_token0`, `return_token1` | What came out over what went in, less one, counted in that token. The two differ by what the price did: a position reads better in the token that fell |
| Seconds held and seconds in range | Liquidity in place, and of that the time the pool's tick was inside the range, from block to block |
| The pool's tick a day, a week and thirty days before it opened, and the spread of the pool's hourly tick changes over the week before | From the pool's tick at the first block of each hour, kept during the replay. Empty where the history does not reach |

A position is followed *whole* when the book saw it start from nothing: minted inside the history, or read from the node as empty the block before its first event. A study uses the whole ones. Reading from the node needs its archive, so the full study runs where the node is; it also fetches the position manager's days that are not stored. With `--offline` the manager's days must be there already, and a position first met in a range others hold, or one from before the history, is never counted as whole however often it is used again: the book does not know what an older position holds, so it can look emptied when it is not. In and out within one block is a row of its own with no time held, which sets apart liquidity placed around a single swap. The figures are before gas: the events do not carry it. The command takes no lock on the store. It reads only days stored complete, which nothing rewrites, so it stops no agent and no paper run however long it runs.

**What the watcher writes.** Five live tables, written straight into Postgres by `lpbot watch-pools` rather than as files, each row replaced by its key. Every write is one transaction. Swaps and minute rows are kept seven days and closed positions ninety (`--keep`, `--keep-closed`); the hourly history of a pool stays in `pool_series`.

| Table | One row per | Holds |
| --- | --- | --- |
| `live_pools` | Pool | The last block applied, the node's head and finalized block, price, active liquidity, value held, dollars per token, volume, fees and swaps over the last hour and day, open positions and those in range, the share of active liquidity attributed to known positions, reorgs and anomalies |
| `live_pool_series` | Pool and minute with activity | Open, high, low and close of the price, liquidity at the close, volume and fees in tokens and dollars, swaps, mints and burns |
| `live_liquidity` | Pool, scope and bucket of prices | The liquidity around the price now, with what it holds by token and in dollars: `near` (a tick spacing per bucket, 2% either side) and `wide` (0.5% buckets, 20% either side) |
| `live_swaps` | Swap | Block, time, transaction, sender and recipient, amounts, buy or sell of the base token, price after, value and fee in dollars |
| `live_positions` | Position | NFT id or owner, range in ticks and prices, liquidity and share of the active liquidity, what it holds now and its dollar value, what its owner could collect now, fees earned while followed, put in, taken out and collected, when it opened and closed, when the watcher started following it |

A position NFT is `nft-<token>`. A pool position is its owner, range and the block its liquidity came in, so the many positions some owners open and close in a single block each keep a row. A position is written when an event touches it, and every minute when swaps went through its range since the last minute, even if the price has left it again: its fees and holdings moved. What it could collect is therefore at most a minute behind the chain; checked on 20 November 2026 against the position manager's own `collect` called as the owner, NFTs out of range agreed to the last unit.

**What the status writes.** One supervisor table, keyed by run, every row replaced at each pass, so it holds the present only:

| Table | One row per | Holds |
| --- | --- | --- |
| `agent_status` | Forward agent run | Experiment, agent, model, what runs it and where, its state, a sentence about it and what to do about it (the commands, and no times, so it stays the same while the state does), whether the agent list names it, looks decided and the last one (number, time, action, range), the next look's due time, when the look waiting was first seen shown, the process waiting for it (kind, id, until when), whether it listens for questions, the fence's holder and since when (never its token), the scheduler and when it was last seen working, the runner's phase, stop and last error, how many agents the pass found, and when it was checked |

**What the ladder and the executor write** (`lpbot_sim::plan_tables`, added at the owner's request on 29 November 2026). Two tables, each write replacing the rows it owns in one transaction:

| Table | One row per | Holds |
| --- | --- | --- |
| `standings` | Candidate of a track of a ladder | The ladder, when it was worked out, its gates in one line and whether they are the example file's placeholders, the track, its capital and its cash share, the run and its experiment, what sets it apart, pool, value token, its stage (practice, forward, passed), what it still needs, days forward, campaigns, results in the value token and in dollars, drawdown, an agent's scored decisions and edge over cash, and its share and capital. `lpbot select ladder --load` replaces the ladder's rows |
| `transactions` | Action of the live executor | Run, experiment, the action's id, campaign and name, its steps (mint, burn, swap), the block and time decided, how far it got (intent, planned, simulated, sent, confirmed, reverted, reconciled, abandoned, or put_off for an exit that failed and is still being tried) and why, where it went, nonce, how many sends (more than one is a replacement), the hash and block that landed, success, gas used, its price and its cost in ETH (from the receipt), what the engine counted it would move (put in, taken out, fees, a swap's amounts, in each token's smallest unit), the position read back, and the journal. `lpbot load-transactions` replaces the rows of every run a journal names |

**The viewer.** It is generic because it knows only these tables, never a particular experiment. A new strategy or sweep needs no new charts. My choice is Grafana, since it is already in the stack for monitoring; a small web page served by the bot itself is the alternative if you prefer no extra tool.

**Finding your way.** Grafana opens on the Overview (`GF_USERS_HOME_PAGE`). Every dashboard belongs to one of five subjects, which its title starts with and its tags carry: Overview, Agents, Pools, Runs and System. The same menu comes first on every dashboard: Overview, Agents, and lists of the Pools, Runs and System dashboards, which carry the chosen experiment, run or pool along. Links between dashboards pass what the next one needs: the experiment, the run, the pool, the agent and the run's window. Each dashboard's description says the question it answers. `crates/cli/tests/dashboards.rs` keeps it so: every link reaches a dashboard and passes only its variables, a link that picks a pool passes its address (the pool variables hold the address and only show the name, so a name matches nothing once the dashboard is open), no query returns two columns of one name (Grafana numbers them, and a link or an override then reads the wrong one), every panel reads a provisioned data source and only the tables above, and every dashboard has its subject, its description and the menu. On our own dashboards it also keeps the labels: every panel has a title short enough for its width (a narrow tile shows about nine characters, so precise names go in the description behind its "i"), every number has a unit or an axis that says what it counts, every table header is plain words (a column named in code is renamed or hidden), and a dashboard of more than six panels has sections. `make dashboards-preview` shows a working copy's dashboards, read-only on the laptop, before they reach the node.

| View | Shows |
| --- | --- |
| Overview | What the whole system is doing now, each a link to its detail: how old the chain head the node follows is and its peers, when the watcher last wrote, how many pools it follows, how many agents are fine and how many need someone, and when their status was checked; what needs attention and why; every forward agent with its state, next look, last decision and result; the busiest followed pools; the newest experiments; and where everything is |
| Runs: experiments | Every experiment, newest first, with its runs, window, pools and best and median result; then any set of runs side by side on headline results in the value token and in dollars, with APR, fee APR, divergence and the share of time in and out of range; a sweep as a grid of pool, value token, width and rule against result | side by side on headline results in the value token and in dollars, with APR, fee APR, divergence and the share of time in and out of range; a sweep as a grid of pool, value token, width and rule against result |
| Runs: one run | The result as separate figures: in the value token and in dollars, against holding the value token, APR, fee APR, drawdown, fees, divergence, gas, campaigns and round trips. How the time split: the share in range, out of range, resting and flat, in range while a position was open, the average campaign and the longest time out of range, the state over time, and campaigns by how long they were out of range. The price in dollars with the range the position held shaded by its state (in range, resting, out of range) and each campaign marked from entry to exit with how it ended; value against holding in the value token, and in dollars against holding ETH and holding dollars; fees against price moves, fees per day; each campaign's range in dollars with its hours in and out of range |
| Runs: compare | Chosen runs side by side: value curves in dollars and in the value token from a common 100, against holding ETH and holding dollars, and a table of their figures including time in and out of range. Every run of the chosen experiments averaged by rule, value token, width, pool or full settings, as curves, a table and bars in both measures |
| Decisions (in Runs: one run) | Each patience decision with its three options, what was chosen and what happened next |
| Runs: pool and range choice | What a run saw when it chose: the pool ranking when it started, and the ranges it looked at with how often price crossed them |
| Pools: history | One pool over its history: price, value held by positions, volume, fees, volume over value held, active liquidity; the liquidity around the price now as stacked bars by token held, and over time as a heat map. Runs: one run shows the same heat map for the run's pool under the price and range |
| Pools: live | Every followed pool now, then one pool: price, value held, volume and fees over the last hour and day, active liquidity, positions open and in range, the share of liquidity attributed, how far behind the head the watcher is and when it last wrote; price, volume, liquidity, fees and events minute by minute; the liquidity near and around the price now; every open position with its NFT (linked to the Uniswap app), owner, range, value, what it could collect and fees earned; recent swaps and recently closed positions. Refreshes every ten seconds. The running bot's own views and safety status come with paper mode |
| System: machine and node | The node's chain head age, blocks and peers, which services Prometheus reaches, and the machine's CPU and drive temperatures, free space on the data volume, load and memory (node-exporter) |
| Agents | Every forward agent now: its state in colour, its next look, its last decision, what waits for it and what schedules it, with the count of agents needing someone and how long ago the status was checked; then the agents of an experiment side by side, their scores, ranges and reasoning |

Backtest, simulation and live runs appear in the same views, so a live run can be laid directly over the simulation it came from.

## Operations

Everything runs from one Docker Compose file on the machine at home, plus the watchdog on a small machine somewhere else. All tooling is open source and free.

**Services.** Ethereum execution and consensus clients, one L2 node per chain, the bot (ingest, engine, executor as one binary at first), the signer, Postgres, Prometheus and Grafana, whose own alerting sends to Telegram. Running today: the two clients, Postgres, Prometheus, Grafana, node-exporter (the machine's temperatures, disk, load and memory), and the watcher (`lpbot watch-pools`), built from the repository by `make up`. Alerts are Grafana rules provisioned from `deploy/grafana/alerting/` and on only on the node machine: the node behind or without peers, a service Prometheus cannot reach, the watcher stopped or behind, an agent that needs someone, its status not written, the disk below 150 GB, the CPU or the drive too hot, and a daily check-in. Each message says what to do and links to `deploy/RUNBOOK.md`, "When something is red". Where a data source is down only the rule for it alerts, so an outage sends one message.

**Keys.**

- The owner key never touches the server. Use a hardware wallet or a Safe.
- The keeper key lives in an encrypted keystore, loaded only by the signer process. The signer signs calls that go through the roles module and nothing else.
- The keeper wallet holds gas money only. If it leaks, the attacker can act inside the allowlist and quotas but not withdraw. The owner rotates it with one transaction.

**What to watch.**

| Area | Metrics | Alert when |
| --- | --- | --- |
| Strategy | Fees, result in the value token, passes completed, time beyond the range | Drawdown limit near; live P&L diverges from paper |
| Execution | Rebalances per day, gas spent, revert rate, time to inclusion | Reverts repeat; a transaction is stuck |
| Data | Head lag, replica checksum, exchange feed age | Any breach of the risk engine's infrastructure checks |
| Node | Peers, disk free, sync status, client version | Disk under 15% free; node not at head |
| Safety | Heartbeat, pause flag, risk events | Heartbeat missed; any exit triggered |

Alerts go to a chat channel you already use; the same channel accepts the `exit-all` command.

**Routine work the bot does not remove.**

- Client upgrades. Releases are frequent (Reth shipped v2.10.1 on 6 November 2026, per [Dwellir](https://www.dwellir.com/blog/reth-explained)), and L2 hard forks halt nodes that miss them. Pin versions and subscribe to release feeds.
- Disk growth. Re-check sizes monthly.
- A ledger export of every mint, burn, swap and fee collection, for accounting and tax.
- A runbook for each of: node out of sync, stuck transaction, depeg, suspected key leak.

## Build plan

Six phases, each with a gate. The path to small live trials is deliberately short, because width and fee tier are settled there and not on paper.

1. **Pool ranking, zone map and simulator.** Build the pool ranking for the blue-chip universe on Ethereum mainnet and backfill prices and events for its top pools. Build the zone map and the return-odds tables. Port the v3 math and the replay engine. Set up experiment files, the result tables and the viewer.
   - Gate: fees of real on-chain positions in those pools reproduced within 0.1%.
2. **Adaptive policy in backtest.** Implement the zone round trip with the three fixed patience rules, then the adaptive decision and the calibrator.
   - Gate: scored walk-forward in the value token, the adaptive decision beats the best fixed rule. If it does not, the fixed rule ships and the adaptive one keeps running in the background.
3. **Simulation mode.** Live data, virtual campaigns, calibrator on its schedule. Public endpoints are enough until the local node is synced.
   - Gate: a few weeks of simulated campaigns in line with the walk-forward scores.
4. **Custody, executor and local node.** Set up the Safe and its roles policy. Write the planner, signer and submitter, and run full campaigns on a local fork. Bring up the Ethereum node at home alongside.
   - Gate: fork tests show the roles policy rejects every call outside the allowlist; exit paths demonstrated on the fork; a week on the local node with no state-checksum failure.
5. **Live trials.** Ethereum mainnet, small campaigns side by side, capped in total, allocator and calibrator both running.
   - Gate: live results track simulation; all three exit paths exercised once in production.
6. **Scale out.** Larger campaigns, L2 chains, the v4 and Slipstream adapters.

Real funds first move in phase 5, and only in campaign-sized amounts.

Phases 3 to 5 are laid out step by step, with their gates and with what only the owner does, in `docs/PLAN.md`.

## Risks and open decisions

The largest risk is the one the patience rule exists for: price leaves a range and does not come back while the bot is holding the other token.

| Risk | Why it matters | What limits it |
| --- | --- | --- |
| Price does not return | The position ends in the other token while your value token rallies | Adaptive patience decision with a loss limit as backstop; campaign size caps; small live trials first |
| Roles policy too broad | A loose permission lets the hot key do more than intended | Policy kept as code; fork tests that every call outside the allowlist fails; tight quotas |
| Keeper key leak | Attacker can trade badly up to the quotas | Tight quotas; private submission; owners remove the role in one transaction |
| A bug in a module the Safe relies on | The June 2026 Zodiac signature bug let attackers act through Roles v2.1.0 and Delay v1.1.0 modules | Roles v2.1.1 only, checked before every send; the Roles modifier as the Safe's only module; plain accounts as members; no Delay module; watch for advisories and redeploy on the patched mastercopy when one comes |
| Single server | Node or host failure leaves a narrow range unattended | Watchdog on a second provider; exit-only fallback through public RPC |
| Sequencer outage on an L2 | No one can transact | Per-chain size caps |
| Token events | Depeg; issuer freezing the vault address on USDC or USDT | Depeg breaker; diversify the quote asset |
| Protocol drift | Fee switch on v3 pools; liquidity moving to v4, which holds 33.5% of Uniswap TVL against 48.7% for v3 ([Blockworks](https://blockworks.com/insights/uniswap-data-dashboard-primer)) | Per-pool protocol-fee read; venue adapters |
| Tax and regulation | Each rebalance may be a taxable disposal | Ledger export; professional advice for your jurisdiction |
| Adaptive settings fitted to the past | History misleads most at a break in market behaviour, which is when the patience decision matters most | Walk-forward scoring; fixed-rule baselines; simulation before capital; the loss limit |

No decisions are open. The next step is phase 1 of the build plan.

## Sources

- [Reth system requirements](https://reth.rs/run/system-requirements)
- [Reth explained](https://www.dwellir.com/blog/reth-explained) — Dwellir
- [Reth Execution Extensions](https://www.paradigm.xyz/2024/05/reth-exex) — Paradigm
- [Ethereum gas fees explained](https://www.dwellir.com/blog/ethereum-gas-fees-explained) — Dwellir
- [Ethereum gas tracker](https://etherscan.io/gastracker) — Etherscan
- [Ethereum gas fees statistics 2026](https://coinlaw.io/ethereum-gas-fees-statistics/) — CoinLaw
- [Zodiac Roles: conditions](https://zodiac-roles-docs-2ovnznd37-gnosis-guild.vercel.app/general/conditions) and [transaction unwrapping](https://zodiac-roles-docs-a5t7pw8sh-gnosis-guild.vercel.app/general/unwrapping) — Gnosis Guild
- [Roles v2 migration and audits](https://forum.balancer.fi/t/bip-xxx-roles-v2-migration-new-treasury-permissions/5742) — Balancer forum
- [Run a full node](https://docs.arbitrum.io/run-arbitrum-node/run-full-node) — Arbitrum docs
- [Timeboost](https://docs.arbitrum.io/launch-arbitrum-chain/features/common/mev/choose-timeboost) — Arbitrum docs
- [The Express Lane to Spam and Centralization](https://arxiv.org/html/2509.22143v1) — Messias and Torres
- [Base node repository](https://github.com/base/node) and [Base node performance tuning](https://docs.base.org/base-chain/node-operators/performance-tuning)
- [Flashbots Protect overview](https://docs.flashbots.net/flashbots-protect/overview)
- [Private MEV Protection RPCs: Benchmark Study](https://arxiv.org/html/2505.19708v1)
- [How to get an Ethereum RPC endpoint (2026)](https://chainstack.com/learn/how-to/how-to-get-ethereum-rpc-endpoint-ai-agents-2026/) — Chainstack
- [Public endpoints](https://nodeflare.app/chains) — NodeFlare
- [Uniswap data dashboard primer](https://blockworks.com/insights/uniswap-data-dashboard-primer) — Blockworks
- [Uniswap protocol revenue after the v4 fee switch](https://thedefiant.io/news/defi/uniswap-protocol-revenue-nearly-triples-after-v4-fee-switch-as-uni-tops-usd4) — The Defiant
