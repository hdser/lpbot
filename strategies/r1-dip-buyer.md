# R1: the dip buyer at the owner's size

**Bet.** Direction: that ETH comes back after a fast fall while its long trend is up. Fees are a smaller second source.

**Why it might earn.** On the regime family from 2023 (`docs/RESEARCH.md`, 1 December 2026, later), the gates that asked for a rising or high market kept their order on 25 months no gate was chosen on, and the best of them made +5.0 to +5.6 points from the position's delta: the dips they bought came back. Before gas, fees beat what a hedged range loses in every regime; at $10,000 and 2023's gas, gas took it. At today's gas (0.12 to 0.15 gwei median) gas is a few hundredths of a percent a campaign at $2,000, so the family can trade more often than it could.

**Rule.** `zone_round_trip`, dollars as the value token: one-sided, 600 ticks below the price, in the range crossed most over the last 90 days among those crossed within the past week and within a width of the price (`entry.place: zone` with the default `zone.lookbacks`; right next to the price instead, it lost in every run, `docs/RESEARCH.md`, 4 December 2026), so it enters nothing in a fall to a new low; left in place (`entry.reposition: false`); entered on a five-minute look after ETH fell 3% to 5% within four hours (`entry.after_move_pct`, `entry.move_direction: down`); only while `regime` allows (up on the quarter, or the upper half of the month's band); out on the first round trip, after one to seven days, or at a 5% loss; a cooldown after each campaign. New in this family: the owner's capital, today's gas, cooldowns down to six hours, more move sizes, and the trend exit (R2).

**Benchmark.** Holding dollars; its random-entry twin.

**Kill.** At S2, if no way of choosing its settings in advance beats cash and the family's average setting, with today's gas, at $2,000, over at least 24 scored months.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 27 November 2026 | `regime-usd-*` (May 2025 to October 2026, $10,000) | 78 a pool, 4 pools | S2: the choice of regime held up over 12 months |
| 1 December 2026 | `e6-regime-usd-*` (April 2023 to November 2026, $10,000) | 78 a pool, 4 pools | S2 failed over 38 months: picking a regime month by month did not hold up |
| 1 November 2026 | Frozen forward: `forward-regime-usdc`, `forward-regime-usdt`, settings fixed on history to 31 October | 28 | S4: forward since 1 November, as paper runs at the head since 30 November |
| 2 December 2026 | `s1-r1-dip-*` ($2,000, gas 0.9 gwei, 0.3% and 1% ETH pools, five gates) and `s1-r1twin-*` (300 random-entry twins) | 30 a 0.3% pool, 60 a 1% pool | S1 passed on the 0.3% pools: every gate above zero (+7.4% and +10.4% on average), the fast fall about 12 points over its twins, 2 of 20 random sets matching it; S2: choosing a gate did not beat the family's average. The 1% pools trade too rarely (`docs/RESEARCH.md`, 2 December 2026) |
| 2 December 2026 | `r1s3-*` (the setting with the best worst pool: a 5% fall in four hours, 600 ticks, seven days, a 5% stop, no gate; its neighbours, its signal, 5 gwei, three blocks of latency, other pools, routed swaps) | 258 | S3 in part: 130 of 162 neighbours and all 54 signal variants above zero, positive at 5 gwei and with latency, the bootstrap's 10th percentile +5.4%; but a peak at 600 ticks and a 5% fall, losing on the 0.05% pools (−6.5% and −11.5%), and 2 of 50 random sets matched it (`docs/RESEARCH.md`, 2 December 2026, later) |
| 2 December 2026 | Frozen forward: `forward-dip-usdc`, `forward-dip-usdt`, the region that held up at S3 (falls of 4% and 5%, 600 and 1,200 ticks, holds of 7 and 14 days) on the two 0.3% pools, $2,000, window from 1 December | 16 | S4: paper runs at the head on the node since 2 December, 06:12 UTC |
| 4 December 2026 | `r1place-*` (the forward region with each placement, April 2023 to November 2026) and `r1place-dec-*` (the same from 1 to 4 December) | 64 | Placement: in the range crossed most among those crossed within the week (`zone`, which every R1 run had used), all 16 runs made money; right next to the price (`nearest`), all 16 lost (−4.9% to −46.8%), buying falls to new lows. From 1 to 4 December next to the price would have made +4.1% to +6.7% on the fall of 3 December, which zone and the forward runs skipped (`docs/RESEARCH.md`, 4 December 2026) |
| 4 December 2026 | `s1-r2-trendexit-*` (R2: the forward region with a trend exit at −5% to −20% over 30 or 7 days) | 160 | No trend exit beat R1 itself: 15 of 16 lost to it, one tied. R1 keeps its stop, round trip and hold (`docs/RESEARCH.md`, 4 December 2026, later) |

**Stage.** S4, forward on paper on the two 0.3% pools at $2,000 (S3 passed there only, with the strict twin bar not met). Its family is also forward at $10,000 since 1 November (`forward-regime-*`).
