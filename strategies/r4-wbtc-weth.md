# R4: the correlated pair

**Bet.** Fees on a ratio that moves less than either price: WBTC against WETH.

**Why it might earn.** Correlated pairs did better than volatile against stable in the studies the source review found (`docs/PIPELINE.md`, "Sources of inspiration"); never tested here.

**Rule.** `zone_round_trip` on WBTC/WETH 0.05% and 0.3%, WETH or WBTC as the value token, one-sided or around the price, 100 to 1,200 ticks wide, out at a 5% loss or after 7 or 30 days, a day's wait; always, or only after the ratio went sideways over three days (R18's gate).

**Benchmark.** Holding the value token; holding the other one. Counted in BTC or ETH; dollars, if shown, are secondary.

**Kill.** If no width and holding time beats holding the value token on either pool.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 2 December 2026 | `s1-r4-btceth-*` | 64 a pool | Not run: capital in dollars needs a dollar coin in the pool (`docs/RESEARCH.md`, 2 December 2026) |
| 2 December 2026, later | `s1-r4-btceth-*` with B11 and routed swaps | 64 a pool | S1 passed counted in ETH around the price with the sideways check: +23.9% on 0.05% and +38.4% on 0.3%, 15 of 16 above zero, drawdowns about 24%; everything counted in BTC lost (BTC doubled against ETH); choosing the check month by month did not hold up (`docs/RESEARCH.md`, 2 December 2026, later) |

| 2 December 2026, at the end | `r4s3-*` counted in ETH (the setting: 300 ticks around the price after three sideways days, a 5% stop, 30 days; its neighbours, the check, the pace, 5 gwei, latency, own-pool swaps, the 0.01% and 1% pools, 60 random-entry twins) | 174 | S3 failed: 9 of 30 random sets matched it (twins +42.3% against +56.3%), the bootstrap's 10th percentile −6.0%, every hold lost on 0.05% at 5 gwei, about nothing on the other pools; in ETH it beat holding ETH but lost to half of each (+64.6%) and to holding BTC (+129.2%) (`docs/RESEARCH.md`, 2 December 2026, at the end) |

**Stage.** Stopped at S3 as a timing rule. A range around the ratio entered seldom earns in ETH however it is timed; as a family of its own its benchmark would be half of each token.
