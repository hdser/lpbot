# R3: the stable pair

**Bet.** Fees, with almost no price risk: USDC/USDT barely moves, so a narrow range earns while it stays in range. The risk is a depeg.

**Why it might earn.** In Bitquery's year of closed positions, USDC/USDT 0.01% was the only pool of our universe where providers together came out ahead after gas; studies find stable pairs modest and positive (`docs/PIPELINE.md`, "Sources of inspiration").

**Rule.** `zone_round_trip` on USDC/USDT 0.01% and 0.05%, USDC as the value token: a range around the price (both coins) or one-sided below it, 0.1% to 2% wide, held; moved back around the price a day after price leaves it, or never; out only at a 3% loss, or never.

**Benchmark.** Holding USDC; for reference, what lending it would have paid.

**Kill.** If, once the engine swaps through the deep pool (B12), it does not beat holding USDC after gas over 44 months.

**Ledger.**

| Date | Experiment | Settings tried | Stage reached |
| --- | --- | --- | --- |
| 2 December 2026 | `s1-r3-stable-*` (first grid with a 1% stop and hourly moves, then `s1-r3-stable-around-*` and `-below-*`) | 32 and 32 a pool | No verdict: the engine swaps through the traded pool, and a price spike in the thin 0.05% pool turned a 3% stop into a 51% loss (`docs/RESEARCH.md`, 2 December 2026) |
| 2 December 2026, later | `s1-r3-stable-around-*`, `-below-*` again, swaps routed through the best pool of the pair (B12) | 32 a pool | S1 passed by its kill: around the price on 0.05% all 16 runs above holding USDC, +9.4% on average over 44 months (+4.3% to +14.0%), on 0.01% +4.3%; one-sided below the price +1.7% to +2.0%. About 2.6% a year at best, before comparing with lending; one hour on 29 October 2026, when USDC/USDT 0.01% traded near 1.17, fired the stops and drew the marks down 19% (`docs/RESEARCH.md`, 2 December 2026, later) |
| 8 December 2026 | The lending benchmark: Aave v3's supply income index for USDC and USDT, at each month's first block, from the node's archive | None | Failed its benchmark: lending made +19.2% (USDC) and +17.7% (USDT) over the window. Dropped |

**Stage.** Dropped on 8 December 2026. S1 passed against holding USDC, but lending USDC on Aave v3 paid +19.2% over the same 44 months (read from the node's archive), against +9.4% on average and +14.0% at best here, with a 19% mark drawdown in one hour (`docs/RESEARCH.md`, 8 December 2026, later).
