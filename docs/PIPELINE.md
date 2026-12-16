# Strategy pipeline: many candidates, scored one way, out of sample and forward

Written on 1 December 2026 at the owner's request. `docs/PLAN.md` builds the road to real positions (milestones M1 to M9) and its evidence track (E1 to E10) tests ideas one at a time. This file turns the evidence track into a pipeline: a steady flow of strategy and agent candidates, each taken through the same stages, scored the same way, on history it was not chosen on and then forward, until a few earn a sleeve. `docs/DESIGN.md` stays the source of truth for what the bot does; `docs/RESEARCH.md` keeps what each run showed.

## Why

After several thousand runs on up to 44 months of real history, nothing has earned a reliable result out of sample (`docs/RESEARCH.md`). What is known:

- A one-sided range is a bet on direction that earns fees on the way. The trend moved results by 15 to 20 points, fees by a few.
- Before gas, fees beat what a range loses to price, by 2% to 7% over 44 months on the regime family: the edge exists and it is thin.
- At $10,000 and 2023's gas, trading often lost everything the fees made. The one family whose order of gates held up on months it was not chosen on (dollars below the price after ETH fell, only while the long trend is up) makes one to two points a year, from ETH's bounce, not fees; choosing its gate month by month failed over 38 months.
- Agents follow written mandates, but six days forward and single-run screens say nothing yet about skill.

So far the work has tested one idea at a time, mostly on ETH against dollars, at $10,000. The owner's capital is $2,000 to $6,000, several strategies should run at once, and ideas should come from outside sources and from what the chain shows, not only from our own guesses. That needs a pipeline.

## What changes with the owner's capital and today's gas

The owner will put $2,000 to $6,000 in, across all strategies. Gas, from the stored fee history (base fee plus the median tip of each block):

| Period | Median block | 90th percentile | 99th percentile |
| --- | --- | --- | --- |
| 2023 to mid-2024 | 22 to 26 gwei | 40 to 57 | 85 to 136 |
| mid-2024 to mid-2025 | 6 to 8 | 21 to 25 | 50 to 54 |
| Since about September 2025 | 0.12 to 0.15 | 0.9 | 5 |

A campaign that opens, closes and swaps once uses about 1,660,000 gas through the Safe and its roles module, where every call is a transaction of its own (measured on a fork on 8 and 9 December 2026: `docs/RESEARCH.md`, 9 December 2026). The base config charges 930,000, a plain account's figure, and every screen before 9 December 2026 ran with it. At ETH at $1,690, through the Safe:

| Gas | Cost of a campaign | Share of $2,000 | Of $4,000 | Of $6,000 |
| --- | --- | --- | --- | --- |
| 0.15 gwei (median now) | $0.42 | 0.02% | 0.01% | 0.01% |
| 0.9 gwei (90th percentile now) | $2.52 | 0.13% | 0.06% | 0.04% |
| 5 gwei (99th percentile now) | $14.03 | 0.70% | 0.35% | 0.23% |
| 25 gwei (median in 2023) | $70.14 | 3.51% | 1.75% | 1.17% |

What follows from it:

- **Today, on mainnet, $2,000 is enough** for a strategy that trades a few times a week, as long as it does not trade into the spikes. Gas killed 2023's runs; it does not kill today's.
- **History from before September 2025 carries a gas regime that is gone.** It still shows how prices moved. So every candidate is scored twice: with each block's gas as it was, and with the gas of today (below).
- **Strategies act when everyone else does.** The fast-move entries paid 9 to 62 gwei on average in 2025. The live trader already refuses entries above `risk.max_gas_gwei`; the backtest does not, and must (B4).
- **With several sleeves in $2,000 to $6,000**, each holds $500 to $2,000. That is fine at today's gas and makes size irrelevant to the pools: no candidate moves a price or fills a range alone.

## The pipeline

Every candidate, rule or agent, goes through the same stages. A stage's gate decides whether it goes on; most should stop at S1.

| Stage | What happens | Where | Gate to go on (proposed; the owner sets the numbers) |
| --- | --- | --- | --- |
| S0 Card | One card per idea: what it bets on, why it should earn (fees, direction, or a mispricing), its rule in figures, its source, its benchmark, and what would kill it. Written before any run | `strategies/<family>.md` | The rule can be written as settings of an existing strategy, or the code it needs is listed |
| S1 Screen | The family's grid, in sample, on every pool of its kind, at $2,000 and $6,000, gas at each block's price, May 2025 to November 2026. Read with the E6 columns (fees against price against gas) | Laptop, copy-on-write clones of the store | Beats its benchmark on at least half its pools; beats its random-entry twin (B2) on the median pool; at least 15 campaigns; worst drawdown under 10% |
| S2 Out of sample | `lpbot select walk-forward` from April 2023: each month trades the setting chosen on the months before it, three ways of choosing, chosen across pools. Twice: gas as it was, and today's gas (`costs.gas: fixed` at 0.9 gwei) | Laptop | Two of the three ways of choosing beat cash and the family's average setting, with today's gas, over at least 24 scored months |
| S3 Robustness | The chosen setting's neighbours (one step each way on every swept setting), three blocks of latency instead of one, the 99th percentile of today's gas, the same rule on pools it was not chosen on, and a bootstrap of its campaigns | Laptop | The neighbours keep the sign (a plateau, not a peak); the bootstrap's 10th percentile of the mean campaign is above zero; it still beats the best of its random-entry twins |
| S4 Forward | The file is frozen and runs as a paper run at the chain's head (`lpbot paper`, M2), with the same scoring | Node | The ladder's gates (`selection/ladder.yml`): days, campaigns, result over its benchmark, drawdown; for agents, also edge over cash a decision |
| S5 Real | The ladder proposes a share, the owner approves the plan, a sleeve trades it live and its forward twin keeps running beside it | Node, the owner's Safe | `docs/PLAN.md`, M7 to M9 |

Agents take a cheaper road to S2: a replay of weeks after the model's training cutoff is clean history for that model (`docs/DESIGN.md`, "Clean or not"), so an agent setup is screened on post-cutoff weeks first (A1) and only then given forward time, which takes months and costs a model call a look as well.

## How every candidate is scored

The same scorecard for all, so candidates can be ranked against each other and not only against zero (B1): `lpbot select scorecard <family>` prints it from the stored runs (`docs/DESIGN.md`, "The scorecard, for any family").

- **Counted in token A or token B.** On any pool a candidate is counted in one of the pool's two tokens, the value token it names: dollars or ETH on USDC/WETH, ETH or BTC on WBTC/WETH. A family may be run counted in each. Dollars can size a run ($2,000 converted once at the start) and are reported beside the result; they never rank a candidate (the owner, 2 December 2026).
- **Benchmarks.** Holding the value token; for a dollar family, lending it (Aave v3 paid +19.2% on USDC from April 2023 to November 2026: `docs/RESEARCH.md`, 8 December 2026, later; `lpbot select scorecard --lend aave_v3` works it out over a card's own days from the stored index, and counts the family with its idle capital lent beside lending alone); holding the other token; holding half of each; and the candidate's random-entry twin: the same exits and the same number of entries, at random looks (B2). The twin answers whether the entry signal adds anything beyond being in the pool as often.
- **Where it came from.** Fees, price (direction and the rest, from `delta_hedge_pnl`), gas and swaps, per campaign and in total: the E6 split. A candidate that wins on direction is a bet on ETH and is labelled so.
- **Periods.** April 2023 to April 2025 (expensive gas, ETH from $1,800 to $4,000 and back), May 2025 to August 2025, September 2025 to November 2026 (today's gas), and forward. A result that appears in one period only is reported as that.
- **Capital.** $2,000 and $6,000. A candidate that needs more to beat its gas is out of range for this owner.
- **The Safe's gas.** From 9 December 2026 a new screen charges what a campaign uses through the Safe, in its file's `set` block: `costs.gas_units: { open: 780000, close: 425000, swap: 455000 }`. The base config's 450,000, 300,000 and 180,000 stay, since the forward runs' identity hangs on them; the scorecard says which a run was charged and never averages the two. A family screened before that date is rescored at the Safe's gas before it goes on (R1 and R18 were: `r1safe-*`, `r18safe-*`).
- **Out of sample only counts once.** Each family's card records every grid it ran and every setting it tried (the ledger). The more settings a family tried, the higher its bar: it must beat the best of as many random-entry twins as it tried settings, not the average one.
- **What "promising" means.** Passed S2 and S3 with today's gas, at $2,000, on more than one pool, with the E6 split saying where it earns.

### What the screens ran, a single setting, and the holdout (8 December 2026)

- **What ran.** The screens of 1 to 4 December 2026 ran at $2,000 only, with gas fixed at 0.9 gwei, from April 2023. No screen has run at $6,000 or at each block's gas, which S1 asks for (`docs/AUDIT.md`, F11). Until one has, a card's stage says which of the two it passed.
- **S2 for a single setting** (proposed; the owner sets it). A family that arrives with one setting, as R18's corner did, has no choice to walk forward. Its S2 is then this: the rule that picked the setting, written on the card before the grid is read (for example "the setting with the best worst pool"), is applied to the first two thirds of the screen's window, and what it picks there must beat cash and the family's average over the last third. If it picks a different setting there than on the whole window, both are reported and the family has not passed.
- **The holdout.** No screen, choice or robustness test reads a day after 30 November 2026. Those days are scored once for each family, by its frozen forward file, and the result goes on its card whatever it is.

### Passing and dropping forward (proposed 8 December 2026; the owner sets the numbers)

S4 is judged by family, not run by run (`docs/AUDIT.md`, F1 and F6). The ladder reads families from its file once that is built (`selection/ladder.proposed.yml`).

- **A family's result** is the equal-weight average of all its runs, counted from the day its files were frozen.
- **It passes** after 90 days and 10 distinct campaigns, with a result above cash and above the median of its random-entry twins over the same days, and a drawdown within twice its rule's own stop.
- **It is dropped** once its result is below −15%, or below zero after 10 campaigns. **It is parked** as untestable at this pace with fewer than 5 campaigns after 180 days.
- **Families of one bet share one allocation.** The three families forward today are one bet: dollars below the ETH price.
- A pass at S4 is necessary for S5 and not enough: `docs/AUDIT.md`, "Before any real money", lists the rest.

### A window no run has read: 10 November 2021 to 28 March 2023 (registered 14 December 2026)

Written and committed before the window's history was on the laptop and before any run on it.

- **Why.** Every screen since 1 December 2026 read April 2023 to November 2026, so no stored history was left untouched (`docs/AUDIT.md`, F3), and forward days come one at a time: at its pace the dip buyer needs over a year for five campaigns a run. The store has never held a day before 2023. The four ETH pools against dollars have traded since May 2021, and the node is an archive.
- **What is stored.** USDC/WETH and WETH/USDT at 0.05% and 0.3%, and each block's gas price, from 11 August 2021 (the first whole day after block 13,000,000: blocks before 5 August 2021 have no base fee), in a store of its own beside the node's (`lake-2021`). Trading starts 91 days into it, as the 2023 screens start 90 days into theirs.
- **The window.** 10 November 2021 to 28 March 2023, 504 days. Registered as ending on 31 March; changed on 15 December 2026, before any run, to the last day the store holds: the node ran too hot to store the last three days (the job gave way to the machine's own work for twelve hours), and three days of 507 are not worth another night's wait. ETH stood at its highest price ever on the first day and was about 60% lower on the last, with the falls of May, June and November 2022 between. Every forward family holds dollars below the ETH price and buys ETH as it falls: this is the market they are built worst for, and no period of 2023 to 2026 is like it.
- **What is scored: the frozen forward settings, and nothing else** (`experiments/oos21-*.yml`, 704 runs).
  - The dip buyer (R1), band farming (R18) and the regime family (R19), each with the sweep of its forward file, on the pools of that file that this store holds. Band farming's 1% and WBTC pools are left out.
  - Charged what real trading pays: the Safe's gas (780,000 to open, 425,000 to close, 455,000 for a swap), each action filled after the events of the block it lands in, one block late, with the entries the forward files let in (a gas multiple of 56).
  - Twice, as every candidate is: at today's gas (0.9 gwei) and at each block's gas as it was. R1 and R18 at $2,000 and $6,000; R19 at its file's $10,000.
  - With the file's stop and with none, since the stop is the owner's open decision 10 (`docs/AUDIT.md`).
  - Each family's random-entry twins, as its `forward-twins-*` file has them (5 seeds at 2 rates), at both gas prices.
- **Each family is scored once.** No setting is chosen on this window. A setting changed after reading it is in sample again, and so is any new family screened on it.
- **The read that decides,** per family: the average of its runs with the file's own stop, at today's gas, at $2,000 for R1 and R18 and $10,000 for R19.
  - It **holds** if that average is above zero (holding the dollars) and above the median of its twins, with at least 10 campaigns over its runs.
  - It **fails** if the average is below zero or below the twins' median, with at least 10 campaigns.
  - With fewer than 10 campaigns it says nothing.
- **Reported beside it and deciding nothing:** each block's gas at both capitals (at $2,000 and 2021's gas the multiple will let few entries in); the runs without the stop; each pool; the two halves (to 30 June 2022, and from 1 July 2022); the worst drawdown against twice the stop; lending the same dollars (Aave v2's supply income, read from the node's archive on 14 December 2026 before any run, from 10 November 2021 to the end of 31 March 2023: USDC +2.3%, +1.4% to 30 June 2022 and +0.8% after; USDT +3.8%, +1.8% and +2.1%); each family with its idle dollars lent, against lending alone (the campaigns' results, plus lending on the time no campaign is open, less lending's own gas taken as half each campaign's gas: `docs/RESEARCH.md`, 14 December 2026); holding ETH. For R19, its seven regimes each on their own, in the order its card claims for them: up on the month ahead of no gate, and down on the month last.
- **What follows from each result** (proposals; the owner decides).
  - A family that holds stays forward as it is. It is still not money: the forward gates and `docs/AUDIT.md`, "Before any real money", stand.
  - A family that fails has its card say so, and the proposal is to drop it from the forward track (decision 2). It is not rescued by a setting found on this window.
  - If all three fail, no rule of this kind has held on history it was not chosen on, in either direction of the market, and the next step is a different bet (`docs/AUDIT.md`, F1: the three are one bet), not a fourth variant of this one.
- **The result, 15 December 2026** (`docs/RESEARCH.md`, 15 December 2026). At today's gas with each file's own stop: the dip buyer +0.8% on 239 campaigns against −4.7% for the median of its twins, so it **holds**, thinly (8 of 16 runs above zero, the two pools 13 points apart, less than lending, a worst drawdown of 32%); band farming −15.5% against −7.6%, so it **fails**; the regime family −6.0% against −5.0%, so it **fails**. The owner kept both failing families forward the same day. Beside it, run on 16 December once the gas prices of 2021 to 2023 were stored (the base fee averaged 44 gwei over the window): at each block's gas all three lost with their stops, the dip buyer −12.1% at $2,000 and −17.5% at $6,000 on the 72 and 138 campaigns the gas multiple let in, none before April 2022; band farming −18.4% and −19.2%; the regime family −14.8% with no run above zero. Each was behind the median of its twins there too. It changes no verdict, as registered; it says the dip buyer's result is one about today's gas.
- **What it cannot say.** It is one path, as 2023 to 2026 is one path. The fees and the volume of 2021 and 2022 came from a market with gas at 30 to 150 gwei and other providers in the ranges (F4), so the run at today's gas prices a market that did not exist. A pass here is necessary and not enough.

## The candidates

### Rules that run on what the engine already does (experiment files only)

| | Family | What it bets on | Why try it | First test |
| --- | --- | --- | --- | --- |
| R1 | The dip buyer at the owner's size: dollars below the price after a 3% to 5% fall, only while the long trend is up | ETH's bounce in a rising market | The one family whose order of gates held up on unchosen months; at $2,000 and today's gas it can trade more often than at 2023's | Screened on 2 December 2026 (`s1-r1-dip-*`, `docs/RESEARCH.md`): on the 0.3% pools every gate made money (+7.4% and +10.4% on average, 26 of 30 runs above zero each), choosing a gate did not beat the average, and the fast fall beat its random-entry twins by about 12 points (2 of 20 random sets matched it). The 1% pools trade too rarely. At S3 on 2 December 2026 (`r1s3-*`, 258 runs): the neighbours kept the sign around widths of 600 to 1,200 ticks after a 4% to 5% fall, all 54 signal variants and 5 gwei stayed positive, routed swaps only helped, the bootstrap's 10th percentile was +5.4%; but 2 of 50 random sets matched it and it lost on the 0.05% pools. A 0.3%-pool rule. Forward on paper on the node from 2 December 2026 (`forward-dip-usdc`, `forward-dip-usdt`, 16 runs, window from 1 December). On 4 December 2026 (`r1place-*`): every R1 run had placed its range where price crossed most within the week (`entry.place: zone`, the default); right next to the price instead, all 16 runs of the forward region lost over 44 months. The placement is part of the rule |
| R2 | Its trend exit (`exit.trend_min_pct`), built and never swept | The same, with a way out when the trend turns | In the regime family's runs without a gate, the 5% stops made 78% of the losses | Dropped on 4 December 2026 (`s1-r2-trendexit-*`, 160 runs, `docs/RESEARCH.md`): on R1's forward region no exit at −5% to −20% over 30 or 7 days beat R1 itself, 15 of 16 lost to it; the exits cut the bounces R1 buys more than they saved from its stops |
| R3 | Stable pair: USDC/USDT 0.01% and 0.05%, a narrow range around the price, held; out beyond a band around the peg | Fees with almost no price risk | The pair barely moves, so the loss that sank every range around an ETH price is small here; never tested | Screened again on 2 December 2026 with swaps routed through the best pool of the pair (B12): around the price on 0.05% all 16 runs beat holding USDC, +9.4% on average over 44 months, about 2% to 3% a year at best (`docs/RESEARCH.md`). Dropped on 8 December 2026: lending USDC on Aave v3 paid +19.2% over the same 44 months (`docs/RESEARCH.md`, 8 December 2026, later) |
| R4 | Correlated pair: WBTC/WETH 0.05% and 0.3%, one-sided and around the price, in either token | The ratio moves less than either price | Never tested; the ratio's volatility against its fee is the question | Screened on 2 December 2026 with B11 and B12 (`docs/RESEARCH.md`): counted in ETH, around the price, with band farming's sideways check, +31% on average over the two pools, 15 of 16 runs above zero; counted in BTC everything lost, as BTC doubled against ETH. Choosing the check month by month did not hold up. Failed S3 the same day (`r4s3-*`, 174 runs): random entries with the same range and exits made +42% against its +56% (9 of 30 random sets matched it), the bootstrap's 10th percentile was −6%, 5 gwei turned the 0.05% pool negative, and half BTC and half ETH did better. Stopped |
| R5 | The 1% pools (USDC/WETH, WETH/USDT, WBTC pairs) after large moves | High fee per pass where few provide | Never tested | Dropped on 2 December 2026: four to seven campaigns a run in 44 months (`s1-r5-onepct-*`) |
| R6 | Levels: after the move, the range where price turned most often (`entry.place: zone`) instead of next to the price | Support and resistance from the zone map's passes | Round 4's "what a person does that the rule does not" | Answered for R1 on 4 December 2026: R1 had used `zone` from the start, and next to the price lost in all 16 runs of its forward region (`r1place-*`, `docs/RESEARCH.md`) |
| R7 | The long-trend gate on the wide one-sided ETH ranges of round 2 | Selling ETH into rises, only when the trend allows | Round 2's best ETH runs were a timing bet that went right | S1, ETH as the value token |
| R8 | Gas-aware entries (B4): no entry above a gas price | Avoiding the spikes the fast-move entries paid | 9 to 62 gwei paid in 2025 | Screened on R1 on 8 December 2026 (`s1-r8-gascap-*`, with `entry.max_gas_gwei`): at $2,000 the cap changes nothing, since the gas multiple already keeps entries out above about 15 gwei; at $6,000 a 20 gwei cap added about three points. A setting to carry in new files, not a family |
| R15 | Depeg ladder on USDC/USDT: one-sided ranges at about 0.97 to 0.995, left in place | A depeg that comes back, bought below the peg | Our store holds March 2023, when USDC traded far below USDT | S1 on 2023 alone, one range first (several need B5) |
| R16 | Wide one-sided ranges, 50% to 200%, held a week or more, while the long trend allows | A slow scaled buy of ETH that earns fees | The widths and holding times that did best in the year of closed positions Bitquery counted | S1 against buying ETH in equal parts over the same weeks |
| R18 | Band farming: once price has gone sideways for a few days after a fall, a range over the part of the band it crossed most (`regime.max_efficiency`, `entry.place: zone`), out at a loss limit or after a hold | That a sideways market stays sideways for a few more days | The owner's observation of 24 November to 1 December 2026: ETH chopped between $1,580 and $1,750, and a range of $1,620 to $1,680 placed with hindsight would have earned about 7% in fees in the week and ended back in dollars (estimated from the live minute bars). The same range in the weeks of 9 and 16 November, which fell 15% to 30%, would have been run through. The question is how often a sideways week stays sideways | Tested on 1 December 2026 (`r18-band-*`, 640 runs at $2,000, `docs/RESEARCH.md`): the family lost at either gas and no way of choosing held up; one corner (sideways three days, 600 ticks, a 6% stop, 14 days) made +41.3% at today's gas (+15.5%, +18.1% and +7.7% by period; +15.3% at the gas as it was), but its neighbours lost. At S3 (`r18s3-*`, 480 runs) it held up as a region: holds of one and two weeks, widths of 450 to 1,200 ticks, stops of 5% to 10% and sideways windows of two to five days mostly earned, on the pools it was not chosen on too; the bootstrap's 10th percentile was +6.7%. Against 240 random-entry twins (B2) it made +41.3% to their −6.7%; the best of the 30 random sets made +30.9% pooled over the pools, and the best single twin beat it on 4 of the 8 pool pairs. Forward on paper on the node from 2 December 2026 (`forward-band-usdc`, `forward-band-usdt`, 16 runs; `strategies/r18-band-farming.md`) |
| R19 | The regime family: R1's rule at a 3% fall, allowed only under a long-timeframe gate (the trend over a month, how straight price went, where it sits in its band), at $10,000 | ETH's bounce while the long timeframe allows | The fifth round: the long timeframe decides whether, the short one when | In sample within a few points of cash. Its order of gates held on unchosen months; choosing a gate month by month failed over 38. Forward on paper since 30 November 2026 (`forward-regime-*`, 28 runs; `strategies/r19-regime-family.md`) |

### Rules that need code first

| | Family | Needs | Why |
| --- | --- | --- | --- |
| R9 | A grid: several one-sided ranges at once below (or above) the price, at levels, each a limit order | Several positions in one campaign (B5) | Range orders as a grid; a person places several, the engine one |
| R10 | A base range around the price plus a one-sided range for the excess token (the vault pattern) | B5, and runs that hold both tokens (B6) | How the public vault managers run, according to their own documentation; to be scored with gas at our size |
| R11 | Copying a provider who keeps both tokens between positions (the intraday providers of 20 November) | B6 | The copy lost only because it swapped into each range from one token; their way it would not |
| R12 | Wings (E8) | `entry.place: wing`, as planned | Scores the put-wing premium net of gas |
| R13 | A delta hedge (E9), in simulation | `Intent::Hedge`, as planned | Takes the bet on ETH out; needs a venue the owner approves before it can trade. The source review found fees short of the hedge's cost on ETH against dollars, and the hedge removes R1's bounce: low priority |
| R14 | R1's range placed ahead of the fall: 3% to 5% below the price while the market is calm and gas cheap, left there | Built on 8 December 2026: `entry.min_gap_ticks`, a placement at a distance from the price | Earns on the way down, and does not enter when everyone else does and gas spikes. **Failed S1 on 8 December 2026** (`s1-r14-*`, 292 runs): the setting named in advance lost 4.5% and 7.8% at 0.9 gwei and half its capital at the gas paid, where 97 of 144 runs hit the 50% loss limit. An order resting below the price is a put sold every two weeks (`docs/RESEARCH.md`, 8 December 2026, later; `strategies/r14-range-ahead.md`) |
| R17 | Ranges skewed toward the expected drift | A skew setting on around-price entries | The part of Cartea, Drissi and Monga that does not rest on arbitrage-loss theory |

### Strategies learned from the chain

| | Study | Needs | What it gives |
| --- | --- | --- | --- |
| C1 | Every position closed in the stored history since 2023, on all 24 pools: what it put in, what it took out and collected, priced at the block, against holding its deposit; with its width, placement against the price, holding time, pool, and the regime at entry | Positions rebuilt from the stored Mint, Burn and Collect events (B7); the position book does it already from 2025 | Which kinds of position won, on which pools, in which markets, counted over every position instead of a handful of providers or our guesses. Each cluster of winners becomes an S0 card, and its rule is tested like any other (the winners are known after the fact, so the cluster is a hypothesis, not a result). **Done on 8 December 2026** (`docs/RESEARCH.md`): 467,622 positions; no kind of position is ahead in both halves of the history, so it gave no card. It gave the base rate a family must beat: 0.15% behind holding a position before gas, 0.6% at our size |
| C2 | The owner's own past positions (`lpbot lp-positions --account`), priced at the block | The owner's addresses, kept in `data/`, never committed | What a person who makes money by hand actually does, turned into rules (round 4's open question) |
| C3 | The public vaults' own rebalances on our pools, followed (`strategy.follow`) | B6 to copy them faithfully | Whether their published rules earn on these pools after gas at $2,000 |
| C4 | Informed flow as an entry filter: skip an entry while the providers who won most in C1 are pulling liquidity on that side of the price | C1's list of providers, and a signal from the stored mints and burns (B10) | Klein and others found such mints and burns predict returns; the watcher already follows every position. **Dropped as written on 8 December 2026:** C1 found no stable group of winners (of 18 providers ahead in 2023 and 2024 with 20 positions in each half, 3 were ahead in 2025 and 2026). A signal from every provider's mints and burns would be a new card |

### Agent setups

| | Setup | What it tests | Needs |
| --- | --- | --- | --- |
| A1 | The post-cutoff bench: every agent setup replayed on the same set of weeks after the model's training cutoff, many at once, scored like the rules | A cheap, clean screen before any forward time | A runner that drives Claude models as the Codex runner does, one fresh call a look (B8; `CLAUDE.md` says it comes next) |
| A2 | The mandates never run: `range`, `fade`, `patient`; and a `dip` mandate written from R1's rule | Whether a model trading R1's thesis does better or worse than R1 itself | Mandate files only |
| A3 | The agent as a filter: a rule proposes each entry, the agent takes or refuses it | Whether judgment adds to a rule that already has a small edge, the use most likely to help | A veto mode (B9) |
| A4 | The agent as a chooser among templates (E10): it picks a shape from a menu, it does not draw one | Whether models choose better than they draw | E10 |
| A5 | Ensembles: three cheap agents vote, or one decides after reading the other two (the board exists) | Whether disagreement is information | Panels and the board exist |
| A6 | Memory: before each look the agent reads its own scored decisions as of that look | Whether a model learns within a run | Its scores are already handed over by the time rule (`agent_peers.rs`) |
| A7 | Models and cost: Haiku, Opus, Sonnet, Codex, on the same setups; cost per look recorded | Which model is worth its price at this capital | B8 records the cost |
| A8 | Forecasts before decisions: score the expected bands agents already give (`--expect-low`, `--expect-high`, `--expect-confidence`) for calibration, alone and as an ensemble, before trusting their entries | Whether a model knows where the price goes at all; the forecasting literature finds ensembles with calibration help | The Brier score is already in `agent_scores` |

Every agent setup is scored with the same scorecard, plus its decision scores (edge over cash at the next look and over a day), and against a random-entry twin with its own number of entries. A3 and A4 also against the rule alone, and a panel against its strongest single agent. A3's gate is written before it runs, as in the QuantConnect case under "Sources of inspiration": a veto that raises the mean campaign but deepens the drawdown fails.

## Sources of inspiration

A web review on 1 December 2026, for S0 cards. The claims are the sources' own, not yet checked against our data: checking them is what S1 is for. Evidence: **strong** (large-scale or out of sample), **medium** (backtest or in-sample), **weak** (documentation, claims, one run). Nothing below has out-of-sample results after gas on mainnet.

**Who makes money as a provider.**
- [Bitquery](https://bitquery.io/investigations/uniswap-v3-lp-returns), 71,166 positions closed on eight mainnet pools, October 2025 to October 2026 (strong, descriptive). 34% beat holding after gas; $1,000 to $10,000 deposits 36%, under $1,000 18%. USDC/USDT 0.01% was the only pool of our universe where providers together came out ahead; on USDC/WETH 0.05% 27% beat holding. Ranges 50% to 200% wide did best and full range worst; positions held a week or more earned 71% of the fees. ETH fell from about $3,960 to $1,690 in that year, so the figures carry the trend.
- [Adams and Liao, Uniswap Labs](https://blog.uniswap.org/fee-returns) (medium, fees only), [Lehar, Parlour and Zoican](https://arxiv.org/abs/2307.13772) (strong), [Sadeghi, Moallemi, Wan and others](https://arxiv.org/abs/2609.37963) (strong, gas left out) and [Falkenstein](https://efalken.substack.com/p/updated-lp-profitability-data) (medium to strong) all point the same way: small and passive providers do better on the higher fee tiers, and ETH against dollars at 0.05% is the hardest pool.
- [BIS working paper 1227](https://www.bis.org/publ/work1227.pdf) (strong) and [Klein and others](https://www.snb.ch/dam/jcr:a60e3838-c2db-4ea3-bcb3-96e87c9ebdc0/sem_2026_05_22_klein.n.pdf) (medium): sophisticated providers earn more, and their mints and burns near the price predict returns.
- [Drossos and others](https://arxiv.org/abs/2501.07828) and [Heimbach and others](https://arxiv.org/abs/2205.08904) (medium): stable pairs are modest and positive; correlated pairs better than volatile against stable.
- Just-in-time liquidity is about 0.3% of the demand and needs a block builder: out of reach.

**Published rules.**
- Vaults ([Charm](https://medium.com/charmfinance/introducing-alpha-vaults-an-lp-strategy-for-uniswap-v3-ebf500b67796): a base range around the price plus a one-sided range for the leftover token; [Revert auto-range](https://docs.revert.finance/revert/auto-range.md): re-centre once out by a set distance; [Maverick's modes](https://docs.mav.xyz/guides/liquidity-providers/understanding-modes); [Steer](https://docs.steer.finance/concentrated-liquidity/official-apps/bollinger-bands): ranges from Bollinger bands; [Kamino](https://kamino.com/docs/products/liquidity/features): tight on pegged pairs, wide on volatile ones). All weak: none publishes results after gas against holding. Charm says its own backtests favour rebalancing rarely.
- [Cartea, Drissi and Monga](https://arxiv.org/abs/2309.08431) (medium): range width from the fee rate, gas and predictable loss, skewed toward the expected drift. Predictable loss is arbitrage-loss theory, which the design keeps out of decisions; only the skew carries over.
- Re-centring rules ([Fan and others](https://arxiv.org/abs/2106.12033)) and a reinforcement-learning rebalancer ([RAmmStein](https://arxiv.org/abs/2602.19419)), weak: the part that survives is to rebalance rarely, which our runs found too.
- Hedged ranges ([Block Scholes and Panoptic](https://blockscholesresearch.substack.com/p/block-scholes-x-panoptic-bridging), medium): on ETH against dollars at 0.3%, fees fell short of the hedge's cost by up to 18%, before gas.
- Stablecoin depegs ([Kaiko on March 2023](https://research.kaiko.com/insights/usdc-depeg-bots)): USDC traded at $0.62 against USDT on Uniswap v3. Our store starts on 1 January 2023, so it holds that event.

**LLM traders.**
- Forward and live: [LiveTradeBench](https://arxiv.org/abs/2511.03628) (50 days, 21 models: a model's general rank does not predict its trading), [Agent Market Arena](https://arxiv.org/abs/2510.11695) (the setup around the model matters more than the model), [StockBench](https://arxiv.org/abs/2510.02209) (after the cutoffs, most models did not beat buy and hold, with smaller drawdowns), the Alpha Arena seasons (weak: four of six models lost in the first).
- Look-ahead: [FINSABER](https://arxiv.org/abs/2505.07078) (strong: reported edges vanish over longer horizons and more assets; too timid in rises, too bold in falls), [Profit Mirage](https://arxiv.org/abs/2510.07920) and [Lopez-Lira and others](https://arxiv.org/abs/2504.14765) (returns collapse after the cutoff; hiding names and dates does not stop recall). Forward or post-cutoff only, as the design already says.
- Designs: a [survey](https://arxiv.org/abs/2603.27539) (compare a debate with the strongest single agent; costs and regimes flip signs); an LLM veto over a fixed rule with a gate set in advance ([a QuantConnect case](https://www.quantconnect.com/forum/discussion/21370/a-frozen-llm-veto-failed-its-added-value-gate-then-the-mechanical-control-failed-locked-final/), weak, a protocol worth copying); ensembles with calibration for forecasts ([ForecastBench](https://arxiv.org/abs/2409.19839), [AIA Forecaster](https://arxiv.org/abs/2511.07678), medium).

**To keep mining.** Bitquery's investigation, the [YummyBait Dune dashboards](https://dune.com/yummybait_fin_team) (result against holding, v3 and v4), Falkenstein's updates, Revert's [playbooks](https://docs.revert.finance/revert/playbooks.md), and our own position book (C1), which covers more pools and years than any of them.

**What it changes here.** The candidates R1, R3, R4 and R5 move to the front; R14 to R17, C4 and A8 come from this review.

## What to build

In order. Each is a pull request with its tests; none changes a stored result unless it says so.

| | What | Size | Unlocks |
| --- | --- | --- | --- |
| B1 | The family card format, the ledger, and `lpbot select scorecard <family>`: the benchmarks, the E6 split, the periods, both capitals and both gas regimes, in one table, from the stored result tables. Built: the cards and ledgers on 8 December 2026 (`strategies/`), the command the same day; it gives the research log's tables for R1 and R18 from the stored runs | Medium | Every stage |
| B2 | Random-entry twins: `entry.random` (a seed and a rate), entering at random looks with the strategy's own exits. Built on 1 December 2026 | Small | S1, S3 |
| B3 | Capital and gas as sweepable run settings, so one file covers $2,000 and $6,000, with and without today's gas | Small | S1, S2 |
| B4 | The live gas cap in the engine: an entry over `risk.max_gas_gwei` waits, in backtests as live | Small | R8, and the same code in every mode |
| B5 | Several positions in one campaign | Large | R9, R10 |
| B6 | Runs that hold both tokens between positions and are measured against holding the mix | Medium | R10, R11, C3 |
| B7 | Position outcomes from the stored events, from 2023, all pools, priced at the block. Built on 8 December 2026: `lpbot position-outcomes` | Medium | C1 |
| B8 | The agent runner for every model, one fresh call a look, with its cost recorded; post-cutoff weeks as a bench | Medium to large | A1, A7 |
| B9 | The agent's veto over a rule's entries | Medium | A3 |
| B10 | A signal from the stored mints and burns: liquidity added or pulled near the price, by all providers and by a list of them | Medium | C4 |
| B11 | Pools with no dollar coin (WBTC/WETH): the run is counted in its value token, BTC or ETH, as every run's result, loss limit and benchmarks already are. Capital is given in the value token (`run.capital` in WETH or WBTC), or in dollars converted once at the start through the value token's preferred dollar pool, for sizing only. Dollar figures are reported beside the result when a dollar price is stored, and decide nothing (the owner, 2 December 2026). Built on 2 December 2026 (`docs/DESIGN.md`, "Capital") | Small to medium | R4 |
| B12 | Entry and exit swaps through the best pool of the pair, not only the pool traded, as a router would. Built on 2 December 2026 as `costs.swap_route: best`: each swap is quoted on every stored pool of the pair as it stands before the block and takes the best, in backtests only | Medium | R3, R15, and fairer exits on every thin pool |

## How it runs

- **History on the laptop.** Each file runs on its own copy-on-write clone of the store, side by side (`CLAUDE.md`); a family's grid takes minutes, a walk-forward calibration under an hour, and calibrations are now independent of the window's start (pull request 59).
- **Forward on the node.** Frozen files as paper runs. The NUC throttles under two or three busy cores, so forward candidates are batched into a few processes, not one each, and the agents' runner keeps its lock discipline.
- **A weekly batch, a monthly review.** Each week: new cards to S1, survivors to S2 and S3, the research log updated. Each month: the scorecard of every live family, what moved stage, what was dropped, and the owner's calls.
- **What is kept.** Cards and experiment files are committed; results stay local and on the node, as now.

## The first eight weeks

| Weeks | Rules | Agents | Build |
| --- | --- | --- | --- |
| 1 to 2 | R18's corner through S3; R1 to R8, R15 and R16 through S1 at $2,000 and $6,000, R1, R3, R4 and R5 first | A2's mandates on one model, post-cutoff weeks, by hand as the wording tests were | B1 to B4 |
| 3 to 4 | Survivors through S2 and S3; C1's study | A1 bench; A8 on the bands already recorded | B7, B8 |
| 5 to 6 | C1's clusters as cards through S1 (C1 gave none); R9 and R10 once B5 lands; R14 | A3, A5, A6 on the bench | B5, B9 |
| 7 to 8 | Whatever passed S3 goes forward; the first monthly review | The best two setups forward on two models | B6 |

## What the owner decides

| Decision | When | Note |
| --- | --- | --- |
| How the $2,000 to $6,000 is split: how many sleeves, and the least a sleeve holds | Before S5 | Today's gas allows $500 a sleeve for a strategy that trades a few times a week |
| The numbers of the gates S1 to S4 | Week 1 | The ones above are proposals |
| A monthly budget for model calls | Before A1 | The bench and forward panels cost a call a look per agent |
| Layer-2 chains (Base, Arbitrum) as a second venue, or mainnet only | Any time | Gas there is near nothing, but each needs its own node and data, and the settled design is mainnet first with a local node |
| The universe: WETH, WBTC, USDC, USDT only, or more pairs (a staked-ETH pair, for one) | Any time | Settled as four tokens; a correlated pair of staked ETH is a classic low-risk provision |
| A venue to hedge on (E9) | After R13 | Settled as no custom contract; a lending market or Panoptic would enter the roles policy |
| The owner's own positions as a source (C2) | Week 3 | Addresses stay local |

## Risks of this pipeline

| Risk | What limits it |
| --- | --- |
| Many candidates find a winner by chance | The ledger raises the bar with every setting tried; random-entry twins; walk-forward before belief; forward before money |
| Fitting to one market | Three periods reported apart; a result from one period is labelled so |
| The chain's winners are winners after the fact | C1's clusters are hypotheses that go through S1 to S4 like any idea |
| Agents that know the history | Only weeks after a model's cutoff, then forward |
| Cost: model calls, the laptop's disk, the node's heat | A budget per month; clones cost no disk; forward runs batched |
| A pipeline that runs and teaches nothing | Each card says what would kill it; the monthly review drops families, not only adds them |
