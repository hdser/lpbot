# R18: band farming

**Bet.** That a market that has gone sideways for a few days stays sideways long enough for a range inside it to fill and empty several times. Fees, with direction as the risk.

**Why it might earn.** The owner's observation of 24 November to 1 December 2026: ETH chopped between $1,580 and $1,750, and a range of $1,620 to $1,680 placed with hindsight would have earned about 7% in fees in the week and ended back in dollars (an estimate from the live minute bars). Bitquery's year of closed positions and the vaults' documentation both favour ranges left alone for days (`docs/PIPELINE.md`, "Sources of inspiration").

**Rule.** `zone_round_trip`, dollars as the value token: one-sided below the price, where price crossed most over the last day and week (`entry.place: zone`, `zone.lookbacks: [1d, 7d]`); only while `regime` says sideways (`chop_window`, `max_efficiency`), optionally with price low in the month's band; out at a loss limit (`exit.max_loss_pct`) or a time limit (`exit.max_hold`); a day's wait after each campaign.

**Benchmark.** Holding dollars; its random-entry twins (`entry.random`, `r18twin-*`).

**Kill.** If the neighbourhood of the best setting does not hold up at S3 (most neighbours below zero at today's gas), the family is dropped as the best of its grid by chance. (Written on 1 December 2026 in the same commit as the first grid's results, not before them.)

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 1 December 2026 | `r18-band-*`, `r18-band-today-gas-*` (four pools, April 2023 to November 2026, $2,000) | 80 a pool, at two gas prices | S1 failed for the family (every gate lost on average); S2 failed (no way of choosing held up). One corner, sideways three days with 600 ticks, a 6% stop and 14 days, made +41.3% at today's gas, above zero in every period; it goes to S3 on its own (`docs/RESEARCH.md`, 1 December 2026, night) |
| 1 December 2026 | `r18s3-*` (S3: 48 shapes and 9 gates around the setting on the four ETH pools, 5 gwei, three blocks of latency, four pools it was not chosen on) | 57 more | S3, two of three tests passed: a plateau at holds of 7 and 14 days (38 of 48 shapes and all 9 gates above zero; 14 of the 16 shapes at 14 days above zero in every period), and a bootstrap 10th percentile of +6.7%. All 8 runs on the pools it was not chosen on ended above zero. It fails on WETH/USDT 0.05% (`docs/RESEARCH.md`, 1 December 2026, late) |
| 1 December 2026 | Frozen forward: `forward-band-usdc`, `forward-band-usdt`, the setting on all eight pools tested, placed or moved, $2,000 a run, gas at each block's price, window from 2 December 2026 | 16 runs, no new settings | S4: paper runs at the head on the node from 2 December 2026, 00:26 UTC (`deploy/RUNBOOK.md`, "Paper mode") |
| 1 December 2026 | `r18twin-*`: the random-entry twins, 10 seeds at 3 rates on the four ETH pools, placed or moved | 240 twins | S3's third test: the setting made +41.3% against the twins' −6.7%; no random set came near it averaged over the pools (best +30.9%), though the best single twin beat it on 4 of 8 pool-and-placement pairs (`docs/RESEARCH.md`, 1 December 2026, at the end) |

**Stage.** S4, forward on paper from 2 December 2026. Its family failed S1 and S2, and S2 was never applied to the corner. At S3 the neighbours and the bootstrap passed. Against 30 random sets it ranked first pooled over the pools (the best made +30.9% against +41.3%), while the best single twin beat it on 4 of the 8 pool pairs; the strict ledger bar (the best of about 137 twins, one per setting tried) is not met. It went forward at the owner's word 36 minutes before the twin test was run. The ladder's gates decide when it could hold money; at 34 campaigns in 44 months, one every five to six weeks a run, that is months. `docs/AUDIT.md` (8 December 2026) has the whole reading.
