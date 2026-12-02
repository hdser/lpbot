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

**Stage.** S1 passed counted in ETH, around the price, with band farming's sideways check as a fixed rule. Next: its random-entry twins, then S3 counted in ETH.
