# R5: the 1% pools after a large move

**Bet.** A high fee per pass where few provide, entered only after a fast fall.

**Why it might earn.** Small providers do better on higher fee tiers (`docs/PIPELINE.md`, "Sources of inspiration").

**Rule.** `zone_round_trip` on USDC/WETH, WETH/USDT, WBTC/USDC and WBTC/USDT at 1%, dollars as the value token: a range 600 or 1,200 ticks wide below the price, where it crossed most (`entry.place: zone`, the default), after the volatile token fell 3% or 5% within four hours, left in place, out on the first round trip, after one, three or seven days, or at a 5% loss, a day's wait.

**Benchmark.** Holding dollars.

**Kill.** Fewer than 15 campaigns a run at S1.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 2 December 2026 | `s1-r5-onepct-*` | 12 a pool | Dropped: four to seven campaigns a run in 44 months, averaging −0.4% to 0.0% (`docs/RESEARCH.md`, 2 December 2026) |

**Stage.** Dropped.
