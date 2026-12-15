# R19: the regime family

**Bet.** Direction: that ETH comes back after a fast fall while its long timeframe allows. Fees are the second source.

**Why it might earn.** The fifth round (`docs/RESEARCH.md`, 27 November 2026): the long timeframe decides whether to trade, the short one when. On the 25 months no gate was chosen on, the gates that asked for a rising or high market kept their order, and the best made +5.0 to +5.6 points from the position's delta: the dips they bought came back (`docs/RESEARCH.md`, 1 December 2026, later).

**Rule.** `zone_round_trip`, dollars as the value token: one-sided, 600 ticks below the price, in the range crossed most over the last 90 days among those crossed within the past week (`entry.place: zone`, the default); entered on a five-minute look after ETH fell 3% within four hours; left in place; out on the first round trip, after three days, or at a 5% loss; a day's wait after each campaign; only while `regime` allows. The forward files run seven regimes on each of four pools: none, up at least 10%, 0% or −10% on the month, a month going sideways, the upper half of the month's band, and down on the month as the check against the trend. $10,000 a run, gas at each block's price.

**Benchmark.** Holding dollars. Its random-entry twins came on 8 December 2026 for forward (`forward-twins-regime-*`) and on 15 December for the window of 2021 to 2023 (`oos21-twins-regime-*`); it had none on history before.

**Kill.** Written on 8 December 2026, after its runs, so it binds only from that day: the family is dropped by the forward rules of `docs/PIPELINE.md`, "Passing and dropping forward", once the owner has set them.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 20 November 2026 | The line it comes from: `spikes-*` (96 settings), `selective-*` (2,304 runs), `anchored-*` (576 runs), May 2025 to October 2026, $10,000 | about 3,000 runs | In sample; no way of choosing its settings in advance held up |
| 27 November 2026 | `regime-usd-*`, `regime-eth-*` (May 2025 to October 2026, $10,000) | 78 a pool, 4 pools, each side | In sample: the best gates made +4.0% and +3.8% against +2.1% ungated. S2 held over 12 scored months by under a point. The ETH side lost |
| 27 November 2026 | Frozen forward: `forward-regime-usdc`, `forward-regime-usdt`, committed on 27 November with a window from 1 November | 28 runs | S4: paper runs at the head since 30 November. 1 to 27 November is a replay of days already past |
| 1 December 2026 | `e6-regime-usd-*` (April 2023 to November 2026, $10,000) | 78 a pool, 4 pools | S2 failed over 38 months: picking a regime month by month did not hold up (+0.1%, −2.6% and −0.1% against +1.2% for the average). The best gate made +5.3% over 44 months, ungated +1.4%; WETH/USDT 0.05% lost under every gate |
| 8 December 2026 | The audit (`docs/AUDIT.md`) | | Forward: −1.05% to −3.45% on the four runs that trade; five of the six gates have never let a trade through; counting only campaigns opened after the commit, −5.8% to −7.2% |
| 15 December 2026 | Out of sample, on a window no run had read (`docs/RESEARCH.md`, 15 December 2026; registered in `docs/PIPELINE.md` on 14 December before the history was stored): `oos21-regime-*-today`, the seven regimes on the four ETH pools from 10 November 2021 to 28 March 2023, while ETH fell 63%, with the Safe's gas, fills a block late and today's gas, and `oos21-twins-regime-*-today` (40 twins, its first) | 28, each run once, with the 5% stop and with none | **Fails.** −6.0% on 718 campaigns, 6 of 28 runs above zero and 5 at their loss limit, against −5.0% for the median twin (21 of 40 at least as good). By regime: up 10% on the month +3.1%, every other below zero, no gate last at −10.7%. Proposed for dropping from the forward track (decision 2). The owner kept it forward on 15 December 2026 |

**Stage.** S4, forward on paper at $10,000, outside the owner's $2,000 to $6,000. On the one window it was not chosen on (November 2021 to March 2023) it failed: −6.0% against −5.0% for random entries. It was proposed for dropping, and the owner kept it forward (15 December 2026): its paper runs go on. It went forward on its 12-month walk-forward result and stayed after that failed over 38 months. S3 was never run for it: no neighbours, no twins, no bootstrap. R1 (`strategies/r1-dip-buyer.md`) is this rule without a gate, at a larger fall and the owner's capital.
