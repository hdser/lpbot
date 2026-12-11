# Decision reviews

What each strategy decided, why, and what that teaches. Two kinds of decision are reviewed: the ones made when a rule was designed (why 600 ticks, why a stop), and the ones the rule or the agent then made in the market (why it entered on that day and left on that one). Newest first.

## 8 December 2026: the first review

**Sources.** The cards and the research log for the design decisions. For the market decisions: the forward runs' `campaigns` tables and journals on the node, the pool's minute bars and swaps, each agent's decisions, reasoning log and scores (`data/agent/<panel>/<name>.jsonl`, `.log.jsonl`, `.eval.jsonl`), and `lpbot explain`, which replays one run and says at every look what stopped an entry. Figures are to 8 December 2026, 05:40 UTC, in each run's dollar token.

### 1. How the rules came to be: each design decision and what we know now

All three forward rule families are the same strategy, `zone_round_trip`, with different settings. Each setting was a decision.

| Decision | Why it was taken | What we know now |
| --- | --- | --- |
| One-sided, in dollars, below the price | Ranges around the price lost in every configuration (−34% and −32% on average, round 2), and moving them back made it worse. A dollar range below the price holds no ETH until price falls into it | Still holds. But it makes every rule the same bet: it buys ETH as it falls. Counted in ETH the mirror image failed three times |
| Enter only after a fast fall (3% to 5% in four hours) | Round 2: of every way in, only entering after a fast move ended near or above its benchmark. A person trading by hand waits for a move | The weakest decision. The four settings it rests on were the best of 96, and three of the four were below zero in their second half. Against random entries the signal adds about 12 points over 44 months, and one random set in ten does as well |
| Enter after the fall, not before it (R14, tried on 8 December) | Never decided: every rule waited for the fall because round 2 found it. R14 asked whether a range left 3% to 5% below the price beforehand would do better | It does far worse. The same range with no trigger lost at both gas prices on both pools (`s1-r14-*`). The trigger is what R1 has; the position below the price is not |
| Which fall: 3%, 4% or 5% | Swept, never chosen on a principle. The regime files froze 3%, the dip files 4% and 5% | Last week it decided everything: 3% entered the evening before the crash and lost 6% to 7%, 4% did not and later made 11.8%. Nothing in 44 months says which is right |
| 600 ticks wide | "Wider, slower and left alone was better throughout". At S3, 300 ticks lost after a 4% fall | Holds in sample. 1,200 ticks trades 5 to 12 times in 44 months, too rarely to judge |
| Where the range goes: the range crossed most over 90 days among those crossed within 7 | Not a decision. It is the engine's default, and the cards said "next to the price" until 4 December | The most important setting of all, found by accident: right next to the price, R1 loses in all 16 runs (−30% and −35%). The default makes the rule buy only where price has recently traded, so it skips falls to new lows |
| Left in place once placed | Round 4: 57% to 65% of campaigns that followed the price ended by being moved, each move paying gas and realising a loss | Holds. Forward, the band run that follows the price paid $6.84 to move an empty range once |
| Out on the first round trip | Round 4: what a person does, take the fees and the dollars back | Holds in sample: round trips average +4.5% a campaign, the best outcome there is |
| A hold limit of 3, 7 or 14 days | Short horizons were churn; at S3 longer holds did better | Holds in sample. The limit also bounds a campaign without a stop: the worst such campaign in 44 months lost 7.9% |
| A stop at 5% (6% for band farming) | A risk limit. Round 2 had already found "every stop did worse than no stop" at 1% to 3% | It costs more than it saves in sample: without it R1 makes +28% and +35% against +17% and +22%, in every period, at twice the drawdown (15% on average, 30% at worst). It realises 6.3% on average, not 5%. Its fills are simulated at the decision price, so the truth is worse still (`docs/AUDIT.md`, F7) |
| A day's wait after each campaign | Round 4: entering the same move again cost six points | Holds |
| A long-timeframe gate (the regime family) | Round 5: the long timeframe decides whether to trade | The order of gates held on unchosen months by a point or two. Choosing a gate month by month failed over 38 months. Forward, five of six gates never traded |
| No gate (R1) | At S1 choosing a gate did not beat the family's average | Holds: a gate adds a choice and no result |
| Three sideways days as the gate (band farming) | The owner's observation of a week in which a hand-placed range would have earned 7% | The family lost under every gate. One corner of 137 settings made +41% at a gas price its history never had, +15% at the gas paid |
| The 0.3% pools only (R1) | R1 lost on the 0.05% pools at S3 | Unexplained. The same rule on the same ETH price differs by 8 to 35 points between pools, as much as the edge claimed |
| $2,000 a run, gas at 0.9 gwei | The owner's capital and today's gas | No run at $6,000 or at each block's gas existed before this audit; R18's result falls from +41% to +15% at the gas paid |
| Forward before the gates were passed | R18 and R1 went forward at the owner's word; the regime family before its long walk-forward | It cost nothing but the meaning of "passed". Forward days are the only clean evidence, and they started sooner |

### 2. What the rules decided in the market

Every line here is from `lpbot explain <experiment> --run <n>` on the forward files, with the store brought to 8 December. A rule looks every five minutes while it holds nothing (every hour for band farming), and the first condition that fails stops the entry.

**The regime family** (`forward-regime-usdc`, run 0: USDC/WETH 0.05%, no gate, $10,000; 1 November to 8 December).

| Entered | What it saw | Range | How it ended | Result |
| --- | --- | --- | --- | --- |
| 23 November, 18:02 | ETH 3.79% down in four hours, at $1,745 | $1,607 to $1,706 | The three-day hold | +$254, fees $260 |
| 27 November, 18:04 | 3.20% down, at $1,668 | $1,559 to $1,656 | The three-day hold | +$113, fees $125 |
| 3 December, 20:09 | 3.28% down, at $1,575 | $1,469 to $1,559 | The stop, 4 December 22:47: decided at $1,397 with the campaign 5.88% down against a stop of 5%, filled at that same price, its swap 0.11% under it | −$623, fees $191 |
| 7 December, 13:15 | 3.74% down, at $1,457 | $1,342 to $1,425 | Open | +$1 |

- **Of 8,057 looks while flat, 6,808 had no 3% fall, 836 were inside the day's wait, and 413 had the fall and no range to enter.** Those 413 fall on twelve days between 5 and 21 November, as ETH slid from $2,250 to $1,650 through one new low after another, and on 3 December: no range below the price had been crossed within seven days. The placement, not a gate, kept the family out of the whole slide.
- **One pool found a range where its twin did not.** On 5 November at 15:00 WETH/USDT 0.05% entered $2,169 to $2,303 and made +$87; on USDC/WETH 0.05% the candidates that hour had not been crossed within seven days.
- **The gates never chose.** In the runs with a gate that needs a rising, sideways or high month, the 3% fall was there at 593 looks and the gate refused every one. The "down on the month" gate allowed every one.
- **The stop was seen already past its level.** The block that took the campaign through 5% ended at 5.88%: the price fell from above $1,410 to $1,397 inside it.

**Band farming** (`forward-band-usdc`, run 0: USDC/WETH 0.05%, moved after the price, $2,000; 2 to 8 December).

| When | What it decided | Why |
| --- | --- | --- |
| 3 December, 06:08 to 14:09 | No entry at 9 hourly looks | The sideways check: over three days price had gone 0.22 to 0.41 straight, with at most 0.20 allowed |
| 3 December, 15:09 | Entered $1,469 to $1,559, at $1,571 | 0.17 straight over three days; the range crossed 0.29 times a day over the week; gas 5 gwei |
| 4 December, 22:47 | Stopped | Decided at $1,397 with the campaign 6.03% down against a stop of 6%, filled at that price: −$127 on $1,996, fees $37, gas $10 |
| 5 December, 22:47 to 6 December, 08:49 | No entry at 11 looks, after the day's wait | The sideways check again, 0.21 to 0.43 |
| 6 December, 09:49 | Entered $1,264 to $1,342, at $1,399 | 0.19 straight; the range crossed 1.71 times a day over the week |
| 6 December, 12:49 | Withdrew | Price was 7.36% from its range, and it stays within 6.18%: gas of $0.57 for nothing |
| Since | No entry | No range crossed within a day |

- **"Sideways" is not "calm".** The check passed at 15:09 on 3 December, nine hours after ETH had fallen 5% to 8% within four hours, because price was back near where it stood three days before. It measures how straight the path was, not how violent.
- **It stood in the same range as the regime family,** $1,469 to $1,559, and was stopped in the same block.
- **On the 1% pool** (run 2) it entered on 6 December with $765 of its $2,000, held to that by the cap on its share of the range's liquidity, and has earned nothing.

**The dip buyer** (`forward-dip-usdc`, run 0: USDC/WETH 0.3%, a 4% fall, 600 ticks, 7 days, $2,000; 1 to 8 December).

| When | What it decided | Why |
| --- | --- | --- |
| To 3 December, 05:51 | No entry | The fall over four hours came no nearer than 3.39% |
| 3 December, 05:56 to 13:00 | No entry at 48 looks, in between looks where the fall was just under 4% | The fall was there, and no range below the price had been crossed within seven days: ETH was at new lows |
| 3 December, 13:05 to 4 December, 22:44 | No entry | The fall came no nearer than 3.94% |
| 4 December, 22:49 to 23:19 | No entry at 7 looks | After the crash, new lows again: no range crossed |
| 4 December, 23:24 to 5 December, 00:33 | An entry decided at 14 looks and not made | Too small for its gas: $1,987 to put in, against the $2,639 that 100 times its gas asked |
| 5 December, 00:41 | Entered $1,303 to $1,383, at $1,409 | 8.90% down in four hours; the range had been crossed once, by the crash two hours before; gas had eased to 12.8 gwei |
| 6 December, 03:11 | Left on the round trip | +$236 on $1,992, fees $245 |

- **Its one trade needed three things at once:** a 4% fall, a range the crash itself had just crossed on that pool, and gas low enough for $2,000.
- **On WETH/USDT 0.3% the second was missing.** From 22:45 to 02:47 its candidates had not been crossed within seven days on that pool; by 02:53 the fall over four hours was under 4%. Same ETH, same rule, no trade.

### 3. What the agents decided

The four agents trade USDC/WETH 0.05% with $10,000 each since 25 November. Each decision is one of enter, hold, exit or stay out, with a note, a reasoning, a band it expects price to stay in until its next look, and the time of that next look. Each is scored afterwards against the alternatives it did not take.

| Agent | Decisions | Result | Where the result came from, as edge over cash summed over its decisions |
| --- | --- | --- | --- |
| a (Opus) | 74 | −10.25% | Holding a resting dollar bid −5.5 points; entering or moving a bid −4.2; holding in range −1.8; exits 0 |
| b (Haiku) | 107 | −8.93% | Holding a range that had filled with ETH −5.7 points; holding in range −4.4; entries +0.9; holding a resting bid +1.3 |
| Codex solo | 280 | −2.51% | Four entries in the first two days, each closed at a loss within six hours; then 258 looks staying out |
| Codex reader | 251 | 0% | Never entered |

- **Both Claude agents wrote themselves the same exit rule in their first days:** leave when the range has filled with ETH and price breaks about 3% lower on rising volume. It is a sound rule and they kept it. It fired three times for a and four for b, and each time one look late: on 27 November at −3.4% and −3.8%, on 5 December at −5.9% and −6.0%. The rule says 3%; the looks are two to four hours apart, and ETH fell 4% to 8% between two of them.
- **Their losses came between looks, not at them.** The five largest falls between two looks were 17%, 16%, 15%, 10% and 5% for a, and 17%, 13%, 13%, 7% and 7% for b. A dollar bid resting below the price is filled by exactly those falls. Agent a at 11:35 on 5 December: "A swing through the bid earned 0.87 percent in fees and left it all USDC again, so I hold". Two hours later the bid had filled and price was 6% below it.
- **Twice they sold near the low.** On 27 November at 15:00 both closed with price, by their own look, "still at its low". On 5 December both closed at about $1,287, 40 to 55 minutes after the day's low of $1,194; a day later ETH was at $1,413, 10% higher. Agent b said so as it did it: "A fall this fast often retraces part of the move, so I may be selling near a local low".
- **Once the rule saved one of them.** Agent b closed at 21:48 on 4 December, at −0.7%, 58 minutes before the crash. Agent a was not looking: its session had stopped on a safety check.
- **The two are one opinion.** Their worst decisions are the same looks (27 November 12:00, 5 December 11:35 and 11:51), and their notes read alike. Agent b reads a's records.
- **The Codex agents found a reason to stay out at every look.** In a fall: "within a broader downtrend". In a rise: "the rebound trades on subdued volume". More than 500 looks, no entry since 26 November. Staying out cannot be wrong against cash, so their scores say nothing.
- **Their expected bands are honest.** Agent a states 65% confidence on average and its band held 68% of the time; b states 61% and held 80%; the Codex agents state 73% and held 61%. A band that holds two times in three does not protect against the third.
- **Entries were not the problem.** Agent b's ten entries sum to +0.9 points over cash, and a's four entries from flat to +0.3.

### 4. What it teaches

| | Lesson | Evidence | What follows |
| --- | --- | --- | --- |
| L1 | One setting on one day decides a month, and a single trade hangs on knife-edges. A forward week proves nothing about a setting, for or against | The 3% and 4% triggers on 3 December. The dip run's +11.8% is one campaign that needed a range crossed two hours before and gas to ease; on the twin pool the same rule made no trade | Judge families over many campaigns, by rules written in advance (`docs/AUDIT.md`, action 4). Do not tune the trigger on last week |
| L2 | The placement is the rule. "Buy where price has recently traded" kept the regime family out of November's whole slide, and R1 out of the first leg of the crash and in for the second | `r1place-*`: zone +17% and +22%, next to the price −30% and −35%. Forward: 413 looks with the fall and no range between 5 November and 3 December | The placement goes on every card and is swept on purpose in every new family. `lpbot explain` shows it look by look |
| L3 | The families do not diversify each other, not even in where they stand. The zone placement gives every rule on a pool the same range | Regime and band farming both held $1,469 to $1,559 on 4 December and were stopped within two blocks | The ladder counts them as one bet (action 10). A second bet has to differ in what it holds, not in when it enters |
| L4 | The stop is insurance, not edge, and it is dearer than its number. In sample it costs 11 to 13 points over 44 months and halves the drawdown; it realises 6% to 7%; live it would be worse | The stop study (`r1stop-*`). On 4 December the stops were first seen at 5.88% and 6.03% down, already past their levels, and filled at that price (`docs/AUDIT.md`, F7). With the Safe's gas at the gas paid (`r1stopsafe-*`, 9 December) it costs 9 to 12 points, a stopped campaign pays three times the gas of any other, and a wider stop sold lower: on 10 October 2025 the 5%, 8% and 12% stops realised 6.9%, 9.3% and 14.6% on a campaign the hold limit ended 5.4% down. A stop that waits for cheaper gas (`exit.max_gas_pct`, `r1exitgas-*`, 9 December) saved 5 to 7 points of gas on the two dear days and, at a bound too tight, sat eleven hours through a fall for nothing: a wait with no longest wait is a second bet on the bounce. A longest wait (`exit.max_gas_wait`, `r1exitwait-*`, 11 December) ends that bet at a set time, not at a good one: 15 minutes and an hour sent a stop out inside a gas spike at twice the loss, four hours under a 1% bound sold a bottom, and four hours behind a 2% or 5% bound or the trader's 150 gwei cap never acted | Decide the stop as the owner's risk limit, sized on honest fills (action 12), not as a setting to optimise. Prefer the hold limit and the size of the position as the first bounds on loss |
| L5 | The fees are earned in violent markets, and that is also where the losses are | The dip campaign earned 12% in 26 hours inside a crash; the regime family's best campaign was in range 64 of 72 hours; positions placed since 6 December have earned nothing | Expect long flat stretches. A result needs the violent days in its sample, and the forward gates need enough campaigns to contain some |
| L6 | An agent that looks every few hours cannot stop a loss. Its judgement was reasonable at each look; the damage was done in between | Section 3: the falls between looks, the exit rule firing one look late three times | An agent's exit must be an order the engine holds between looks (a stop or a "leave if filled and x% lower" attached at entry), or the agent must be woken by the event. Until then an agent is slower than a rule at the one thing that mattered |
| L7 | Selling after a fast fall sold near the low, for the rules' stops and the agents' exits alike | 27 November, 4 and 5 December: ETH was 3% to 10% higher within a day of each | The same as L4. An exit that waits for a bounce inside the hold limit did better in sample; neither is proven for a fall that does not bounce |
| L8 | Agents that read each other are not independent | Agents a and b | A panel needs agents that cannot read each other before their decision, or it is one sample |
| L9 | "Stay out" with a fresh reason each look costs calls and teaches nothing | The Codex panel, more than 500 looks | A mandate must say what would make the agent enter, and a flat agent should look less often, not more |
| L10 | Operations decided results as much as judgement did | Agent a's three-day stall turned −1.5% into −5.6%; b's exit before the crash happened only because its session was awake | One runner for every agent, with a fresh call a look (action 18), before any agent result is read as skill |
| L11 | Defaults are decisions nobody took. The placement, the 90-day ranking and the fill price were all engine defaults that the cards described wrongly for weeks | `docs/AUDIT.md`, F7 and F11 | A card lists every setting the rule runs with, defaults included, taken from `lpbot plan --show-config`, not from memory |
| L12 | A one-sided range is a put that has been sold. Left in the market all the time it collects large fees and loses more: the round trip caps the gain at the fees, and nothing caps the loss | R14: fees of +163 points of the capital and −158 on price in 44 months; 12 campaigns won 3% each, 49 lost 3.2% on price each after their fees | Never run a range that is always in the market. A rule needs a reason to be there on that day, and its test is whether that reason beats the same range entered at random |
