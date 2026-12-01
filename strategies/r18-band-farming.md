# R18: band farming

**Bet.** That a market that has gone sideways for a few days stays sideways long enough for a range inside it to fill and empty several times. Fees, with direction as the risk.

**Why it might earn.** The owner's observation of 24 November to 1 December 2026: ETH chopped between $1,580 and $1,750, and a range of $1,620 to $1,680 placed with hindsight would have earned about 7% in fees in the week and ended back in dollars (an estimate from the live minute bars). Bitquery's year of closed positions and the vaults' documentation both favour ranges left alone for days (`docs/PIPELINE.md`, "Sources of inspiration").

**Rule.** `zone_round_trip`, dollars as the value token: one-sided below the price, where price crossed most over the last day and week (`entry.place: zone`, `zone.lookbacks: [1d, 7d]`); only while `regime` says sideways (`chop_window`, `max_efficiency`), optionally with price low in the month's band; out at a loss limit (`exit.max_loss_pct`) or a time limit (`exit.max_hold`); a day's wait after each campaign.

**Benchmark.** Holding dollars; the same rule with no gate (a stand-in for the random-entry twin until B2).

**Kill.** If the neighbourhood of the best setting does not hold up at S3 (most neighbours below zero at today's gas), the family is dropped as the best of its grid by chance.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 1 December 2026 | `r18-band-*`, `r18-band-today-gas-*` (four pools, April 2023 to November 2026, $2,000) | 80 a pool, at two gas prices | S1 failed for the family (every gate lost on average); S2 failed (no way of choosing held up). One corner, sideways three days with 600 ticks, a 6% stop and 14 days, made +41.3% at today's gas, above zero in every period; it goes to S3 on its own (`docs/RESEARCH.md`, 1 December 2026, night) |

**Stage.** S3 for the corner only: a grid around and beyond it, then a random-entry twin.
