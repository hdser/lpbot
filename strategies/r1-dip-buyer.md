# R1: the dip buyer at the owner's size

**Bet.** Direction: that ETH comes back after a fast fall while its long trend is up. Fees are a smaller second source.

**Why it might earn.** On the regime family from 2023 (`docs/RESEARCH.md`, 1 December 2026, later), the gates that asked for a rising or high market kept their order on 25 months no gate was chosen on, and the best of them made +5.0 to +5.6 points from the position's delta: the dips they bought came back. Before gas, fees beat what a hedged range loses in every regime; at $10,000 and 2023's gas, gas took it. At today's gas (0.12 to 0.15 gwei median) gas is a few hundredths of a percent a campaign at $2,000, so the family can trade more often than it could.

**Rule.** `zone_round_trip`, dollars as the value token: one-sided, 600 ticks next to the price, left in place (`entry.reposition: false`); entered on a five-minute look after ETH fell 3% to 5% within four hours (`entry.after_move_pct`, `entry.move_direction: down`); only while `regime` allows (up on the quarter, or the upper half of the month's band); out on the first round trip, after one to seven days, or at a 5% loss; a cooldown after each campaign. New in this family: the owner's capital, today's gas, cooldowns down to six hours, more move sizes, and the trend exit (R2).

**Benchmark.** Holding dollars; its random-entry twin.

**Kill.** At S2, if no way of choosing its settings in advance beats cash and the family's average setting, with today's gas, at $2,000, over at least 24 scored months.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 27 November 2026 | `regime-usd-*` (May 2025 to October 2026, $10,000) | 78 a pool, 4 pools | S2: the choice of regime held up over 12 months |
| 1 December 2026 | `e6-regime-usd-*` (April 2023 to November 2026, $10,000) | 78 a pool, 4 pools | S2 failed over 38 months: picking a regime month by month did not hold up |
| 1 November 2026 | Frozen forward: `forward-regime-usdc`, `forward-regime-usdt`, settings fixed on history to 31 October | 28 | S4: forward since 1 November, as paper runs at the head since 30 November |

**Stage.** S1 again, at the owner's size and today's gas.
