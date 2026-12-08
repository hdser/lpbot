# R14: the range placed ahead of the fall

**Bet.** Fees first, with a bet on direction it cannot avoid: that ETH comes back after it falls into the range.

**Why it might earn.** R1 (`strategies/r1-dip-buyer.md`) enters after a fast fall, when everyone else does and gas is highest, and it misses the fall itself. A range left 3% to 5% below the price beforehand is already there when price arrives: it earns on the way down as well as on the way back, and it is placed on a calm day at cheap gas. Source: the review of outside strategies in `docs/PIPELINE.md` ("Sources of inspiration"), and R1's own campaigns, whose fees were earned inside the fall.

**Rule.** `zone_round_trip`, dollars as the value token, on the two 0.3% ETH pools: one-sided, at least 300 or 500 ticks below the price (`entry.min_gap_ticks` with `entry.place: nearest`), 600 or 1,200 ticks wide; no entry signal, on a five-minute look; left in place (`entry.reposition: false`); out on the first round trip, or after 7, 14 or 30 days whether price reached it or not; a day's wait, then placed again. Optional: only on a day whose volatility is at most 3% (`entry.max_daily_vol_pct`), a 5% stop, a gas cap (`entry.max_gas_gwei`). $2,000 a run. Everything else is the base config's default (`lpbot plan --show-config`).

**Benchmark.** Lending the dollars (Aave v3, +19.2% on USDC and +17.7% on USDT over the test window), R1's forward region over the same months, and the same order right under the price (distance 0) as the control.

**Kill.** Only the setting to judge by was fixed before the runs: 300 ticks away, 600 wide, 14 days, no gate, no stop (it is in the screen files' headers). The bar was the pipeline's S1 against the benchmarks above, at the gas paid.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 8 December 2026 | `s1-r14-usdc`, `s1-r14-usdt` (gas fixed at 0.9 gwei), `s1-r14-usdc-chain`, `s1-r14-usdt-chain` (gas at each block's price), `s1-r14-*-gascap` (the named setting under a cap of 3 and 5 gwei). April 2023 to November 2026 | 72 a pool at each gas price, 48 of them away from the price; 292 runs | S1 failed. The named setting: −4.5% and −7.8% at 0.9 gwei, −50.5% and −50.2% at the gas paid (the run's loss limit). Of the 96 runs away from the price, 25 ended above zero at 0.9 gwei and 14 at the gas paid (`docs/RESEARCH.md`, 8 December 2026, later) |

**Stage.** Dropped at S1 on 8 December 2026: the named setting lost on both pools at both gas prices, and the grid with it. An order that rests below the price is a put sold every two weeks: the round trip caps what a campaign wins at its fees (about +3% each on 12 campaigns), and nothing caps what it loses while it holds the ETH it bought (49 campaigns closed at the hold limit, 3.2% down on price each after 2.5% of fees). At $2,000 the gas of placing it again every one to four weeks took 34% of the capital over 44 months at the gas of the time. Do not bring it back with another distance or hold: the grid was monotone (farther lost less only because fewer orders filled), and the stop and the calm-day gate both made it worse. What it leaves behind is the setting, `entry.min_gap_ticks`, for a rule that has a reason to be at a distance on a particular day.
