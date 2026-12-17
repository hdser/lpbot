# Strategy audits

What the strategies have shown, how sound the evidence is, and what to do next. Newest first. Each entry names its sources, so every figure can be checked again.

## 8 December 2026: the first full audit

**The question.** Twenty days after the first backtests on real history, with three rule families and two agent panels running forward: does anything deserve real money, how good is the evidence behind each strategy, and what should be done next?

**How it was done.**

- **The written evidence** (`docs/RESEARCH.md`, `docs/PIPELINE.md`, `docs/PLAN.md`, the cards in `strategies/`, the frozen forward files) was read again from start to end by a reader with no part in writing it, and its main claims were checked against the files and the git history.
- **The engine** (`crates/sim/src/engine.rs`, the signals, paper mode, the cost settings and the executor in `crates/exec`) was read by a second reader for anything that makes a backtest or paper result differ from live trading. Its finding on fills was confirmed with a scratch program driving the engine, and here against the paper runs' journal. The executor was read, not run.
- **The forward results** are the node's, on 8 December 2026 at about 05:40 UTC: the six paper runs, the two agent panels and their scores.
- **Checks run for this audit:** every forward run held against the plan's example ladder gates (`lpbot select ladder`); the journalled steps of the 4 December exits; the dip buyer's forward fees against the pool's own minute bars; the dip buyer's backtest campaigns one by one (`runs/r1place`); the frozen files' git history; the node's logs for pauses, late looks and put-off looks.
- **Not covered:** the pool maths and the replica (Phase 1's gates), the custody policy, the signer and the Safe monitor (M4, M5), and no new backtest was run.

### The short answer

1. **Nothing has earned real money.** Held against the example ladder (30 days, 5 campaigns, a result above cash, a drawdown within 5%), none of the 64 forward runs passes: "Nothing has passed: the track stays in cash."
2. **No family has passed the walk-forward stage (S2),** the three running forward included. Each went forward on in-sample results or at the owner's word.
3. **The three forward rule families are one bet:** dollars placed below the ETH price, which buy ETH as it falls. On 4 December they were all stopped out within two blocks.
4. **The dip buyer (R1) is the only candidate with a positive result both in the backtests and forward.** It rests on 15 to 17 campaigns a run in 44 months, with its three best campaigns carrying most of the profit, and its forward gain is one campaign.
5. **Band farming's (R18) +41% is the best of 137 settings, at a gas price that did not exist for most of its history.** At the gas actually paid it made +15%. Forward it lost 6% to 7% in its first week.
6. **The agents are all behind cash.** The two Claude agents are at −9% and −10%; the two Codex agents have stopped trading.
7. **At the owner's capital the best in-sample figures are about $90 to $230 a year on $2,000.** That is before the selection that produced them is discounted, and it has never been set against lending the same dollars.
8. **The simulation fills a stop at the very price it was decided on.** On 4 December that was −5.9%; two blocks later it was −7.3%, and two minutes later −9.7%. The live executor as built would most likely not have sold at all.

### 1. Forward results to 8 December

Results are in each run's value token (USDC or USDT), so holding it scores 0%.

| Candidate | Capital, window | ETH over the window | Runs that traded | Result | Campaigns | Worst drawdown |
| --- | --- | --- | --- | --- | --- | --- |
| Regime family (`forward-regime-*`) | $10,000, from 1 November | −36% | 8 of 28 | −1.05% to −3.45% | 4 to 5 | 6.8% to 8.1% |
| Band farming, R18 (`forward-band-*`) | $2,000, from 2 December | −13% | 16 of 16 | −6.4% to −7.4% on seven runs of the ETH 0.05% and 0.3% pools, −0.35% on the eighth; −0.01% to −0.07% on the 1% and WBTC pools | 1 to 2 | up to 8.4% |
| Dip buyer, R1 (`forward-dip-*`) | $2,000, from 1 December | −13% | 4 of 16 | +11.80% on the four 600-tick runs of USDC/WETH 0.3%; the rest made no entry | 1 | 8.5% |
| Agent a (Opus) | $10,000, from 25 November | −14% | | −10.25% | 17 | 16.3% |
| Agent b (Haiku) | the same | −14% | | −8.93% | 10 | 14.4% |
| Codex solo | the same | −14% | | −2.51% | 4, none since 26 November | 3.1% |
| Codex reader | the same | −14% | | 0% | none in 251 looks | |

- **The crash.** On 4 December at 22:46 UTC, ETH on USDC/WETH 0.05% went from $1,446 to a low of $1,336 inside one minute, and to $1,247 four minutes later; it closed the day at $1,403. The regime and band positions, in the range $1,469 to $1,559 since 3 or 4 December, hit their stops together: 14 of the 15 stop exits are in block 26559876 and the last in the next. Each regime run lost $584 to $722 on that one campaign, more than everything it had made since 1 November.
- **The dip buyer was flat when it happened.** Its four runs entered at 00:41 on 5 December, in $1,303 to $1,383, and left on the round trip 26 hours later with $245 of fees on $2,000. The fees are real: over those hours the pool traded $188 million inside that range and paid $566,000 in fees, and the position's share of the liquidity gives about $300 at minute resolution.
- **One setting separates +11.8% from −6%.** The regime family enters after a 3% fall, the dip buyer after 4% or 5%. On the evening of 3 December the four-hour fall was 3% to 3.5%: the regime runs entered, at 20:09 and at 02:40 the next morning, before the crash, and the dip buyer did not. Otherwise the two are close to the same rule.
- **The same rule on the same ETH price traded on one pool and not the other:** the dip buyer entered on USDC/WETH 0.3% and made no entry on WETH/USDT 0.3%.
- **Only part of the regime result is forward.** The files were committed on 27 November at 21:40 UTC with a window from 1 November. Two or three of each run's four or five campaigns opened before the commit. Counting only what opened after it, the four trading settings have lost 5.8% to 7.2%.
- **The 28 regime runs are four results.** Five of the six gates have never let a trade through, and the sixth ("down on the month") has never blocked one, so each pool has one distinct trading run.

### 2. What the evidence supports, family by family

The pipeline's stages: S1 a screen in sample, S2 a walk-forward choice, S3 robustness (neighbours, random-entry twins, a bootstrap, gas, latency, other pools), S4 forward on paper, S5 real money. All backtest figures below are in sample unless said.

| Family | In sample | Walk-forward (S2) | Robustness (S3) | Forward | Standing |
| --- | --- | --- | --- | --- | --- |
| Regime family: dollars after a 3% fall, under a long-timeframe gate, $10,000 | Best gates +4.0% over 18 months and +5.3% over 44; ungated +2.1% and +1.4%; all within a few points of cash | Held over 12 scored months by under a point; failed over 38 | Never run; no twins, no bootstrap | −1.05% to −3.45% | Forward since before its S2 failed |
| Band farming, R18: a dollar range after three sideways days, $2,000 | The family lost under every gate (−14.8% to −35.7%); one corner made +41.3% at 0.9 gwei, +15.3% at the gas paid | Failed for the family; never applied to the corner | Neighbours positive at 7 and 14 days (median of all 48: +8.5%); bootstrap 10th percentile +6.7%; best random set +30.9% against +41.3% pooled, and a random twin beat it on 4 of 8 pool pairs | −6.4% to −7.4% where it traded for fees | Forward at the owner's word, 36 minutes before its twin test was run |
| Dip buyer, R1: dollars after a 4% or 5% fall, 600 or 1,200 ticks, $2,000 | +16.7% and +22.1% on the two 0.3% pools over 44 months, all 16 runs above zero; −6.5% and −11.5% on the 0.05% pools | Choosing a gate did not beat the family's average, which is the card's own kill | Two of three bars: neighbours and bootstrap (10th percentile +5.4%); the best random set made +43.2% against its +24.6% | +11.8% on one campaign, on one of its two pools | Forward at the owner's word |
| R2 trend exit, R5 1% pools, R4 WBTC/WETH, the ETH side, intraday, around the price, stops and horizons, copying providers, the adaptive patience decision | Lost, or matched by random entries | | | | Dropped or stopped |
| R3 stable pair | +9.4% over 44 months on USDC/USDT 0.05%, three campaigns a run | | | | Waiting for a lending rate to compare with |
| R7 to R17, C1 to C4 | | | | | Never tested |

What the log says drives results, in every round that looked:

- **Direction decides the sign and fees decide a few points.** It recurs in five independent rounds. In the regime family the best gates made 5.0 to 5.6 points from direction and the worst lost 1.8.
- **Fees are roughly what price takes from the range.** It recurs in eight rounds, from the recentring range (fees of 67% of the capital, result −31%) to R18's family (fees 144%, lost to price 135%). The only measured net is 2.0% to 7.2% over 44 months before gas, with direction hedged at no cost.
- **Trading less beats trading more, and choosing settings in advance has failed every time it was tried:** round 4, E7, the regime family over 38 months, R18, R1 and R4.

### 3. Findings

**F1. One bet, counted three times.** All three forward families hold dollars below the ETH price on the same ETH pools, and R1 is the regime rule without a gate at a larger trigger. Their losses arrive together: the 4 December stops fell within two blocks. Nothing measures them jointly. The ladder shares capital by each run's result per day, with no term for runs that are the same bet, so three passes would be three shares of one position.

**F2. Each family went forward without passing the stage before.**

- The regime files were committed on its 12-month walk-forward result, and stayed after that failed over 38 months. S3 was never run for it.
- R18's family failed S1 and S2. Its corner was sent forward at 21:38 UTC on 1 December; the twin test was committed at 22:14. The corner also breaks S1's own drawdown limit (13% to 31% against 10%), and its kill criterion was written in the same commit as its results.
- R1's card says to kill it "if no way of choosing its settings in advance beats cash and the family's average setting". None did (+1.5%, +1.3% and +0.2% against +2.9%). It failed the twin bar at S3 and lost on the pools it was not chosen on. R4 was stopped for that pattern; R1 was sent on.
- The pipeline was written at 20:15 UTC on 1 December and put "whatever passed S3 goes forward" in weeks 7 to 8. Two families were forward within 10 hours.

**F3. There is no untouched history left.** Every screen since 1 December used all 44 months, and the same months chose R18's corner, R1's gates, R1's centre and R1's forward region. R1's line alone descends from about 4,350 runs. The "pools it was not chosen on" share ETH's path. Only forward days are clean. Since 15 December 2026 one more window has been read, once: November 2021 to March 2023, stored for the purpose and scored by a rule written down first (`docs/RESEARCH.md`, 15 December 2026). It is spent now.

**F4. The backtests score 2023 and 2024 at a gas price those years never had.** At 0.9 gwei R18's corner made +41.3%; at the gas paid, +15.3%. The volume and fees of those years came from a market whose gas was many times higher (the strategies paid 9 to 62 gwei on average in 2025). R18's corner and R1's centre setting are both weakest per month in the last 15 months, the only period at today's gas. Out of sample it is the same (`docs/RESEARCH.md`, 15 December 2026): on November 2021 to March 2023 R1's forward region made +0.8% at 0.9 gwei and −12.1% at the gas paid, which averaged 44 gwei and let no entry in before April 2022.

**F5. R1's profit is thin and concentrated.** Over its 16 forward-region backtests (257 campaigns):

| How the campaign ended | Campaigns | Average, % of capital | Worst | Best |
| --- | --- | --- | --- | --- |
| Ran its full hold | 196 | +1.75% | −3.4% | +9.4% |
| Round trip | 28 | +4.49% | +1.0% | +12.5% |
| Stop at 5% | 29 | −6.31% | −8.2% | −5.1% |

- A stop takes back the gain of three to four ordinary campaigns, and it realises 6.3% on average, not 5%.
- In the 600-tick runs the best three campaigns make 15 to 29 of the 23 to 49 points; in three of the 16 runs they make more than the whole result.
- The 1,200-tick runs trade 5 to 12 times in 44 months.
- The forward +11.8% is the size of the best campaign in 44 months of backtests. It says the rule can catch such a day, not how often.

**F6. The forward test cannot decide soon, and its gates do not fit the rules.**

- At its historical pace R1 opens 15 to 17 campaigns a run in 44 months: five campaigns take over a year. R18's corner, at 34 in 44 months, takes about six months on the ETH pools.
- The example ladder's 5% drawdown gate is breached by one stop of any forward rule (5% or 6%, realising about 6% to 7%). The dip run at +11.8% already fails it, at 8.5%.
- A candidate is one run, not a family. With 60 rule runs forward, some will end above zero by chance, and there is no rule for a family whose runs disagree.
- The only benchmark in the gates is cash: no random twin, no holding ETH, no half of each.
- There is no limit after which a quiet or losing candidate is dropped.
- The ladder's nightly job (`deploy/selection/nightly.sh`) was never installed on the node, so no standings exist there.
- Paper mode's own gate (M2) is open: two weeks with every replay check equal, with a reorg and a restart in them. The regime runs have 8 days without a break and 2,086 equal checks; no reorg has been seen, and mainnet may not supply one in two weeks.

**F7. A stop is filled at the price it was decided on, and the live executor as built could not have made the fill.** This is the largest gap between the results and real money.

- **What the engine does.** A stop is decided at the end of a block and carried out at the next block in which the pool has an event, before that block's events (`crates/sim/src/engine.rs`, `schedule` and `apply`). No event lies between the two, so the fill is the decision price, less the swap's fee and its own impact. A real transaction lands inside that next block at best, behind its arbitrage. The engine's opening comment and `docs/DESIGN.md` say nothing is decided and filled on the same information; for the price, it is.
- **The latency test tests little.** With `sim.latency_blocks` at 3 the fill is still the same state whenever the pool had no event in between. A scratch run of the engine gave the same result at 1, 2 and 300 blocks. Of five stop events in `r1s3-latency-*`, three did not change and two were 0.3 and 0.5 points worse.
- **4 December, block by block** (USDC/WETH 0.05%, the regime run's $10,365 position, 6.92 ETH bought at $1,513 on average; from the stored swaps):

| The exit swap fills at | Price | Result of the campaign |
| --- | --- | --- |
| The stop's own level | $1,410 | −5.0% |
| The decision block's last price, as simulated | $1,397 | −5.9% |
| The end of the next block | $1,405 | −5.4% |
| Two blocks later | $1,376 | −7.3% |
| Five blocks later | $1,346 | −9.4% |
| Ten blocks later, two minutes | $1,341 | −9.7% |
| The low, sixteen blocks later | $1,247 | −16.0% |
| Twenty-five blocks later, five minutes | $1,313 | −11.5% |

- **The pool matters as much as the delay.** In the decision block USDC/WETH 0.3% stood at $1,385 against $1,397 on the 0.05% pool, 0.85% apart. A paper or live run swaps through its own pool. On the 50 matched stops of `runs/r1s3`, swaps through the pair's best pool lost 5.6% and 4.6% a stop against 6.1% and 5.6% through the pool traded, with single stops up to 7 points apart. Routed swaps are refused outside backtests, and they assume no delay between pools, so neither figure is what a live run would get.
- **The live executor, by reading its code (not run).**
  - It acts after two confirmations, polls every 30 seconds and sends a close as separate transactions: its swap lands ten blocks or more after the simulated fill.
  - The swap's minimum output is the engine's own rate less 0.3% (`crates/exec/src/planner.rs`, `trader.rs`). With the price more than 0.3% lower, the transaction is not sent, the action is closed in the journal and "not tried again" (`crates/cli/src/live_cmd.rs`). The liquidity is out and the ETH unsold until the run's own loss limit acts.
  - `exit-all` bounds its swap at the mid price less 0.3% by default, which the fee of a 0.3% pool alone uses up; its fork test uses a 0.05% pool.
  - Three of the checks `docs/PLAN.md` lists as wired into the trader are called only by their own tests: the price against its average and twin pool, the node behind the public head, and the replica against the chain (`crates/risk/src/checks.rs`).
- **Entries.** Live refuses a mint once the price is in or past the range and does not try again. Paper counts entries made during a fast fall that a live run would miss, the winners and the losers.
- **Gas.** The units are estimates (450,000 to open, 300,000 to close, 180,000 a swap), never set against a receipt, without the approvals and without the Safe and roles wrapper. The price is the landing block's base fee and a 20-block median tip, which lags a spike.
- **Paper mode is a replay.** A result does not depend on when the process saw a block, so the hourly pauses of F10, a lagging node or a stopped process leave no trace in it.
- **What is sound.** No signal reads data at or after its decision block. The fee share counts the position's own liquidity; the overstatement is under 0.3% of the fees at these sizes. Swaps run the contract's loop over the pool's real liquidity, fee included. Stops and the loss limit are checked every block. Paper equals the replay of the same file.

**F8. The economics at the owner's capital are small before any discount.**

| Candidate | In-sample result over 44 months | A year | On $2,000 | On $6,000 |
| --- | --- | --- | --- | --- |
| R1, forward region, USDC/WETH 0.3% | +16.7% | 4.6% | $91 | $273 |
| R1, forward region, WETH/USDT 0.3% | +22.1% | 6.0% | $121 | $362 |
| R18's corner at 0.9 gwei | +41.3% | 11.3% | $225 | $676 |
| R18's corner at the gas paid | +15.3% | 4.2% | $83 | $250 |
| R18, median of the corner's 48 neighbours | +8.5% | 2.3% | $46 | $139 |
| Regime family, best gate, at $10,000 | +5.3% | 1.4% | | |

- These are the figures the settings were chosen on; what a chosen setting earns later is lower.
- No run exists at $6,000, although the pipeline asks for both capitals at S1.
- The benchmark is holding dollars at 0%. Lending the same dollars is the honest alternative, and the store holds no lending rates. R1 is in a position for a small part of the time, so its capital could earn the lending rate between campaigns.
- Against this stand the node's running cost and the model calls of the agents, neither of which is recorded.

**F9. The agents have shown no skill and one of them no activity.**

| Agent | Decisions | Enter, hold, exit, stay out | Edge over cash a decision (to the next look) | Looks its expected band held |
| --- | --- | --- | --- | --- |
| a (Opus) | 74 | 17, 42, 3, 12 | −0.131% | 50 of 74 |
| b (Haiku) | 107 | 10, 60, 4, 33 | −0.075% | 65 of 81 |
| Codex solo | 280 | 4, 7, 4, 265 | −0.009% | 167 of 273 |
| Codex reader | 251 | 0, 0, 0, 251 | 0 | 145 of 243 |

- Both Claude agents bought the first leg of the 5 December fall and lost about $600 each on that campaign. Over the same days the ungated regime rule on their pool lost about 5%.
- The Codex agents have asked for about 500 model calls since 26 November to say "stay out".
- Agent a stopped twice on a safety check and waited for the owner: 3.2 days from 1 December (its filled range lost about 4 points meanwhile) and 7 hours on 4 December.
- No forward agent result is written in the research log, and the cost of a look is not recorded.

**F10. Operations: what would have hurt a live run.**

- **The hourly scoring stops every paper run, and for longer each day.** `refresh.sh` scores every decision of the Claude panel again each hour while holding the store's lock. The median pause was 7 minutes on 28 November and 17 on 7 December; the longest, 27 minutes on 8 December, was the Codex panel's daily scoring. A live run would be blind for those minutes of every hour.
- **Heat.** The CPU sits at 79 to 100 °C nearly idle. The Codex runner put off 115 looks for it since 26 November.
- **The Codex runner's daily scoring** outran its 22-minute limit on 8 December and was recorded as failed; fixed the same day (pull request 67).
- **Paper mode** skipped blocks when started before its window opened; fixed on 3 December (pull request 63).
- **Disk.** 433 GB free on the node, falling about 2 GB a day; the Codex runner stops scheduling below 150 GB, which is about four months away.

**F11. The cards and files describe rules that do not run.**

- "Next to the price" in the frozen dip and regime files, in R5's card and in several entries of the log: every one of those runs uses the zone placement, and the two differ by 28 to 86 points.
- The zone placement itself is described loosely, in this month's entries too: with the default lookbacks it takes the range crossed most over 90 days among those crossed within the last 7. Only the band files set a day and a week.
- The engine's opening comment and `docs/DESIGN.md` say nothing is decided and filled on the same information (F7).
- R1's card describes falls of 3% to 5%, a regime gate and holds of one to seven days; its forward file has 4% and 5%, no gate, and 7 or 14 days. The card's bet is "direction, fees second"; S3 measured the opposite.
- R18's pipeline row says "out when price leaves the band" and "+41% at today's gas in every period"; the file exits on a 6% loss or 14 days, and the periods were +15.5%, +18.1% and +7.7%. Its card says "a campaign every one to two weeks"; the corner made 34 in 44 months.
- "S3 passed" on R1's and R18's cards and in `CLAUDE.md`, against two of three bars in the log.
- "Forward since 1 November" for files committed on 27 November.
- "The one family that held up out of sample" (`docs/PLAN.md`, `docs/PIPELINE.md`), written before its 38-month walk-forward failed.
- S1 is specified at $2,000 and $6,000, at each block's gas, from May 2025; every screen ran at $2,000, at 0.9 gwei, from April 2023.

**F12. Findings the log never reconciled.**

- "Every stop did worse than no stop" (round 2), stops made 78% of the ungated regime losses, and R1's stops cost 11 to 12 points a run. Yet every forward rule has a stop, and no run of R1 or R18 without one exists.
- Next to the price lost in every R1 run, but in E7 next-to-price ranges entered after a 3% fall, with no stop and a 30-day roll, ended above zero in five of six cells on the same 0.3% pools (+2% to +44%). Placement and the stop were never varied together.

### 4. Action plan

Eighteen actions over three horizons. Nothing here changes a frozen forward file.

**Now: keep the forward evidence clean and the node dependable** (a week; no decision needed beyond the owner's yes where marked)

| | Action | Why | Done when |
| --- | --- | --- | --- |
| 1 | Make the hourly scoring stop pausing the paper runs: score only decisions not yet scored over a complete horizon, or read the store without its lock | F10: the pause grows a minute a day and would blind a live run | The paper runs' longest hourly pause is under two minutes for a week |
| 2 | Install the ladder's nightly job on the node (the owner's crontab, the runbook's line) and load its standings | F6: no standings exist; this audit ran the ladder by hand | `standings` holds every forward run each morning |
| 3 | Correct the cards, the pipeline rows and `CLAUDE.md` where they differ from what runs, and add a card for the regime family | F11 | Each line of F11 is fixed or struck |
| 4 | Write down, before more forward days pass, when each forward family is dropped and what counts as a pass, as a family and not run by run | F6: without it any outcome can be read as a pass | The owner has agreed decisions 1 and 2 below |
| 5 | Fix the cooling (fan, dust, BIOS profile), or turn turbo off at start-up | F10 | The CPU stays under 80 °C at normal load |

**Next: settle the open questions with runs that cost nothing but laptop time** (two to four weeks)

| | Action | Why | Done when |
| --- | --- | --- | --- |
| 6 | The scorecard (the pipeline's build B1) for the two frozen settings from runs that exist: fees against direction, the hedged result, each block's gas, $6,000, holding ETH and half of each, the worst campaign, the three best campaigns' share | F4, F5, F8: says whether R18's corner and R1 earn fees or a bet, and what $6,000 does | One table per family in the research log |
| 7 | The stop, studied on R1 and R18: no stop, 8%, 12%, and the stop with swaps routed | F5, F12: the stop is the largest single cost and was never tested against its absence | A verdict on whether the stop stays, in sample and by period |
| 8 | Random-entry twins for the forward settings that have none (1,200 ticks, 14 days; R18 on the 1% and WBTC pools), and as many twins as settings tried | F2: the strict bar was never applied | Each forward family has its strict twin result |
| 9 | The gas cap in the engine (the pipeline's build B4), then R8 on R1 | The cap will apply live and is not in the backtests; R1 enters when gas spikes | Backtests and paper runs wait above the cap as live would |
| 10 | A joint view of the forward families: one equity line for all of them at the ladder's shares, its drawdown, and the ladder treating runs of one bet as one candidate | F1 | The ladder's plan cannot give one bet more than one share |
| 11 | Define S2 for a single frozen setting, and keep a holdout from now on: no new family is screened on days after 30 November 2026 | F3 | The pipeline's table says so, and the next screen follows it |
| 12 | Make the engine able to fill an action after the events of its due block, and rerun the frozen settings and the forward files with fills 1, 2 and 12 blocks late | F7: today's fill is the decision price, and the latency test does not move it | R1's and R18's results with honest fills, by period; the design and the engine's comment say what the fill is |
| 13 | R3 against lending, and lending as the benchmark of every dollar family | F8: one missing series | The lending rate over the same 44 months is in the store or the log |

**Later: new evidence, and the path to a first real position** (one to three months)

| | Action | Why |
| --- | --- | --- |
| 14 | The study of every closed position since 2023 (the pipeline's C1, which needs its build B7) | The one source of ideas not mined from our own grids on the same price path |
| 15 | R14, R1's range placed before the fall | It answers R1's known weakness, entering when everyone else does |
| 16 | The executor's exits: bound the swap by the pool price when it is sent, try a refused exit again, send a close as one batch, wire the three unwired checks, and show on a fork an exit with the price moving 2% between decision and send; set the gas units from a Safe open and close on the fork | F7: as built it would not sell in a fall |
| 17 | A dust-size trial of the pipes (M7), labelled a cost and outside the ladder, if the owner chooses it | F7: fills, latency and reverts are only measured with real transactions |
| 18 | The agents on one runner with a fresh call a look and its cost recorded (B8), or paused until there is a budget | F9: the stalls, and no cost figure |

**Not worth the effort now**, each for a reason already in the log: R7 (the ETH side failed three times), R12 and R16 (E7 ran those widths and nothing went forward), R9, R10 and R17 (built on around-price ranges, which lost everywhere), R11 (copies an edge measured at about zero), R15 (one depeg in the store), the adaptive patience decision (twelve calibrations lost of twelve), and the agent candidates A1 to A8 before a budget exists.

**Before any real money**, all of these:

1. A family, counted as a family, has passed the forward gates the owner set in advance (action 4).
2. Its strict twin result and its scorecard exist (actions 6 and 8), and its result survives fills two and twelve blocks late (action 12).
3. The executor has sold in a falling market on a fork and tried a refused exit again (action 16).
4. Paper mode has passed M2, and the paper runs have gone two weeks with no pause over two minutes (action 1).
5. The node has gone two weeks without a late agent, a failed job or a heat deferral (action 5).

### Decisions for the owner

| | Decision | A proposal to accept or change |
| --- | --- | --- |
| 1 | The forward gates | By family, not by run: 90 days and 10 campaigns; above cash and above the median of its random twins over the same days; drawdown within twice the rule's own stop |
| 2 | When a forward family is dropped | Below −15% at any time; or below zero after 10 campaigns; or fewer than 5 campaigns after six months, in which case it is parked as untestable at this pace. On the window of 2021 to 2023 that no run had read, band farming and the regime family failed the registered read and were proposed for dropping, and the owner kept both forward the same day; the dip buyer held thinly (`docs/RESEARCH.md`, 15 December 2026) |
| 3 | The Codex panel | End it or leave it: `reader` has made no entry in 251 looks |
| 4 | The Claude panel | Leave it forward as it is, or pause it until the runner (action 18) exists |
| 5 | A monthly budget for model calls | Needed before action 18 and before any agent bench |
| 6 | The Codex runner's heat limit | 80 °C as now, or 95 °C until the cooling is fixed. On 15 December 2026, with turbo on, the board peaked at 99 to 100 °C in five-minute stretches with no extra job running, and both Codex agents were 7 to 10 hours late, put off for heat since 11:03 UTC. The owner switched turbo off at about 20:13 UTC and the sensors read 69 to 77 °C within half an hour; the setting is lost at a restart. After that the runner's looks were still put off, by its load limit of 4 and by the live store's lock, which the six paper sessions hold in turn |
| 7 | A dust trial of the pipes (action 17) before any candidate passes | The plan leaves it open; F7 is the case for it, after action 16 |
| 8 | Whether idle dollars may sit in a lending market | It would enter the Safe's roles policy; it changes the benchmark and R1's economics. Counted in sample on 14 December 2026: R1 is in a pool 6% to 9% of the time, and with the rest lent it made +29.1% at $2,000 with no stop against +17.7% for lending alone, and +19.3% with its 5% stop (`docs/RESEARCH.md`, 14 December 2026). Built as a count on 16 December (`lpbot select scorecard --lend`, with Aave's index day by day and lending's own gas): +30.1% and +20.0% against +17.6%; on 2021 to 2023 at today's gas +3.8% and +2.5% against +3.0%, and at the gas of the time one supply cost 12% of $2,000, so lending at high gas needs a rule for when to supply (`docs/RESEARCH.md`, 16 December 2026). The count moves nothing; lending for real is still this decision |
| 9 | Disk: when to prune the archive | About four months of room at today's pace |
| 10 | The stop on a forward rule | None, wider, or the 5% and 6% the files have. In sample no stop made 12 points more on R1 at twice the drawdown; on 4 December a stop sold 6% down at best and 11% to 12% down at a live delay (`docs/RESEARCH.md`, 8 December 2026, later). Priced again on 9 December with the Safe's gas, the gas paid, the files' entries and fills a block late (`docs/RESEARCH.md`, 9 December 2026, later): on R1 no stop +14.9%, 5% +5.6%, 8% +7.2%, 12% +9.1% at $2,000, no stop ahead in every period and setting at twice the drawdown, and a wider stop worse than either choice; on R18 a stop wider than 6% is worse on every count, and between 6% and none the sign turns with the period. Out of sample, in the fall of 2021 to 2023 (`docs/RESEARCH.md`, 15 December 2026): no stop made R1 1.2 points more on average (+2.0% against +0.8%), with the worst run at −38.5% against −18.2% and the worst drawdown at 57% against 32%. At the gas of the time there (run on 16 December) the stop cost far more: R1 made −4.9% with none and −12.1% with it at $2,000, −3.0% and −17.5% at $6,000, a stopped campaign losing 7.6% of its position, 3.1 points of it gas. A stop pays the gas of the hour it sells in, so its price rises with gas |
| 11 | The executor's exit tolerance and retries (pull request 71) | As built: 0.3% under the pool's price when sent, tried again at every step with no backoff. In a backtest or a paper run nothing bounded the gas an exit pays: in the backtests of 9 December a stop paid 8% to 24% of a $6,000 position on 5 August and 13 April 2024, at 200 to 550 gwei. The live trader does bound it (corrected on 9 December: this row said nothing did): an exit is sent only while the base fee is under five times `--max-gas-gwei`, 150 gwei unless given, and is put off and tried again at every step above it, with no longest wait. Built and measured the same day (`exit.max_gas_pct`, off unless set; `docs/RESEARCH.md`, 9 December 2026, last): a campaign's own exits wait while ending it would cost more than a share of what went in. In sample a 2% bound was never worse than none on R1 and worse in one pair of 64 on R18, and most of its gain is those two days; a 1% bound sat through the fall of 2 to 3 February 2025 for eleven hours and turned a stop at 6.5% into one at 16.3%. A longest wait was built and measured on 11 December (`exit.max_gas_wait`, `exit.max_gas_gwei` for the trader's cap in a backtest, `lpbot live --exit-gas-wait`, all off unless set; `docs/RESEARCH.md`, 11 December 2026). No length did well on all three days that decide it: a wait of 15 minutes or an hour sent the stop of 13 April 2024 out inside the spike, 22% to 36% lost against 9.4% with the 2% bound and no wait; under the 1% bound four hours sold the bottom of 3 February 2025 at 15% in gas; four hours changed no run under the 2% and 5% bounds or under the cap. The base fee was at or over 150 gwei for 44 hours in 44 months, half its stretches over in two blocks and one longer than four hours (5 May 2023). To decide: whether a forward rule carries a bound and at what share; whether the live trader gets a longest wait (four hours behind the cap is what the history supports, as a backstop); and whether an exit that has waited may pay any gas price, since nothing caps it after the wait |
| 12 | Whether families and their joint line go on the ladder dashboard | It needs new columns on `standings` or a table |

### Where the action plan stood that evening

| | Action | State |
| --- | --- | --- |
| 1 | The scoring pause | Built (pull request 72) and on the node since 8 December 2026, 09:52 UTC. At the first scoring there (10:17, a full pass of 368 scores after the rebuild, 17 minutes) the store's lock was held 1.7 and 2.3 seconds, and no paper run stopped for longer than its usual 68 seconds between log lines. On the laptop an hourly pass replayed 22 of 364 scores. The next hourly pass on the node (11:17) took 3 minutes, replayed 10 of 152 and 12 of 216 scores, and held the lock 3.5 and 8.9 seconds |
| 2 | The ladder's nightly job | In the node's crontab since 8 December 2026 (05:13 UTC, on `selection/ladder.proposed.yml`). Run by hand there that morning: the six twin files and the ladder in 3 minutes 21 seconds, 60 rows into `standings`, nothing passed |
| 3 | The cards and plans | Done (pull request 69) |
| 4 | Passing and dropping forward | Proposed in the pipeline (pull request 69) and in `selection/ladder.proposed.yml` (pull request 70). The owner sets the numbers |
| 5 | The cooling | `deploy/host/lpbot-no-turbo.service` is written (pull request 69); the owner installs it. The fan needs a look in person |
| 6 | The scorecard | Done. The runs and the tables are in the research log, and `lpbot select scorecard <family>` (the pipeline's build B1) prints them from the stored runs: on R1 and R18 it gives the log's lines to the tenth. Its periods are read off the equity line, so they differ a little from the log's, which dated a campaign's result at its close (noted there) |
| 7 | The stop | Done: `docs/RESEARCH.md`, 8 December 2026, later. Priced again with the Safe's gas, the gas paid and fills a transaction could get on 9 December 2026 (`r1stopsafe-*`, `r18stopsafe-*`, 864 runs): the trade is the same, 9 to 12 points of 44 months on R1 for half the drawdown. A bound on what an exit pays in gas was built and measured after it (`exit.max_gas_pct`; `r1exitgas-*`, `r18exitgas-*`, 960 runs; `docs/RESEARCH.md`, 9 December 2026, last) |
| 8 | The twins | Done for every forward setting of R1 and for R18 on all its pools, R18 against 138 random sets (none reached it; the best came within three points). The forward twin files the ladder's `beat_twins` gate needs are written and the nightly job replays them (pull request 70) |
| 9 | The gas cap | Built (`entry.max_gas_gwei`, pull request 73) and screened on R1 (R8) |
| 10 | The joint view and bets | Built (pull request 70) |
| 11 | S2 for one setting, and the holdout | Proposed in the pipeline (pull request 69) |
| 12 | Honest fills | Built (`sim.fill: block_end`, pull request 73) and run on both candidates and on the forward days |
| 13 | Lending | Done: Aave v3 read from the node's archive. R3 is dropped against it |
| 14 | The study of every closed position | Done. `lpbot position-outcomes` is built (pull request 76) and ran on the node on 8 December 2026 in 30 minutes: 467,622 positions emptied since January 2023, every one adding up to the unit. The study is in the research log. Held an hour or more on the volatile pools, positions earned 1.02% in fees and ended 0.15% behind holding, 0.6% behind at our size, before gas; no kind of position is ahead in both halves of the history, and the providers ahead in the first half were not ahead in the second. It gave no S0 card, and the pipeline's C4 is dropped as written |
| 15 | R14 | Done: the placement is built (`entry.min_gap_ticks`) and R14 failed S1 the same day, at both gas prices on both pools |
| 16 | The executor's exits | Built (pull request 71). All ten fork tests pass on a fork of mainnet, four of them through a Safe with the roles module. A round trip through the Safe used 1.64 million gas against the 930,000 the engine charges. On 9 December 2026 it was measured again transaction by transaction, and new scoring files charge it (780,000 to open, 425,000 to close, 455,000 for a swap; the base config keeps its figures, which the forward runs' identity hangs on). R1 and R18 rescored: at 0.9 gwei and $2,000, +17.8% from +19.4% and +38.1% from +41.3%; at the gas paid, +6.1% from +7.9% and +12.0% from +15.3% (`docs/RESEARCH.md`, 9 December 2026) |
| 17 | A dust trial | The owner's |
| 18 | One runner for every agent | Not started. It needs decision 5, the budget |

Also from that day: `lpbot explain` (pull request 73) and the first decision review written from it (`docs/DECISIONS.md`).

**Sources.** Forward results: `runs/paper/*`, `runs/panel-forward`, `runs/codex-panel-forward` on the node, 8 December 2026, 05:40 UTC. Steps of the 4 December exits: `data/paper/forward-regime-usdc/*.steps.jsonl`. Minute bars and the crash's swaps: `live_pool_series`, `live_swaps`. R1's campaigns: `runs/r1place` (`experiments/r1place-*.yml`). Operations: `logs/paper-forward-*.log`, `logs/agent-refresh.log`, `journalctl --user -u codex-panel`. The ladder: `lpbot select ladder` on `selection/ladder.example.yml`'s gates over those results.
