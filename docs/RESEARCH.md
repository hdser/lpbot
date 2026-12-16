# Research log

What backtests on real history have shown, newest first. Each entry names the experiment files, so every figure can be rerun: `cargo run --release -p lpbot -- run <file>`, then `lpbot load-results` to see the runs in Grafana. All results here are in-sample unless an entry says otherwise.

## 16 December 2026: the idle capital lent, counted by the scorecard

**The question.** The count of 14 December was made by hand: lending's rate spread evenly over three periods and added, and lending's own gas guessed at half each campaign's. The owner asked for it built. With the market's index day by day and lending charged its own gas, what does a rule make with its capital lent while no campaign is open, in sample and on 2021 to 2023?

**What was built.** `lpbot lending-history` stores what Aave paid, and `lpbot select scorecard --lend <market>` counts a card's runs with their idle capital lent (`docs/DESIGN.md`, "Lending the idle capital, counted"). No run was made or changed, and no setting of a rule was touched: the count reads the stored campaigns. The capital is supplied an hour after a campaign closes and withdrawn in the block the next opens; what lending made is lent again and stays out of the campaigns; lending pays a supply and a withdrawal each time, priced as the run prices its own gas.

**How it was run.**

- **The index.** Aave's own figure for what one unit supplied has become (`getReserveNormalizedIncome`), read from the node's archive after one block in every 7,200: Aave v3 from its start to 16 December 2026 (USDC and WETH from 28 January 2023, 1,409 samples; USDT from 14 February 2023) and Aave v2 from 1 August 2021 (1,904 samples a token). On Aave v3, USDC grew 19.73% (4.75% a year), USDT 18.59% (4.54%), WETH 7.46% (1.87%) and WBTC 0.34%. On Aave v2 since August 2021, USDC 15.77% (2.76% a year), USDT 17.87% (3.11%), WETH 3.33% and WBTC 0.37%.
- **It agrees with the figures read by hand.** Over the in-sample runs' days: +19.2% on USDC (+12.4%, +1.3%, +4.7% by period), the figures of 8 December to the tenth, and +17.7% on USDT (+11.4%, +1.3%, +4.2%). Over 10 November 2021 to 28 March 2023 on Aave v2: +2.2% on USDC (+1.4% to 30 June 2022, +0.8% after) and +3.8% on USDT (+1.7%, +2.0%), against +2.3% and +3.8% by hand.
- **Lending's gas, measured as far as it can be without a Safe.** The first sixty direct calls of each kind on Aave v3 from 13 December 2026: a supply of USDC used 160,953 gas at the median and 173,826 at the 90th percentile (USDT 158,272 and 173,793), a withdrawal 169,505 and 184,193 (USDT 173,296 and 190,040). An approval of USDC sent directly costs 55,570 and cost 102,572 through the Safe on 9 December; the Safe's other approval cost 113,434. From those the count charges 350,000 for a supply (the approval at 110,000, the supply at 175,000, and 65,000 for the Safe and its roles module) and 250,000 for a withdrawal (185,000 and 65,000). They are estimates: no supply has gone through the Safe on a fork. `--lend-gas` sets others.
- **The runs.** In sample, the forward case of 9 December (`r1stopsafe-*-chain-fill1`, `r18stopsafe-*-chain-fill1`: the Safe's gas at each block's price, the files' entries, fills a block late), April 2023 to November 2026, on Aave v3. Out of sample, the registered runs of 15 December (`oos21-*-today` and `oos21-*-paid`), 10 November 2021 to 28 March 2023, on Aave v2, the market that was there. That window is spent: this is reported and decides nothing.
- **What the first fetch did to the node.** Reading four years of one token at full speed, fifty calls a request, took the machine's load from 1.1 to 4.3 for its 22 seconds, the level at which the Codex runner puts a look off (06:33 UTC; its journal shows none put off in those minutes). The command now asks ten blocks a request with a pause after each: 97 seconds a token, and the load did not move.

**In sample, April 2023 to November 2026** (percent of the starting capital; ahead is runs that made more with lending than lending alone):

| Family, capital, stop | Runs | Campaigns alone | Lent | Interest | Lending's gas | With lending | Lending alone | Ahead | By hand, 14 December |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| R1, $2,000, no stop | 16 | +14.9% | 93.3% | 17.7% | 2.5% | +30.1% | +17.6% | 16 | +29.1% |
| R1, $2,000, 5% stop | 16 | +5.6% | 93.6% | 17.3% | 3.0% | +20.0% | +17.6% | 12 | +19.3% |
| R1, $6,000, no stop | 16 | +15.2% | 91.1% | 16.9% | 2.8% | +29.4% | +18.2% | 14 | +28.2% |
| R1, $6,000, 5% stop | 16 | +3.3% | 91.5% | 16.3% | 3.3% | +16.3% | +18.2% | 8 | +15.7% |
| R18, $2,000, no stop | 8 | +18.5% | 81.4% | 15.4% | 6.7% | +27.2% | +17.6% | 4 | +25.6% |
| R18, $2,000, 6% stop | 8 | +9.4% | 83.4% | 15.4% | 7.8% | +17.0% | +17.6% | 4 | +15.5% |
| R18, $6,000, no stop | 8 | +18.1% | 80.9% | 15.0% | 4.9% | +28.2% | +18.2% | 5 | +26.4% |
| R18, $6,000, 6% stop | 8 | +25.6% | 80.3% | 15.6% | 5.9% | +35.3% | +18.2% | 6 | +32.5% |

With lending, by period (lending alone made +11.1%, +1.3% and +4.5% at $2,000, and +11.7%, +1.3% and +4.5% at $6,000):

| Family, capital, stop | April 2023 to April 2025 | May to August 2025 | September 2025 to November 2026 |
| --- | ---: | ---: | ---: |
| R1, $2,000, no stop | +16.4% | +3.2% | +7.9% |
| R1, $2,000, 5% stop | +10.5% | +1.0% | +7.4% |
| R1, $6,000, no stop | +12.3% | +5.3% | +9.0% |
| R1, $6,000, 5% stop | +3.4% | +3.1% | +9.4% |
| R18, $2,000, no stop | −3.4% | +7.4% | +20.7% |
| R18, $2,000, 6% stop | −2.3% | +7.5% | +9.6% |
| R18, $6,000, no stop | −8.3% | +10.0% | +24.6% |
| R18, $6,000, 6% stop | +6.1% | +11.3% | +13.6% |

**November 2021 to March 2023, deciding nothing.** Lending alone is before any withdrawal, as the runs with lending are.

| Family, capital, stop | Gas | Runs | Campaigns alone | Lent | Interest | Lending's gas | With lending | Lending alone | Ahead |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| R1, $2,000, 5% stop | 0.9 gwei | 16 | +0.8% | 78.5% | 2.5% | 0.8% | +2.5% | +3.0% | 8 |
| R1, $2,000, no stop | 0.9 gwei | 16 | +2.0% | 78.0% | 2.6% | 0.7% | +3.8% | +3.0% | 11 |
| R1, $6,000, 5% stop | 0.9 gwei | 16 | +1.9% | 78.5% | 2.5% | 0.3% | +4.2% | +3.0% | 8 |
| R1, $6,000, no stop | 0.9 gwei | 16 | +3.1% | 78.0% | 2.6% | 0.2% | +5.4% | +3.0% | 11 |
| R18, $2,000, 6% stop | 0.9 gwei | 8 | −15.5% | 57.6% | 1.6% | 1.9% | −15.9% | +3.0% | 0 |
| R18, $2,000, no stop | 0.9 gwei | 8 | −13.0% | 55.1% | 1.6% | 1.5% | −12.9% | +3.0% | 2 |
| R18, $6,000, 6% stop | 0.9 gwei | 8 | −13.0% | 57.6% | 1.6% | 0.6% | −12.0% | +3.0% | 0 |
| R18, $6,000, no stop | 0.9 gwei | 8 | −11.9% | 55.1% | 1.6% | 0.5% | −10.8% | +3.0% | 3 |
| R19, $10,000, 5% stop | 0.9 gwei | 28 | −6.0% | 86.0% | 2.4% | 0.3% | −3.8% | +3.0% | 5 |
| R19, $10,000, no stop | 0.9 gwei | 28 | −2.4% | 89.6% | 2.6% | 0.2% | 0.0% | +3.0% | 15 |
| R1, $2,000, 5% stop | as paid | 16 | −12.1% | 93.7% | 2.3% | 16.4% | −26.1% | −9.8% | 1 |
| R1, $2,000, no stop | as paid | 16 | −4.9% | 92.5% | 2.4% | 16.2% | −18.7% | −9.8% | 4 |
| R1, $6,000, 5% stop | as paid | 16 | −17.5% | 88.7% | 2.4% | 9.5% | −24.6% | −1.3% | 2 |
| R1, $6,000, no stop | as paid | 16 | −3.0% | 87.0% | 2.6% | 7.9% | −8.3% | −1.3% | 6 |
| R18, $2,000, 6% stop | as paid | 8 | −18.4% | 84.2% | 2.1% | 21.0% | −37.3% | −9.0% | 0 |
| R18, $2,000, no stop | as paid | 8 | −7.2% | 82.0% | 2.2% | 19.8% | −24.8% | −9.0% | 0 |
| R18, $6,000, 6% stop | as paid | 8 | −19.2% | 72.6% | 2.0% | 12.7% | −29.9% | −1.0% | 0 |
| R18, $6,000, no stop | as paid | 8 | +3.1% | 71.9% | 2.2% | 10.2% | −4.9% | −1.0% | 4 |
| R19, $10,000, 5% stop | as paid | 28 | −14.8% | 92.2% | 2.5% | 7.7% | −20.0% | +0.6% | 0 |
| R19, $10,000, no stop | as paid | 28 | −7.3% | 90.7% | 2.5% | 8.3% | −13.0% | +0.6% | 2 |

**What it says.**

- **The count by hand holds.** Built, the figures in sample are 0.6 to 2.8 points above it, since the gas measured is less than the guess and interest compounds. The dip buyer without its stop made +30.1% and +29.4% against +17.6% and +18.2% for lending alone; with its 5% stop +20.0% at $2,000 (12 of 16 runs ahead) and +16.3% at $6,000 (8 of 16), which is behind. Band farming is ahead on average in three of four cases and in only 4 to 6 of its 8 runs, and behind lending alone for the first 25 months in every case.
- **Lending is most of what the combination earns.** Interest is 15 to 18 points of the 16 to 35. The campaigns add to it or take from it, and the stop still decides which for the dip buyer (decision 10).
- **Lending's own gas is not small at these sizes.** Over the 44 months it took 2.5% to 3.3% of the capital for the dip buyer and 4.9% to 7.8% for band farming. At the gas of direct calls (175,000 and 185,000) the dip buyer with its stop makes +21.3% at $2,000 and +17.8% at $6,000; at 500,000 and 400,000, +18.4% and +14.6%. Band farming at $2,000 with its stop goes from +20.6% to +13.1% across the same range, on either side of lending alone: for it the answer hangs on a figure not yet measured through the Safe.
- **How long the capital waits before it is supplied hardly matters.** At once, after an hour, a day or a week: within a point for both families with their stops. For the dip buyer at $2,000 the days lent fall from 94% to 88% with a week's wait, and the gas saved pays for the interest lost.
- **On 2021 to 2023 at today's gas the dip buyer with lending is level with lending alone:** +2.5% with its stop and +3.8% without at $2,000, +4.2% and +5.4% at $6,000, against +3.0%, with 8 and 11 of 16 runs ahead. Behind in the first half (+0.2% against +1.5% with the stop at $2,000) and ahead in the second (+2.2% against +1.4%). Band farming and the regime family stay far behind lending alone with it: no run of band farming with its stop ahead, and 5 of 28 for the regime family.
- **At the gas of the time, lending at these sizes lost money by itself.** One supply through the Safe on 10 November 2021 cost about 12% of $2,000, 4% of $6,000 and over 2% of $10,000, to earn 3% over the 17 months: lending alone ends at −9.8%, −1.3% and +0.6%. Lending's gas was 8 to 21 points on every line and made each of them worse. The count supplies whatever gas costs. A lender that waits, as the gas multiple makes an entry wait, is not built; at today's gas it would change nothing (at ETH at $1,690 a supply and a withdrawal cost $0.15 at 0.15 gwei and $0.91 at 0.9 gwei).

**What it cannot say.**

- It is in sample for 2023 to 2026, twice over as on 14 December, and the 2021 to 2023 window is spent. No setting of a rule was chosen here. The count's own two settings are the hour's wait, fixed before any card was read, and lending's gas, set from the measurement after one card at a first guess of 460,000 and 380,000 had been read (the dip buyer in sample with its stop: +18.7% and +15.0%).
- Lending's gas through the Safe is put together from parts, not measured. A withdrawal is one more transaction before an entry, and the count takes it as done in the entry's block.
- The market is taken to pay out every withdrawal at once and its risk is not priced.
- No paper run is counted yet: their tables are on the node, which runs this once it is rebuilt from `main` and the index is stored there (`make lending-history FROM=<day>`). The nightly job then writes `data/selection/lending.md`.

## 15 December 2026: the forward rules on a window no run had read, November 2021 to March 2023

**The question.** Every result so far was read on April 2023 to November 2026, the months that chose the rules. Do the three forward families hold on history they were not chosen on, in the market they are built worst for? The test was written down and committed before the history was on the laptop (`docs/PIPELINE.md`, "A window no run has read", 14 December 2026): what is scored, what counts as holding and failing, and what follows.

**How it was run.** The four ETH pools against dollars at 0.05% and 0.3%, stored on the node from 11 August 2021 to 28 March 2023 into a store of its own; trading from 10 November 2021, 504 days. ETH went from $4,732 to $1,773, −62.6%: −78.4% to 30 June 2022 and +72.7% after. The frozen forward settings of the dip buyer (R1), band farming (R18) and the regime family (R19) and their random-entry twins, with the Safe's gas, fills one block late and today's gas of 0.9 gwei: `experiments/oos21-*-today.yml`, 352 runs, each run once, on 15 December. The replay ends where the chain is: the four pools' prices at the last block of 28 March 2023 match the node's to the cent.

- The window was registered as ending on 31 March and changed to 28 March before any run: the node ran too hot to store the last three days.
- **Run on 16 December:** the same 352 runs at each block's gas as it was (`oos21-*-paid.yml`), each once. The gas price of every block from 13,000,000 to 16,999,999 is stored, none missing; the node finished the last of them at 01:44 UTC on 16 December. They are reported beside the read that decides and change no verdict: "At each block's gas as it was", below.

**The read that decides:** the average of a family's runs with its file's own stop at today's gas, against zero and against the median of its twins.

| Family | Runs | Campaigns | Average | Median run | Worst and best run | Runs above zero | Twins: median, average, best | Twins at least as good | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| R1, $2,000, 5% stop | 16 | 239 | +0.8% | −0.2% | −18.2%, +17.8% | 8 | −4.7%, −4.4%, +12.5% | 24 of 80 | holds |
| R18, $2,000, 6% stop | 8 | 263 | −15.5% | −16.6% | −30.5%, −0.5% | 0 | −7.6%, −9.0%, +27.0% | 51 of 80 | fails |
| R19, $10,000, 5% stop | 28 | 718 | −6.0% | −5.4% | −20.4%, +7.4% | 6 | −5.0%, −5.5%, +8.8% | 21 of 40 | fails |

What each result is made of, in percent of the starting capital (`lpbot select scorecard`):

| Family | Fees | Gas | Price | Of which direction | Campaigns a run | Drawdown, average and worst | Twice its stop |
| --- | --- | --- | --- | --- | --- | --- | --- |
| R1 | +39.2% | −2.0% | −36.4% | −4.0% | 14.9 | 16.1%, 31.8% | 10% |
| R18 | +72.5% | −5.0% | −83.0% | −16.3% | 32.9 | 34.8%, 45.4% | 12% |
| R19 | +22.8% | −0.8% | −27.9% | −6.4% | 25.6 | 13.0%, 24.9% | 10% |

Five of R19's 28 runs ended at their 20% loss limit.

**Beside it, deciding nothing.**

| | R1 | R18 | R19 |
| --- | --- | --- | --- |
| With no stop, the deciding capital | +2.0%, 11 of 16 up, worst run −38.5%, worst drawdown 57.0% | −13.0%, 3 of 8, worst −42.4%, 59.1% | −2.4%, 15 of 28, 10 runs at the loss limit |
| $6,000, own stop | +1.9%, 8 of 16 | −13.0%, 1 of 8 | |
| $6,000, no stop | +3.1%, 11 of 16 | −11.9%, 3 of 8 | |
| To 30 June 2022, own stop | −0.6% | −19.0% | −6.8% |
| From 1 July 2022, own stop | +1.4% | +5.1% | +0.8% |
| With idle dollars lent, own stop, against lending's +3.0% | +2.2%, 7 of 16 ahead | −16.3%, none | −3.8%, 5 of 28 |
| With idle dollars lent, no stop | +3.4%, 11 of 16 ahead | −13.2%, 2 of 8 | +0.1%, 15 of 28 |

- **By pool, the dip buyer is two results.** On USDC/WETH 0.3% it made −5.7% (8 runs: 45 stops, 10 round trips, 66 ended on time); on WETH/USDT 0.3% +7.3% (30 stops, 23 round trips, 65 on time). The two pools trade one price. Its twins made −3.3% and −5.5% on them, so the pool is not what differs: thirteen points is what the same rule spreads over on one path.
- **Band farming by pool:** −10.7% and −23.7% on USDC/WETH 0.05% and 0.3%, −11.4% and −16.3% on WETH/USDT; no run above zero.
- **The regime family by regime,** with its 5% stop: up 10% or more on the month +3.1% (4 runs, 56 campaigns), up on the month −2.4%, not deep in a fall −7.3%, a sideways month −7.4%, the upper half of the month's band −8.4%, down on the month −8.8%, no gate −10.7%. Its card's order held at the top (up on the month ahead of no gate) and not at the bottom (no gate was last, not down on the month).
- **Lending** (Aave v2) paid +2.3% on USDC and +3.8% on USDT; holding ETH −62.6%; half of each −31.3%.
- The dip buyer was in a pool 21% of the window, against 6% to 9% in 2023 to 2026: a falling market gives it its signal more often.

**At each block's gas as it was (16 December), deciding nothing.** The base fee averaged 100 gwei in November and December 2021, 84 in the first quarter of 2022, 55 in the second, 15 to 16 in the second half of 2022 and 25 in the first quarter of 2023: 44 over the window, against today's 0.9. Each file's own stop, in percent of the starting capital:

| Family | Runs | Campaigns | Average | Runs above zero | Fees | Gas | Price | Gas price paid | Twins: median, at least as good | With no stop |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| R1, $2,000, 5% stop | 16 | 72 | −12.1% | 1 | +9.4% | −10.2% | −11.3% | 27 gwei | −6.5%, 57 of 80 | −4.9%, 7 of 16 up |
| R1, $6,000, 5% stop | 16 | 138 | −17.5% | 2 | +20.0% | −14.0% | −23.6% | 49 gwei | | −3.0%, 6 of 16 |
| R18, $2,000, 6% stop | 8 | 91 | −18.4% | 0 | +21.3% | −24.5% | −15.2% | 20 gwei | −8.2%, 65 of 80 | −7.2%, 1 of 8 |
| R18, $6,000, 6% stop | 8 | 165 | −19.2% | 0 | +45.8% | −23.2% | −41.8% | 27 gwei | | +3.1%, 5 of 8, worst run −50.3% |
| R19, $10,000, 5% stop | 28 | 393 | −14.8% | 0, and 12 at the loss limit | +14.0% | −14.2% | −14.6% | 38 gwei | −11.4%, 28 of 40 | −7.3%, 4 of 28, 9 at the loss limit |

- **The gas multiple kept the dip buyer out until April 2022.** At today's gas it opened 47 of its 239 campaigns before April 2022; at the gas of the time none, at $2,000 or at $6,000. What this read scores is twelve months, not seventeen. Band farming at $2,000 opened none before April 2022 either, and the regime family none in 2021.
- **A campaign paid in gas about what it earned in fees.** The dip buyer at $2,000: $45 of gas against $42 of fees a campaign; band farming $43 against $37; the regime family at $10,000, $101 against $100. At $6,000 fees were ahead ($139 against $97 on the dip buyer, $133 against $68 on band farming) and the price loss was two to four times what they left.
- **The stop is what cost most at that gas.** A stopped campaign of the dip buyer lost 7.6% of its position at $2,000, against 4.8% at today's gas, and paid 3.1% of the position in gas where one that ended on time paid 1.7%: a stop sells in the hour everyone does. The stop took 7 points from the dip buyer at $2,000 and 15 at $6,000, 11 and 22 from band farming, 8 from the regime family.
- **By half,** own stop: the dip buyer at $2,000 −6.7% to 30 June 2022 and −5.8% after; band farming −9.0% and −9.7%; the regime family −8.9% and −6.3%. No half was above zero.
- **Every regime of R19 was below zero:** up 10% or more on the month −6.1%, up on the month −11.1%, no gate −20.1% with all four of its runs at the loss limit.
- **Against their twins all three are behind at that gas too,** and the comparison is uneven: fewer random entries got through the gas multiple (2.6 campaigns a twin against the dip buyer's 4.5 a run), so the twins paid less gas (5.7% of the capital against 10.2%).
- Lending the same dollars paid +3.0% over these days (+2.3% on USDC, +3.8% on USDT).

**What it says.**

- **The dip buyer did not lose money buying ETH through a 63% fall, and that is all it did.** It holds by the registered rule: above zero and above the median random entry, on 239 campaigns. It is not an edge shown: half its runs lost, the median run is below zero, the two pools are 13 points apart, it made less than lending with its stop, and its drawdown was 16% on average and 32% at worst, three times the limit proposed for a forward family (twice the stop). Fees of 39% paid for a price loss of 36%: the result is the small difference of two large numbers.
- **Band farming fails, and its sideways gate did worse than no signal.** 51 of 80 random entries with its exits did at least as well. It was in a pool 42% of the window and lost 19% in the first half.
- **The regime family fails.** It ended below zero and below its twins' median. It is below zero forward too, and its choice of regime failed at S2 over 38 months. One gate of seven was above zero.
- **The stop cut the worst case in half and cost little here.** With no stop the dip buyer made 1.2 points more on average, its worst run lost 38.5% against 18.2% and its worst drawdown was 57% against 32%. In 2023 to 2026 no stop made 9 points more. The owner's decision 10 now has both markets.
- **Lending the idle dollars is the steady part in this window too, and the dip buyer's campaigns added nothing to it:** −0.8 points with the stop and +0.4 without at $2,000, +1.0 and +2.1 at $6,000.
- **At the gas of the time none of the three made money, and the dip buyer's "holds" is a statement about today's gas.** With the gas a transaction paid then, it lost 12.1% at $2,000 and 17.5% at $6,000, with one run of 16 and two of 16 above zero, behind its twins at $2,000 and behind lending. The registered rule read on these runs would fail all three. The verdicts stand as registered, since today's gas is the read that decides and what a position would pay now; what the dip buyer's +0.8% shows is narrower than it looks: with gas near zero its fees covered its price loss in a fall. It is F4 measured out of sample: the fees of 2022 were there to earn only next to a gas price that took them back at this size.
- **At that gas the stop cost 7 to 22 points, against 1 to 4 at today's gas.** A stop pays the gas of the hour it sells in. If gas rises again, decision 10 reads differently.

**What follows** (the registration's own words; the owner decides).

- The dip buyer stays forward as it is. It is still not money.
- Band farming and the regime family are proposed for dropping from the forward track (decision 2). Neither is rescued by a setting found on this window. **The owner kept both forward on 15 December 2026:** their paper runs go on, and their cards say they failed this test.
- No setting was chosen on this window. A setting changed after reading it, or a new family screened on it, is in sample again.

**What it cannot say.** One path. The fees of 2021 and 2022 came from a market with gas at 15 to 100 gwei on a quarter's average (44 over the window) and other providers in the ranges; the run at today's gas prices a market that did not exist. Lending's gas in the idle-dollars count is a guess (half each campaign's gas). It is counted with its own gas in the entry of 16 December, above. The runs at each block's gas score twelve months of the seventeen for the dip buyer, the ones in which the gas multiple let an entry in.

## 14 December 2026: lending the dollars while no campaign is open

**The question.** The forward rules hold dollars and wait: the dip buyer (R1) is in a pool 6% to 9% of the time and band farming (R18) 17% to 20%. Lending the same dollars paid +19.2% on USDC over the 44 months, more than either rule made at the gas paid in seven of the eight cases below (8 and 9 December 2026). What does a rule make if its dollars are lent whenever no campaign is open, and does the campaign part then add to lending or take from it? This is the owner's decision 8 (`docs/AUDIT.md`); nothing here is built.

**How it was counted.** No new runs: the runs of 9 December with the Safe's gas at each block's price, the forward files' entries and fills one block late (`experiments/r1stopsafe-*-chain-fill1.yml`, `r18stopsafe-*-chain-fill1.yml`), with the files' stop and with none. For each run and month: what the campaigns closed in it made, plus lending on the part of the month with no campaign open, less lending's own gas. In sample, April 2023 to November 2026.

- Lending is Aave v3's supply income by period (12.4%, 1.3% and 4.7% on USDC, 11.4%, 1.3% and 4.3% on USDT), spread evenly over each period's days and added, not compounded: 17.7% over the window, averaged over the two tokens.
- Lending's gas is not measured. It is taken as half of each campaign's gas, for a withdrawal before the campaign and a supply after it through the Safe. That is 2.5 to 3.9 points for R1 and 6.2 to 9.0 for R18 over the window.
- The campaign is charged the lending it displaces: "over lending" is the campaigns' result less lending on the days they were open and less lending's gas.

| Family, capital, stop | Runs | Campaigns alone | With idle dollars lent | Over lending alone | Runs ahead of lending | Worst and best run over lending |
| --- | --- | --- | --- | --- | --- | --- |
| R1, $2,000, no stop | 16 | +14.9% | +29.1% | +11.4 | 16 | +0.8, +36.8 |
| R1, $2,000, 5% stop | 16 | +5.6% | +19.3% | +1.6 | 11 | −6.2, +11.1 |
| R1, $6,000, no stop | 16 | +15.2% | +28.2% | +10.5 | 14 | −4.4, +36.0 |
| R1, $6,000, 5% stop | 16 | +3.3% | +15.7% | −2.0 | 7 | −15.7, +5.5 |
| R18, $2,000, no stop | 8 | +18.5% | +25.6% | +7.9 | 4 | −32.9, +66.8 |
| R18, $2,000, 6% stop | 8 | +9.4% | +15.5% | −2.2 | 4 | −46.7, +34.3 |
| R18, $6,000, no stop | 8 | +18.1% | +26.4% | +8.7 | 5 | −60.0, +54.1 |
| R18, $6,000, 6% stop | 8 | +25.6% | +32.5% | +14.8 | 6 | −50.2, +48.2 |

Over lending alone, by period (points, with the runs ahead):

| Family, capital, stop | April 2023 to April 2025 | May to August 2025 | September 2025 to November 2026 |
| --- | --- | --- | --- |
| R1, $2,000, no stop | +5.0 (16 of 16) | +2.0 (10) | +4.4 (13) |
| R1, $2,000, 5% stop | −0.9 (9) | −0.5 (6) | +3.1 (13) |
| R1, $6,000, no stop | +0.3 (11) | +4.2 (14) | +5.9 (15) |
| R1, $6,000, 5% stop | −8.6 (4) | +1.6 (12) | +5.0 (15) |
| R18, $2,000, no stop | −15.2 (1 of 8) | +4.5 (7) | +18.6 (5) |
| R18, $2,000, 6% stop | −14.2 (2) | +4.8 (7) | +7.2 (6) |
| R18, $6,000, no stop | −21.1 (2) | +6.8 (7) | +23.1 (7) |
| R18, $6,000, 6% stop | −6.9 (4) | +8.8 (8) | +13.0 (7) |

**What it says.**

- **Lending is most of what a waiting rule would earn, and it is the steady part.** With the idle dollars lent the dip buyer, averaged over its runs, was up in 39 to 42 of the 44 months, against 16 to 23 months in which a campaign closed at all; its worst month was −2.1% to −4.5%. Band farming's was up in 31 to 34 months with a worst month of −9.5% to −15.4%.
- **The dip buyer with no stop added to lending in every period and, at $2,000, in every run:** +11.4 points over the 44 months, +10.5 at $6,000. With its 5% stop it added +1.6 at $2,000 and took 2.0 at $6,000. The stop is still what decides it (decision 10).
- **Band farming did not add to lending for the first 25 months.** Its campaigns lost 7 to 21 points to lending there, with 1 to 4 runs of 8 ahead, and made most or all of it back after May 2025. Two to four of its eight runs end behind lending and the spread between runs is over 80 points. It is not steady by this count, with or without lending.
- **At $2,000 the dip buyer's 44 months are two years.** At the gas paid, the gas multiple let in no campaign in 2023 and 2 in 2024, across 16 runs; 109 to 115 opened in 2025 and 47 in 2026. In 2023 and 2024 the rule was lending and nothing else. At $6,000 it opened 47 to 49 in 2024. Band farming at $2,000 opened none in 2023 and 27 to 29 in 2024.

**What it does not say.**

- It is in sample twice over: the forward settings came from this history, and "no stop" is one of four stops read after the runs. The test registered the same day on 2021 to 2023 (`docs/PIPELINE.md`, "A window no run has read") reports the same count beside its deciding read.
- Lending's gas is a guess until the Safe has done a supply and a withdrawal on a fork, and a withdrawal before an entry is one more transaction between the signal and the position.
- A lending market is one more contract in the roles policy and one more thing that can fail: the dollars are a claim on Aave while they are lent. Lending paid 5.5% to 6% a year in the first 25 months and about 3.5% in the last 15.

## 11 December 2026: the longest an exit waits for gas

**The question.** The entry below ends on a hole: an exit held for its gas has no longest wait, under the engine's bound or under the live trader's own cap, and on 2 to 3 February 2025 a tight bound sat through a fall for eleven hours. What does a longest wait save and cost, and what would the live trader's cap have done on the same history?

**What was built.** Three settings, each off unless set, and what `lpbot explain` says of them (`docs/DESIGN.md`, "Each campaign's own exits" and "Which pre-trade checks are built").

- `exit.max_gas_wait`: the longest an exit waits for gas. Under `exit.max_gas_pct` the bound holds the exits of one campaign for at most that long in all: a rule held at one block end is withheld until the next, those times are added up over the campaign, and once the sum is the wait or more a rule that asks is followed whatever ending the campaign costs.
- `exit.max_gas_gwei`: the live trader's cap on an exit's gas price, in the engine. A close due in a block whose gas price is above it stays decided and is tried at the next block, with the position open meanwhile. Unlike the bound it is asked where the exit lands, it holds every exit, the loss limit's included, and it never drops one. With a longest wait, an exit put off that long since it was first due goes at the next block.
- `lpbot live --exit-gas-wait`: the same longest wait for the live trader's cap, which had none. The journal's `put_off` lines carry the time gas first put the exit off (`gas_since`); that long after it, the exit's tries are sent with no cap on their fee. Nothing starts the count anew, and the exit-all that takes an exit's place goes on from that exit's count. Without the flag the trader is as it was.
- `lpbot explain` shows each stretch an exit was put off by the cap, with the gas prices it saw, and says of an exit that went because it had waited for how long it had.

**A first version counted wrongly, and the runs showed it.** The wait under the bound was first counted as one unbroken stretch of block ends, starting anew whenever no rule asked. On 2 February 2025 a 15-minute wait then let the stop out 44 minutes after it first asked: price crossed the stop's level back and forth, the stop asked at 116 block ends in those 44 minutes, and no unbroken stretch reached 15 minutes before 23:16. A longest wait that a wavering price can stretch is not one. The count is now the time withheld in all, and every figure below is from that version. The live trader's count was made a hard one for the same reason: a try that something else stops (the floor, a failed simulation) does not start it anew.

**How it was run.** `r1exitwait-*` and `r18exitwait-*`, 1,248 runs, on the forward case of the entry below: the Safe's gas at each block's price, the files' entries (a gas multiple of 56), every action filled one block late after that block's events. R1's 16 forward settings and R18's setting on its four pools in both placements (8 runs), without a stop and with the files' (5% and 6%), at $2,000 and $6,000. The `bound` files: bounds of 1%, 2% and 5% with waits of 15 minutes, 1 hour and 4 hours (864 runs); their twins with no wait are the entry below's runs. The `cap` files: the cap at 150 gwei, the live trader's default, with no wait and with the three (384 runs). April 2023 to November 2026, in sample, on the laptop's store.

**How long gas stays dear, whatever a strategy holds.** Counted from the stored gas history (`<lake>/gas`, every block from April 2023 to early December 2026, 9.6 million): stretches of consecutive blocks with the base fee at or over a price, at 12 seconds a block. This is what the live trader's cap waits out: it sends an exit at the first step with the base fee under it.

| Base fee at or over | Hours in all | Stretches | Half are under | Longest | 15 minutes or more | 1 hour or more | 4 hours or more |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 50 gwei | 1,259 | 17,000 | 24 s | 117 h | 592 | 155 | 40 |
| 100 gwei | 170 | 2,519 | 36 s | 13.3 h | 99 | 27 | 6 |
| 150 gwei | 44 | 1,021 | 24 s | 5.5 h | 39 | 5 | 1 |
| 300 gwei | 2.9 | 72 | 36 s | 27 min | 3 | 0 | 0 |

Over 150 gwei, the live trader's default cap: 44 hours in 44 months, and five stretches of an hour or more. The longest by far is 5 May 2023 from 13:49 UTC, five and a half hours at up to 299 gwei, in the memecoin days of that May (6 and 10 May have 80 and 61 minutes). Then 13 April 2024 (87 minutes, up to 586 gwei), 5 August 2024 (84 minutes from 01:07, up to 702), 19 January 2025 (52), 10 October 2025 (45), 3 February 2025 (43 minutes from 01:57, up to 826) and 4 December 2026 (35). No exit of the runs below fell due on 5 May 2023, so they never met the one stretch longer than four hours.

**The cap at 150 gwei** (`cap` files). Result, with the worst drawdown in brackets:

| | R1, $6,000, 5% stop (16 runs) | R18, $6,000, 6% stop (8 runs) |
| --- | --- | --- |
| No cap | +3.3% (22.6%) | +25.6% (39.0%) |
| Cap, no longest wait | +4.6% (18.6%) | +25.5% (40.1%) |
| Cap, at most 15 minutes | +4.6% (18.8%) | +23.2% (50.3%, one run halted) |
| Cap, at most 1 hour | the same as no wait | +24.9% (43.9%) |
| Cap, at most 4 hours | the same as no wait | the same as no wait |

In the six other cells of each family ($2,000 with and without the stop, $6,000 without) the cap changed no run, with any wait.

**The bound** (`bound` files, with the twins of the entry below). With the stops:

| Bound, longest wait | R1, $2,000, 5% stop | R1, $6,000, 5% stop | R18, $2,000, 6% stop | R18, $6,000, 6% stop |
| --- | --- | --- | --- | --- |
| No bound | +5.6% (18.9%) | +3.3% (22.6%) | +9.4% (35.1%) | +25.6% (39.0%) |
| 1%, none | +6.6% (16.9%) | +7.4% (14.2%) | +9.1% (40.4%) | +27.1% (33.5%) |
| 1%, 15 minutes | +6.5% (16.9%) | +6.6% (14.2%) | +10.7% (34.8%) | +28.5% (29.3%) |
| 1%, 1 hour | +6.5% (16.9%) | +7.3% (14.2%) | +10.5% (33.6%) | +24.1% (44.0%) |
| 1%, 4 hours | +6.6% (16.9%) | +7.4% (14.2%) | +5.8% (50.0%, one run halted) | +25.5% (33.8%) |
| 2%, none | +5.7% (18.9%) | +6.6% (14.2%) | +10.4% (31.4%) | +26.5% (33.3%) |
| 2%, 15 minutes | the same | the same | the same | +23.1% (50.7%, one run halted) |
| 2%, 1 hour | the same | the same | the same | +25.0% (44.0%) |
| 2%, 4 hours | the same | the same | the same | the same |
| 5%, none | +5.6% (18.9%) | +6.5% (14.2%) | +9.4% (35.1%) | +25.6% (39.0%) |
| 5%, 15 minutes | the same | the same | the same | +23.2% (50.7%, one run halted) |
| 5%, 1 hour | the same | the same | the same | +24.9% (44.0%) |
| 5%, 4 hours | the same | the same | the same | the same |

Each run against its twin with the same bound or cap and no longest wait, all 1,152 pairs (a run counts as changed from 0.005 points of the capital):

| | At most 15 minutes | At most 1 hour | At most 4 hours |
| --- | --- | --- | --- |
| 1% bound, 96 runs each | 35 changed: 3 better, 32 worse | 29: 2 better, 27 worse | 7: none better, 7 worse |
| 2% bound | 3: all worse | 1: worse | none |
| 5% bound | 1: worse | 1: worse | none |
| Cap at 150 gwei | 5: all worse | 1: worse | none |

- **Where a wait was reached it sent the exit out at the wrong moment, with two exceptions that are one event.** Of 83 changed runs five are better. Four are the two $2,000 runs of 2 February 2025 under the 1% bound, with waits of 15 minutes and an hour. The fifth parted from its twin in April 2023 and was not in the pool on 13 April 2024, which says nothing about a wait. A wait of four hours changed nothing under the 2% and 5% bounds and under the cap, in 288 runs: nothing those held lasted that long.
- **The wait counts the time a rule was held, not how much later the exit is.** On 5 August 2024 the 2% bound's exit left an hour after its twin's, and no wait changed it: the stop was held at one block end and then no longer asked, and the round trip was held for 18 more, four minutes in all.
- **2 to 3 February 2025: a short wait gave back most of what the tight bound lost, and four hours found the bottom.** R18 at $2,000 on WETH/USDT 0.05%, ranges moved, the 6% stop first asked at 22:32 UTC with ending the campaign at 1.09% of what went in:

  | 1% bound, longest wait | Closed | Lost, of what went in | Of it gas |
  | --- | --- | --- | --- |
  | No bound | 2 February 22:32 | 6.5% | 1.6% |
  | None | 3 February 10:13 | 16.3% | 1.7% |
  | 15 minutes | 2 February 23:06 | 10.6% | 4.4% |
  | 1 hour | 3 February 00:16 | 8.1% | 2.2% |
  | 4 hours | 3 February 03:17 | 31.9% | 15.0% |

  With 15 minutes the stop was held at 71 block ends and went at 23:06, 6.8% under what went in, at 26 gwei. With an hour, at 260 block ends, and it went at 00:16 at 11 gwei. With four hours it was held at 967 block ends while ending the campaign went as high as 90% of what went in, and its time was up at 03:17: price 16.6% under and gas at 113 gwei, little more than half an hour after the base fee had come down from 826 gwei. The run ended at its own 50% loss limit. The campaign on USDC/WETH 0.05% did the same: 8.0% with no bound, 15.8% with no wait, 10.6%, 8.9% and 28.1%. Even the best of them is behind having no bound.
- **13 April 2024: a wait shorter than the spike pays for the spike and for the fall.** R18 at $6,000 on WETH/USDT 0.05%, the 6% stop asked at 19:56 UTC, at the start of 87 minutes over 150 gwei:

  | | Closed | Lost, of what went in | Of it gas |
  | --- | --- | --- | --- |
  | No bound, no cap | 19:56 | 15.9% | 10.4% |
  | 2% bound, no wait or 4 hours | 23:27 | 9.4% | 2.9% |
  | 5% bound, no wait or 4 hours | 22:17 | 16.3% | 6.1% |
  | 2% or 5% bound, 1 hour | 20:57 | 22.0% | 11.3% |
  | 2% or 5% bound, 15 minutes | 20:12 | 35.0% | 25.4% |
  | Cap, no wait or 4 hours | 21:23 | 17.7% | 7.0% |
  | Cap, 1 hour | 20:57 | 21.8% | 11.1% |
  | Cap, 15 minutes | 20:11 | 35.9% | 25.0% |

  Fifteen minutes in, the exit went at 554 gwei with price 4.3% lower than at 19:56: $1,476 of gas on $5,822. An hour in, at 239 gwei and 5.4% lower. All three 15-minute runs ended at their 50% loss limit. The cap by itself did worse than no cap here: it put the exit off for 279 blocks, saved 3.4 points of gas and sold 5.5% lower. Only the 2% bound, which waited three and a half hours for 45 gwei, came out ahead, and a wait of four hours left it alone by half an hour.
- **5 August 2024: the cap's one clear gain, and a wait took a little of it back.** R1 at $6,000, the four 600-tick settings on WETH/USDT 0.3%: the 5% stop was decided at 06:25 UTC and put off for 30 blocks, 19 minutes, at 156 to 323 gwei. It landed at 06:44 at 143 gwei: 6.3% to 6.6% lost against 10.7% to 11.1%, gas 5.5% to 5.7% against 8.1% to 8.5%. The cell gains 1.4 points and its worst drawdown goes from 22.6% to 18.6%. A wait of 15 minutes sent it at 06:40, four minutes before gas came under the cap, for a quarter of a point more.
- **On R1 a wait under the 1% bound gives the bound's gain back as gas.** At $6,000 a 15-minute wait moved 12 campaigns in each cell, of the 210 and 216 that opened as in the twin: out 0.8 hours sooner on average, 0.93 points of what went in worse, 0.92 of it gas. The cell without a stop goes from +16.2% back to +15.2%, what it makes with no bound. An hour moved 10 campaigns by 0.1 to 0.2 points. At $2,000 one campaign moved in each cell.
- **The harmless side of the hole stays harmless.** The two-week hold limit that waited 63 hours for gas in April 2023 (R18, $6,000, 1%) went out 59 to 63 hours sooner. The campaigns a wait moved in that cell lost 0.4 points of what went in on average and 1.3 at most.
- **Runs that part from their twin.** A campaign that ends at another block opens the next one elsewhere, and from there two runs are two paths. The largest differences above are that and not the wait: R18 at $6,000 without a stop under 1% and an hour is 27 points behind its twin in one run, while the five exits the wait moved in that cell cost 0.4 points each on average.

**What follows.**

- **The hole of the entry below is closed in the code, and everything is off.** No forward file and no default sets `exit.max_gas_wait`, `exit.max_gas_gwei` or `--exit-gas-wait`; a run without them is as it was.
- **For the owner's decision 11: no length of wait did well on all three days.** February 2025 wanted minutes, and no bound at all did better still. 13 April 2024 wanted more than three and a half hours, 5 August 2024 more than 19 minutes. A wait ends at a time, and what it costs is where price and gas are at that time, which it does not look at.
- **What the history supports is a long wait behind a loose bound: a backstop, not a tool.** Four hours changed no run under the 2% and 5% bounds or under the cap, and the gas history has one stretch over 150 gwei longer than that in 44 months. Fifteen minutes and an hour were worse than no wait wherever they acted, February 2025 apart. So if a forward rule or the live trader carries a bound or the cap, a wait of four hours behind it costs nothing in sample and ends the case where gas never comes back. Three days decide this, as two decided the entry below.
- **A 1% bound is out, with or without a wait.** With none it sat through eleven hours of a fall, with four hours it sold the bottom at 15% in gas, and with a short one it gave back on R1 what it had gained.
- **The cap is not a free good.** On its two days it gained four points once and lost nearly two once, selling 5.5% lower to save 3.4 points of gas. It is there to keep a transaction out of a spike, and half the stretches over 150 gwei are over in two blocks; over 87 minutes it is a bet on the price.
- **"Whatever gas costs" has no ceiling.** Once the wait is up, the exit goes at any price: at 300 gwei and $3,000 an ether a close and its swap through the Safe cost about $790, 13% of a $6,000 position and 40% of a $2,000 one. For a small position the wait is the wrong end to be short on. Not built: a second, higher cap that still holds after the wait.
- **Not built, and less clean than it sounded:** a fall past which nothing holds an exit, the other half of the entry below's list. On 13 April 2024 the campaign was 10.9% under what went in fifteen minutes after the stop asked, with gas at 554 gwei: a rule that lets go at a fall of 10% would have sold there.

**What it leaves out.** Everything is in sample, and three days carry it. Only waits of 15 minutes, an hour and four hours, and only fills one block late: an exit that lands twelve blocks late in a spike was not rerun. The engine's cap looks at the gas price it charges (base fee and tip) and the live trader at the base fee alone. In a run that `lpbot live` follows the engine's wait and the trader's add up, so such a run should leave the engine's cap out (`docs/DESIGN.md`). The live trader's wait is tested on the trader's mock chain, not on a fork. The gas history ends in early December 2026 and its newest stretch over 150 gwei, 35 minutes on 4 December 2026, is after the runs' last day.

## 9 December 2026, last: a bound on what an exit pays in gas

**The question.** The entry below found two days on which a stop paid 8% to 24% of a $6,000 position in gas. Would a campaign's own exits do better waiting while ending it costs more than a set share of the position, and what does the wait cost when price goes on falling?

**A correction first.** That entry says nothing bounds what an exit pays. That holds for backtests and paper runs, not for `lpbot live`, which has had a cap of its own since it was built: an exit's transaction is sent only while the base fee is under five times `--max-gas-gwei` (150 gwei unless given), and above it the exit is put off and tried again at every step (`lpbot_exec::submit::FeePolicy`; "gas is over the cap" in `deploy/RUNBOOK.md`). It is a gas price and not a share: at 150 gwei and $3,000 an ether a close and its swap through the Safe (880,000 gas) cost about $400, 7% of a $6,000 position and 20% of a $2,000 one. Both stops of that entry were asked above 200 gwei, so the live trader would have put both off. The engine does not model that cap, so those backtests paid for exits a live run would have waited out.

**What was built.** `exit.max_gas_pct` (`docs/DESIGN.md`, "Each campaign's own exits"), off unless an experiment sets it. At the end of a block where one of the campaign's own exit rules is met (the hold limit, the stop, the trailing stop, the return and trend exits, the round trip), the engine works out what ending the campaign there would be charged, the close and the swap when there is something to swap, and when that is more than the bound, in percent of what went into the campaign, the rule is not followed. The next block asks again, so the rule must still be met: a stop that price has come back from is dropped, not carried out late. It never holds the run's loss limit, a close the patience rule decides, a followed provider's exit or an agent's. It is the engine's, so it holds in a backtest, a paper run and the run a live trader follows alike. `lpbot explain` shows each stretch an exit was held, the rule that asked and what ending would have cost.

**How it was run.** `r1exitgas-*` and `r18exitgas-*`, 960 runs: R1's forward region (16 settings) without a stop and with the files' 5%, R18's frozen setting (8 runs) without one and with its 6%, each with no bound and with bounds of 1%, 2%, 5% and 10%, at $2,000 and $6,000, filled 1 and 12 blocks late. The rest is the forward case of the entry below: the Safe's gas, each block's price, the files' entries (a gas multiple of 56), fills after the events of the block (`sim.fill: block_end`), April 2023 to November 2026, in sample, on the laptop's store. A bound reads as a gas price. At $3,000 an ether, 1% of a $2,000 position buys an exit at about 8 gwei and of a $6,000 one at 23; 2% is 15 and 45 gwei; 5% is 38 and 114; 10% is 76 and 227.

Result, with the average and the worst drawdown in brackets, filled one block late:

| R1, 16 runs | $2,000, no stop | $2,000, 5% stop | $6,000, no stop | $6,000, 5% stop |
| --- | --- | --- | --- | --- |
| No bound | +14.9% (15.4%, 31.9%) | +5.6% (7.4%, 18.9%) | +15.2% (16.1%, 31.5%) | +3.3% (10.1%, 22.6%) |
| 1% | +15.0% (15.4%, 31.9%) | +6.6% (6.9%, 16.9%) | +16.2% (16.0%, 31.5%) | +7.4% (7.6%, 14.2%) |
| 2% | +14.9% (15.4%, 31.9%) | +5.7% (7.4%, 18.9%) | +15.4% (16.1%, 31.5%) | +6.6% (7.9%, 14.2%) |
| 5% | the same as no bound | the same | the same | +6.5% (8.0%, 14.2%) |
| 10% | the same | the same | the same | the same |

| R18, 8 runs | $2,000, no stop | $2,000, 6% stop | $6,000, no stop | $6,000, 6% stop |
| --- | --- | --- | --- | --- |
| No bound | +18.5% (29.4%, 42.8%) | +9.4% (21.5%, 35.1%) | +18.1% (36.5%, 50.2%) | +25.6% (19.0%, 39.0%) |
| 1% | +18.9% (29.4%, 42.8%) | +9.1% (22.3%, 40.4%) | +26.3% (33.9%, 41.5%) | +27.1% (19.0%, 33.5%) |
| 2% | the same as no bound | +10.4% (20.8%, 31.4%) | +18.2% (36.5%, 50.2%) | +26.5% (18.3%, 33.3%) |
| 5% | the same | the same | the same | +25.6% (19.0%, 39.0%) |
| 10% | the same | the same | the same | the same |

Each run against its twin without a bound, in points of the capital, with the 5% and 6% stops. "Exits moved" counts the campaigns that opened in the same block as in the twin and closed in another:

| | Bound | Result, on average | Worst run, best run | Runs better, worse | Worst drawdown | Exits moved | Later by, on average and at most |
| --- | --- | --- | --- | --- | --- | --- | --- |
| R1, $2,000 | 1% | +1.0 | 0.0, +2.8 | 8, 0 of 16 | 18.9% to 16.9% | 10 of 160 | 1.9 h, 2.3 h |
| R1, $2,000 | 2% | +0.0 | 0.0, +0.5 | 1, 0 | 18.9% | 1 | 0.2 h |
| R1, $6,000 | 1% | +4.1 | 0.0, +17.0 | 11, 0 | 22.6% to 14.2% | 16 of 206 | 1.0 h, 2.0 h |
| R1, $6,000 | 2% | +3.4 | 0.0, +15.6 | 8, 0 | 22.6% to 14.2% | 11 | 0.4 h, 1.0 h |
| R1, $6,000 | 5% | +3.2 | 0.0, +15.2 | 4, 0 | 22.6% to 14.2% | 7 | 0.5 h, 0.9 h |
| R18, $2,000 | 1% | −0.3 | −7.2, +5.1 | 3, 2 of 8 | 35.1% to 40.4% | 11 of 176 | 3.0 h, 11.7 h |
| R18, $2,000 | 2% | +1.0 | 0.0, +5.7 | 2, 0 | 35.1% to 31.4% | 2 | 1.7 h, 1.7 h |
| R18, $6,000 | 1% | +1.5 | −7.3, +10.6 | 3, 1 | 39.0% to 33.5% | 9 of 220 | 14.6 h, 62.9 h |
| R18, $6,000 | 2% | +0.9 | 0.0, +6.5 | 2, 0 | 39.0% to 33.3% | 2 | 1.8 h, 3.5 h |
| R18, $6,000 | 5% | −0.0 | −0.0, 0.0 | 0, 1 | 39.0% | 1 | 2.4 h |

- **A 10% bound never held an exit, and at $2,000 neither did a 5% one.** The gas multiple lets a $2,000 run in only while gas is under about 7 gwei (at $3,000 an ether), and no rule of its campaigns asked for an exit at five times that. Where a bound loose enough to leave ordinary exits alone could act, it had two days in 44 months to act on, both at $6,000.
- **R1: no bound was worse than none, and what the bound gained is one day.** Of 512 pairs of runs two are worse, each by 0.03 points, both filled twelve blocks late at 1%. At $6,000 with the 5% stop, bounds of 1%, 2% and 5% add 4.1, 3.4 and 3.2 points, put 15 runs of 16 above zero against 12, and take the worst drawdown from 22.6% to 14.2%. At 5% four runs are better and twelve are the same to the last cent: the four 600-tick settings on WETH/USDT 0.3%, on 5 August 2024. That campaign opened at 04:26 UTC with $5,845. At 06:25 the stop asked, 5.2% down, with gas above 200 gwei: ending it would have cost 6.9% of what went in.
  - Without a bound it closed there: $477 of gas, 10.7% of what went in lost.
  - With the 2% bound the stop was held at that block. In the next one price was 2% higher and the stop was no longer asked. At 07:17 the round-trip rule asked and was held for 18 blocks, at 2.0% to 2.6%; it closed at 07:28 at 56 gwei, $162 of gas in all, 0.5% lost. The 5% bound let the round trip out ten minutes sooner (0.8% lost); the 1% bound waited until 08:23 (0.5% made).
  - Of the ten points between the two, five to six and a half are gas. The rest is that ETH was 10% higher an hour after the stop asked, which is selling near the low again (`docs/DECISIONS.md`, L7), not the bound's doing: it cannot know a bounce from a fall.
- **A 1% bound is the entry's own gate turned on the exit.** With a gas multiple of 56 an entry's round trip costs at most 1.8% of what goes in, and the close and the swap are 53% of it: 0.95%. So a 1% bound lets a campaign out only at about the gas price it went in at. On R1 that still gained: at $2,000 with the stop ten campaigns waited two hours on average, paid 1.2% in gas where they had paid 2.6%, and the cell gains a point with no run worse; without a stop, round trips and hold limits that waited an hour add a point at $6,000 and nothing at $2,000.
- **On R18 the 1% bound sat through a fall.** On 2 February 2025 at 22:32 UTC the 6% stop of a $2,000 campaign on WETH/USDT 0.05% asked, 6.05% down, with gas at 7 gwei: ending it would have cost 1.09% of what went in, nine hundredths of a point over the bound. It was held for 11 hours 40 minutes, 2,368 block ends, while ETH went from $2,853 to $2,572 and the exit's cost went as high as 90% of the position. It closed at 10:13 on 3 February, 16.3% down against 6.5%, having saved nothing: its gas was 1.7% against 1.6%. The campaign on USDC/WETH 0.05% did the same (15.8% down against 8.0%). The cell loses 0.3 points on average and 7.2 in its worst run, and its worst drawdown goes from 35.1% to 40.4%; filled twelve blocks late, 1.3 points, 7.8, and 38.6% to 43.7%.
- **Nothing bounds how long a held exit waits, or how far price may fall meanwhile.** That is the hole, and February 2025 is what it costs. The same hole from its harmless side: at $6,000 and 1%, a two-week hold limit on WETH/USDT 0.05% waited another 63 hours in April 2023 for gas to come down.
- **On R18 the 2% bound helped or changed nothing, and the 5% bound shows why a looser bound is not a milder one.** On 13 April 2024 at 19:56 UTC the 6% stop of the $6,000 campaign on WETH/USDT 0.05% asked with gas above 200 gwei. Without a bound it closed there: 15.9% lost, 10.4 points of it gas. The 2% bound held it for three and a half hours, through 655 block ends at up to 26% of what went in, and closed it at 23:27 at 45 gwei and a price 1.1% lower: 9.4% lost, 2.9 of it gas. The 5% bound let it out after two hours twenty at 120 gwei, in the middle of the fall, at $2,892 against $3,069: 16.3% lost. The 4.3 points of gas it saved went on a price 5.8% lower. The wait ends where gas happens to cross the bound, wherever price is then.
- **R18 at $6,000 without a stop: the 1% bound's 8.1 points are not the bound's.** The exits it moved account for 0.7 of them. The rest is one run of the eight (WETH/USDT 0.05%, ranges left where they were placed): without the bound its own 50% loss limit halted it in April 2025, and with it the run parted from its twin at the 63-hour wait of April 2023 and ended at −4.6%. Two paths of one run on either side of a limit say nothing about the bound. The cell with the stop reads the same way: the exits moved account for 0.1 of its 1.5 points, and its worst run, 7.3 points down, moved one exit for a quarter of a point more and then parted from its twin.
- **Twelve blocks late a bound is worth more,** since an exit decided in a spike lands deeper in it: with the stops at $6,000, R1 gains 3.9, 3.2 and 3.0 points at 1%, 2% and 5%, and R18 5.2, 2.1 and 0.7, with no run worse. The bound is asked when the exit is decided, not where it lands.
- **What a stop realises.** R1 at $6,000: 11.1% of what went in at worst without a bound, 6.2% to 6.4% with one of 1% to 5%, and a stopped campaign's gas goes from 1.5% to 0.5%. R18 at $6,000: 15.9% at worst, 9.4% at 2%, 16.3% at 5%. R18 at $2,000 and 1%: 8.7% at worst becomes 16.3%.

**What follows.**

- **For the owner's decision 11.** The setting exists and is off; the forward files are as they were. In sample a 2% bound was never worse than none on R1 (128 pairs of runs) and worse once on R18 (one pair of 64, by 0.4 points), and most of what it gained is two days at $6,000. That shows the mechanism does what it was built to do. It does not show that 2% is the number: two events decide every figure above.
- **1% is too tight at these sizes:** it is the gas the entry itself accepted. **5% is about where the live trader's own cap already sits** for a $6,000 position: 150 gwei was 4.8% of it on 5 August 2024 and 7.0% on 13 April. For a $2,000 position that cap was 14% and 20% on those days, above anything measured here.
- **Not to be used on a real position before it has a longest wait.** Neither the bound nor the live trader's five-times cap has one: an exit put off is tried again at every step for as long as gas stays over it. In the engine the run's loss limit is the only thing behind a held exit. Not built then: a longest wait, a fall past which the bound no longer holds, and the trader's gas-price cap in the engine, so that a backtest waits where the live trader would. The wait and the cap were built on 11 December (the entry above).
- **At $2,000 the question hardly arises:** the gas multiple keeps a small position out of the weeks in which an exit is dear. The bound is a setting for the size at which the multiple lets an entry in at 20 gwei and more.

## 9 December 2026, later: the stop, priced with the Safe's gas and fills a transaction could get

**The question.** The stop was studied on 8 December at a plain account's gas, a fixed 0.9 gwei and fills at the decision price. Each of those has since been corrected on its own: fills after the block's events (8 December), the Safe's gas (this morning). The owner is to set the stop of a forward rule (`docs/AUDIT.md`, decision 10: none, wider, or the 5% and 6% the files have). What does each choice make with all three corrections at once?

**How it was run.** `r1stopsafe-*` and `r18stopsafe-*`, 864 runs. R1's forward region (16 settings on the two 0.3% pools) with no stop and with stops of 5%, 8% and 12%; R18's frozen setting (8 runs on the four ETH pools) with none, 6%, 10% and 15%: the grids of 8 December. Every run charges the Safe's gas (`costs.gas_units: { open: 780000, close: 425000, swap: 455000 }`). Step by step: gas fixed at 0.9 gwei; each block's own gas, with a gas multiple of 100 and of 56 (56 lets in the entries the forward files make, whose 100 is counted at 930,000); then the files' entries with every action filled after the events of the block it lands in, 1 and 12 blocks after its decision (`sim.fill: block_end`). At $2,000, and from the gas paid on at $6,000 too. April 2023 to November 2026, in sample, on the laptop's store. "The forward case" is the nearest a backtest comes to a forward file traded live: the Safe's gas, each block's price, the files' entries, filled one block late.

| R1, 16 runs | No stop | 5% | 8% | 12% |
| --- | --- | --- | --- | --- |
| At 930,000 gas and 0.9 gwei (8 December) | +31.5% | +19.4% | +22.0% | +25.6% |
| The Safe's gas, 0.9 gwei | +29.9% | +17.8% | +20.4% | +24.0% |
| At the gas paid, a gas multiple of 100 | +15.4% | +6.1% | +7.9% | +9.8% |
| The files' entries (a multiple of 56) | +14.9% | +4.6% | +7.3% | +9.5% |
| Filled 1 block late: the forward case | +14.9% | +5.6% | +7.2% | +9.1% |
| Filled 12 blocks late | +14.4% | +4.4% | +6.4% | +7.7% |
| $6,000, the gas paid, a multiple of 100 | +19.9% | +10.1% | +12.0% | +14.5% |
| $6,000, the forward case | +15.2% | +3.3% | +7.4% | +9.8% |
| $6,000, filled 12 blocks late | +15.0% | +3.3% | +7.4% | +9.3% |

| R18, 8 runs | No stop | 6% | 10% | 15% |
| --- | --- | --- | --- | --- |
| At 930,000 gas and 0.9 gwei (8 December) | +52.5% | +41.3% | +31.4% | +34.6% |
| The Safe's gas, 0.9 gwei | +49.1% | +38.1% | +28.0% | +33.6% |
| At the gas paid, a gas multiple of 100 | +23.8% | +12.0% | +12.4% | +15.3% |
| The files' entries (a multiple of 56) | +18.6% | +7.2% | +4.8% | +5.6% |
| Filled 1 block late: the forward case | +18.5% | +9.4% | +5.2% | +7.0% |
| Filled 12 blocks late | +13.1% | +7.2% | +3.6% | +6.6% |
| $6,000, the gas paid, a multiple of 100 | +32.8% | +24.4% | +19.8% | +16.6% |
| $6,000, the forward case | +18.1% | +25.6% | +13.9% | +13.4% |
| $6,000, filled 12 blocks late | +14.2% | +22.0% | +8.7% | +10.8% |

The forward case in full. The periods are April 2023 to April 2025, May to August 2025 and September 2025 to November 2026, read off the equity line. A stop's loss is counted on what went into the campaign, as the stop itself is, and its gas is the campaign's, in the same terms. Lending the same dollars made +19.2% on USDC (+12.4%, +1.3%, +4.7%) and +17.7% on USDT.

| The forward case | Result | By period | Runs above zero | Drawdown, average and worst | Stops | A stop realises, on average and at worst | Of that, gas |
| --- | --- | --- | --- | --- | --- | --- | --- |
| R1, $2,000, no stop | +14.9% | +6.0%, +3.5%, +5.3% | 16 of 16 | 15.4%, 31.9% | | | |
| R1, $2,000, 5% | +5.6% | +0.3%, +0.9%, +4.4% | 16 | 7.4%, 18.9% | 24 | −5.8%, −7.1% | 1.4 |
| R1, $2,000, 8% | +7.2% | +3.0%, +1.5%, +2.6% | 14 | 9.4%, 32.4% | 14 | −9.5%, −11.9% | 1.7 |
| R1, $2,000, 12% | +9.1% | +6.0%, +3.5%, −0.5% | 16 | 10.0%, 22.0% | 8 | −14.6%, −14.7% | 2.3 |
| R1, $6,000, no stop | +15.2% | +3.6%, +5.2%, +6.2% | 15 | 16.1%, 31.5% | | | |
| R1, $6,000, 5% | +3.3% | −4.7%, +2.4%, +5.5% | 12 | 10.1%, 22.6% | 32 | −5.9%, −11.1% | 1.5 |
| R1, $6,000, 8% | +7.4% | +0.4%, +3.3%, +3.6% | 14 | 9.4%, 28.2% | 16 | −8.6%, −10.0% | 0.6 |
| R1, $6,000, 12% | +9.8% | +3.6%, +5.2%, +0.9% | 15 | 10.1%, 20.0% | 8 | −13.3%, −13.5% | 0.8 |
| R18, $2,000, no stop | +18.5% | −9.6%, +8.0%, +20.1% | 5 of 8 | 29.4%, 42.8% | | | |
| R18, $2,000, 6% | +9.4% | −7.7%, +8.4%, +8.6% | 5 | 21.5%, 35.1% | 39 | −6.4%, −8.7% | 0.8 |
| R18, $2,000, 10% | +5.2% | −13.4%, +7.9%, +10.7% | 5 | 28.6%, 48.9% | 28 | −11.1%, −13.4% | 1.0 |
| R18, $2,000, 15% | +7.0% | −17.1%, +7.5%, +16.6% | 4 | 32.8%, 52.3% | 16 | −15.7%, −19.8% | 1.7 |
| R18, $6,000, no stop | +18.1% | −14.2%, +9.4%, +22.9% | 6 | 36.5%, 50.2% | | | |
| R18, $6,000, 6% | +25.6% | +1.1%, +11.9%, +12.6% | 7 | 19.0%, 39.0% | 43 | −6.3%, −15.9% | 0.6 |
| R18, $6,000, 10% | +13.9% | −9.5%, +9.8%, +13.6% | 6 | 28.1%, 50.3% | 30 | −11.0%, −20.6% | 0.9 |
| R18, $6,000, 15% | +13.4% | −16.4%, +9.3%, +20.6% | 4 | 34.5%, 50.7% | 20 | −15.3%, −20.5% | 1.0 |

- **R1: no stop is ahead of every stop, in every row, every period and every setting.** Setting by setting it ended ahead in each of the eight 600-tick settings and level in the 1,200-tick ones, where a stop hardly ever fires. In the forward case the files' 5% stop costs 9.3 points of 44 months at $2,000 and 11.9 at $6,000, and buys half the drawdown: 7.4% on average against 15.4%, 18.9% at worst against 31.9%. The three corrections moved the level of every column and left that trade where 8 December had it, at 12 points.
- **All of it is the 600-tick range.** At 600 ticks no stop makes +25.4% with a drawdown of 28.6% on average, and the 5% stop +6.9% with 12.8%. At 1,200 ticks every column is +4.4% with a drawdown of 2.1%: the wider range does what the stop is for, and earns a quarter of what lending paid.
- **A wider stop is not a cheaper stop.** The 8% stop fires 14 times, leaves two runs below zero and a worst drawdown as deep as no stop's. The 12% stop fired once in 44 months, in all eight 600-tick runs, on 10 October 2025. The campaigns opened on 7 October show the whole order: the 5% stops sold from 15:32 UTC at a loss of 6.9%; the 8% stops between 19:30 and 20:52 at 9.3%; the 12% stops at 21:13 at 14.6%; and with no stop the hold limit ended them one or two weeks later at a loss of 5.4%. Until September 2025 a 12% stop is no stop, and since then it is the worst column. One event decides that, which is the point: a wide stop is hit only in the falls where selling costs most.
- **What a stop realises past its level is about the campaign's gas:** 0.8, 1.5 and 2.6 points past the 5%, 8% and 12% at $2,000, where the stopped campaigns paid 1.4, 1.7 and 2.3 points in gas, most of it for the close. The entry of 8 December counted a stop's loss on the starting capital (−6.3% for the 5% stop), which overstates the gap where a run had grown: of what went in it was −5.4%.
- **A stopped campaign pays about three times the gas of any other:** in R1's forward case at $2,000, 1.4% of the capital, against 0.5% for a campaign ended by its hold limit and 0.3% for a round trip. A stop fires when everyone is sending, and its close is five transactions. Two days show where that leads at $6,000, where the gas multiple had let the entry in:
  - **5 August 2024,** R1 with its 5% stop on WETH/USDT 0.3%: opened at 04:26 UTC, stopped at 06:25 with the base fee at 224 gwei. $476 of gas, 7.9% of the capital, and a loss of 10.4% of it.
  - **13 April 2024,** R18 with its 6% stop on WETH/USDT 0.05%: stopped at 19:56 UTC with the base fee at 206 gwei. $604 of gas, 10.1% of the capital, and a loss of 15.5% of it; filled twelve blocks late, at 302 gwei, $865 and 19.9%. With a 10% stop the same campaign was stopped twelve minutes later, as the base fee went from 232 gwei to 547 within a dozen blocks: filled there, its gas came to $1,434, 23.9% of the capital, and it lost 34.8%.
  - At $2,000 neither campaign existed: the gas multiple had kept the run out that week. It gates the entry. Nothing bounds what an exit pays in a backtest or a paper run (the live trader puts an exit off above five times its gas cap: the entry above).
- **Later fills cost little on average and a great deal on the worst day,** as on 8 December. Twelve blocks cost R1 up to a point and a half. R18 acts more often and loses up to 5 points, stop or no stop.
- **R18: the stops do not order, and the sign turns with the period.** The 6% stop is ahead of 10% and 15% in seven of the eight cells at the gas paid, with a drawdown of 18% to 22% on average against 25% to 36%, and the wider stops and no stop leave runs halted by the run's own 50% limit. Between 6% and none the sample does not decide: none is ahead at $2,000 (+18.5% against +9.4%, in five of the eight settings) and the stop at $6,000 (+25.6% against +18.1%, in five of eight). To April 2025 the stop saved 2 to 15 points; since September 2025 it has cost 10 to 12. Eight runs on one price path do not settle a choice whose sign depends on the year.
- **At the gas paid, R18's result is its two 0.3% pools.** In the forward case at $2,000 they make +31% to +58% under every stop, and the two 0.05% pools lose on average under every stop, −3% to −51%. With the files' stop, seven of the eight runs were above zero at a fixed 0.9 gwei; at the gas paid five are.
- **Against lending** no column of R1 gets there at the gas paid: +14.9% without a stop over the 44 months in which lending made +19.2% and +17.7%. R18 without a stop is level with it, at a drawdown of 29% on average.

**What follows.**

- **For the owner's decision 10.** On R1 the choice is between no stop and the files' 5%, and it is a price: 9 to 12 points of 44 months for half the drawdown. A wider stop is worse than either. On R18 a stop wider than 6% is worse on every count, and between 6% and none this sample cannot say. In every case the first bounds on a loss are the width of the range, the hold limit and the size of the position (`docs/DECISIONS.md`, L4).
- **No stop is not safe.** As on 8 December, the window holds no fall that did not bounce within two weeks, and the hold limit bounds a campaign's loss only as far as the range is narrow.
- **An exit's gas has no bound in a backtest, and that is new.** The gas multiple and the gas cap gate entries; a stop pays whatever the block asks, and on two days of 44 months that was 8% to 24% of a $6,000 position. Worth measuring before a real position: a stop that waits while its own exit would cost more than a set share of the position, against the fall it would sit through. It belongs with the audit's decision 11 on the exit's tolerance and retries. Built and measured the same day: the entry above.
- **R18's 0.05% pools** lose at the gas paid whatever the stop. The four forward band runs on them are to be read with that.
- The forward files stay as they are.

## 9 December 2026: the gas a campaign pays through the Safe

**The question.** Every backtest in this log charged a campaign 930,000 gas: 450,000 to open, 300,000 to close and 180,000 for a swap, the figures of a plain account (`config/mainnet.yml`, `costs.gas_units`). Live, each call goes through the Safe and its roles module as a transaction of its own. The fork test of 8 December put a round trip at 1.64 million. What do R1 and band farming (R18) make when they are charged that? In sample, April 2023 to November 2026, on the laptop's store, like the entry it corrects (8 December 2026, later).

**The measurement.** `crates/exec/tests/safe_fork.rs` on a fork of mainnet served from the node, now printing each transaction: a one-sided entry on USDC/WETH 0.05% and a close that sells the other token, through a Safe 1.4.1 and Roles v2.1.1 with the policy applied.

| | 8 December | 9 December | Charged from now on | The base config |
| --- | --- | --- | --- | --- |
| Open: the approval and the mint | 777,612 | 692,531 (102,572 and 589,959) | 780,000 | 450,000 |
| Close: the decrease, the collect and the burn | | 423,157 (181,822, 142,143 and 99,192) | 425,000 | 300,000 |
| Swap: its approval and the swap | | 452,475 (113,434 and 339,041) | 455,000 | 180,000 |
| Close with its swap | 864,116 | 875,632 | 880,000 | 480,000 |
| Round trip with one swap | 1,641,728 | 1,568,163 | 1,660,000 | 930,000 |

- A round trip is seven transactions. The two days differ by 85,000 on the open, at different blocks and prices: a mint costs more when its ticks are new to the pool, which was not checked. The figures charged are the higher of each, rounded up.
- A round trip that ends back in the value token needs no swap: 1,205,000 against the base config's 750,000.
- At ETH at $1,690 a round trip with a swap costs $0.42 at 0.15 gwei (today's median), $2.52 at 0.9 gwei, $14.03 at 5 gwei and $70.14 at 25 gwei (2023's median): 0.02%, 0.13%, 0.70% and 3.51% of $2,000.
- Not measured: a USDT pool, where the allowance has to be set to zero first (a transaction more); a close sent as one batch; a flip.

**How it was run.** `r1safe-*` and `r18safe-*` are the runs of the scorecard (`r1stop-*` and `r18stop-*` with their stops of 5% and 6%, `r1score-*`, `r18score-*`) with `costs.gas_units: { open: 780000, close: 425000, swap: 455000 }` in the file's `set` block and nothing else changed: R1's forward region, 16 runs on the two 0.3% pools, and R18's frozen setting, 8 runs on the four ETH pools. The base config keeps its figures, since the forward runs' identity hangs on them. `lpbot select scorecard` now says what its runs charge an action and never averages runs that differ in it.

| | Capital | Gas price | At 930,000 | At the Safe's 1,660,000 | The Safe's gas, the same entries |
| --- | --- | --- | --- | --- | --- |
| R1 | $2,000 | 0.9 gwei | +19.4% | +17.8% | |
| R1 | $2,000 | as paid | +7.9% | +6.1% | +4.6% |
| R1 | $6,000 | 0.9 gwei | +20.5% | +20.0% | |
| R1 | $6,000 | as paid | +8.7% | +10.1% | +1.9% |
| R18 | $2,000 | 0.9 gwei | +41.3% | +38.1% | |
| R18 | $2,000 | as paid | +15.3% | +12.0% | +7.2% |
| R18 | $6,000 | 0.9 gwei | +42.9% | +42.4% | |
| R18 | $6,000 | as paid | +23.4% | +24.4% | +22.7% |

The last column is explained below. By period, at $2,000, read off the equity line as the scorecard does:

| | April 2023 to April 2025 | May to August 2025 | September 2025 to November 2026 |
| --- | --- | --- | --- |
| R1 at 0.9 gwei, at 930,000 | +10.0% | +2.4% | +5.7% |
| R1 at 0.9 gwei, the Safe's | +9.3% | +2.1% | +5.3% |
| R1 at the gas paid, at 930,000 | +1.0% | +1.0% | +5.7% |
| R1 at the gas paid, the Safe's | +0.5% | +0.5% | +5.0% |
| R1 at the gas paid, the Safe's, the same entries | +0.2% | 0.0% | +4.3% |
| R18 at 0.9 gwei, at 930,000 | +15.5% | +12.4% | +8.5% |
| R18 at 0.9 gwei, the Safe's | +13.9% | +12.1% | +7.8% |
| R18 at the gas paid, at 930,000 | −3.9% | +10.5% | +7.9% |
| R18 at the gas paid, the Safe's | −5.1% | +9.8% | +6.6% |
| R18 at the gas paid, the Safe's, the same entries | −7.6% | +8.5% | +5.7% |
| Lending USDC | +12.4% | +1.3% | +4.7% |

- **At a fixed 0.9 gwei the Safe's gas is a plain cost.** The campaigns are the same, 16 a run for R1 and 34 for R18, and gas goes from 1.9% to 3.3% of the capital for R1 and from 3.9% to 6.9% for R18 at $2,000: 1.6 and 3.2 points of 44 months. At $6,000 it is half a point. No verdict changes.
- **R18 with its direction hedged away keeps +1.7% of its +38.1%,** down from +4.7%, and at the gas paid it is at −10.1%. It was a bet on direction before; the fees now pay for even less of the range.
- **At the gas paid, the same entries cost far more through the Safe** (the last column: the Safe's figures with a gas multiple of 56, which is a hundred round trips at 930,000, so the entries are those the base figures let in). R1 falls from +7.9% to +4.6% at $2,000 and from +8.7% to +1.9% at $6,000, where 11 of 16 runs end above zero and the worst campaign loses 12.2%. R18 falls from +15.3% to +7.2% and from +23.4% to +22.7%. This is the nearest a backtest comes to a file frozen on the base figures and traded through the Safe: its entries are decided at 930,000 and paid for at 1,660,000.
- **The gas multiple, counted in the Safe's units, wins back about half of that at $2,000 and more than all of it at $6,000.** `entry.min_gas_multiple: 100` refuses an entry smaller than a hundred round trips, and counts a round trip in the units the run is charged. At the Safe's figures the gas price that keeps a run out falls to 56% of what it was, about 8 gwei from about 15 at $2,000. It kept out or put off the entries whose gas was dearest: R1 +6.1% and +10.1%, R18 +12.0% and +24.4%. At $6,000 that is above the scorecard of 8 December, because the entries it refused, most of them in 2023 and 2024 when a round trip cost over 1% of the capital, lost on average (R1 made 11.2 campaigns a run instead of 13.5). It is the gas cap's finding again (R8, 8 December): at $6,000 a tighter gate on gas was worth more than it cost.
- **What costs is the exit in a crash, which nothing gates.** One run's campaign of 7 October 2025 (USDC/WETH 0.3%, 600 ticks, a 4% fall) shows it. At the base figures it was stopped on 10 October at 18:48 UTC, having paid $9.86 in gas, and lost $101.50. With the same entry at the Safe's figures its stop fired at 15:35, in the first leg of that day's fall, the campaign's gas came to $53.82, 2.7% of the capital, and it lost $137.60. With the gate at the Safe's figures the run waited 73 minutes for gas to ease before entering, paid $13.95 and lost $105.90. A close with its swap is 880,000 gas, sent when everyone else is sending.
- **Since September 2025, at the gas paid, R1 is level with lending and R18 a point or two above it:** R1 +5.0% (+4.3% with the same entries), R18 +6.6% (+5.7%), lending +4.7% on USDC and +4.3% on USDT. A campaign there cost R1 0.17% of $2,000 in gas and R18 0.26%, where the base figures had 0.13% and 0.15%.

**The twins at the Safe's gas** (`r1safetwin-fwd-*`, `r18safetwin-more-*`: the twins of 8 December with the same `set` line, at $2,000 and 0.9 gwei).

| | Twins | Average | Median | Best | The family | Twins at least as good |
| --- | --- | --- | --- | --- | --- | --- |
| R1 at 930,000 | 400 | +1.9% | +2.1% | +48.4% | +19.4% | 21 of 400 |
| R1 at the Safe's | 400 | +0.3% | +0.8% | +45.5% | +17.8% | 21 of 400 |
| R18 at 930,000 | 864 | −5.5% | −8.2% | +89.2% | +41.3% | 24 of 864 |
| R18 at the Safe's | 864 | −8.1% | −11.0% | +83.7% | +38.1% | 26 of 864 |

- **R1 keeps its distance:** 17.5 points over its average twin at either figure, and 21 twins of 400 do at least as well, as many as before. Its twins open 17.9 campaigns a run to its 16.1 and pay about as much more.
- **R18's lead over its best random set shrinks from 3.2 points to 0.6.** By set (a seed and a rate over the eight runs of pool and placement; these are 108 of the 138 sets it was held against on 8 December, the first 30 were not run again), the average set goes from −5.5% to −8.1% and none reaches the setting. But the best set trades at the lowest rate and loses 0.6 points to the Safe's gas, where R18, at 34 campaigns a run, loses 3.2: +37.5% against +38.1%. A rule that trades that often pays most for dearer actions.

**The forward paper runs** charge the base figures and stay frozen. To 9 December the sixteen band-farming runs have paid 0.3% of their capital in gas over 1.5 campaigns a run, the dip buyer's sixteen 0.1% and the regime family's twenty-eight, at $10,000, under 0.05%. Through the Safe that would be about 1.8 times as much: 0.2 points more so far for band farming and less for the others, beside results of −3.1%, +3.0% and −0.7%. Their gas multiple of 100 is counted at 930,000, so live they would enter up to a round trip of 1.8% of the capital, not 1%.

Reading them showed a wrong label. The scorecard puts the band runs on two lines: ten at the gas paid (−4.9%, 0.4% in gas) and six at "1 gwei" (0.0%). The six are the runs on the thinnest pools (one of the four USDC pools, two of the four USDT pools), which had not traded yet when the run was set up; a run named its gas by whether prices had been read by then, not by what its config asks for. All sixteen paid each block's own gas (0.19 to 4.47 gwei on average over a run). The label now follows the config, and the six runs' tables will say so once the paper runs restart on that build; their identity does not change.

**What follows.**

- **Every new screen charges the Safe's gas** (`docs/PIPELINE.md`, "How every candidate is scored"), its twins too, and a family screened before today is rescored before it goes on. The scorecards of 8 December stand as what they were: results at a plain account's gas.
- **R1 and R18 stay where they are, R18 with less room.** At today's gas neither loses its case to 730,000 gas more a campaign, and neither had much of one against lending to begin with. R18's margin over the best of its random sets is now inside a point.
- **A new file sets its gas multiple knowing the units:** 100 at the Safe's figures is a round trip of 1% of the capital, about what was meant. The forward files are not touched.
- **The stop is dearer again than its number** (`docs/DECISIONS.md`, L4): in a crash it pays the gas spike on a close of five transactions. That adds to the case for the hold limit and the size of the position as the first bounds on loss, and it is a reason to price the stop on honest fills and the Safe's gas together before the owner sets it (decision 10 of the audit).
- **For the owner:** a close sent as one batch through MultiSend would be one transaction instead of five and should use less gas; it needs a delegate call from the Safe, which the plan advises against (`docs/PLAN.md`, the open decision on batches). It was not measured.

## 8 December 2026, last: every position emptied on the 24 pools since 2023

**The question.** Everything else in this log is our own rules replayed on one price path. The audit's action 14 (the pipeline's C1) asks the chain instead: of every position anyone opened and emptied on the stored pools, which kinds ended ahead of holding their deposit, on which pools and in which markets, and do the providers who won keep winning? Its clusters of winners were to become S0 cards.

**How it was run.** `lpbot position-outcomes` on the node, 8 December 2026, 11:14 to 11:44 UTC: 22 minutes to fetch and store the position manager's 780 days before 2025 (the store now holds it from 1 January 2023), then under 7 minutes to replay 1,437 days block by block, the node's archive saying what each position first met held the block before. It wrote 467,622 positions emptied and followed from nothing (255,292 NFTs, 212,330 positions held in a pool directly), 13,994 emptied that began before 2023 (not counted), 987 emptied and not collected, and 13,345 still open. No event failed to add up, and for every one of the 467,622 what was collected equals what was withdrawn plus the fees, to the unit. The queries behind every table are in `docs/research/position-outcomes.sql`.

**How to read it.** "Against holding" is what a position paid out over its deposit, both valued at its closing price, minus one: the fees less what the price moving through the range cost. "Ahead" is the share of positions above zero. "Weighted" weighs each position by the dollars it deposited, and the dollar column applies the percentage to the deposit. The base token is the one that is not the dollar (WBTC in WBTC/WETH); the other is the quote token: dollars, or WETH in WBTC/WETH. Everything is before gas, and holding earns nothing here, where lending the dollars paid about 5% a year (the entry below). Nothing was fitted, but a cluster picked out of these tables is as mined as a corner of a grid, so each table is read in two halves, by the year a position opened.

### 1. Nearly all the dollars go in and out within one block

| Held | Kind | Positions | Deposited | Ahead | Median | Weighted | Against holding |
| --- | --- | --- | --- | --- | --- | --- | --- |
| The same block | NFT | 11,331 | $270.7 bn | 99.1% | +0.0003% | +0.0005% | +$1.3M |
| The same block | Pool | 199,692 | $1,453.2 bn | 99.0% | +0.0003% | +0.0014% | +$20.8M |
| Under an hour | NFT | 36,314 | $16.8 bn | 43.5% | 0.0% | −0.010% | −$1.7M |
| An hour to a day | NFT | 62,134 | $26.6 bn | 54.6% | +0.002% | −0.043% | −$11.4M |
| A day to a week | NFT | 64,550 | $15.4 bn | 53.0% | +0.009% | −0.125% | −$19.3M |
| A week to a month | NFT | 45,175 | $7.3 bn | 54.9% | +0.087% | −0.323% | −$23.6M |
| One to three months | NFT | 22,289 | $3.4 bn | 54.1% | +0.208% | −0.713% | −$24.2M |
| Over three months | NFT | 13,499 | $1.9 bn | 56.4% | +0.705% | +0.864% | +$16.2M |

- 211,023 positions (45%) and $1,724 bn of the $1,800 bn deposited went in and out in one block: liquidity placed in front of a single swap. 99% end ahead, by a thousandth of a percent a time, $22M in all. It needs the block builder's seat and is not a strategy of ours.
- Positions held in a pool directly for an hour or more are ahead 61% to 65% of the time and above zero weighted, on $4 bn; they are contracts, not people.
- From an hour to three months the typical NFT is ahead and the capital is behind: a position wins a little most of the time and loses several times that when it loses.

From here the tables leave out what was held under an hour and the stable pair: 200,502 positions on the volatile pools, $45.0 bn deposited.

### 2. The base rate: fees of 1.02%, and 0.15% behind holding

| Opened | Positions | Deposited | Ahead | Median | Weighted | Fees | Against holding |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2023 to 2026 | 200,502 | $45.0 bn | 52.5% | +0.004% | −0.149% | 1.021% | −$67.1M |
| 2023 and 2024 | 66,603 | $27.1 bn | 55.9% | +0.016% | −0.038% | 1.020% | −$10.2M |
| 2025 and 2026 | 133,899 | $17.9 bn | 50.8% | +0.001% | −0.318% | 1.023% | −$56.9M |

| Opened | Positions | Deposited | Ahead | Weighted | Fees |
| --- | --- | --- | --- | --- | --- |
| 2023 | 32,989 | $13.4 bn | 56.9% | −0.011% | 0.76% |
| 2024 | 33,614 | $13.8 bn | 54.8% | −0.063% | 1.27% |
| 2025 | 61,945 | $12.4 bn | 53.9% | −0.293% | 1.15% |
| 2026 | 71,954 | $5.5 bn | 48.0% | −0.375% | 0.74% |

- Providers earned 1.02% of their deposits in fees and the price moving through their ranges cost 1.17%. The fees are the same in both halves; the cost rose from 1.06% to 1.34%.
- Every year is worse than the one before, while the positions doubled and the capital in them more than halved.
- By pool, weighted: USDC/WETH 0.05% −0.02% on $15.3 bn; WETH/USDT 0.3% −0.38% (−$23M); WBTC/WETH 0.05% −0.37%; WBTC/WETH 0.3% −0.67%; USDC/WETH 0.3% −0.41%; WETH/USDT 0.05% −0.14%. Ahead: WBTC/USDC 0.3% +0.26% and WBTC/USDT 0.3% +0.30%, on $3.9 bn and $1.6 bn. The stable pair USDC/USDT 0.01%, left out above, is ahead 80% of the time and +0.03% a position.

### 3. What decides a position: whether the price was still there at the end

Weighted result, with the share ahead, by what the base token did between the opening and the emptying:

| Placed | Fell over 10% | Fell 3% to 10% | Within 3% | Rose 3% to 10% | Rose over 10% |
| --- | --- | --- | --- | --- | --- |
| Around the price | −1.72% (21%) | +0.07% (43%) | +0.29% (75%) | +0.21% (46%) | −2.48% (26%) |
| Base token above the price | +1.09% (80%) | +0.54% (79%) | +0.23% (63%) | −0.92% (30%) | −4.95% (16%) |
| Quote token below the price | −9.61% (12%) | −1.13% (30%) | +0.35% (71%) | +0.90% (80%) | +2.16% (79%) |

| Share of its life in range | Positions | Deposited | Ahead | Weighted |
| --- | --- | --- | --- | --- |
| All of it | 60,748 | $7.7 bn | 70.0% | +0.231% |
| Most of it | 65,971 | $13.9 bn | 45.3% | −0.186% |
| A quarter to three quarters | 42,592 | $11.9 bn | 45.2% | −0.200% |
| Under a quarter | 31,191 | $11.5 bn | 43.5% | −0.306% |

- A position that ends with the price within 3% of where it opened is ahead in 63% to 75% of cases, by 0.2% to 0.35%. One the price ran away from by over 10% loses 1.7% to 9.6%: six to thirty times the gain.
- The quote token below the price is a bet that the base token does not keep falling, and the base token above it a bet that it does not keep rising. Round 1 found this for our own runs ("a directional bet that earns fees"); it holds for every provider on the chain.

### 4. Placement, width and size

| Placed | Positions | Deposited | Ahead | Weighted | In range |
| --- | --- | --- | --- | --- | --- |
| Around the price | 161,403 | $22.4 bn | 50.0% | −0.223% | 82% |
| Quote token below the price | 21,210 | $11.9 bn | 65.0% | +0.010% | 34% |
| Base token above the price | 17,889 | $10.7 bn | 59.9% | −0.171% | 35% |

| Width | Positions | Deposited | Ahead | Weighted | Against holding |
| --- | --- | --- | --- | --- | --- |
| Under 0.5% | 5,569 | $2.7 bn | 56.0% | −0.059% | −$1.6M |
| 0.5% to 2% | 16,729 | $4.1 bn | 53.1% | −0.066% | −$2.7M |
| 2% to 6% | 28,548 | $8.2 bn | 51.3% | +0.033% | +$2.7M |
| 6% to 20% | 68,069 | $15.6 bn | 47.5% | −0.269% | −$41.9M |
| 20% to 100% | 63,426 | $11.3 bn | 54.5% | −0.239% | −$27.0M |
| Over 100% | 18,161 | $3.1 bn | 64.4% | +0.112% | +$3.5M |

| Deposited | Positions | Capital | Ahead | Weighted | Against holding |
| --- | --- | --- | --- | --- | --- |
| Under $1,000 | 47,741 | $0.02 bn | 49.5% | −0.808% | −$0.1M |
| $1,000 to $10,000 | 59,051 | $0.25 bn | 49.8% | −0.613% | −$1.5M |
| $10,000 to $100,000 | 56,954 | $2.1 bn | 53.4% | −0.351% | −$7.3M |
| $100,000 to $1M | 29,293 | $9.3 bn | 58.0% | −0.185% | −$17.1M |
| Over $1M | 7,463 | $33.4 bn | 63.2% | −0.122% | −$40.9M |

- Around the price holds half the capital and does worst. The quote token below the price is ahead most often and flat on its capital.
- All of the loss is in ranges 6% to 100% wide, where two positions in three sit.
- The larger the position, the more often it is ahead and the less it loses. At our size, $1,000 to $10,000, half the positions are ahead and the capital ends 0.6% behind, before gas.

### 5. No kind of position is ahead in both halves

Weighted result by where the range was placed and what the base token had done in the week before, positions opened in 2023 and 2024, then in 2025 and 2026:

| Placed | Fell over 10% | Fell 3% to 10% | Within 3% | Rose 3% to 10% | Rose over 10% |
| --- | --- | --- | --- | --- | --- |
| Around the price | +0.08%, −0.55% | −0.38%, −0.40% | −0.26%, −0.34% | −0.12%, −0.63% | +0.57%, 0.00% |
| Base token above the price | +0.02%, +0.38% | −0.21%, −0.08% | −0.47%, +0.08% | −0.25%, −0.11% | −0.51%, +0.12% |
| Quote token below the price | +0.38%, −0.14% | +0.14%, −0.39% | +0.29%, −0.31% | +0.21%, −0.96% | +0.45%, −0.29% |

- The quote token below the price (dollars, on the ETH pools), the family R1 belongs to, was ahead in every market of the first half and behind in every market of the second. What it earned was 2023 and 2024.
- Around the price is ahead in two cells of ten, both in the first half.
- One cell of fifteen is ahead in both halves: the base token above the price after it fell over 10% in a week (+0.02% on 569 positions, +0.38% on 2,919). One in fifteen is what chance gives. It is not a card.

### 6. The positions nearest R1

Dollars below the price on USDC/WETH 0.3% and WETH/USDT 0.3%, in a range 3% to 15% wide:

| Opened | The week before | Positions | Deposited | Ahead | Median | Weighted | Median days held |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2023 and 2024 | ETH fell 3% or more | 140 | $63M | 57.1% | +0.08% | −0.41% | 9.8 |
| 2023 and 2024 | Otherwise | 324 | $288M | 67.3% | +0.11% | −0.46% | 2.7 |
| 2025 and 2026 | ETH fell 3% or more | 451 | $167M | 61.2% | +0.08% | −0.82% | 2.1 |
| 2025 and 2026 | Otherwise | 753 | $350M | 57.2% | +0.03% | −3.12% | 2.5 |

- The 591 positions that entered roughly as R1 does ended ahead six times in ten and behind on their capital in both halves. The entry by itself is not an edge on the chain's evidence. What R1 adds is where it places the range (the zone crossed most) and when it leaves (after a round trip, at its stop, or at its limit of days); the forward run is the test of those.

### 7. Winners do not stay winners

43,811 addresses held these positions. The 1,399 with 20 or more hold 77% of the capital ($34.5 bn), and 35% of them are ahead in total. The 20 best made $32M against holding and the 20 worst lost $47M, of a net −$67M.

| Owners with, in each half | Owners | Ahead in 2023–24 | Ahead in 2025–26 | Ahead in both | Correlation of the weighted result | Correlation of the share ahead |
| --- | --- | --- | --- | --- | --- | --- |
| 20 positions or more | 53 | 34.0% | 30.2% | 5.7% | −0.13 | 0.55 |
| 5 positions or more | 314 | 44.3% | 40.8% | 18.2% | 0.00 | 0.35 |

| Owners with, in each half | In 2023–24 | Owners | Ahead in 2025–26 | Median later | Later against holding |
| --- | --- | --- | --- | --- | --- |
| 20 positions or more | Ahead | 18 | 16.7% | −0.40% | −$2.0M |
| 20 positions or more | Behind | 35 | 37.1% | −0.05% | −$1.2M |
| 5 positions or more | Ahead | 139 | 41.0% | −0.10% | −$5.0M |
| 5 positions or more | Behind | 175 | 40.6% | −0.17% | −$8.7M |

- Being ahead in the first half says nothing about the second: 3 of the 18 ahead in 2023–24 were ahead again, and 13 of the 35 behind.
- What does carry is the habit. The share of an owner's positions that end ahead correlates 0.55 between the halves, and 0.73 between an owner's odd and even positions in time order (535 owners with 20 of each), where the weighted result correlates 0.34 in that split and not at all across time. How often a provider is ahead is its style; whether its capital is ahead is the market it met.
- So a list of "the providers who won most" is not a signal. Round 3's 18 providers from revert.finance did not beat holding either.

### What it leaves out

- **Positions still open.** 12,020 followed from nothing on the volatile pools. Under $10,000: 10,095 positions, a median 314 days old, 50.6% ahead, 4.4% behind on their capital. $10,000 to $1M: 1,867, 46.5% ahead, 3.2% behind. Over $1M there are 58, with $3.9 bn of deposits counted each time they were made, most of it three positions filled and emptied hundreds of times. The positions nobody closed do not hide the winners.
- **Gas.** None is charged. A round trip through the Safe measured 1.64 million gas: 0.0015 ETH at 0.9 gwei, about $2.50 with ETH near $1,700, a further 0.12% of $2,000 a position.
- **Positions from before 2023** that were emptied in the history (13,994): what they first put in is not known.
- **A position used again** counts once per emptying, and a vault or a manager contract is one owner.
- **Prices** are each pool's own, at the block of each movement.

### What follows

- **No S0 card comes out of the study.** No kind of position, by placement, width, size, pool or the week before, is ahead in both halves by more than chance gives. That is a result: sorted by what a provider could know at the opening, no group of positions on the chain made money in both halves.
- **It sets the bar instead.** The average position held an hour or more ends 0.15% behind holding before gas, and 0.6% behind at our size. A family goes forward against that, which is why its gates compare it with its random-entry twins and with lending, not with zero.
- **Staying in range is the whole game, and nobody on the chain shows a way to know it in advance.** Seven in ten win when the price is still there; the rest lose several times as much. Our candidates are bets that it stays or comes back (R1 on a bounce, R18 on a sideways market), and the scorecard already says how much of each result is fees and how much is direction.
- **C4 as written is dropped:** it filters entries on what "the providers who won most in C1" do, and there is no such stable group. A flow signal from all providers' mints and burns (B10) would be a different idea and needs its own card.
- **Nearly all the liquidity deposited is there for one block.** It takes the best swaps before a resting range sees them, which may be why every year since 2023 is worse. Not measured here.
- **The files stay for checks, not for mining.** A card can now say what the chain's positions of its kind did (section 6 for R1), next to its random twins.

## 8 December 2026, later: lending, the scorecard, the stop, the twins and R14

**The question.** The audit (`docs/AUDIT.md`) left four things unmeasured for the two candidates forward at the owner's size, R1 and band farming (R18): what lending the same dollars paid, what they make at the gas actually paid and at $6,000, whether they earn fees or a bet on direction, what the stop costs, and how they stand against random-entry twins of every forward setting. All of it is in sample, April 2023 to November 2026, on the laptop's store.

**The lending benchmark.** Aave v3 on Ethereum, the supply income index (`getReserveNormalizedIncome`), read from the node's archive at the first block of each month.

| | April 2023 to November 2026 | April 2023 to April 2025 | May to August 2025 | September 2025 to November 2026 |
| --- | --- | --- | --- | --- |
| Lending USDC | +19.2% | +12.4% | +1.3% | +4.7% |
| Lending USDT | +17.7% | +11.4% | +1.3% | +4.3% |
| Holding ETH | −8.5% | | | |
| Half ETH, half dollars | −4.3% | | | |

- **R3, the stable pair, fails its benchmark.** USDC/USDT 0.05% around the price made +9.4% on average and +14.0% at best over the same 44 months, with a 19% mark drawdown in one hour. Lending the same dollars made +19.2% with none. R3 is dropped.
- From here, lending is the benchmark of every family counted in dollars. Holding dollars at 0% was too easy a bar.

**The scorecard** (`r1score-*`, `r18score-*`, and the runs at $2,000 and 0.9 gwei in `r1stop-*` and `r18stop-*`). R1 is its forward region, 16 runs: falls of 4% and 5%, 600 and 1,200 ticks, 7 and 14 days, on the two 0.3% pools. R18 is its frozen setting on the four ETH pools, placed or moved, 8 runs. Direction is what a short of the ETH held would have offset; hedged is the result with that short, at no cost.

| | Capital | Gas | Result | Above zero | Fees | Gas | Direction | Hedged | Campaigns a run | Drawdown, average |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| R1 | $2,000 | 0.9 gwei | +19.4% | 16 of 16 | 42.4% | 1.9% | +4.5 | +14.9% | 16 | 7.2% |
| R1 | $2,000 | as paid | +7.9% | 16 of 16 | 25.7% | 3.0% | +2.0 | +5.8% | 10 | 7.0% |
| R1 | $6,000 | 0.9 gwei | +20.5% | 16 of 16 | 42.6% | 0.6% | +4.3 | +16.2% | 16 | 7.1% |
| R1 | $6,000 | as paid | +8.7% | 15 of 16 | 29.8% | 3.9% | +2.2 | +6.5% | 14 | 7.8% |
| R18 | $2,000 | 0.9 gwei | +41.3% | 7 of 8 | 119.2% | 3.9% | +36.6 | +4.7% | 34 | 17.3% |
| R18 | $2,000 | as paid | +15.3% | 5 of 8 | 71.6% | 10.6% | +20.5 | −5.3% | 26 | 20.1% |
| R18 | $6,000 | 0.9 gwei | +42.9% | 7 of 8 | 119.0% | 1.3% | +35.9 | +7.0% | 34 | 16.9% |
| R18 | $6,000 | as paid | +23.4% | 7 of 8 | 88.8% | 9.1% | +24.9 | −1.4% | 30 | 20.5% |

By period, a run, at $2,000:

| | April 2023 to April 2025 | May to August 2025 | September 2025 to November 2026 |
| --- | --- | --- | --- |
| R1 at 0.9 gwei | +10.0% | +2.8% | +6.6% |
| R1 at the gas paid | +1.0% | +1.1% | +5.7% |
| R18 at 0.9 gwei | +15.5% | +18.1% | +7.7% |
| R18 at the gas paid | −3.9% | +13.2% | +6.0% |
| Lending USDC | +12.4% | +1.3% | +4.7% |

This table dates a campaign's whole result at its close, in points of the starting capital. `lpbot select scorecard`, built later the same day, reads a period off each run's equity line instead: a campaign open across a boundary is split at its mark, and a period's change is on the equity it began with, as lending's is. It gives +10.0%, +2.4%, +5.7% for R1 at 0.9 gwei and +1.0%, +1.0%, +5.7% at the gas paid; +15.5%, +12.4%, +8.5% and −3.9%, +10.5%, +7.9% for R18. The lines above it are the command's to the tenth. The reading below stands with either: over the last 15 months R1 is a point above lending, and R18 two to four.

- **At the gas paid, R1 made +7.9% in 44 months, less than half of lending.** Most of the difference is entries that never happened: `entry.min_gas_multiple: 100` keeps a $2,000 run out above about 15 gwei, so before May 2025 a run opened 2.3 campaigns where the 0.9 gwei runs opened 7.9.
- **Only the last 15 months are at today's gas, and there the candidates are a point or two above lending:** R1 +5.7% to +6.6%, R18 +6.0% to +7.7%, lending +4.3% to +4.7%. That is 5 campaigns a run for R1 and 12 for R18.
- **R1 earns fees; R18's setting is a bet on direction.** With direction hedged away R1 keeps +14.9 of its +19.4 points. R18 keeps +4.7 of +41.3, and at the gas paid it is below zero. Its dips came back; the fees did not pay for the range.
- **$6,000 adds about a point at 0.9 gwei.** At the gas paid it adds campaigns, since the gas multiple lets more entries through.
- **The profit is concentrated.** The best three campaigns make 15 to 16 of R1's 17 to 22 points a pool, and 32 to 35 of R18's 35 to 48.
- **Worst campaigns:** −8.2% for R1 and −11.6% for R18, against stops of 5% and 6%.

**The stop** (`r1stop-*`, `r1stop-route-*`, `r18stop-*`).

| R1, 16 runs | Result | By period | Drawdown, average and worst | Stops a run | A stop realises |
| --- | --- | --- | --- | --- | --- |
| No stop | +31.5% | +17.1%, +6.5%, +8.0% | 15.8%, 31.5% | | The hold limit ends the worst campaign at −7.9% |
| 5% | +19.4% | +10.0%, +2.8%, +6.6% | 7.2%, 17.6% | 1.8 | −6.3% |
| 8% | +22.0% | +13.4%, +4.4%, +4.2% | 8.8%, 23.9% | 1.0 | −10.3% |
| 12% | +25.6% | +17.1%, +6.5%, +2.0% | 9.4%, 19.2% | 0.5 | −17.2% |

- **For R1 the 5% stop costs 12 points in 44 months and buys half the drawdown.** No stop was ahead in every period and in all 16 runs. The whole difference is at 600 ticks (+54.4% against +30.9%); at 1,200 ticks the stop hardly fires (+8.7% against +7.9%).
- **A stop realises 1.3 to 5 points more than its level,** and these fills are at the decision price (`docs/AUDIT.md`, F7): the true figure is worse.
- **Routed swaps add 1 to 1.5 points a run** at every stop; a 5% stop then realises −6.0% in place of −6.3%.
- **For R18 nothing is clear.** No stop +52.5%, 6% +41.3%, 10% +31.4%, 15% +34.6%, each 7 of 8 runs above zero, with drawdowns of 29%, 17%, 26% and 32% on average and up to 54%. Eight runs do not order four stops.
- **No stop is not safe.** The window holds no fall that did not bounce within two weeks. The hold limit bounds a campaign's loss only as far as the range is narrow.

**The twins of every forward setting** (`r1twin-fwd-*`, `r18twin-other-*`, `r18other-*`; rates from `r1twin-pilot-*`).

- **R1 at 600 ticks stands well clear of random entries.** Against 50 twins a pool and hold (25 seeds at two rates, 20 to 28 campaigns), the twins average about zero and 0 to 4 of 50 match each setting. The 5% fall with 14 days beat all 50 on both pools.
- **R1 at 1,200 ticks does not.** 4 to 28 of 50 twins match each setting; on USDC/WETH with 14 days after a 4% fall, more than half do.
- **The forward region as a whole:** against 50 random sets of 8 runs (one seed and rate across both pools, widths and holds), the sets average +1.9%, the best +19.7%, and 1 of 50 matches the region's +19.4%. For the 600-tick half it is 1 of 50, for the 1,200-tick half 7 of 50.
- **R18 on the pools its first twins left out** (the 1% ETH pools and the WBTC pools, 30 twins a pool and placement): the setting beat its twins' median in 6 of 8 cases and the best twin in 2 of 8, both on the WBTC pools with the range left in place (+28.4% and +20.4%). Moved after the price, it made +0.7% to +1.6% on three of the four pools, no better than random.
- **R18 against as many random sets as its family tried settings** (`r18twin-more-*`: 108 sets more on the four ETH pools, 138 with the first 30). No random set reached the setting's +41.3%. The best made +38.1%, the next +30.9% and +30.7%; the sets average −5.8%, and 39 of 138 ended above zero. Pair by pair, the setting beat all 138 twins on two of the eight pool-and-placement pairs and all but 1 to 5 on five more; on the one it lost (WETH/USDT 0.05%, left in place, −15.7%) 33 twins did better.
- **So the strict bar is met, by three points, and that settles less than it sounds.** The setting is the best of about 137 its family tried, and the best of 138 random draws came within three points of it. A best-of-many that close to the best random draw is what choosing looks like with or without a signal.

**Fills a transaction could get** (`r1fill-*`, `r18fill-*`, `fwdfill-*`; `sim.fill: block_end`, built for this). The engine's default fills an action on the pool as it stood before the first event of the block it lands in, which for a stop is the price it was decided at (`docs/AUDIT.md`, F7). With `block_end` it is filled after that block's events, 1, 2 or 12 blocks after the decision.

| | Default | End of block, 1 later | 2 later | 12 later |
| --- | --- | --- | --- | --- |
| R1 with its 5% stop, 16 runs | +19.4% | +20.3% | +21.9% | +22.5% |
| R1 with no stop | +31.5% | +31.4% | +33.7% | +33.8% |
| A 5% stop of R1 realises, 29 stops | −6.3% | −5.8% | −6.1% | −5.9% |
| R18's setting with its 6% stop, 8 runs | +41.3% | +48.6% | +46.4% | +50.3% |
| A 6% stop of R18 realises, 46 to 48 stops | −7.7% | −7.2% | −7.1% | −7.3% |
| The forward files, 4 December: a regime stop | −5.6% to −7.0% | −6.0% to −6.1% | | −10.6% to −11.4% |
| The forward files, 4 December: a band stop | −6.4% to −7.4% | −6.2% to −6.5% | | −11.7% to −12.4% |

- **Over 44 months, later fills cost nothing.** Results were a point or more higher, and stops realised a little less: after most stops price steadied or came back within minutes, and entries a block or twelve later missed nothing.
- **On 4 December they doubled the loss.** That fall went on for sixteen blocks after the stops were seen, and a fill twelve blocks late lost 11% to 12% in place of 6%. With it the forward regime runs stand at −7.0% to −9.0% and the band runs at −11.8% to −13.4%.
- **So the average is not the risk.** The default fill is a fair estimate of a typical stop and the wrong one for a crash, which is when a stop matters. On a pool that does not trade every block the two fills bracket the truth: `block_end` waits for the next block with an event.

**A gas cap on R1's entries, R8** (`s1-r8-gascap-*`; `entry.max_gas_gwei`, built for this; at each block's gas).

| Capital | No cap | 20 gwei | 10 gwei | 5 gwei |
| --- | --- | --- | --- | --- |
| $2,000 | +7.9% | +7.9% | +7.9% | +8.0% |
| $6,000 | +8.7%, 15 of 16 above zero | +11.5%, 16 of 16 | +9.5% | +9.7% |

- At $2,000 the cap does nothing: the gas multiple already keeps a run out above about 15 gwei.
- At $6,000 it never hurt and a 20 gwei cap added about three points, by dropping the entries that paid most for gas (6.5 gwei on average without it, 4.2 with).
- R8 is a setting to carry, not a family: new files set it to what the live trader enforces.

**R14, R1's range placed before the fall** (`s1-r14-*`, 292 runs; `entry.min_gap_ticks`, built for this). The card's idea (`docs/PIPELINE.md`): do not wait for the fall and enter with everyone else at the gas of that hour; leave a range of dollars 3% to 5% below the price and let the fall come to it. One-sided, at least 300 or 500 ticks below the price, 600 or 1,200 wide, left in place, out on the first round trip or after 7, 14 or 30 days, placed again a day later; with and without a calm-day gate (the day's volatility at most 3%) and a 5% stop; distance 0, the same order right under the price, as the control. $2,000 a run on the two 0.3% pools, April 2023 to November 2026. The setting named before the runs: 300 ticks away, 600 wide, 14 days, no gate, no stop.

| | At 0.9 gwei | At the gas paid |
| --- | --- | --- |
| The named setting, USDC/WETH and WETH/USDT | −4.5% and −7.8% | −50.5% and −50.2%, both stopped by the run's 50% loss limit |
| Distance 0 (the control), 48 runs | −43.2%, 1 above zero | −44.1%, 3 above zero |
| 300 ticks away, 48 runs | −22.6%, 9 above zero | −41.4%, 4 above zero |
| 500 ticks away, 48 runs | −9.7%, 16 above zero | −31.6%, 10 above zero |
| Away, no stop, no gate, 24 runs | +9.3%, 13 above zero | −18.4%, 7 above zero |
| Away, no stop, the calm-day gate, 24 runs | +2.4%, 12 above zero | −27.0%, 7 above zero |
| Away, with the 5% stop, 48 runs | −38.2%, none above zero | −50.3%, none above zero |
| For comparison: R1's forward region, lending | +19.4%, +19.2% | +7.9%, +19.2% |

- **It fails the screen everywhere.** No cell of the grid comes near lending or R1, and at the gas paid 97 of 144 runs lost half their capital. The named setting lost at both gas prices on both pools.
- **Where the money went, for the named setting on USDC/WETH at 0.9 gwei:** fees +162.8 points of the capital, price −157.6, gas −9.7. Of its 95 campaigns, 33 were never reached and cost only their gas (−2.7 points together); 12 came back up through the range and were taken out on the round trip (+38.4, about +3% each); 49 were reached, did not come back within 14 days and were closed at the limit (−40.3: they earned 122.6 points in fees and lost 157.6 on price, 3.2% a campaign).
- **It is a put sold every two weeks.** The round trip caps what a campaign can win at its fees; nothing caps what it loses while it holds the ETH it bought. The fees are large, about 2.5% of the capital for each fortnight in range, and the falls cost more.
- **Distance helps and does not rescue it:** each step away from the price lost less (−43%, −23%, −10% at 0.9 gwei), because fewer orders fill. The calm-day gate made it worse, and the 5% stop turned every run negative: a stop on an order that is always in the market realises each fall in turn.
- **Gas alone sinks it at $2,000:** an order placed again every one to four weeks paid 34% of the capital in gas over 44 months at the gas of the time, 10% at 0.9 gwei. A cap of 3 or 5 gwei on the named setting changed little (−52.2% and −51.0% on USDC/WETH, −39.3% and −36.2% on WETH/USDT).
- **What it says about R1.** The same range without the trigger loses. What R1 has is not the position below the price but the choice of which falls to buy: a fast one, entered once, about 25 times in 44 months against R14's 95. That agrees with the twins above, and it is the part of R1 that rests on the fewest observations.

**Gas through the Safe** (measured on a fork of mainnet, `crates/exec/tests/safe_fork.rs`): an open used 777,612 gas and a close 864,116, against the 450,000 and 480,000 the engine charges. A round trip through the Safe and its roles module costs 1.77 times what every backtest assumes. At 0.9 gwei that takes R1's gas from 1.9% to about 3.4% of the capital over 44 months; at the gas paid, from 3.0% to about 5.3%.

**Verdicts.**

- **R1:** its entry signal is real against random entries at 600 ticks, and it earns fees more than direction. But at the gas its history really paid it made less than half of lending, and at today's gas it is a point or two above lending on five campaigns. Its 1,200-tick settings are not told from random and trade too rarely; they stay forward only because the files are frozen.
- **R18:** a bet on direction that the sideways gate happened to time. Hedged it makes about nothing, and at the gas paid less than nothing. No random set of 138 matched it, by three points: the best of its family's 137 settings against the best of as many random draws.
- **R14:** fails S1. An order resting below the price is a put sold again and again; its fees do not pay for the falls it buys.
- **The stop** is the owner's risk limit, not a setting to tune: decision 10 below.
- **R3:** dropped against lending.

**What follows.** Lending goes into the scorecard as the dollar benchmark. The engine's gas units should be set from the Safe's measured figures before the next screen. For the owner: whether a rule carries no stop, a wider stop or the 5% the forward files have is a risk decision to take before any real position, knowing that the stop cost 12 points in sample, halved the drawdown, and in the one crash of the forward window sold 6% down at best and 11% down at a live delay.

## 8 December 2026: the audit, and corrections to this log

The first full audit of the strategies is in `docs/AUDIT.md`: the forward results to 8 December, the evidence behind each family, twelve findings and an action plan. It found the statements below wrong, or stronger than their evidence. The entries are left as they were written; read them with these.

- **"Next to the price"** (the entries of 20 and 27 November and of 1 to 4 December, for the anchored, regime, R1 and R5 runs). Every one of those runs used the default placement, `entry.place: zone`: the range crossed most over 90 days among those crossed within the last 7. Right next to the price is `entry.place: nearest`, and on R1 it lost in all 16 runs (4 December).
- **R1's random twins** (2 December, later): "2 of the 50 random sets did as well", read as about one in twenty-five. Thirty of those 50 sets trade two to eight times as often as R1 and were already known to lose more. Among the 20 sets at R1's own number of campaigns, 2 did as well: one in ten, as the entry of 2 December first said. The best random set made +43.2% against the setting's +24.6%.
- **"The one family that held up"** (20 November, the fast-move entry). Three of its four chosen settings were below zero in the second half (+1.6%, −3.3%, −0.7% and −1.5%), and the four were the best of 96 in sample.
- **"Forward since 1 November"** for the regime files. They were committed on 27 November, so 1 to 27 November is a replay of days already past.
- **R18's "plateau at holds of one and two weeks"** (1 December, late). Among the 48 neighbours, 14-day holds averaged +28.1%, 7-day holds +7.0% and 30-day holds −1.0%; at 14 days, 450 and 600 ticks averaged about +40% and 900 and 1,200 ticks about +16%. It is a ridge at 14 days and the two narrower widths; the median of all 48 is +8.5%.
- **"Pools it was not chosen on"** (R1 and R18 at S3). They share ETH's price path with the pools the setting was chosen on, so they are not an independent test.
- **"Three blocks of latency"** (every S3). The engine fills an action on the pool's state before the first event of its due block. With no pool event in between, the fill is the decision price at one block or at three, so those rows test little (`docs/AUDIT.md`, F7).

## 4 December 2026, later: R2, R1's trend exit, at S1

**The question.** R2 (`docs/PIPELINE.md`): does R1 do better with a way out when the trend turns? The trend exit (`exit.trend_min_pct`) closes a campaign once ETH's change over `regime.trend_window` has fallen below a threshold. In the regime family's runs without a gate, the 5% stops made 78% of the losses.

**The test.** `s1-r2-trendexit-usdc` and `s1-r2-trendexit-usdt`, 160 runs: R1's forward region (as in `r1place-*`, in the range where price crossed most within the week), with exits at −20%, −15%, −10% and −5% over 30 days and over 7 days, and with none, which is R1 itself and reran to +16.7% and +22.1%. No entry gate. $2,000 a run, gas fixed at 0.9 gwei, swaps through the pool traded, April 2023 to November 2026.

| Trend window | Exit below | USDC/WETH 0.3% | WETH/USDT 0.3% | Runs better than R1 |
| --- | --- | --- | --- | --- |
| None (R1) | | +16.7% | +22.1% | |
| 30 days | −20% | +10.3% | +11.6% | 0 of 16 |
| 30 days | −15% | +7.7% | +9.4% | 0 of 16 |
| 30 days | −10% | +3.7% | +7.3% | 0 of 16 |
| 30 days | −5% | +3.4% | +5.7% | 0 of 16 |
| 7 days | −20% | +16.9% | +17.4% | 4 of 16 |
| 7 days | −15% | +13.0% | +13.1% | 0 of 16 |
| 7 days | −10% | +2.7% | +3.3% | 0 of 16 |
| 7 days | −5% | +1.7% | +4.1% | 1 of 16 |

- **Every exit cut R1's winners more than its losses.** R1's stops cost 11.1 and 11.8 points a run over the 44 months; with an exit at −10% to −20% they cost 4.4 to 8.0. But the campaigns that ran their full hold, which made 19.8 and 23.1 points in R1, made 7.1 to 18.9, and the trend exits themselves came to about nothing (−1.8 to +0.2 points). R1 buys after a fall, when the trend is down, so an exit keyed to the trend closes campaigns before the bounce they are there for.
- **Tighter exits churn.** At −5% the exit fired 16 to 22 times a run, and campaigns went from 15 to 17 a run to 22 to 24.
- **The one tie** is the loosest exit over the shortest window, a 20% fall within 7 days, which fired four to five times a run. On USDC/WETH it matched R1 in every period (+9.9%, +1.8% and +5.1% from April 2023 to April 2025, the summer of 2025 and September 2025 on, against +9.7%, +1.8% and +5.1%); on WETH/USDT it lost 4.7 points, in two of the three periods.
- **Paired with the same gate on entry**, as `docs/DESIGN.md` suggests, the exit makes R1 a gated rule, which S1 already screened: choosing a gate did not beat the family's average, and on WETH/USDT no gate did best (2 December 2026).
- **Verdict.** R2 fails S1: no window or threshold beat R1 itself, and 15 of the 16 lost to it. R1 keeps its exits: the 5% stop, the round trip and the hold. R2 is dropped.

**What follows.** The next screens: R8, a gas cap on entries, once B4 is built; then R7, R16 and R15.

## 4 December 2026: where R1 places its range

**The question.** R1's forward runs (`forward-dip-*`) entered nothing on 3 December 2026. That morning ETH fell as much as 5.8% and 5.7% within four hours on the two 0.3% pools, past their 4% and 5% triggers, to $1,430 and $1,434, below the previous week's low of $1,585 and $1,610. Gas was not the cause (0.4 to 1.5 gwei as the fall began). The cause is where R1 puts its range. The engine's default, `entry.place: zone`, enters only a range price crossed within the shortest zone lookback (seven days), the one crossed most among those within a width of the price. At a new low no range below the price qualifies. Later that day the four-hour fall was smaller: the regime runs' 3% trigger fired from 20:09 UTC, R1's 4% and 5% did not. Every R1 run so far, S1, S3 and forward, used the default, although R1's card said "next to the price". Would a range right next to the price, crossed or not (`entry.place: nearest`), have done better?

**The test.** `r1place-usdc` and `r1place-usdt`: the forward region (falls of 4% and 5% within four hours, 600 and 1,200 ticks, holds of 7 and 14 days, a 5% stop, a day's wait) with each placement. $2,000 a run, gas fixed at 0.9 gwei, swaps through the pool traded, April 2023 to November 2026, 32 runs. The zone runs at S3's centre reran to S3's figures (+26.3% and +23.0%). Then `r1place-dec-*`: the same 32 runs from 1 December 2026, the forward window's first day, to the newest stored block on 4 December, at each block's gas, on the node.

| Pool | Placement | Average | Above zero | Worst, best | Campaigns | Fees | Gas | Drawdown |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| USDC/WETH 0.3% | zone | +16.7% | 8 of 8 | +1.9%, +36.8% | 15 | 38.7% | 1.7% | 7.2% |
| USDC/WETH 0.3% | nearest | −30.5% | 0 of 8 | −46.3%, −20.3% | 62 | 105.0% | 6.6% | 37.8% |
| WETH/USDT 0.3% | zone | +22.1% | 8 of 8 | +9.1%, +48.8% | 17 | 46.1% | 2.0% | 7.2% |
| WETH/USDT 0.3% | nearest | −34.5% | 0 of 8 | −46.8%, −4.9% | 61 | 106.1% | 6.6% | 42.1% |

- **Next to the price was worse in all 16 pairs,** by 28 to 86 points. It made about four times the campaigns: 33 to 70 a run that zone did not make, the falls zone skips. 43% of those went up, and together they lost 26% to 60% of the capital. Next to the price earned more than twice the fees and paid three to four times the gas, and price took more still.
- **By period,** averaged over a pool's eight runs, zone against nearest: April 2023 to April 2025 +9.7% and +10.2% against −21.4% and −20.0%; the summer of 2025 +1.8% and +3.5% against +2.0% and +2.4%; September 2025 to November 2026 +5.1% and +8.3% against −11.1% and −17.0%.
- **Month by month,** next to the price was ahead in 14 and 13 of the 44 months and behind in 21 and 22. It was never more than 2.8 points ahead in a month, and as much as 8.7 behind (USDC/WETH, November 2026, as ETH slid from $2,250 to about $1,650).
- **The forward days.** From 1 December, the zone runs made no entry, the same as the paper runs, run for run. Next to the price, every run entered at 05:56 to 06:01 UTC on 3 December. On USDC/WETH that was $1,469 to $1,559 at 600 ticks, which went out on its round trip at +6.7%, and $1,383 to $1,559 at 1,200 ticks, still open at +4.3%. On WETH/USDT the figures were +6.6% and +4.1%. The one fall the rule skipped paid; over 44 months such falls did not.
- **Verdict.** The placement is part of R1's rule, not a detail. Providing below the price only where price has traded within the week skips falls to new lows, and on these pools those kept falling more often than they came back. The forward runs stay as frozen: their quiet on 3 December was the rule doing what it was tested to do. R6, levels instead of next to the price, is answered for R1: R1 has used levels from the start.

**What follows.** R1's card and the pipeline now say where its range goes.

## 2 December 2026, at the end: R4 at S3, counted in ETH

**The question.** Does R4's screen result hold: WBTC/WETH counted in ETH, a range around the ratio entered after it went sideways?

**The test.** `r4s3-*`, 174 runs, $2,000 converted once into ETH, gas fixed at 0.9 gwei unless said, swaps through whichever WBTC/WETH pool gives most, April 2023 to November 2026. The setting is the one with the best worst pool at S1: 300 ticks around the price, entered once the ratio had gone sideways over three days (straightness at most 0.2), out at a 5% loss or after 30 days, a day's wait, hourly looks. It made +54.7% on 0.05% and +57.9% on 0.3%, about 100 campaigns each, drawdowns of 25% to 27%. Fees were about 256% of the capital on each pool, and the rest of price took nearly as much.

| Test | What it showed |
| --- | --- |
| Neighbours: widths of 150 to 600 ticks, holds of 14 to 60 days, stops of 3% to 8% (54 runs) | 51 above zero, +28.3% and +39.7% on average; longer holds did better |
| The sideways check: over 2, 3 or 5 days, straightness at most 0.15, 0.2 or 0.25 (18 runs) | All 18 above zero, +20.0% to +93.3% |
| Pace: looks every 15 minutes, hourly or every four hours, a wait of half a day to two days (18 runs) | All 18 above zero, +19.1% to +80.9% |
| Three blocks of latency | −4.4 to +8.7 points |
| Swaps through the pool traded instead of routed | 3 to 6 points less on 0.05%, 12 to 20 points less on 0.3% |
| Gas at 5 gwei, today's 99th percentile | 41 to 73 points less: every hold lost on 0.05% (−3.9% to −25.4%), and on 0.3% the 14-day hold lost (−20.2%). About 100 campaigns of an open, a close and swaps at $2,000 is where gas bites |
| The pools it was not chosen on, 0.01% and 1% | About nothing: −3.7% to +6.1%, 30 to 48 campaigns |
| Random-entry twins: the same range, exits and wait, entered at random hourly looks (60 runs, rates bracketing its campaigns) | The twins made money too: +42.3% on average over both pools against its +56.3%, 56 of 60 runs above zero, and 9 of the 30 random sets matched or beat it (the best +100.2%) |
| Bootstrap by month | 27 months up, 17 down; the 10th percentile −6.0%, 88% of draws above zero |
| Benchmarks in ETH | Holding WBTC instead made +129.2%, half of each +64.6%: it beat holding ETH and lost to both |

- **By period**, averaged over the two pools: +28.1% from April 2023 to April 2025, −10.6% in the summer of 2025, +38.8% from September 2025.
- **What earns is the range, not the timing.** A range around the ratio, re-entered only now and then, made money in ETH whichever way its entries were timed; the sideways check adds about 14 points over random entries, and a third of the random sets did as well. Entering again at once after every exit (S1's runs without the check, about 175 campaigns) made about nothing: the entries right after a stop are the costly ones.
- **Verdict.** S3 failed: the bootstrap's 10th percentile is below zero, the random twins match it, it loses at 5 gwei on 0.05% and does not carry over to the other two pools. Counted in ETH, a WBTC/WETH range did beat holding ETH over these 44 months, but holding half BTC and half ETH did better, and holding BTC far better.

**What follows.** R4 stops at S3 as a timing rule. What it found, a range around the ratio entered seldom, is a family of its own whose benchmark is half of each token, not ETH; it goes back to S0 as a new card only if the owner wants a sleeve counted in ETH.

## 2 December 2026, later: runs in either token, routed swaps, R1 at S3, R3 and R4 screened

**What was built.** Two pieces the screens were waiting for (`docs/DESIGN.md`, "Capital" and step 5 of the replay).
- **B11, either token of any pool.** A run is counted in its value token, token A or token B of its pool, on any pool (the owner: dollars may be used but are always secondary). Capital is given in dollars (`run.capital_usd`, converted once as trading starts) or in whole value tokens (`run.capital`). On a pool without a dollar coin, such as WBTC/WETH, the dollar figures beside the result come from the value token's preferred dollar pool, minute by minute, and decide nothing; there "up" and "down" are the other token's price in the value token.
- **B12, swaps through the best pool of the pair** (`costs.swap_route: best`). Each swap is quoted on every stored pool of the pair as it stands before the block the swap lands in and goes through the one that gives most. The other pools are replayed beside the run, so a run on USDC/WETH 0.3% holds USDC/WETH 0.05%'s 44 months in memory (about 4.7 GB) and is about three times slower; backtests only.

**R1 at S3** (`r1s3-*`, 258 runs, $2,000 a run, gas fixed at 0.9 gwei unless said, April 2023 to November 2026). The setting tested is the S1 setting with the best worst pool: dollars in a 600-tick range next to the price after ETH fell 5% within four hours, left in place, out on the first round trip, after seven days or at a 5% loss, a day's wait, no long-timeframe gate. It made +26.3% on USDC/WETH 0.3% and +23.0% on WETH/USDT 0.3%, 19 and 21 campaigns.

| Test | What it showed |
| --- | --- |
| Neighbours: falls of 4% to 6%, holds of 3 to 14 days, widths of 300 to 1,200 ticks, stops of 3% to 8% (162 runs) | 130 above zero, +11.9% and +6.2% on average. Widths of 600 and 1,200 ticks were above zero in all 72 runs with falls of 4% and 5%; 300 ticks lost after a 4% fall (2 of 18 above zero). Holds of 14 days did better than 7 (+36.8% and +48.8% at the centre) |
| How the fall is seen: within 2, 4 or 8 hours, looked at every 5 or 15 minutes or hourly, a wait of half a day to two days (54 runs) | All 54 above zero; within four hours did best |
| Gas at 5 gwei, today's 99th percentile | 10.7 and 11.9 points less at the centre (+15.6%, +11.0%); every hold still above zero |
| Three blocks of latency | −0.9 to +7.1 points |
| Swaps through the best pool of the pair (B12) | Never worse: +0.2 to +2.1 points at 600 ticks, +6 to +16 at 300 ticks, where more exits hold ETH; WETH/USDT at 300 ticks and seven days went from −2.6% to +13.4% |
| The pools it was not chosen on | Lost on the 0.05% pools (−6.5% on USDC/WETH, −11.5% on WETH/USDT at seven days; 22 and 31 campaigns, fees of 36% and 49% outrun by price); about nothing on the 1% pools (five campaigns) |
| Random-entry twins with the same exits (the S1 twins at seven days, 50 sets of a seed and a rate) | At its number of campaigns the twins averaged −0.2% to −4.1% a pool against its +24.6% over both pools; 2 of the 50 random sets did as well, the best +43.2% |
| Bootstrap by month (5,000 draws of 44 months) | 18 months with campaigns, 11 up and 7 down; the 10th percentile +5.4%, the 5th +0.6%, 96% of draws above zero |

- **By period**, averaged over the two pools: +14.3% from April 2023 to April 2025, +6.4% in the summer of 2025, +4.0% from September 2025 to November 2026. Fees made 24.2, 8.0 and 21.7 points of it, the delta (what a short of ETH would have offset) +4.3, +2.4 and −0.4: the recent months earned from fees, the earlier ones partly from ETH's bounces.
- **Verdict.** Two of S3's three bars are met on the 0.3% pools: the neighbours keep the sign around a region (widths of 600 to 1,200 ticks after a fall of 4% to 5%), and the bootstrap's 10th percentile is above zero. The third is not: 2 of 50 random sets matched it, about one in twenty-five. And the rule does not carry over to the 0.05% pools, the out-of-sample pools of this test. It is a 0.3%-pool rule with weaker evidence than band farming's.

**R3, the stable pair, with routed swaps** (`s1-r3-stable-around-*`, `-below-*` again, 64 runs). The swaps now go through whichever USDC/USDT pool gives most.

| Shape | Pool | Runs | Average | Above zero | Best | Worst | Campaigns | Fees | Gas |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Around the price | USDC/USDT 0.05% | 16 | +9.4% | 16 | +14.0% | +4.3% | 3 | 10.3% | 0.8% |
| Around the price | USDC/USDT 0.01% | 16 | +4.3% | 11 | +12.2% | −3.9% | 3 | 9.6% | 2.1% |
| One-sided below | USDC/USDT 0.05% | 16 | +2.0% | 10 | +11.8% | −1.4% | 2 | 3.2% | 0.2% |
| One-sided below | USDC/USDT 0.01% | 16 | +1.7% | 13 | +10.0% | −5.7% | 12 | 4.8% | 1.1% |

- **The best runs hold one range for most of the 44 months**, 20 to 100 ticks around the price: about 2% to 3% a year after gas.
- **One hour moved the drawdowns.** At about 21:00 UTC on 29 October 2026 USDC/USDT 0.01%, the deep pool, priced USDC near 1.17 USDT for about an hour (a range opened then sat at ticks 1,587 to 1,637). Ranges marked at that price showed drawdowns of 19%, and 3% stops fired: a run that held its range throughout made +12.2%, the same with the stop +0.1%. The engine marks at the pool's own price; an exchange price would not have moved.
- **Verdict.** S1 passed against its kill (beat holding USDC after gas). Whether 2% to 3% a year beats lending the same dollars is the next question, and the store holds no lending rates.

**R4, WBTC/WETH, counted in ETH and in BTC** (`s1-r4-btceth-*`, 128 runs). The first runs on a pool with no dollar coin: $2,000 converted once into the value token through its dollar pool (B11), swaps routed (B12). Over the window BTC doubled against ETH: holding WBTC made +109% in dollars, holding WETH −8.6%.

| Value token | Shape | Sideways check | 0.05%: average, above zero | 0.3%: average, above zero | Campaigns a run | Drawdown |
| --- | --- | --- | --- | --- | --- | --- |
| WETH | Around the price | Yes | +23.9%, 7 of 8 | +38.4%, 8 of 8 | 140 to 153 | 24% |
| WETH | Around the price | No | −0.7%, 4 of 8 | −4.8%, 3 of 8 | 173 to 180 | 41% |
| WETH | One-sided | Yes | −0.1%, 2 of 8 | +2.4%, 5 of 8 | 119 to 156 | 18% to 21% |
| WETH | One-sided | No | −20.2%, 2 of 8 | +2.8%, 5 of 8 | 144 to 194 | 22% to 32% |
| WBTC | Around the price | Either | −50%, 0 of 16 | −50%, 0 of 16 | 59 to 64 | stopped by the loss limit |
| WBTC | One-sided | Either | −22.0% to −22.9%, 6 of 16 | −19.5% to −20.2%, 6 of 16 | 54 to 92 | 31% |

- **Which token it is counted in decides everything.** The same ranges around the ratio lose half the capital counted in BTC and make money counted in ETH: the position ends holding more ETH as ETH falls against BTC, which costs nothing against holding ETH and costs that whole fall against holding BTC.
- **Counted in ETH, around the price, band farming's sideways check** (sideways over three days, set on the ETH dollar pools in R18, not chosen here) turned about nothing into +31% on average, 15 of 16 runs above zero, at every width from 100 to 1,200 ticks. Fees were 2 to 3 times the capital and the rest of price took almost as much: a narrow-range fee business on the ratio. By period, averaged over its 16 runs: +21.3% from April 2023 to April 2025, −14.9% in the summer of 2025, +24.7% from September 2025.
- **Out of sample**, choosing between the check and no check month by month did not hold up counted in ETH (−6.3% to −16.3% on 0.05%, −12.2% to +0.1% on 0.3%, against averages of +0.05% and +9.8%). As a fixed rule it is the screen's best result; as a choice it is not.
- **Verdict.** S1 passed counted in ETH, around the price, with the sideways check; failed counted in BTC. Next, its random-entry twins and the S3 tests, counted in ETH.

**What follows.**
- **R1 goes forward** (the owner, 2 December 2026): `forward-dip-usdc` and `forward-dip-usdt`, the region around the setting (falls of 4% and 5%, 600 and 1,200 ticks, holds of 7 and 14 days, 16 runs) on the two 0.3% pools at $2,000, frozen with a window from 1 December, the first day no setting was chosen on. Paper runs on the node since 06:12 UTC on 2 December; paper runs swap through the pool traded, which S3 showed costs a little at 600 ticks.
- **R4 counted in ETH:** random-entry twins of the sideways setting, then S3.
- **R3:** set against what lending USDC paid over the same months before it goes further.
- Routed swaps (`costs.swap_route: best`) for every new screen: they are what a trader would get, and on R1 they never cost anything.

## 2 December 2026: the pipeline's first screens (R1, R3, R4, R5)

**The question.** Which of the candidates the outside sources put first (`docs/PIPELINE.md`, "Sources of inspiration") pass the screen (S1) at the owner's capital and today's gas: the dip buyer at $2,000 on the 0.3% and 1% pools (R1), the stable pair (R3), WBTC/WETH (R4), and the 1% pools after a large move (R5)?

**The test.** `s1-*`, at $2,000 a run with a 50% loss limit, gas fixed at 0.9 gwei, April 2023 to November 2026, so the same runs serve the screen and the walk-forward. The laptop's store now holds 22 of the 24 pools (all but the two 0.01% ETH pools), copied from the node to 30 November.

**R1, the dip buyer at $2,000** (`s1-r1-dip-*`, 180 runs): dollars in a 600-tick range next to the price after ETH fell 3% or 5% within four hours, left in place, out on the first round trip, after one, three or seven days or at a 5% loss, a day's wait; no gate or one of the four long-timeframe gates that did best from 2023.

| Pool | Runs | Average | Above zero | Campaigns a run | Worst drawdown, average | Fees | Gas |
| --- | --- | --- | --- | --- | --- | --- | --- |
| WETH/USDT 0.3% | 30 | +10.4% | 26 | 22 | 6.9% | 28.9% | 2.8% |
| USDC/WETH 0.3% | 30 | +7.4% | 26 | 22 | 7.9% | 27.1% | 2.7% |
| USDC/WETH 1% | 60 | 0.0% | 16 | 7 | 2.9% | 3.6% | 0.7% |
| WETH/USDT 1% | 60 | −0.2% | 28 | 4 | 1.1% | 1.6% | 0.5% |

- **On the 0.3% pools every gate made money:** +5.2% to +8.4% on USDC/WETH, +7.3% to +15.6% on WETH/USDT, where no gate did best. The 1% pools give a fast fall too few trades to tell anything.
- **By period** (0.3% pools): +3.9% and +5.2% from April 2023 to April 2025, +3.3% and +4.5% in the summer of 2025, +0.2% and +0.7% from September 2025 to November 2026. Positive throughout, small lately.
- **Out of sample**, choosing a gate month by month did not beat the family's average (the best of the last three months +1.5%, of six +1.3%, so far +0.2%, against +2.9% for the average over the four pools); choosing single runs held up in 4 of 12 ways, which is noise as before. The family works without a choice; a choice does not add to it.
- **Against random-entry twins** (`s1-r1twin-*`, 300 runs: the same placement, width and exits entered at random five-minute looks, ten seeds at five rates). At R1's own number of campaigns (rates 0.0003 and 0.0005, 17 to 38 campaigns) the twins averaged −3.1% over the two pools and three holds, against R1's +8.9%; 2 of the 20 random sets did as well (the best +17.1%), and 13 of the 120 twins beat R1's average for their pool and hold. More random entries lost more: at rates of 0.001 to 0.004 (42 to 170 campaigns) they lost 4% to 28%. The fast fall adds about 12 points over 44 months, with about a one-in-ten chance that random entries match it: weaker evidence than band farming's.
- Two calibrations of the twins' rate went wrong before this one (a pattern macOS `sed` does not read left the fast-fall trigger in a calibration file; the next rates gave five times R1's campaigns). Their runs are discarded.

**R3, the stable pair** (`s1-r3-stable-*`): **no verdict; the engine cannot score it yet.** The engine routes entry and exit swaps through the pool it trades. On USDC/USDT 0.05% (about $3 million a day) a price spike on 29 October 2026 (the pool's price reached 1.0141) crossed a USDC range, and the 3% stop swapped back through the same thin pool at that moment: the simulation lost 51% of the capital on a pair whose price stayed between 0.99 and 1.014 for 44 months. A trader would swap through the deep pool. On the 0.01% pool, an hourly move back around the price paid gas every time (2,494 moves in the stopped campaigns of the first grid). Campaigns that were left alone for 30 days earned about 0.4% in fees each; the best runs, which moved their range at most once, made +10% to +13% over 44 months (their drawdowns come from the same spikes). It needs swaps through the deepest pool of the pair (B12).

**R4, WBTC/WETH** (`s1-r4-btceth-*`): **not run.** Capital is given in dollars and the pool holds no dollar coin, which the engine refuses ("pools without one are not supported yet"). It needs the value token priced through another pool (B11).

**R5, the 1% pools after a large move** (`s1-r5-onepct-*`, 48 runs): **fails the screen on too few trades.** Four to seven campaigns a run in 44 months on USDC/WETH, WETH/USDT, WBTC/USDC and WBTC/USDT at 1%, averaging −0.4% to 0.0%.

**What follows.**
- **R1 goes to S3** at $2,000 on the two 0.3% pools: the neighbourhood of its settings (moves of 2% to 6%, holds of 3 to 14 days, widths of 300 to 1,200 ticks, stops of 3% to 8%), 5 gwei, three blocks of latency. Its family is already forward at $10,000 (`forward-regime-*`, since 1 November).
- **Build B11 and B12** before R3, R4 and the depeg ladder (R15) can be screened.
- **R5 is dropped.** The 1% pools are too quiet for a fast-move entry.

## 1 December 2026, at the end: band farming against its random-entry twins (B2)

**The question.** Does band farming's sideways check pick better moments to enter, or would the same ranges and exits, entered as often at random, do as well? This was S3's third test, waiting for B2.

**What was built.** `entry.random: { seed, rate }` (`crates/sim/src/engine.rs`, `RandomEntry`). At each look where a flat run has a range to enter and its other gates are open, a draw fixed by the seed and the look's slot (its time over `entry.check_every`) lets it start with the chance `rate`. Set with `regime` off, it is a strategy's twin: the same placement, width and exits, entered at random moments among those where it could have entered. The draws do not depend on where a replay starts, and a test feeds a twin block by block as paper mode does and gets the replay's result. The first version drew at every look, most of which have no range to enter; its twins made 1 to 6 campaigns in 44 months, against the setting's 25 to 55, and were discarded.

**The test.** `r18twin-*`, 240 runs: the setting's placement, 600 ticks, 6% stop, 14 days and a day's wait, with no sideways check and `entry.random` at ten seeds and three rates (0.02, 0.05 and 0.1 of the looks with a range to enter), on the four ETH pools, placed or moved, $2,000 a run, gas fixed at 0.9 gwei, April 2023 to November 2026. The rates were chosen on one pool and one seed so the twins' campaigns bracket the setting's.

| | Campaigns a run | Average result | Runs above zero |
| --- | --- | --- | --- |
| The setting (8 runs) | 34 | +41.3% | 7 of 8 |
| Twins at 0.02 (80 runs) | 25 | −5.7% | 28 of 80 |
| Twins at 0.05 (80 runs) | 42 | −6.8% | 26 of 80 |
| Twins at 0.1 (80 runs) | 53 | −7.5% | 33 of 80 |

- **Pool by pool, placement by placement**, 12 of the 240 twins (5%) did at least as well as the setting on the same pool and placement; of the 97 twins within 30% of its number of campaigns, 5 did. On WETH/USDT 0.05% with the range left in place, where the setting lost 15.7%, 7 of 30 twins did better; on the other seven pairs 0 to 2 of 30.
- **Averaged over the eight pairs**, no one of the 30 random sets (a seed and a rate) came near the setting: the best made +30.9%, the average −6.7%, against +41.3%. Ranked first of 31, it is about a one-in-thirty chance that the order is luck.
- **The best single twin beat the setting on 4 of the 8 pairs**: USDC/WETH 0.3% with both placements (by 7 and 16 points), USDC/WETH 0.05% left in place (by 14) and WETH/USDT 0.05% left in place (by 29, where the setting lost). Random luck on one pool can match it; on all of them at once it did not.
- **So the sideways check adds about 48 points over 44 months** to ranges that, entered at random, lose about 7%.

**What it does not settle.** The setting is the best of about 137 settings this family tried (`strategies/r18-band-farming.md`, the ledger). The pipeline's strict bar asks it to beat the best of that many twins, and it was set against 30. The forward runs are the test that does not depend on any of this.

**What follows.** S3 is passed on its three tests as written in `docs/PIPELINE.md`, with the strict ledger bar not met. The forward runs (`forward-band-usdc`, `forward-band-usdt`) stay as they are. Random-entry twins are now part of every screen (S1) and robustness test (S3).

## 1 December 2026, late: band farming's best setting at S3

**The question.** In the band-farming grid (below), one setting made +41% at today's gas: sideways over three days (straightness at most 0.2), 600 ticks, a 6% stop, 14 days. Its neighbours in that grid lost, and it was the best of 80. Is it a peak found by chance, or the middle of a region that earns (`docs/PIPELINE.md`, S3)?

**The test.** `r18s3-*`, 480 runs at $2,000, April 2023 to November 2026, gas fixed at 0.9 gwei unless said, every other setting as in R18:
- **Shape** (`r18s3-shape-*`): widths 450, 600, 900 and 1,200 ticks (450 rounds to 480 on the 0.3% pools), stops of 5%, 6%, 8% and 10%, holds of 7, 14 and 30 days, on the four ETH pools, the range placed or moved: 384 runs.
- **Gate** (`r18s3-gate-*`): sideways over two, three or five days at straightness 0.15, 0.2 or 0.25, with the setting's shape: 72 runs.
- **Stress** (`r18s3-gas5-*`, `r18s3-latency-*`): the setting at 5 gwei (today's 99th percentile), and with three blocks between a decision and its fill instead of one.
- **Pools it was not chosen on** (`r18s3-other-*`): USDC/WETH 1%, WETH/USDT 1%, WBTC/USDC 0.3% and WBTC/USDT 0.3%. The laptop's store held only the four ETH pools; these four pools' history was copied from the node. The WBTC pools hold no WETH, so their gas is priced at ETH $2,500 (`costs.eth_price_usd`).

**The shape is a plateau at holds of one and two weeks.** The average of 8 runs a setting, in dollars against holding dollars, with the runs above zero:

| Hold | Stop | 450 ticks | 600 | 900 | 1,200 |
| --- | --- | --- | --- | --- | --- |
| 7 days | 5% | +5.3 (6/8) | +8.6 (5/8) | +9.2 (6/8) | +9.1 (6/8) |
| 7 days | 6% | +13.7 (5/8) | +6.6 (4/8) | +10.1 (7/8) | +8.3 (6/8) |
| 7 days | 8% | +4.0 (3/8) | +9.1 (6/8) | +6.7 (5/8) | +8.4 (6/8) |
| 7 days | 10% | +0.3 (4/8) | 0.0 (3/8) | +4.2 (5/8) | +7.9 (6/8) |
| 14 days | 5% | +42.8 (8/8) | +43.4 (7/8) | +19.2 (6/8) | +17.2 (6/8) |
| 14 days | 6% | +59.9 (7/8) | **+41.3 (7/8)** | +19.6 (6/8) | +17.2 (6/8) |
| 14 days | 8% | +36.1 (7/8) | +38.0 (7/8) | +15.8 (6/8) | +14.6 (6/8) |
| 14 days | 10% | +28.1 (6/8) | +31.4 (7/8) | +11.9 (6/8) | +12.3 (6/8) |
| 30 days | 5% | +13.0 (6/8) | +6.2 (4/8) | −1.5 (6/8) | −5.8 (2/8) |
| 30 days | 6% | +25.2 (7/8) | +1.7 (4/8) | −1.6 (5/8) | −4.9 (0/8) |
| 30 days | 8% | +6.7 (5/8) | +5.6 (5/8) | −10.7 (4/8) | −5.4 (2/8) |
| 30 days | 10% | −14.6 (2/8) | −0.8 (4/8) | −18.1 (2/8) | −11.6 (2/8) |

- 38 of the 48 settings ended above zero (median +8.5%), and 247 of the 384 runs. Every setting with a hold of 7 or 14 days did, one only just; 6 of the 16 with 30 days did.
- **In each period:** 14 of the 16 settings with a 14-day hold were above zero in all three periods (April 2023 to April 2025, May to August 2025, September 2025 to November 2026), at +9.2%, +9.9% and +8.9% on average. With 7 days, 8 of 16; with 30 days, none.
- **By pool:** WETH/USDT 0.3% 87 of 96 runs above zero (+28.4% on average), USDC/WETH 0.3% 81 (+24.8%), USDC/WETH 0.05% 67 (+9.7%), WETH/USDT 0.05% 12 (−17.6%). The one pool where it fails is the one where every family has done worst.
- The setting itself reran to the same figures as in R18, run by run.

**The gate is a plateau from two to five days.** With the setting's shape, every one of the nine gates averaged above zero: two days +4.2% to +18.6%, three days +17.7% to +45.0%, five days +19.1% to +42.1%, with 5 to 8 of their 8 runs above zero each. A sideways week (seven days) lost at the same shape in R18 (−16.2% and −18.2%), and so did no gate (−15.8%, with about twice the campaigns).

**Stress.**
- Three blocks of latency: +44.2% on average, against +41.3% at one block.
- At 5 gwei: +20.4% on average; gas took 15% to 30% of the capital. WETH/USDT 0.05% lost (−30.0% and −10.2%), the other three pools made +14% to +48%.
- On pools it was not chosen on, all eight runs ended above zero: USDC/WETH 1% +13.8% and +14.7%, WETH/USDT 1% +1.6% and +4.0%, WBTC/USDC 0.3% +0.7% and +27.9%, WBTC/USDT 0.3% +0.05% and +19.8%. They made 13 to 18 campaigns each over the 44 months, with drawdowns of 7% to 15%.

**The bootstrap.** The setting's campaigns summed by the month they opened, averaged over its 8 runs: +41.3% over 44 months, +0.94% a month, 22 months above zero. Over 5,000 draws of 44 months with replacement, the 10th percentile was +6.7%, the 5th −2.4%, the median +41.5%, and 93.8% of the draws ended above zero.

**Checked.** The sideways measure looks back only: `TickBuckets::efficiency` reads the closes of the buckets that ended before the look (`crates/data/src/odds.rs`).

**What it does not show yet.**
- **The region was found on these same 44 months.** The pools it was not chosen on are the only part out of sample, and they share ETH's path with the rest; the WBTC pools do not.
- **No random-entry twin yet.** No gate at the same shape lost, but it entered twice as often, which is not the same test. (Done later that night, above: no random set of twins came near it.)
- **Drawdowns of 13% to 31%** on the ETH pools at the setting itself. At $2,000 that is $260 to $620 at the worst point.

**What follows.**
- **It passes two of S3's three tests:** the neighbours keep the sign at holds of one and two weeks, and the bootstrap's 10th percentile is above zero. The third, the random-entry twin, waits for B2.
- **Forward:** at the owner's word, the setting runs on paper at the head on the node from 2 December 2026, 00:26 UTC, on all eight pools tested, placed or moved, $2,000 a run, gas at each block's price, from 2 December (`forward-band-usdc`, `forward-band-usdt`, 16 runs). B2 is built meanwhile.
- **No money goes in on this.** The ladder's gates (30 days and 5 campaigns forward, at least) come first.

## 1 December 2026, night: band farming (R18) at the owner's size

**The question.** In the week to 1 December ETH chopped between $1,580 and $1,750, and a range of $1,620 to $1,680 placed with hindsight would have earned about 7% in fees and ended back in dollars (an estimate from the live minute bars, not a run). As a rule: once ETH has gone sideways, provide dollars below the price where it crossed most lately, and get out when the band breaks. Does that hold over 44 months, at the owner's $2,000 and today's gas (`docs/PIPELINE.md`, R18)?

**The test.** `r18-band-*` and `r18-band-today-gas-*`, 640 runs: USDC/WETH and WETH/USDT at 0.05% and 0.3%, April 2023 to November 2026, $2,000 each with a 50% loss limit.
- **Entry:** a look every hour; a one-sided dollar range below the price where price crossed most over the last day and week (`entry.place: zone`, `zone.lookbacks: [1d, 7d]`), 300 or 600 ticks wide; no entry for less than 100 times its gas (`entry.min_gas_multiple`); a day's wait after each campaign.
- **Exit:** a 3% or 6% loss (`exit.max_loss_pct`), or after 3 or 14 days; the range left in place or moved to a busier one (`entry.reposition`).
- **Gates:** none; sideways over three days (straightness at most 0.2); sideways over a week (at most 0.2, or 0.3); and a sideways week with price in the lower half of the month's band, the owner's "a little above the bottom".
- **Gas:** each block's price, and, in the `today-gas` files, 0.9 gwei throughout (the 90th percentile since September 2025).

**In sample.** The average of 64 runs a gate (16 a pool), in dollars against holding them:

| Gate | Gas as it was | Runs above zero | Today's gas | Runs above zero |
| --- | --- | --- | --- | --- |
| No gate | −41.9% | 1 | −35.7% | 3 |
| Sideways three days | −23.1% | 13 | −14.8% | 15 |
| Sideways week (0.2) | −32.9% | 3 | −30.3% | 2 |
| Sideways week (0.3) | −37.9% | 1 | −32.7% | 0 |
| Sideways week, low in the month's band | −26.3% | 4 | −14.3% | 19 |

- **The family loses at either gas.** One gate on one pool ended above zero on average. The 0.3% pools lost least: the owner's gate came to +3.6% on WETH/USDT 0.3% and −4.2% on USDC/WETH 0.3% at today's gas, against −28% on both 0.05% pools.
- **By period, at today's gas,** the owner's gate made −2.5% from April 2023 to April 2025, −0.7% from May to August 2025, and −11.1% from September 2025 to November 2026; sideways three days −9.8%, +2.3% and −7.3%. The cheap-gas months were not the good ones.
- **Settings, at today's gas:** 600 ticks −13.2% against 300 ticks −37.9%; ranges left in place −22.2% against moved −28.9%; a 6% stop −23.4% against 3% −27.7%; 14 days −24.5% against 3 days −26.6%. Wider, slower and left alone was better throughout.

**Fees against price** (E6; each run's campaigns summed in percent of capital, averaged over the gate's runs, today's gas):

| Gate | Fees | Direction | Rest of price | Gas | Result | Hedged |
| --- | --- | --- | --- | --- | --- | --- |
| No gate | 144.1 | −30.3 | −135.2 | 14.3 | −35.7 | −5.5 |
| Sideways three days | 108.6 | −13.2 | −100.8 | 9.4 | −14.8 | −1.6 |
| Sideways week, low in the band | 79.1 | −12.3 | −75.2 | 5.9 | −14.3 | −2.0 |

- **The ranges earned a great deal and gave nearly all of it back.** Over 44 months the ungated runs collected fees worth 1.4 times their capital; price moving through the ranges took 1.35 times, and the fall of ETH through them a further 0.3.
- **The sideways gates halve the loss to direction**, as meant, but not the rest: a sideways week breaks often enough.
- **Campaign by campaign** (today's gas): the winners earned about 2.0% in fees, lost 0.2% to price, were held five days and in range 37% of the time; the losers earned 0.8%, lost 2.7% to price, were held under three days and in range 25%. The stops, a fifth of all campaigns, lost 4.3% each; a round trip made about 3%.

**Out of sample** (`lpbot select walk-forward`, months of 30 days, the last 38 scored):
- **Choosing the gate for all four pools at once:** no way of choosing held up, at either gas. At today's gas the best of the last three months made −19.8%, of the last six −12.2%, the best so far −10.3%, against −26.6% for the average gate; even the best gate with hindsight lost 16.5%.
- **Choosing the width** the same way: nothing held up.
- **Choosing single runs pool by pool:** 1 of 12 ways held up at today's gas (+2.4%, USDC/WETH 0.05%), 2 of 12 at the gas as it was (+13.1% and +15.4%, USDC/WETH 0.3%). As in every round, choosing among single runs is mostly noise.

**One corner of the grid.** Sideways three days, 600 ticks, a 6% stop and 14 days:
- At today's gas it made +41.3% on average over 44 months, about 10% a year: 7 of its 8 runs above zero (+26% to +65%, and −15.7% on WETH/USDT 0.05% with the range left in place), worst drawdowns 13% to 31%, 25 to 55 campaigns. It was above zero in each period (+15.5%, +18.1%, +7.7%), and 6 of its 8 runs in the last fifteen months. At the gas as it was, +15.3%, 5 of 8 above zero.
- **It is a peak, not a plateau:** the same shape under the other four gates lost 13% to 18% at today's gas (8% to 30% at the gas as it was), and its neighbours (a 3% stop, or 3 days) lost 2% to 16%. It sits at the corner of the grid (widest, slowest, loosest stop), so the next settings out are untested. And it is the best of 80 settings, which no way of choosing found in time.

**The week the owner saw.** Campaigns opened from 20 November 2026 mostly won: under the sideways-week gate 37 of 58 at +1.16% each on average, under sideways three days 52 of 84 at +0.41% (today's gas). The rule caught the chop the owner saw. Over 44 months, the weeks like it paid less than the weeks that broke took.

**What follows.**
- **Band farming as a family does not go forward.**
- **The corner goes to S3** (`docs/PIPELINE.md`): a grid around and beyond it (stops of 5% to 10%, holds of 7 to 30 days, widths of 450 to 1,200 ticks, sideways windows of two to five days and straightness 0.15 to 0.25), and a random-entry twin when B2 lands. If the neighbourhood holds up, it is frozen and runs forward on paper; if it does not, it was the best of 80 by chance.
- **Wider, slower and left alone** won in every comparison here, as in E7 and the regime family.

## 1 December 2026, last: the patience rules from 2023 (E4, E5), with the E6 diagnostics

**The question.** On 30 November always-wait beat the adaptive patience decision out of sample in all six calibrations, over 32 two-week windows of a rising market. Does that hold on the store from 2023, which adds 56 windows and months when ETH fell? And what do the three fixed rules do in sample over 44 months, read with the E6 diagnostics?

**The test.** WETH/USDT 0.3% (pinned; the ranking chose it in November), the value token ETH, $10,000, gas at each block's price. The window is 6 April 2023 to 30 November 2026, chosen so that the score windows fall on the same days as November's.

- `scored-rules-eth-2023`: the three fixed rules at 60 and 120 ticks, 6 runs, every decision scored over a day. The loss limit is 50% in ETH, not 5%: at 5% these runs would stop in 2023's first weeks and show nothing after.
- `conditioned-odds-eth-2023`: the adaptive decision with the odds counted on every starting point, on those as far away, and on those also away as long, at 60 and 120 ticks, 6 runs, a 5% loss limit as in November. Then `lpbot calibrate`: fit on 90 days, score on the next 14, 88 windows from 5 July 2023 to 17 November 2026, against the fixed rules over the same windows.
- The calibration file scores no decisions. Scoring adds only its own columns, and the calibration would replay it for every setting of every window.
- `lpbot calibrate` calibrates an experiment's runs one after another, and each window replays from the window's start. The six calibrations therefore ran side by side, from one-run copies of the file (same settings and config hashes), each on its own copy-on-write clone of the store, in 35 to 38 minutes.

**Out of sample.** Each window's result in ETH, summed over the windows, in percent:

| Width | Odds counted on | Adaptive | Always wait | Always flip | Always close | Adaptive beat wait in |
| --- | --- | --- | --- | --- | --- | --- |
| 60 | every starting point | −195.4 | **−157.7** | −304.9 | −344.8 | 7 of 88 |
| 60 | as far away | −255.6 | **−157.7** | −304.9 | −344.8 | 10 of 88 |
| 60 | as far and as long away | −258.8 | **−157.7** | −304.9 | −344.8 | 21 of 88 |
| 120 | every starting point | −185.2 | **−144.3** | −268.9 | −292.9 | 10 of 88 |
| 120 | as far away | −230.5 | **−144.3** | −268.9 | −292.9 | 13 of 88 |
| 120 | as far and as long away | −221.1 | **−144.3** | −268.9 | −292.9 | 23 of 88 |

Always-wait ships in all six, as in every calibration on real history so far.

By period, at 60 ticks (120 is alike):

| Windows | How many | Wait | Flip | Close | Adaptive, the three odds |
| --- | --- | --- | --- | --- | --- |
| 5 July 2023 to 29 July 2025 | 54 | −154.4 | −263.3 | −270.5 | −176.5 to −231.7 |
| November's, 30 July 2025 to 20 October 2026 | 32 | +1.8 | −40.9 | −71.1 | −13.9 to −25.0 |
| 21 October to 17 November 2026 | 2 | −5.1 | −0.8 | −3.2 | −3.5 to −5.1 |

- **Every rule lost in almost every window of 2023 and 2024.** Always-wait lost 2.9% a window on average, flip and close 4.9% and 5.0%, close to the 5% limit. Each window starts a fresh $10,000, and at that period's gas a fresh entry and its repositioning cost more than two weeks of fees.
- **Conditioning did not help on the longer history.** Counting the odds on starting points as far and as long away was November's one near miss (−6.0 against −5.7 at 120 ticks). Over 88 windows it came to −221.1 against −144.3, worse than counting on every starting point (−185.2). It beat always-wait in more windows (21 and 23 of 88, against 7 and 10) but lost more when it lost.
- **The windows in 2023 and 2024 rank the rules as November's did:** wait first, then the adaptive decision, flip and close last. So months when ETH fell did not change the order.

**November's 32 windows did not reproduce exactly.** November's own file reruns to the same figures with today's binary on this store, but a window's result in the calibration depends on how much history the replay saw before it. Here every window replays from April 2023, in November from May 2025.
- The fixed rules moved by −0.38 to +0.39 points a window, and their sums by −0.3 to −1.5 points (wait at 60 ticks: +2.3 became +1.8).
- The adaptive decision moved more, because the fit chose other settings in 7 to 10 of the 32 windows. Its sums moved by −8.4 to +6.2 points; at 120 ticks with distance and time, −6.0 became −11.3.
- No verdict changes. But a fold should not depend on where the experiment's window starts; see "What follows".

**In sample, the whole window.** In ETH, and in dollars against holding ETH, which made −12.6% from $1,910 to $1,668:

| Rule | Width | ETH | Dollars | Fees | Gas | Average gwei | Campaigns | Stopped |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| wait | 60 | −10.1% | −21.5% | +10.1% | −17.6% | 39.6 | 26 | no |
| flip | 60 | −50.6% | −56.8% | +5.9% | −50.0% | 42.3 | 45 | 28 April 2023 |
| close | 60 | −50.3% | −56.6% | +3.3% | −49.5% | 40.8 | 75 | 23 April 2023 |
| wait | 120 | −6.0% | −17.9% | +10.3% | −13.0% | 29.7 | 27 | no |
| flip | 120 | −51.1% | −57.3% | +5.3% | −50.0% | 56.0 | 34 | 6 May 2023 |
| close | 120 | −51.0% | −57.2% | +3.4% | −50.0% | 50.3 | 60 | 4 May 2023 |

Fees and gas are in percent of the starting capital.

- **Gas is what happened in 2023.** The runs paid 30 to 56 gwei on average, against 2 to 5 in November's runs. Flip and close spent half the capital on gas in their first four weeks (April and May 2023) and stopped at the 50% limit. Always-wait paid 2.7% of what a campaign put in for each 2023 campaign; flip paid 7.0% and close 4.1%.
- **Always-wait held two positions for most of the window.** One opened on 12 October 2023 and sat beyond its range through the 2024 rally for 542 days, until ETH fell back in April 2025. It came back with +2.8% (60 ticks) and +5.0% (120). The next opened on 9 April 2025 and was still beyond its range at the window's end, 601 days later, marked at −13.2% and −11.9%. So May 2025 to November 2026 is one campaign for each width, decided at every look.
- **A day later, always-wait's decision was the best of the three 84% (60 ticks) and 77% (120) of the time in April 2023 to April 2025, against 42% and 31% in May 2025 to October 2026.** The later figures are close to November's 34% and 26%. In a market that mostly went sideways, waiting was usually right a day later; in one that ran away from the range, it was not.

**The E6 reading.** 267 campaigns across the six runs, every one of them in a range of 60 or 120 ticks:

- **Tenor sorts nothing here.** Every campaign's range has a tenor under six hours at the entry volatility.
- **Fees against price.** Campaigns lost on gas, not price: on average +0.66% fees, −0.51% price and −4.63% gas per campaign. Always-wait's 16 winning campaigns made +3.6% fees at almost no price cost and were held 84 days on average. Its 37 losing campaigns earned 0.77% fees, lost 0.77% to price and 2.78% to gas.
- **Hedging the direction would have made always-wait worse:** −14.9% and −9.2% hedged against −10.1% and −6.0% as run. Flip and close lose 47% to 50% either way.
- **Implied against realised volatility at entry sorted campaigns a little, the other way round from the regime family.** Campaigns entered at 2 or more lost 3.2% on average and won 14% of the time. Those entered below 1.2 lost 5.2% to 5.5% and won 0% to 5%. The difference is mostly fees (+1.02% against +0.54% to +0.66%) and gas, and 44 campaigns is few.

### What follows

- Always-wait stays the rule that ships, now on 88 windows. Conditioning the odds does not carry over to the longer history; drop it from the next candidates.
- The small ranges of this strategy cannot carry 2023's gas at $10,000. Before reading anything else into 2023 and 2024, rerun at a capital where gas is a small share, or with fewer, longer campaigns.
- A calibration window should replay from a fixed warm-up before its fit window, not from the experiment's start. Today its results depend on where the window starts (up to 0.4 points a window for the fixed rules, other fitted settings in a quarter of the windows for the adaptive decision), and the cost grows with the square of the window's length.
- The adaptive decision has lost every calibration on real history so far. Its one remaining candidate is the long-horizon state in the conditioning, the part of E4 not built.

## 1 December 2026, later: the regime family from 2023, read with the E6 diagnostics

**The question.** The regime round (27 November) found one choice that held up out of sample: which long-timeframe gate to put on the family that provides dollars after ETH fell, picked for all four pools at once and scored on twelve months. Does it hold up on the store from 2023, which adds 25 months no regime was chosen on? And with E6's columns, do its campaigns win on fees or on price?

**The test.** `e6-regime-usd-*`, 312 runs. Each pool's 78 runs of `regime-usd-*` are unchanged:
- 600 ticks next to the price, left in place, entered on a five-minute look after a 3% or 5% fall within four hours;
- out after one, three or seven days, at a 5% loss or on the first round trip, with a day's wait after each campaign;
- thirteen regimes.

They ran on USDC/WETH and WETH/USDT at 0.05% and 0.3%, April 2023 to November 2026, with gas at each block's price. ETH ended the window about 9% below where it began. A backtest holds the store's lock for its whole length, so files run on one store wait for each other. Each file ran on its own copy-on-write clone of the store (`cp -cR`, no extra disk), and all four finished in 15 minutes.

**In sample, the whole window.** The average of six runs a pool, in dollars against holding them; in brackets the campaigns a run made.

| Regime | USDC/WETH 0.05% | USDC/WETH 0.3% | WETH/USDT 0.05% | WETH/USDT 0.3% | All | Runs above zero |
| --- | --- | --- | --- | --- | --- | --- |
| Upper half of the month's band | +3.6% (22) | +9.0% (19) | −3.2% (32) | +11.9% (18) | +5.3% | 13 of 24 |
| Up on the quarter | +5.4% (19) | +8.6% (15) | −5.8% (25) | +9.0% (16) | +4.3% | 14 of 24 |
| Up at least 10% on the month | +2.6% (12) | +6.5% (9) | −0.2% (14) | +7.6% (11) | +4.2% | 14 of 24 |
| A month going sideways | +2.8% (17) | +7.8% (15) | −7.6% (22) | +8.2% (15) | +2.8% | 13 of 24 |
| Up on the week | −0.2% (23) | +5.1% (18) | −0.8% (25) | +3.5% (18) | +1.9% | 11 of 24 |
| Up on the month | −0.9% (16) | +4.6% (12) | −2.6% (19) | +5.5% (13) | +1.7% | 11 of 24 |
| No worse than −10% on the month | +0.3% (22) | +8.7% (18) | −10.2% (27) | +7.7% (18) | +1.6% | 11 of 24 |
| No gate | −3.9% (43) | +9.5% (37) | −12.1% (56) | +12.3% (37) | +1.4% | 12 of 24 |
| A pullback in a rising quarter | +2.0% (7) | +3.5% (6) | −3.7% (11) | +3.2% (7) | +1.2% | 13 of 24 |
| A week going sideways | +2.9% (19) | +2.2% (16) | −5.7% (26) | +2.8% (17) | +0.5% | 13 of 24 |
| A rising month, a sideways week | −0.5% (11) | +0.6% (7) | −3.8% (14) | +3.8% (8) | +0.1% | 10 of 24 |
| Down on the month (the check) | −3.2% (27) | +4.6% (25) | −11.6% (37) | +6.3% (24) | −1.0% | 10 of 24 |
| Lower half of the month's band | −6.9% (24) | +3.3% (21) | −14.9% (29) | +5.8% (23) | −3.2% | 11 of 24 |

Over 44 months every regime ended within a few percent of holding dollars. The order is the thesis's, with the trend at the top and against it at the bottom. WETH/USDT 0.05% lost under every gate.

**The 25 months no regime was chosen on.** Each run's campaigns that opened from April 2023 to April 2025, summed over its capital and averaged over the regime's 24 runs, beside the regime round's own months:

| Regime | April 2023 to April 2025 | Runs above zero | May 2025 to October 2026 |
| --- | --- | --- | --- |
| Up on the quarter | +2.2% | 13 of 24 | +2.1% |
| Up on the week | +1.8% | 13 of 24 | −0.3% |
| Upper half of the month's band | +1.4% | 13 of 24 | +4.0% |
| A month going sideways | +1.3% | 14 of 24 | +1.5% |
| Up on the month | +0.7% | 11 of 24 | +0.9% |
| A pullback in a rising quarter | +0.6% | 13 of 24 | +0.6% |
| Up at least 10% on the month | +0.1% | 11 of 24 | +4.1% |
| No worse than −10% on the month | −0.6% | 11 of 24 | +2.3% |
| A rising month, a sideways week | −1.6% | 2 of 24 | +1.6% |
| A week going sideways | −2.6% | 10 of 24 | +0.8% |
| No gate | −2.8% | 10 of 24 | +1.7% |
| Down on the month (the check) | −3.7% | 8 of 24 | +0.3% |
| Lower half of the month's band | −4.6% | 8 of 24 | −0.9% |

- **On months it was not chosen on, the order held.** Every gate that asks for a rising or high market beat no gate, and the two that ask for the opposite came last.
- **The size is small:** the best made 2.2% over 25 months.
- **The regime that did best out of sample on 27 November did not repeat.** Up at least 10% on the month made 0.1% here: it needs a strong month, and there were few.
- **Gas was dearer then.** It cost the ungated family 8.3% of capital in those 25 months, against 1.2% from May 2025. Part of what the gates did early is trade less.

**Out of sample, 38 months.** `lpbot select walk-forward --results-dir runs/e6-regime --experiment e6-regime-usd`, months of 30 days, the first six only fitted on.

- **Picking a regime for all four pools at once** (`--by regime --across-pools`): no way of picking held up.
  - The best of the last three months made +0.1%, the best of the last six −2.6%, and the best so far −0.1%.
  - The average regime made +1.2%, and the best with hindsight (the upper half of the band) +5.5%.
  - The choice that held up over twelve months on 27 November does not hold up over 38.
- **Picking a regime pool by pool:** 2 of 12 ways held up, both on USDC/WETH 0.05%.
- **Picking single runs pool by pool:** 8 of 12 ways held up, none of them on WETH/USDT 0.05%. Two of those picks beat the best single run chosen with hindsight: +34.3% against +26.7% on USDC/WETH 0.3%. Only switching between runs at no cost can do that, so as in E7 and the regime round, it is not evidence.

**Fees against price (E6).** Each run's campaigns are summed in percent of capital and averaged over the regime's 24 runs.
- `Direction` is what the position's delta made: the negative of the delta hedge's result (`-delta_hedge_pnl`).
- `Rest of price` is the price result without it, which is what a hedged range loses, swap costs included.
- `Hedged` is the result with the hedge. The hedge is free: no borrowing or swap cost, rebalanced every five minutes.

| Regime | Fees | Direction | Rest of price | Before gas | Gas | Result | Hedged |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Upper half of the month's band | 24.2 | +5.6 | −19.1 | +5.1 | 5.4 | +5.3 | −0.3 |
| Up on the quarter | 23.6 | +5.0 | −18.1 | +5.6 | 6.4 | +4.2 | −0.8 |
| Up at least 10% on the month | 11.5 | +5.1 | −8.9 | +2.6 | 3.8 | +3.9 | −1.2 |
| A month going sideways | 20.7 | +2.7 | −16.7 | +4.0 | 4.0 | +2.7 | 0.0 |
| No gate | 45.7 | +3.9 | −38.5 | +7.2 | 9.5 | +1.5 | −2.3 |
| Down on the month (the check) | 32.6 | +0.6 | −28.8 | +3.7 | 5.0 | −0.6 | −1.2 |
| Lower half of the month's band | 26.7 | −1.8 | −23.1 | +3.6 | 5.1 | −3.4 | −1.6 |

What the columns say:
- **Fees beat what a hedged range loses, before gas, in all thirteen regimes,** by 2.0% to 7.2% over the window.
- **Gas takes all of it.** Hedged and after gas, every regime ends between −2.3% and 0.0%.
- **Direction is what separates the regimes.**
  - The three gates that did best made +5.0 to +5.6 from the position's delta: ETH came back after the dips they bought.
  - The check made +0.6 and the lower half −1.8: dips in a falling market kept falling.
  - Fees and the hedged loss both grow with how often a regime trades. Their difference before gas does not rank the regimes the way the result does.
  - So the long-timeframe gate works as a filter on direction, as its thesis says, not by choosing dips that pay more fee for the risk.
- **Winners against losers, campaign by campaign** (the ungated runs, 1,036 campaigns):
  - The 498 that won earned 1.76% in fees and lost 0.17% to price. They were in range 37% of the time.
  - The 538 that lost earned 0.41% and lost 1.39% to price. They were in range 16% of the time: the fall went on through the range.
  - The 88 stops, at −5.8% each, made 78% of the ungated losses. Under "up at least 10% on the month" there were 2 stops, making 16% of its losses.
- **Implied against realised volatility at entry does not sort campaigns.**
  - In the ungated runs, campaigns entered with the zone's fee-implied volatility at least 1.2 times the week's realised made 0.13 points more than those under 0.8 times, with a standard error of 0.16.
  - The best gates entered at lower ratios (medians 0.78 to 0.87) than the check and the lower half (1.07 and 1.18): a falling market's ranges are busy.
  - On this family, a gate on implied over realised volatility would point the wrong way.
- **Volatility after entry does sort them, but it cannot be known at entry.**
  - Campaigns where volatility over the campaign fell below 0.7 times that at entry made 1.08 points more than those where it rose above 1.3 times (standard error 0.34).
  - Volatility usually fell after a fast move (median ratio 0.85), which is part of why entering after one works at all.
- **Tenor:** 600 ticks at the week's volatility is a tenor of about five hours (median 0.22 days). It hardly varied, so it sorts nothing.

**What follows.**

- **Nothing new goes forward.** The regime thesis kept its order on 25 months no regime was chosen on, and the gates work through direction. But they made one to two points a year over holding dollars, and picking among regimes month by month did not hold up over 38 months. The frozen forward runs (`forward-regime-*`) stay as they are.
- **Gas is the line between a small gain and a small loss.** Fewer, longer campaigns are the lever, not more gates.
- **For the open owner decision on gating entries by implied against realised volatility:** on this family it sorts nothing, and the best regimes enter where it is low.
- **E9 (a delta hedge in simulation) would remove what pays here.** This family's edge is the bounce. Even a free hedge leaves every regime at or below zero after gas.

## 1 December 2026: week-to-month tenors (E7), out of sample

**The question.** Panoptic reads a range as a short option whose width is its tenor (`docs/PANOPTIC.md`). Every width we had tried was a tenor under about four days, and theirs run a week to a month. Do longer tenors make one-sided liquidity pay?

**The test.** The `e7-*` experiments, 112 runs:
- **Pools:** USDC/WETH and WETH/USDT at 0.05% and 0.3%, April 2023 to November 2026, on the store from 2023 (44 months).
- **Money:** $10,000 a run with a 50% loss limit, gas at each block's price.
- **Ranges:** sized from the week's volatility at a day's, a week's or a month's tenor (`width_vol_multiple` 3.2, 8.4, 17.5).
- **Placement:** next to the price (`entry.place: nearest`, new: the zone choice keeps ranges this wide out) and left there.
- **Entry:** at any look, or only after a 3% move in four hours on the side that bets it stalls.
- **Exit:** on the first round trip, or after 7 or 30 days, the calendar roll.
- **Arms:**
  - One-sided in dollars below the price (a short put) and in ETH above it (a short call), 48 runs each.
  - A month-wide range around the price (Panoptic's short straddle) in both, 16 runs.

ETH ended the window about 9% below where it began, by way of $4,000 and back.

**In sample, dollars below the price** (result over the window in dollars; any look / after a 3% fall):

| Tenor, roll | USDC/WETH 0.05% | USDC/WETH 0.3% | WETH/USDT 0.05% | WETH/USDT 0.3% | Average |
| --- | --- | --- | --- | --- | --- |
| Day, 7 days | −53.9 / −33.6 | −53.5 / −19.4 | −52.6 / −37.7 | −51.7 / −13.2 | −52.9 / −26.0 |
| Day, 30 days | −18.4 / −14.6 | −28.0 / +2.0 | +8.4 / −29.0 | −34.1 / +22.6 | −18.0 / −4.8 |
| Week, 7 days | −27.5 / −20.0 | −52.1 / −6.8 | −25.2 / −29.8 | −30.3 / −0.4 | −33.8 / −14.3 |
| Week, 30 days | −20.8 / −26.1 | −30.4 / +17.6 | −39.2 / −25.7 | −25.7 / −3.3 | −29.0 / −9.4 |
| Month, 7 days | −21.8 / −20.0 | −36.3 / −12.0 | −28.0 / −21.9 | −25.2 / −16.8 | −27.8 / −17.7 |
| Month, 30 days | −3.2 / −4.7 | +13.2 / +44.1 | −11.1 / −6.3 | −16.2 / +8.7 | −4.3 / +10.5 |

- **Longer tenors and the 30-day roll lost less.** The month tenor with the 30-day roll was the least bad, and its +10.5% after a fall rests on one pool: USDC/WETH 0.3% made +44.1% with a 9% drawdown, where the same rule on the 0.05% pool of the same pair lost 4.7%.
- **Fees against price.** Over the window:
  - Day-tenor ranges rolled monthly earned 1.4 to 2.1 times their capital in fees and gave about as much back to price.
  - Month-tenor ranges earned about 40% of it and lost about 36% to price.

  This is the short option of `docs/PANOPTIC.md`: a small net between two large numbers, smaller as the range widens.
- **7-day rolls paid 23% to 39% of capital in gas** over about 100 to 190 campaigns.
- **ETH above the price lost in every one of its 48 runs.** The month tenor with the 30-day roll was the least bad, at −6% to −21% in ETH.
- **Around the price, at a month's tenor, lost 29% to 53% in dollars and 16% to 51% in ETH.** Fees over the window ran to 0.9 to 1.3 times the capital, and price took more. Panoptic's own year of short straddles had a Sharpe ratio near zero. Here, over 44 months with gas, it lost.

**Out of sample** (`lpbot select walk-forward --results-dir runs/e7`, months of 30 days, scored on the last 38, the first six only fitted on):

- **Choosing the tenor for all four pools at once** (`--by entry.width_vol_multiple --across-pools`, dollars): no way of choosing held up.
  - The best of the last three months lost 22.7%, the best of the last six 15.0%, and the best so far 24.1%.
  - The average tenor lost 13.0%.
  - The month tenor was best with hindsight, and it still lost 6.8%.
- **Choosing the roll or the entry** the same way: nothing held up either, at −3.8% to −12.6%.
- **Choosing among single runs pool by pool:** 7 of 12 ways held up, but not on the same pool or the same settings.
  - On USDC/WETH 0.3%, where the best run with hindsight made +42.9%, every way of choosing lost 16% to 33%.
  - On WETH/USDT 0.3% the best of the last three months made +77%. That is more than any single run made, because a pick switches runs at no cost.

  As in the regime round, choosing among single runs is noise.
- **ETH above the price:** the average tenor lost 35% in ETH, and the best with hindsight lost 21%. **Around the price:** nothing to choose and nothing above zero.

**What follows.**

- **Nothing from E7 goes forward.** Longer tenors make the loss smaller, not a gain. The one strong result (USDC/WETH 0.3%, month, after a fall) cannot be chosen in advance.
- **E8 (wings by delta) would mostly place these same ranges further from the price.** On this evidence, cut it to a small check of the month tenor at 10 and 20 delta on the 0.3% pools, or drop it.
- **With the E6 diagnostics merged**, rerun the regime family, the one choice that held up out of sample (27 November). Then read whether its campaigns win on fees or on price.

## 30 November 2026: conditioned odds and scored decisions (E4, E5), the patience decision out of sample

**The question.** Two gaps of Phase 2 had been built and run only on simulated data. Does counting the odds of a return only from starting points like the present one, as far from the range and away as long (`patience.conditioning`), make the adaptive patience decision beat always waiting out of sample (E4)? And a day after each decision, how often was the option taken the best of the three (E5)?

**The test.** WETH/USDT 0.3%, the value token ETH, $10,000, a 5% loss limit in ETH, May 2025 to October 2026, gas at each block's price, at the pool's two smallest widths (60 and 120 ticks).

- `scored-rules-eth`: the three fixed rules, 6 runs.
- `conditioned-odds-eth`: the adaptive decision with the odds counted on every starting point (`off`), on those as far away (`distance`), and on those also away as long (`distance_time`), 6 runs.
- In all twelve, every decision is scored over a day against the two options not taken (`patience.score_horizon: 1d`): each is carried out at the decision, with the run's rule deciding after it.
- Then `lpbot calibrate experiments/conditioned-odds-eth.yml`. Each run pins its conditioning; the calibrator fits horizon, margin and reinvest credit on 90 days and scores on the next 14, over 32 windows from 30 July 2025 to 20 October 2026, against the fixed rules over the same windows.

**The whole window, in sample.** All twelve runs stopped at the 5% loss limit in ETH. In dollars they made +19.2% to +19.6%, against +25.9% for holding ETH. As in every earlier round, a campaign in this pool is a bet against ETH's rise.

| Rule | Width | Campaigns | Gas, ETH | Decisions scored | Best of the three, a day later | ETH given up against the best |
| --- | --- | --- | --- | --- | --- | --- |
| wait | 60 | 3 | 0.006 | 153 | 34% | 2.54 |
| flip | 60 | 17 | 0.12 | 53 | 47% | 0.87 |
| close | 60 | 79 | 0.23 | 40 | 50% | 0.27 |
| adaptive, odds off | 60 | 60 | 0.25 | 139 | 40% | 1.02 |
| adaptive, distance | 60 | 69 | 0.28 | 141 | 40% | 0.86 |
| adaptive, distance and time | 60 | 55 | 0.16 | 82 | 40% | 0.78 |
| wait | 120 | 3 | 0.006 | 133 | 26% | 3.28 |
| flip | 120 | 9 | 0.09 | 33 | 45% | 1.63 |
| close | 120 | 95 | 0.28 | 42 | 57% | 0.26 |
| adaptive, odds off | 120 | 84 | 0.27 | 122 | 37% | 0.87 |
| adaptive, distance | 120 | 96 | 0.31 | 73 | 68% | 0.30 |
| adaptive, distance and time | 120 | 93 | 0.28 | 64 | 66% | 0.29 |

"ETH given up" is summed over decisions whose day-long horizons overlap, so it counts some moves more than once. Compare it between rows; do not read it as money lost.

- **A day later, always-wait looks like the worst decision-maker.** Its choice was the best of three only 26% to 34% of the time, and it gave up the most. Closing was the best most often (50%, 57%) and gave up the least. Over the whole window and out of sample the order reverses (below). Closing made 79 to 95 campaigns and paid 40 to 50 times wait's gas. Each close also made an excursion's cost final instead of waiting for price to come back. A day's score sees the move a decision avoided, not the churn the rule repeats. Each score is a one-step deviation (`docs/DESIGN.md`, "Scoring decisions"): it tells a decision from the options beside it, not one rule from another.
- **Conditioning made the adaptive decision better decision by decision, at 120 ticks.** It was the best option 66% to 68% of the time instead of 37%, and gave up a third as much. At 60 ticks it gave up less (0.78 and 0.86 against 1.02) but was not the best more often (40% in all three).

**Out of sample.** Each window's result in ETH, summed over the 32 windows, in percent:

| Width | Odds counted on | Adaptive | Always wait | Always flip | Always close |
| --- | --- | --- | --- | --- | --- |
| 60 | every starting point | −20.0 | **+2.3** | −39.4 | −70.0 |
| 60 | as far away | −16.6 | **+2.3** | −39.4 | −70.0 |
| 60 | as far and as long away | −15.8 | **+2.3** | −39.4 | −70.0 |
| 120 | every starting point | −18.1 | **−5.7** | −30.9 | −41.7 |
| 120 | as far away | −18.8 | **−5.7** | −30.9 | −41.7 |
| 120 | as far and as long away | −6.0 | **−5.7** | −30.9 | −41.7 |

The adaptive decision lost to always-wait in all six, so the fixed rule ships in each, as in every calibration on real history so far.

- **Conditioning helped, not enough.** At 60 ticks it lifted the adaptive decision from −20.0 to −16.6 and −15.8. At 120, distance alone did nothing, and distance with time came to −6.0, within 0.35 points of waiting.
- **Flip and close lost far more than either.**
- **The fit is unstable.** The fitted settings jump from window to window: a horizon of 6, 24 or 72 hours, a margin of 0.1% to 1%. Many 90-day fit windows themselves ended at the loss limit. Three months of one rising market fit little.

### What follows

- Always-wait stays the rule that ships. Conditioning on distance and time is the one change that came close; carry it in later tests, do not ship it.
- Rerun both on the store from 1 January 2023 (E3). That adds about fifty score windows, and months when ETH fell as well as rose.
- Add the long-horizon state, the regime gates' trend, to the conditioning. It is the part of gap 1 not built.
- Score over the decision's own horizon and to the campaign's end as well as over a day, and feed the scores to the calibrator, so a score can tell one rule from another and not only a decision from its neighbours.

## 29 November 2026: the next trend wording, on four weeks no wording had run on

**The question.** The five wordings of 28 November left four things unclear: what "slowed" means, how to give up a filled range that price has left, when a resting range is stale, and where a range is while its edges are printed from the moving price. `trend-exit` (`crates/cli/mandates/trend-exit.md`) answers each in figures, and `frame: range` adds a `Range` line to every look: the range's width, the same at every look, and where the price is against its two edges. Is the new text followed, by Haiku and by Opus?

**The test** (`agent-wording-e` to `-h`, USDC/WETH 0.05%, $10,000 in USDC, each agent alone, about 30 looks a week). `trend` against `trend-exit` with the frame, on Haiku 5.5 and Opus 5.5. The weeks were fixed by rules that read no prices: first the two newest complete weeks no wording had run on (9 and 16 November); when both turned out to sit in a falling month, the two September 2026 weeks no wording had run on (7 and 21 September). All are after the models' training data. Result against holding dollars, with campaigns:

| Week | Haiku, `trend` | Haiku, `trend-exit` | Opus, `trend` | Opus, `trend-exit` |
| --- | --- | --- | --- | --- |
| 9 November (falling month) | 0.00% (0) | 0.00% (0) | 0.00% (0) | 0.00% (0) |
| 16 November (falling month) | 0.00% (0) | 0.00% (0) | 0.00% (0) | 0.00% (0) |
| 7 September (rising month) | +0.05% (2) | +0.01% (1) | +0.24% (4) | 0.00% (0) |
| 21 September (rising month) | +0.49% (2) | 0.00% (0) | +0.06% (4) | 0.00% (0) |

One run a cell: this screens a wording, it does not rank it. What it shows:

- **The falling-month test is followed by both models under both wordings.** In November the 30-day change was −14% to −36% against a line of about −12%, and all eight runs stayed out at every look while the weeks fell 15% to 30%.
- **The new entry timing is unusable as written.** In the rising weeks three of the four `trend-exit` runs never entered and the fourth entered at its 29th look of 30. Both models gave the same reason: it asks for a 4-hour fall of at least the day line's `vol/day` and an hour under a quarter of it at the same look, but a fall meets the first only while it is still running, and by the time the hour is quiet the fall has left the 4-hour window. One spike also raises the day's `vol/day` and shuts entries for a day. The old wording's looser "after a fall has slowed" let the same models trade and make a little. The exits, the stale range and the frame were therefore hardly tried.
- **Still unclear, in most reports:** a round trip under `trend` has no depth, so touching a range's top counts and invites churn (`trend-exit`'s "at least halfway across" answers it, untried); a range three times the day's `vol/day` right after a spike is very wide (13% on a 0.05% pool); the 90-day change jumps by ten points in a day when the price it is compared with 90 days back moves; the sign of `change` is not stated; nothing is said about entering with hours left.
- **Without the frame,** a `trend` agent holding a resting range had to infer whether price had touched it, as on 28 November.
- One Haiku run made one call outside the `lpbot agent` commands, a tool listing that read nothing of the run; its decisions are kept.

**What follows.** A wording that measures "slowed" so it can be met at a few-hour cadence: the price at least the day line's `vol/day` below the day line's high, with the last hour moving less than a quarter of that. Also: width from the smaller of the day's and the week's `vol/day`, and the sign of `change` said once in the brief. Test it on weeks none of these nine ran on, August 2026 first, again on both models, and tune nothing on these four.

## 27 November 2026: the long timeframe decides whether, the short one when

**The question.** Round 4's one family that came near holding up waits for ETH to move 3% to 5% within four hours and provides on the side that bets on the move stalling. It knows nothing of the weeks before the move. Does asking the long timeframe first, and entering on the short one only when it agrees, help? The engine got three long-timeframe gates (`regime.*`: the trend over a window, how straight price went, where it sits in its band) and a trend exit, and `lpbot select walk-forward` now does the out-of-sample scoring that round 4 did by hand.

**The regime grid** (`regime-usd-*`, `regime-eth-*`, 624 runs, `runs/regime`): the anchored family as it was (600 ticks next to the price, left in place, a 3% or 5% move within four hours on a five-minute look, out after one, three or seven days, at a 5% loss or on the first round trip, a day's wait after each campaign), on USDC/WETH and WETH/USDT at 0.05% and 0.3%, May 2025 to October 2026, gas at each block's price, under thirteen regimes: no gate; ETH up (or, for the ETH side, down) on the week, the month, the quarter; the month's move at least 10% the right way, or no worse than 10% the wrong way; the opposite trend as a check; a week or a month going sideways; price in the lower or upper half of the month's band; and two combinations.

**Dollars after ETH fell, by regime, in sample.** The average of six runs a pool (two move sizes, three time limits), in dollars against holding them; in brackets the campaigns a run made.

| Regime | USDC/WETH 0.05% | USDC/WETH 0.3% | WETH/USDT 0.05% | WETH/USDT 0.3% | All | Runs above zero |
| --- | --- | --- | --- | --- | --- | --- |
| No gate | −7.5% (21) | +2.6% (17) | +6.7% (22) | +6.4% (18) | +2.1% | 16 of 24 |
| Up at least 10% on the month | +3.3% (7) | +4.4% (5) | +2.7% (8) | +5.4% (7) | +4.0% | 19 of 24 |
| Upper half of the month's band | +2.3% (14) | +5.5% (11) | +1.5% (15) | +6.1% (12) | +3.8% | 13 of 24 |
| No worse than −10% on the month | +1.2% (12) | +3.0% (9) | +0.4% (13) | +3.9% (11) | +2.1% | 15 of 24 |
| Up on the quarter | +1.4% (8) | +2.7% (6) | −0.2% (9) | +4.0% (7) | +2.0% | 13 of 24 |
| A month going sideways | +0.3% (9) | +1.9% (7) | +0.2% (9) | +3.0% (8) | +1.4% | 13 of 24 |
| Up on the month | +0.2% (10) | +1.3% (7) | −0.2% (10) | +2.2% (9) | +0.9% | 14 of 24 |
| Down on the month (the check) | −7.7% (12) | +1.4% (10) | +4.6% (12) | +4.0% (9) | +0.6% | 16 of 24 |
| Up on the week | −2.3% (13) | +0.3% (10) | −0.3% (13) | +1.1% (11) | −0.3% | 11 of 24 |
| Lower half of the month's band | −8.8% (9) | −1.1% (8) | +6.3% (8) | +1.5% (8) | −0.5% | 14 of 24 |

Two gates were positive on all four pools, where the ungated family lost 7.5% on the busiest one: the month up at least 10%, and price in the upper half of the month's band. Both say the same thing: buy the dip of a market that is high and rising, not the dip of one already falling. They also trade a third to two thirds as often, five to fifteen campaigns in eighteen months, which is little to stand on. The lower half of the band, buying where price has already fallen, is the worst gate.

**Out of sample** (`lpbot select walk-forward --results-dir runs/regime --experiment regime-usd`, months of 30 days, scored on the last twelve, the first six only fitted on):

- *Picking a single setting* (78 a pool) by what made most over the last three months, the last six, or everything so far: 3 of 12 picks held up, all three on USDC/WETH 0.3%; the others lost 2% to 13% where the average setting made −2.5% to +1.5%. As in round 4.
- *Picking a regime* (`--by regime`, each judged on the average of its six runs), pool by pool: 1 of 12 held up.
- *Picking a regime for all four pools at once* (`--across-pools`, 24 runs a regime): the best of the last six months made +0.9% and the best so far +0.4% over the twelve months, against −0.1% for the average regime and +1.1% for the best with hindsight; the best of the last three made nothing. Over those twelve months the regimes ranked, out of sample: up 10% on the month +1.1%, no worse than −10% +1.0%, a rising month with a sideways week +0.9%, up on the month +0.7%, a month sideways +0.6%, upper half of the band +0.5%; no gate −0.8%; lower half of the band −1.1%, up on the week −1.2%, a week sideways −1.5%, and down on the month, the check against the thesis, last at −1.5%.

So the order is what the thesis says: with the long trend at the top, against it at the bottom, no gate in between, in sample and in the twelve months no gate was fitted on. The size is small, about a point a year over holding dollars and two over the ungated family, in a year when ETH fell 24%. It is the first choice of settings in this log that held up at all out of sample, and only when the choice is among regimes, pooled over the pools; choosing among single runs is still noise.

**ETH after it rose** (`regime-eth-*`): no. Over the last seventeen months the average regime lost 2.5% in ETH and the ungated family 6.1%. Two regimes ended above zero, both asking for a sideways week (+1.7%, and +2.4% with a falling month); a falling month alone lost 5.1%. Out of sample, picking a regime for all pools held up for one way of picking in three, at +0.2%. As in round 4, the ETH side does not work, with or without a long timeframe.

**The frozen rules, forward** (`forward-regime-usdc`, `forward-regime-usdt`, 28 runs: a 3% fall, three days, seven regimes, four pools, settings fixed on history to 31 October). Over 1 to 19 November two runs made one campaign each, +0.9% on WETH/USDT 0.05% (no gate, and down on the month); the other 26 saw no entry. `lpbot select ladder` lists all 28 as needing more days and more campaigns. Nineteen days say nothing yet.

**Agents on a mandate, practice** (`agent-mandates-practice`, USDC/WETH 0.05%, $10,000 in USDC, five days of October 2026, after the models' training data; each agent alone, about 40 looks at most). The three agents on the `trend` mandate:

| Agent | Looks | Campaigns | Result | Fees | Edge over cash a decision, over a day | Decisions that were the best, over its next look |
| --- | --- | --- | --- | --- | --- | --- |
| Haiku 5.5 | 31 | 3 | −1.4% | $49 | −0.29% | 25 of 31 |
| Sonnet 5.5 | 15 | 6 | −5.2% | $169 | −0.54% | 7 of 15 |
| Opus 5.5 | 19 | 5 | −6.1% | $172 | −0.48% | 7 of 19 |

All three lost to holding dollars. The quarter was up 30% to 40% and the month about flat, so the mandate allowed ranges below the price; ETH then fell by several percent twice within the five days, through the ranges, and each agent sold what the range had bought once the 30-day line turned, near the low, before the bounce. Sonnet and Opus kept ranges next to the price and earned 1.7% in fees against 7% to 8% lost that way; Haiku stayed out more and lost less. Their own reports name the same two faults: the range was too close to the price for a day's volatility of 3% to 4%, and one new 30-day low is not a turn of the trend. Three agents, five days and one market: this shows the panel, the scoring and the mandate text working end to end, not which model is better. The three Sonnet agents on the other mandates (none, range, fade) did not run: the model's safeguards stopped each session at its first message, so the comparison of mandates is still to do.

**The `trend` mandate rewritten** (28 November 2026). The agents had read "the long timeframe turned" off the 30-day change, which sat near zero: a 4% day took it from +1% to −3%, and they sold. The mandate now says what clearly against the trend means, in figures a day's move cannot reach: the 90-day change against the agent's side, or the 30-day change against it by more than three times that line's daily volatility. A range is at least three times the day's volatility wide; one that price has moved into is held through the pullback and given up only on that test; the exit is the round trip; a resting range is not moved after the price. The same five days again:

| Agent | Looks | Campaigns | Result | Largest drawdown | Fees | Edge over cash a decision, over a day | Decisions that were the best, over its next look |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Haiku 5.5 | 30 | 3 | +1.1% | 1.9% | $114 | +0.21% | 19 of 30 |
| Opus 5.5 | 25 | 3 | +0.9% | 2.3% | $138 | +0.15% | 15 of 25 |

Both now did what the mandate says: ranges 4% to 9% wide entered after a fall had slowed, no range moved after the price, every exit a round trip, and the position held through the 6% day that had made all three sell. Read this as the wording being followed, not as a result. These are the five days the wording was written on, and they ended with the bounce: holding through is exactly what pays when price comes back and what loses most when it does not, with only the test and the run's loss limit behind it (20% in the practice file). The 30-day change reached −6.1% against a line of −7.1% at the low. The Sonnet agent did not run this time either (the safeguards again), so there is no third row. The agents' own notes: closing after a round trip of a few hundredths of a percent is churn, and five days are too short for a 90-day test to mean anything.

**Five wordings of the trend mandate, on four weeks they were not written on** (28 November 2026; `agent-wording-a` to `-d`, USDC/WETH 0.05%, $10,000 in USDC, Haiku 5.5, each agent alone, about 40 looks a week). The wordings are files in `crates/cli/mandates/`: `trend-v1` (the first text, "give a position up when the long timeframe turns"), `trend` (the rewrite above), `trend-stop` (the rewrite, plus giving a filled range up once price is beyond its far edge by more than the range's width), `trend-steps` (the rewrite as a numbered procedure) and `trend-why` (how a range earns and loses, with the agent naming its own two exit conditions before each entry), beside a model with no mandate. The weeks were fixed by rule before any run, from the Monday-to-Sunday weeks of September and October 2026 other than the one the rewrite was made on: the largest rise (14 September, +6.6%), the smallest distance between high and low (28 September), the largest fall (5 October, −7.1%, low −11.4%) and the most negative 30-day change at its start (26 October, −13.4%). Result against holding dollars, with the largest drawdown where there was one:

| Setup | Rise | Quiet | Fall | Month down | Sum |
| --- | --- | --- | --- | --- | --- |
| No mandate | 0.00% | 0.00% | 0.00% | 0.00% | 0.0% |
| `trend-v1` | +1.56% (3.1%) | +0.37% | −5.72% (8.0%) | 0.00% | −3.8% |
| `trend` | +1.19% (1.5%) | +0.10% | −2.92% (8.1%) | 0.00% | −1.6% |
| `trend-stop` | +0.88% (0.7%) | −0.01% | +0.97% (2.9%) | 0.00% | +1.8% |
| `trend-steps` | +0.91% (1.1%) | +0.35% | −4.09% (9.2%) | 0.00% | −2.8% |
| `trend-why` | +2.29% (2.2%) | −0.02% | −2.69% (6.1%) | 0.00% | −0.4% |

One run a cell, one model: this screens wordings, it does not rank them. What it shows:

- **Without a mandate the model never traded:** 137 looks over four weeks, every one `stay_out`. A wording is what makes it provide liquidity at all.
- **The test for a falling month works as written.** In the week that began with the month down 13% every wording stayed out at every look, the first text included, and missed nothing: the week ended lower after a spike.
- **The falling week is the one that tells them apart, and it is one week.** The first text sold three filled ranges once the 30-day change dipped under zero and lost most, as on the days it was rewritten for. The rewrite did not sell, and carried an 8% drawdown instead: its test for a falling month never fires in a week's slide inside a rising quarter, so it has no exit for the case that costs most. The procedure followed the same rule most literally and lost more. The agent that named its own conditions got out after the range was run through, a look late.
- **`trend-stop` did not win by its stop.** It entered two days later than the others, after the fall, and its stop never fired. Its figure says something about waiting for a fall to slow and nothing about the stop.
- **In the rising and the quiet week every wording that entered made a little**, more the longer it left a range alone: one range held all week made +2.3%, three round trips +0.9%.

What the agents found unclear, in most reports: "a fall has slowed" has no measure; a range's edges are printed in percent from the price now, so a range left alone seems to move from look to look; nothing says what to do with a resting range that price has left far above; "round trip" covers a touch of a few hundredths of a percent. The second is the look's wording, not the mandate's. A typo in the procedure ("show no a fall") ran in all four weeks and is fixed since.

### What follows

- The regime gate that held up is slow: five to fifteen campaigns in eighteen months. The forward runs need months, not weeks, before the ladder's gates mean anything; earlier history would say more, sooner.
- The next wording of the trend mandate: keep the test for a falling month, give a filled range that price has left an exit of its own (a distance or a time, in figures), say what "slowed" means, and say when a resting range is stale. Test it on weeks none of the five ran on, and on Opus as well as Haiku; do not tune it on these four. The other mandates (range, fade, patient) have not run at all. (Done on 29 November 2026 as `trend-exit`, above: its entry timing turned out unusable.)
- Print a position's range in a frame that does not move with the price (how far price is from each edge, and which side it is on), since every wording was harder to follow for it.
- The trend exit (`exit.trend_min_pct`) is built and tested and has not been swept on real history.
- Regimes on other families: the wide one-sided ETH ranges of round 2, and the agents' own entries scored by the regime they were made in.

## 20 November 2026, last: selective entries the way a person trades them, scored out of sample

**The question.** Trading by hand, in for hours or days, out with the value token back plus fees, makes money; can a rule do the same? Round 3 showed the entry decides it. This round builds the rule that way: one-sided in the value token, entered only after ETH moved, on the side that bets on the move stalling (dollars after a fall, ETH after a rise), looked for every five minutes, out after a time limit, at a stop, or (`exit.after_round_trips: 1`, new) as soon as a round trip brings it back wholly into the value token with its fees. Gas at each block's price. Every result is in the value token, against holding it; over May 2025 to October 2026 holding ETH made +25.6% in dollars and half and half +12.8%, and from February 2026 on ETH fell 24%.

**The selective grid** (`selective-*`, 2,304 runs on USDC/WETH and WETH/USDT, 0.05% and 0.3%): moves of 2%, 3% or 5% within one, four or twelve hours; ranges 120 or 600 ticks wide; one or three days; the round-trip exit or not; a 2% or 5% stop; a day's wait after each campaign or none. 339 of the 2,304 runs ended with more of their value token, 13.7% less on average; the best made +26.7% in dollars (WETH/USDT 0.05%). With dollars as the value token 288 of 1,152 ended ahead, with ETH 51. A 600-tick range averaged −6.2%, a 120-tick one −21.1%.

What it showed besides:

- **Re-entering the same move.** Looking every five minutes, the move signal stays true for hours after it fires, and without a wait the run went back into the same falling market after each exit and took the same stop again. `entry.cooldown` (new) holds it out for a while after a campaign: a day's wait raised the average by six points (−10.5% against −16.8%).
- **Following the price.** 57% to 65% of all campaigns ended by being moved: a resting range that price had left was withdrawn and entered again nearer the price, each time paying gas and entering closer to a move still under way. `entry.reposition: false` (new) leaves a range where it was placed until its time limit, stop or round trip, as an order that does not fill would be left.

**The anchored grid** (`anchored-*`, 576 runs): the settings the 0.3% pools favoured (moves of 3% or 5%, a day's wait, a 5% stop) with ranges left in place, 300 or 600 ticks wide, one, three or seven days.

| Dollars after ETH fell, 600 ticks | First nine months | Last nine months | Whole window | Runs ending with more dollars |
| --- | --- | --- | --- | --- |
| WETH/USDT 0.3% | +2.6% | +3.4% | +6.1% | 27 of 36 in the last nine months |
| WETH/USDT 0.05% | +0.5% | +4.4% | +4.9% | 34 of 36 |
| USDC/WETH 0.3% | +3.9% | −0.4% | +3.4% | 17 of 36 |
| USDC/WETH 0.05% | −6.0% | −0.3% | −6.3% | 11 of 36 |

(The averages of 36 runs each: three windows, two move sizes, three time limits, with and without the round-trip exit.) The worst drawdown was about 5%. ETH after a rise lost on every pool, −1% to −16% on average at 600 ticks, and on the WETH/USDT pools every one of its runs lost in the last nine months.

**Out of sample.** Three ways of choosing in advance, none of which made money:

- Month by month, the setting that did best over the three months before, or six, or everything since May 2025: on the selective grid's 0.3% pools it lost 11% to 41% in dollars (in ETH, from +3% to −35%); on round 2's fast-move family −1% to −29%, where the setting chosen with hindsight had made +8.0%.
- The first nine months to choose, the last nine to score: the best settings of the first half made 0% to −16% in the second.
- The dollar family's best value of each setting on the first half, pooled over the pools (a day, a 5% move within four hours, the round-trip exit, 600 ticks): −0.6%, −0.6%, +1.8% and −0.5% in the last nine months, below the family's own average there.

So: a family that waits for ETH to fall 3% to 5%, provides dollars in a wide range below the price for a day or so, and does it once per move, earned a few percent over holding dollars on three of four pools, at small drawdowns; no way of picking its settings in advance turned that into a reliable result, and the version that does the same with ETH does not work at all. That is weaker than what trading by hand is said to make. What a person does that these rules do not: chooses the level, not the nearest range; chooses when not to trade at all, beyond a move signal; and decides when to give up on a position that has not come back. The way to find out which of those matters is to replay a person's own positions (`lpbot lp-positions --account`), priced at the block, against holding.

### What follows

- Replay the owner's own positions, when available, and turn what they do into rules.
- Levels instead of the nearest range: enter at a level price has turned at before (the zone map has the passes), after the move.
- A larger window: eighteen months with one rise and one fall is little to choose settings on.

## 20 November 2026, later: gas block by block, intraday positions, and copying real providers

**How results are counted.** A run starts in its value token and is turned back into it at the end. Its result is the value token it ends with against what it started with: against simply holding that token outside the pool, after fees, gas, swaps and price moving through its ranges. A run that reaches the 50% loss limit stops and holds the value token to the end of the window. The same capital is also valued in dollars, which can be set against holding ETH or half ETH and half dollars over the same window: May 2025 to October 2026 holding ETH made +25.6% and half and half +12.8%; December 2025 to October 2026, −24.6% and −12.3%. A dollar run that lost 6.7% in those last months lost to holding dollars but did better than holding ETH or the mix, only because it held dollars while ETH fell.

**What changed in the engine.** The replay already applied every event in block order, accrued fees swap by swap and checked stops after every block. What was not at that grain: gas was a fixed 1 gwei, converted to dollars at the run's first price; the signals counted on ten-minute steps; zone lookbacks were whole days, scored once a day; and time in range was counted from hourly series rows. Now each action pays the base fee of its block plus the median tip of the last 20 blocks, from `lpbot gas-history` (every block since 31 January 2025, 4.7 million, read from the node's fee history), turned into the value token at the pool's price at that moment; signals, lookbacks and the look for an entry can each run down to one block; and each campaign counts its seconds in range block by block. Every figure below is at each block's gas price.

**What gas cost.** The fixed 1 gwei was neither high nor low throughout. The median block paid, base fee and tip together:

| Months | Median block, gwei | 95th percentile of base fee |
| --- | --- | --- |
| May to July 2025 | 1.3 to 1.9 | 6 to 7 |
| August to November 2025 | 0.2 to 0.5 | 1.8 to 2.8 |
| December 2025 to November 2026 | 0.05 to 0.3 | 0.2 to 2.1 |

The strategies paid more than the median block: they act most in the first months of the window, and at volatile hours, when everyone else does. The round 2 families paid 1.7 to 6.2 gwei on average per action; entries after a fast move within 15 minutes or an hour paid 9 to 62 gwei on average in 2025.

### 1. Round 2 again at each block's gas price (520 runs, `runs/chain`)

The ranking of the families did not change, and every family did a little worse, the dollar runs most: their gas had been understated twice, by the price per gas and by converting it at May 2025's ETH price.

| Family | Value token | Average, USD, at 1 gwei | At each block's price | Best, at each block's price | Gas, share of capital |
| --- | --- | --- | --- | --- | --- |
| After a fast move | ETH | +14.7% | +11.6% | +33.0% | 4.2% |
| One-sided, plain | ETH | +8.1% | +6.4% | +72.9% | 0.4% |
| Stops | ETH | −29.9% | −31.5% | +72.9% | 11.3% |
| Around the price | ETH | −34.4% | −35.2% | −7.9% | 3.8% |
| After a fast move | dollars | −13.9% | −17.3% | +8.0% | 6.0% |
| Leave on the return | dollars | −17.5% | −28.8% | −0.9% | 8.4% |
| One-sided, plain | dollars | −25.3% | −33.8% | −3.9% | 8.1% |
| Holding horizons | dollars | −38.0% | −40.1% | −10.2% | 21.0% |
| Stops | dollars | −39.3% | −41.9% | −6.7% | 21.9% |

The four fast-move settings that held up in round 2 (one-sided, leave after a day or at −2%, on the side that bets on the move stalling): dollars after a 3% fall in four hours made +8.0% on USDC/WETH 0.05% (+9.6% at 1 gwei) and −0.3% on WETH/USDT 0.3% (+1.3%); ETH after a 3% rise made +5.9% in ETH on USDC/WETH 0.05% (unchanged) and +2.5% on WETH/USDT 0.3% (+2.6%). They trade a few dozen times and paid 1 to 1.9 gwei on average. It is still the one family worth taking further.

Of the 520 runs, 37 ended with more of their value token than they started with: 32 with ETH, 5 with dollars. The ones that did either entered selectively (the fast-move family) or held wide one-sided ETH ranges through to the return of the price: 600 ticks on WETH/USDT 0.3% ended with 37.4% more ETH over 8 campaigns, at a worst drawdown of 54%, and the same leaving after seven days at most with 25.5% more ETH over 89 campaigns at 32%. Those sold ETH through the range near the 2025 top and bought it back lower: a bet on where ETH would go that earned fees on the way, not a yield.

### 2. Intraday positions (`intraday-hold-*`, `intraday-spikes-*`)

On the three busiest small-fee pools (USDC/WETH 0.05% and 0.01%, WETH/USDT 0.05%): one-sided ranges next to the price, 10, 30 or 100 ticks wide, ranked on the last hour and day, looked for every minute, closed back to the value token after 15 minutes, an hour or four hours, with or without a 0.5% stop (`hold`, 36 runs a pool); and the same entered only after ETH moved 1% or 2% within 15 minutes or an hour (`spikes`, 64 runs a pool).

- **May 2025 to October 2026, $10,000:** all 300 runs reached the 50% loss limit, half of them by the middle of June 2025. Gas did much of it at first: a campaign cost $10 in gas on average ($3 to $27) in the summer of 2025, and one entered after a fast move $47 ($12 to $277).
- **December 2025 to October 2026, the cheap months (`*-cheap-gas`), $10,000:** still every hold run at the loss limit. At well under a dollar a round trip, entering again at once after each close made 430 to 10,000 campaigns, and gas came to 7% to 47% of the capital.
- **The same at $100,000** (`--capital 100000`): gas fell to 1% to 49% of the capital and fees came to 1% to 72%, and no run made money: the best lost 6.7% (WETH/USDT 0.05%, 100 ticks, an hour), and 62 of 108 reached the loss limit. On USDC/WETH 0.05% fees came to 37% of the capital on average and the runs lost 49% on average: price moving through a range next to it, which the position buys going down and sells going up, cost more than everything the range earned.
- **Entering only after a fast move, the cheap months:** 188 of 192 runs at $10,000 reached the loss limit and none made money; at $100,000 none reached it and none made money either, the best losing 4.6% (dollars on USDC/WETH 0.01%, after a 2% rise in 15 minutes). These entries paid 7.6 gwei on average at $10,000 and 14 at $100,000, up to 66, in months when the median block paid 0.05 to 0.3: a fast move is when everyone else sends transactions too.

So the intraday play as written, in and out next to the price on a clock, loses before gas, not because of it. What decides it is the entry, not the cadence: the one entry that held up waits for a fast move and holds for a day.

### 3. Copying the providers revert.finance shows (`follow-revert-*`)

The owners of the top open positions on revert.finance's pool pages on 20 November 2026: 18 of the 21 had positions on the stored pools since May 2025, 771 stretches of liquidity in all (`lpbot lp-positions`). Two of them are intraday providers: one put about $173,000 into each 20-tick USDC/WETH 0.05% range (and 17 ticks on 0.01%) for a median of 51 minutes, 105 times; another about $110,000 into one or two tick spacings of WETH/USDT 0.05% for half an hour, 92 times. The rest hold ranges of 300 to 7,000 ticks for one to twenty days.

What they made, position by position, their own gas left out, priced at the pool's tick in the block each position opened and closed (from the stored swap events):

| Provider | Positions | Fees per position | Against holding what they put in | In dollars |
| --- | --- | --- | --- | --- |
| Intraday, USDC/WETH 0.05% | 105 | 0.13% | +0.01% (better on 50% of them) | −0.14% |
| Intraday, WETH/USDT 0.05% | 92 | 0.25% | −0.04% (48%) | −0.27% |
| All 17 with positions closed by 17 November, four pools | 659 | 1.09% | −0.27% (50%) | −0.56% |

Priced with the hourly ETH price instead, the intraday USDC/WETH provider looked better than holding by +0.15% a position on 67% of them: for a position of 50 minutes the hour's price moves as much as its edge, which is why the comparison is made at the block. At the block, none of these providers beat holding their own deposits by more than the noise, and most did worse.

Copied with $10,000, one value token, entering each of their positions in the block after theirs and closing in the block after they close (521 of their 659 positions; the others opened while one was being copied): the copies earned the same fees as the providers, position by position (correlation 0.98 to 0.996; 0.124% against 0.125% for the intraday USDC/WETH provider), which checks the engine's fee accounting from outside. But a copy enters from one token and leaves to it, so it swaps into each range's mix and back: about 0.1% a round trip in a 0.05% pool, plus 0.02% to 0.05% gas, more than the providers' edge over holding, which was none: the copies' dollar runs lost 0.71% a position where the providers lost 0.59%. The copy of the intraday USDC/WETH provider lost 20% in dollars over 77 positions; across all 27 copies the dollar runs lost 13% on average (6 above zero) and the ETH runs 0.4% (15 above zero, the best +31% from timing ETH's fall, not from fees).

### What follows

- Copying an intraday provider needs a run that keeps both tokens between positions and swaps only the difference, measured against holding the mix: the provider's way. It is not built.
- The fast-move entry, at real gas, walk-forward and on the other pools.
- Entries on a clock lose to price moving through the range; the next intraday tests should change the entry (after a move, at a level price keeps returning to), not the holding time.

## 20 November 2026: eighteen months, 520 runs, every way in and out

**Data.** The store now starts on 31 January 2025: a year more of the 24 pools, and every pool replays to its state on the chain. The runs trade May 2025 to October 2026 (zones look back up to 90 days before that). ETH went from about $1,800 at the start to a monthly average of $4,342 in September 2025, down to $1,695 in June 2026 and back to $2,252: holding ETH made +25.9% in dollars over the window, +66.1% to the end of December 2025 and −24.2% after. Holding half ETH and half dollars made +12.9%.

**Settings.** As in the first round: all capital in each campaign, a 50% loss limit so every run sees the window (a run that hits it shows −50% in its value token; with ETH as the value token that is −37.2% in dollars), gas at 1 gwei, the plain `wait` rule. Around the price and one-sided ran on four pools (USDC/WETH and WETH/USDT, 0.05% and 0.3%); the other families on USDC/WETH 0.05% and WETH/USDT 0.3%. Each family is one experiment file per pair: `around-*`, `one-sided-*`, `horizons-*`, `stops-*`, `return-exit-*`, `spikes-*`, `vol-width-*`.

| Family | Value token | Runs | Average, USD | Median, USD | Best | At the loss limit |
| --- | --- | --- | --- | --- | --- | --- |
| After a fast move (`spikes`) | ETH | 48 | +14.7% | +20.5% | +33.0% | 0 |
| One-sided, plain | ETH | 16 | +8.1% | +26.0% | +73.7% | 7 |
| Leave on the return (`return-exit`) | ETH | 32 | −24.1% | −37.2% | +73.7% | 27 |
| Holding horizons | ETH | 40 | −25.5% | −37.1% | +73.7% | 31 |
| Width from volatility | ETH | 16 | −27.4% | −37.2% | +60.2% | 14 |
| Stops | ETH | 72 | −29.9% | −37.2% | +73.7% | 52 |
| Around the price | ETH | 36 | −34.4% | −37.2% | −7.4% | 31 |
| After a fast move | dollars | 48 | −13.9% | −7.9% | +9.6% | 5 |
| Leave on the return | dollars | 32 | −17.5% | −17.1% | +2.7% | 3 |
| Width from volatility | dollars | 16 | −22.0% | −19.5% | −2.3% | 4 |
| One-sided, plain | dollars | 16 | −25.3% | −21.6% | +14.0% | 5 |
| Around the price | dollars | 36 | −32.1% | −30.5% | −4.8% | 13 |
| Holding horizons | dollars | 40 | −38.0% | −50.0% | −4.8% | 25 |
| Stops | dollars | 72 | −39.3% | −50.0% | +1.3% | 48 |

Every family's best ETH run is the same one: plain one-sided, 600 ticks wide, on WETH/USDT 0.3% (the families include the plain rule as their baseline).

### 1. Around the price: the loss of price leaving the range, realized

A range around the price earns from the first block and lost in every configuration: −34% and −32% on average in dollars. Moving it back around the price as soon as price leaves (`exit.recenter_after: 0`) makes the loss of the move permanent each time: a ±3% range on USDC/WETH 0.05% moved 132 times in six months of 2026, earned fees of 67% of its capital, and lost 31% in ETH. A day's grace changed nothing; never moving was the least bad for dollar runs (−16% against −40%). The fees a range earns per unit of capital and what each move locks in both grow as the range narrows, so width alone does not fix it: what decides it is the pool's fees against its volatility, and on these pools in this window volatility won.

### 2. Cutting losses only works with a selective entry

Every stop did worse than no stop: −30% to −48% in dollars against −12% to −13% without, with 170 to 490 campaigns instead of 4 to 43. Closing a campaign at a 1% or 3% loss and entering again at the next look puts the bot straight back into the same conditions, and it takes the same loss again. Shorter horizons were worse in steps (an hour: every run at the loss limit; then six hours, a day, a week; never closing was best), and leaving on the return after a 2% excursion was worse than after 10%, which was no different from waiting.

### 3. After a fast move: the one family that held up

Entering only after ETH moved 3% or 6% within four hours, in a range a day's volatility wide, leaving after six hours or a day or at a 2% loss, was the only family near or above its benchmark, with no run at the loss limit with ETH as the value token. The direction matters, and it is the one the owner suggested: provide liquidity on the side that bets on the move stalling.

| Setting (one-sided, leave after a day or at −2%) | Pool | In the value token | Worst drawdown | Campaigns | First half | Second half |
| --- | --- | --- | --- | --- | --- | --- |
| Dollars, after ETH fell 3% in four hours (buys the dip) | USDC/WETH 0.05% | +9.6% | 5% | 54 | +7.8% | +1.6% |
| Dollars, same | WETH/USDT 0.3% | +1.3% | 5% | 48 | +4.8% | −3.3% |
| ETH, after ETH rose 3% in four hours (sells the rip) | USDC/WETH 0.05% | +5.9% | 3% | 46 | +11.4% vs ETH | −0.7% vs ETH |
| ETH, same | WETH/USDT 0.3% | +2.6% | 5% | 40 | +7.9% vs ETH | −1.5% vs ETH |

(For ETH runs the halves are the run's dollar result less what holding ETH did.) Around the price after the same moves lost, as it did everywhere. Directions that bet on the move continuing (dollars after a rise, ETH after a fall) lost. These were chosen in sample among 96 settings; each trades a few dozen times in eighteen months, so a few campaigns more or less move the figures.

### 4. The rest

- One-sided wide ranges with ETH as the value token earned in ETH (600 ticks: +23% on average, +38% on WETH/USDT 0.3%), with drawdowns above 50%: they sold ETH on the way up in the summer of 2025 and held dollars through the fall. That is the trend bet of the first round, made with good timing.
- Ranges sized from the day's volatility did no better than fixed widths.
- How settings ranked in the first half said little about the second: within a family and value token the correlation between the halves ran from −0.7 to 0.96, positive in nine of the fourteen groups and negative for around the price, stops and dollar horizons. Almost every run lost in the second half, when ETH fell 24%.

### What follows

- Score the fast-move entries walk-forward (choose on one stretch, score the next) and on the other pools, with the bot's own latency, before trusting them.
- Gas is still at 1 gwei; the stop-heavy families would look worse at real gas prices.

## 19 November 2026: the first backtests on real history

**Data.** The 24 pools of the universe, 31 January to 18 November 2026, from the owner's archive node (13.9 million logs; every pool replays to its state on the chain). Most runs trade May to October 2026. ETH went from $2,258 down to $1,622 at the end of June (with a wick to about $1,520 on 6 June), up to $2,784 in mid-September and back to $2,254 at the end of October: flat over the window, with a 28% fall and a 72% rise inside it.

**Every run is counted in ETH and in dollars** (`result_pct`, `result_pct_usd`), with what simply holding the value token did in dollars (`hold_value_pct_usd`).

### 1. Why the first gates run lost

`width-and-patience-eth.yml` (16 runs, WETH/USDT 0.3%, ETH as value token): every run stopped at the 5% loss limit. Two settings made it quick: only a quarter of the capital goes into a campaign (`capital_share: 0.25`), so the deployed part could lose only about 20%; and the widths 10, 20 and 40 all round up to the pool's tick spacing of 60, so the sweep held two widths, three times over.

### 2. Scan: six pools, eight widths, two value tokens, three rules

`scan-usdc-weth.yml`, `scan-weth-usdt.yml` (288 runs; all capital in, 50% loss limit so every run sees the window).

| Rule | Value token | Median result, USD | Best | Runs at the loss limit | Median campaigns |
| --- | --- | --- | --- | --- | --- |
| close | ETH | −50.1% | −8.2% | 71% | 775 |
| close | dollars | −50.0% | −6.9% | 71% | 812 |
| flip | ETH | −50.1% | −2.5% | 71% | 404 |
| flip | dollars | −46.7% | −4.5% | 46% | 417 |
| wait | ETH | −4.8% | +6.5% | 0% | 37 |
| wait | dollars | −0.4% | +13.1% | 0% | 28 |

Exiting at every excursion (`close`) or chasing the price (`flip`) is churn: each cycle locks in a small loss, pays the pool fee on the closing swap and the gas of an open, a close and a swap (about $2 at 1 gwei; 800 cycles on $10,000 is 17% in gas alone).

### 3. Where results come from

Completed round trips earned in every pool: on WETH/USDT 0.3%, 16 of them made 24% of the capital in six months. What lost was one campaign per run: on 6 June ETH wicked to about $1,520 for an hour, every run that was flat then entered a range just above the wick (the wick itself counted as a crossing on the 7-day lookback), price went straight through it, and the position held dollars for 148 days. That one campaign cost more than all the round trips earned. `entry.min_passes_per_day` now lets a run require that a range has been crossed on the long lookback too.

The instant large losses of the `close` runs were not price moves: on WETH/USDT 0.01% with ranges of a few ticks, the cap on the share of the liquidity in the range let only $2–3 in, and each cycle's $2 of gas consumed it. `entry.min_gas_multiple` now refuses such entries.

### 4. What the conditions at entry say

Every one of the scan's 168,474 campaigns, with the pool's features in the hour it opened (from `lpbot pool-stats`): the day's realized volatility, trend, drift and volume over value held. The day's volatility against the range width separated results more than anything else:

| Day's volatility ÷ range width at entry | close: mean per campaign | wait: mean | wait: median |
| --- | --- | --- | --- |
| under 3.5 | −0.13% | +0.27% | +0.13% |
| 3.5 to 7 | −0.17% | −0.08% | +0.19% |
| 7 to 15 | −0.31% | −0.46% | +0.13% |
| 15 to 33 | −0.52% | −0.25% | +0.06% |
| over 33 | −2.82% | −2.57% | −0.79% |

Ranges of 20 ticks or less lost in every regime; ranges of 40 ticks and more with `wait` earned 0.6–0.8% a campaign when the day's volatility was under 1.9%. High volume relative to value held at entry went with larger losses; the trend measure (how much of the movement was net direction) showed no clear pattern.

### 5. Active management

`active-usdc-weth.yml`, `active-weth-usdt.yml` (192 runs): the plain `wait` rule against the new rules, all optional and off by default: an entry gate on the day's volatility in range widths (`entry.max_vol_to_width`), stepping aside to cash when it turns wild (`exit.max_vol_to_width`), a longest wait for a stranded position (`patience.max_wait`), and a minimum entry against its gas (`entry.min_gas_multiple: 100` in every run).

| Entry gate | Step aside | Longest wait | Average USD | Median USD | Best |
| --- | --- | --- | --- | --- | --- |
| 4 widths | 12 widths | none | −1.0% | −5.9% | +29.5% |
| off | off | none | −3.6% | −1.4% | +9.1% |
| any | any | 72h | −23% to −30% | −25% to −29% | +4.1% |

A longest wait of three days is the worst rule tried: it closes stranded positions near the bottom, then re-enters and does it again. Waiting matters. Stepping aside alone churns (back in at the next look); it only makes sense with an entry gate at or below it.

### 6. The value token, period by period: a directional bet that earns fees

The same rules on each half of the window (`split-*-h1.yml`, `split-*-h2.yml`, not out of sample) and on March and April, which none of the rules was chosen on (`unseen-*.yml`, zones looking back 7 and 30 days because the history starts on 31 January). Plain `wait`, averages over 8 runs each:

| Period | ETH held, in USD | ETH as value: in ETH | in USD | Dollars as value: in USD |
| --- | --- | --- | --- | --- |
| Mar–Apr (out of sample) | +16.5% | −6.5% | +9.0% | +3.9% |
| May–Jul | −17.6% | +2.9% | −15.2% | −18.4% |
| Aug–Oct | +21.2% | −15.7% | +2.1% | +6.5% |

A one-sided range is a limit order that earns fees while it fills. With dollars as the value token it sits below the price and buys ETH as ETH falls: long ETH after a fall, so it loses in a falling market and wins when the dips it bought come back. With ETH as the value token it is the mirror image: it sells ETH into a rise, so it gains ETH in a falling market and gives it up in a rally. Fees moved results by a few points; the trend against the value token moved them by 15 to 20. Over May to October the dollar side looked like the winner only because the window was a dip followed by a recovery.

The gates helped where they were chosen (dollars, August to October: +6.5% to +11.9%) and did not out of sample (March and April: 0.6 to 1 point worse). Under the design's rule they stay off by default; the plain `wait` rule ships.

### What follows

- A one-sided campaign carries the trend. Results should be read against holding the value token and against holding the other one, not against zero, and a strategy that wants to earn fees without the bet needs the entries that are not built yet: around the price, a ladder on both sides, or a hedge.
- The gates need more history to be fitted and scored walk-forward: the store starts on 31 January 2026, and one more year would give several regimes of each kind. With the batched backfill a year of the 24 pools takes about one to two hours on the node.
- Gas is charged at 1 gwei throughout; historical gas prices follow once block headers are stored.
- Much ETH-dollar volume has moved to Uniswap v4 pools, which the store does not cover.
