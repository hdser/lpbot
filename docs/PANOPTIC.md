# Panoptic: what its docs and research mean for lpbot

Panoptic builds perpetual options out of Uniswap liquidity. Its documentation and its research blog are, among other things, the most sustained public writing on what a concentrated-liquidity position is worth and when it pays. This note says what they hold that bears on lpbot, how much of it to believe, and what to build or test from it, both as fixed rules and in the agent mode.

Read on 1 December 2026:

- **Research:** all 76 research posts at [panoptic.xyz/research](https://panoptic.xyz/research/) and the about page.
- **Docs:** the 106 prose pages of [panoptic.xyz/docs](https://panoptic.xyz/docs/intro), covering the product, trading, glossary, protocol, V2 risk engine, developers and subgraph.
- **Contract reference:** the V2 pages for `FeesCalc`, `PanopticMath`, `RiskEngine`, `CollateralTracker`, `SemiFungiblePositionManager` and `TokenId`. The remaining contract reference pages are generated API listings and were skipped.
- **How it was read:** through a fetch tool that summarises each page. The figures and formulas this note relies on were checked against the raw page text:
  - the width-to-time formula;
  - the timescale table;
  - the short straddle and strangle table;
  - the put-wing figures.
- **Not read:** charts that exist only as images.

## In short

- **An LP range is a short option.** Panoptic's whole design rests on this:
  - A range below the price, funded in the quote token, is a short put. Our dollar-value one-sided entry is one.
  - A range above the price, funded in the asset, is a short call. Our ETH-value entry is one.
  - The fees are the premium.
  - The width is the tenor: a wider range behaves like a longer-dated option.
- **Our own research says the same thing.** It found that a one-sided campaign is a directional bet that earns fees, with the trend moving results 15 to 20 points and fees a few. In option terms, that is a short option's delta and gamma against its theta.
- **Our ranking already uses their implied volatility.** The formula Panoptic uses for implied volatility from fees, volume and in-range liquidity is the one `lpbot_core::metrics::implied_vol_annual` already ranks pools by (`docs/DESIGN.md`, "Pool universe and ranking"). The two forms are the same once Panoptic's "tick liquidity" is read as the value within one tick spacing.
- **Their evidence is weaker than ours.** It is vendor research:
  - Most backtests are in sample, count no gas or swap costs, and assume the premium equals the fees, times 1.2 for sellers.
  - Several posts disagree with their own tables.
  - Nothing is scored walk-forward.
  - Their most careful net result is a year of short straddles and strangles on ETH/USDC 0.3%. Its Sharpe ratio on net return was −0.08 to +0.02 at every roll frequency: the fees were real, and the price moves took them back.

  Treat their results as hypotheses for our experiments, not findings.
- **What is new and testable on plain Uniswap v3, without Panoptic:**
  - **Week-to-month tenors.** Every width we have tested corresponds to a tenor of under about four days.
  - **Placing a one-sided range by its option delta.** The range goes at a fixed distance from the price for a chosen tenor (a "wing").
  - **Diagnostics** that say whether each campaign lost to price or earned too little fee.
  - **A simulated delta hedge.** Its design already exists, but it is not built.
- **For the agents:**
  - The tenor of each range at today's volatility, and the fee-implied volatility, in the look.
  - Wing templates the agent can choose by name.
  - A wing mandate.
  - An options-language wording for the wording test.
- **Two owner decisions:**
  - **Panoptic as a venue.** Selling its options instead of LPing, buying puts as crash protection, and borrowing for a hedge would add a protocol to the Safe's roles policy. The docs do not show markets on our pools.
  - **The IV-versus-RV rule.** Their rule for when LPing pays compares fee-implied volatility with realised volatility. That comparison is the fees-against-arbitrage-loss break-even in other units, so it may decide nothing until the owner reopens the rule against arbitrage-loss theory in decision logic.

## The ideas, in our terms

| Panoptic | What it means | In lpbot today |
| --- | --- | --- |
| "LP = −put" | A range below the price funded in the quote token is a short put. A range above the price funded in the asset is a short call (covered). Both buy the volatile token as price falls and sell it as it rises | `entry.shape: one_sided`. With `value_token` a dollar, entries below the price are short puts. With `value_token: WETH`, entries above it are short calls |
| Streamia | The premium a buyer of a Panoptic option pays: the fees the range would have earned while price is inside it. Sellers get it times a spread multiplier (1 to 3.25 in V1, rising with the share of the range bought) | The campaign's fees, exact from the replica's fee growth |
| Strike and width | The strike is √(lower·upper), the range's middle in log price. `r` is √(upper/lower), so the range is strike/r to strike·r | `entry.width_ticks`, or `entry.width_vol_multiple` times the day's volatility |
| Timescale | The tenor of the European option the range matches: T = (2π/σ²)·((√r − 1)/(√r + 1))² ([LPing vs selling options](https://panoptic.xyz/research/uniswap_vs_panoptic)). Shown as a table at 50% volatility: an hour is about ±1%, a day ±4%, a week ±13%, a month ±27% ([timescales](https://panoptic.xyz/research/timescales-in-panoptic)) | Each campaign's `tenor_days`, at the volatility at entry (E6). The section below converts our widths |
| Fee-implied volatility | 2·fee·√(volume / liquidity within one tick spacing) ([new formulation](https://panoptic.xyz/research/new-formulation-implied-volatility)) | The ranking metric, at the price and per zone. The same formula |
| Implied against realised | "LPs are paid when IV exceeds RV". Good pools sit below the IV = RV line and bad ones above it ([good and bad pools](https://panoptic.xyz/research/uniswap-options-lp-analysis)) | Recorded, not used: each campaign's `entry_zone_iv` beside `entry_vol_per_day` and `campaign_vol_per_day` (E6). See "Constraints" |
| Theta dominance | fees / (fees + \|price P&L\|) per day. ENS made 466% in fees against −371% from price, UNI 309% against −332% | Each campaign's `theta_share`, over its life, beside `price_result` (E6) |
| Rolls | Close and reopen around the price daily, weekly or monthly | No calendar roll. The patience rule decides about a range price has left, and always-wait ships |
| Hedges | A loan (borrow the asset and sell it), a put spread (buy a lower put), a calendar (buy a same-strike put of another width), a short straddle (sell the call too) ([hedge](https://panoptic.xyz/docs/product/uniswap-lps/hedge)) | `Intent::Hedge` and the "hedged variant" are designed (`docs/DESIGN.md`, "Strategy framework"), not built |
| Delta | An option's delta. Sellers are told to sell near the money, and the research sells 10, 15 and 30 delta wings | Not computed as an option's delta. A campaign's token split carries the same information, and `delta_hedge_pnl` scores a short of it (E6) |

### Our widths as tenors

Solving their formula for the range: with x = σ·√(T/2π), the half-width in log price is ln r = 4·atanh(x), which is about 1.6·σ·√T. The full width is about 3.2 times the move one standard deviation over T. With σ per day and T in days:

- the full width is about 3.19 · σ_day · √T_days;
- `width_vol_multiple: m` is a tenor of about (m / 3.19)² days.

At 60% a year (3.1% a day), a typical level for ETH:

| Tenor | Half-width | Range | Full width in ticks | `width_vol_multiple` |
| --- | --- | --- | --- | --- |
| 1 hour | ln r = 0.0102 | ±1.0% | about 205 | 0.65 |
| 1 day | 0.0501 | ±5.1% | about 1,000 | 3.2 |
| 1 week | 0.133 | +14.2% / −12.4% | about 2,650 | 8.4 |
| 1 month | 0.275 | +31.6% / −24.0% | about 5,500 | 17.5 |

At their 50%, the formula gives ±4.3% for a day and a factor of 1.26 (+26%, −21%) for a month, against their table's ±4% and ±27%. Two notes on reading these tenors:

- **A tenor is not an expected stay.** The timescale is the option tenor whose premium matches the range, not how long price stays inside it. For Brownian price, the mean time to leave a centred range of half-width a is a²/σ², about 2.5 times the tenor.
- **Price is not Brownian on Uniswap.** Panoptic's own post on ETH/USDC jumps finds power-law tails ([GBM](https://panoptic.xyz/research/uniswap-violates-geometric-brownian-motion)), so both numbers are rough.

What we have tried, in these terms:

- **The second round's volatility-scaled widths** (`width_vol_multiple` 0.5 to 4) were tenors of about 35 minutes to 1.6 days. They did no better than fixed widths.
- **The fourth round's 600-tick family** is about a nine-hour put sold after a 3% to 5% fall.
- **The widest around-price range** (2,000 ticks) was about a four-day straddle.

Panoptic's strategies run at a week to a month. That region is untested here.

## What their evidence is worth

The posts that count, checked against the pages:

- **Short straddles and strangles, ETH/USDC 0.3%, May 2024 to April 2025** ([short vol](https://panoptic.xyz/research/short-strangle-vs-straddle)). The legs were 50 and 30 delta at about a one-month width, rolled daily, weekly or monthly, fully collateralised, with no commission and without the spread multiplier.
  - The premium alone had Sharpe ratios of 0.55 to 2.9.
  - Price P&L was negative in every configuration.
  - On net return, Sharpe ran from −0.08 to +0.02.
  - Win rates were 58% to 71%.
  - The worst month lost 13.7%.

  This is the closest of their results to an honest net test, and it says what our second and third rounds said about ranges around the price: the fees are real, and so is what the price takes back.
- **Gamma scalping, Block Scholes for Panoptic, 2024 to 2025** ([report](https://panoptic.xyz/research/panoptic-block-scholes-research-gamma-scalping)).
  - On ETH/USDC 0.3%, LP fees were up to 18% less than the cost of hedging the LP's delta. On average, the fees did not pay for the gamma.
  - The long-option side made money when delta-hedged on most pairs. Gas was not counted, and the hedge bands are the best of several tried.
- **Put and call wings** ([puts](https://panoptic.xyz/research/implied-volatility-put-wing-premia), [calls](https://panoptic.xyz/research/implied-volatility-call-wing-premia)). Selling a 10-delta put monthly on ETH/USDC 0.3% from May 2021 to March 2025 earned 3.9% a month on average in premium, 153% in all.
  - This is gross: the premium before what the price did to the position, and with the 1.2 multiplier applied.
  - Call wings earned less, and best when implied volatility was low.
  - No net figure is given.
- **Width studies, 2021 to 2023.**
  - ETH/USDC 0.3% ranges re-centred daily, weekly or monthly ([width](https://panoptic.xyz/research/uniswap-lp-width)): the widest won over the full period and in the bear half, and narrower ranges won in the bull half.
  - Twenty-one pools with daily re-centring ([21 pools](https://panoptic.xyz/research/uniswap-lp-backtest)): seven of eight ETH/stablecoin pools lost in dollars.
  - Neither counts gas, and both pick the best width on the data they report.

Common faults:
- The returns are often sums of per-period P&L with no capital base, which is how −101% and +539% appear.
- One pool, or one year.
- The spread multiplier is assumed, not measured.
- Fee accrual is estimated in the 2025 series.
- Text disagrees with its own tables (the June 2025 drawdowns, the May 2025 bull post).
- Several regime posts report best months picked afterwards (risk reversals, variance premium).

Their timing signals (spot-vol correlation, Hurst exponent, vol of vol, skew) come only with best-month figures, and no post tests any of them forward.

Where they and we differ:
- **Patience.** Panoptic's docs advise a seller to consider closing once price has left the range, since no premium accrues there. Our calibrations shipped always-wait in every fold (`docs/RESEARCH.md`, 30 November 2026). Theirs is advice; ours is a walk-forward result.
- **Width.** Their width studies favour wide ranges in falling markets. Our second round found wide one-sided ranges in ETH did well because they sold ETH on the way up in 2025, which is the trend bet again.

## Constraints that shape what we take

- **No arbitrage-loss theory in decision logic** (`CLAUDE.md`, settled decisions). The fee-implied volatility squared is proportional to fees per day per unit of in-range liquidity. Realised volatility squared over 8 is what arbitrage costs that liquidity per unit time. So "IV above RV" is the fees-against-arbitrage-loss break-even, up to a factor of √2. It may appear as a diagnostic in results. It may not gate entries until the owner reopens the rule. Delta-hedging cost is in the same family, so it is a diagnostic only.
- **Tables.** The sixteen tables are fixed. New numbers go into columns of existing ones (`campaigns`, `decisions`), and `deploy/postgres/schema.sql` follows through its test. A new table needs the owner's yes.
- **Exact math.** Option deltas and tenors are floating-point signals. They choose a tick range, which is then rounded to the tick spacing. Token amounts stay integer, as now.
- **Custody.** A Safe with the Zodiac Roles module, no custom contract. Panoptic is driven by plain calls to its pools (`dispatch`), so it fits the model. Its docs say its own delta-hedging bot runs through a Safe with scoped Roles permissions. Even so, it would be a new protocol in the policy: the owner's call.
- **Universe and markets.** Panoptic V2 runs on Ethereum mainnet on Uniswap v3 and v4 pools. The docs list contract addresses but not markets. The only mainnet market they name is an ETH/USDC v4 pool on the legacy engine, now close-only. Whether our pools have V2 markets needs one read of their subgraph's `panopticPools`.
- **The time rule for agents.** An agent reads only what `agent next` prints. Panoptic's posts carry 2021 to 2025 prices, so they are not agent reading. Their ideas reach an agent only as numbers in the look, or as a mandate's wording.

## Algorithmic: what to build and test

Each item names the experiment it becomes (`docs/PLAN.md`, "The evidence track"). As always, nothing ships unless it beats the fixed rules out of sample.

### 1. Diagnostics first (E6)

**Idea.** Panoptic splits an LP's result into premium and price P&L, and classes pools by implied against realised volatility. Our results do not show that split. When a campaign loses, we cannot tell whether it lost to price or earned too little fee.

**Build.** Columns in `campaigns`, written by the engine for every run:
- fees and price P&L against holding the value token;
- theta dominance, fees / (fees + |price P&L|);
- the zone's fee-implied volatility at entry and the realised volatility over the campaign;
- the range's tenor at entry (the formula above, from the realised volatility over `entry.vol_window`);
- the time it spent in range;
- the cost of hedging its delta at a set interval: a replay of the campaign's own token amounts, diagnostic only.

No decision reads them. Built on 1 December 2026, as the columns listed in `docs/DESIGN.md`, "The campaign diagnostics".

**Test.** Rerun the round-4 families and the fixed rules on the store from 2023. Read whether winners and losers differ by tenor or by implied against realised volatility.

**Result** (the regime family from 2023, 1 December 2026, `docs/RESEARCH.md`):
- Fees beat what a hedged range loses before gas in all thirteen regimes, by 2% to 7% over 44 months. Gas took all of it.
- What made the best gates win was direction: ETH came back after the dips they bought.
- Implied against realised volatility at entry sorted nothing, and the best regimes entered where it was low. Volatility falling after entry sorted campaigns, but that is not known at entry.
- Tenor hardly varied at 600 ticks (about five hours), so it sorted nothing. The fixed patience rules from 2023 are still to run.

**Why first.** It is cheap, it decides nothing, and it answers the owner's question about the IV/RV rule with our data instead of Panoptic's.

### 2. Week-to-month tenors (E7)

**Idea.** Panoptic's strategies sit at tenors of a week to a month. Ours stopped at about a day and a half (one-sided) or four days (around the price).

**Build.** `width_vol_multiple` already sets a width from the day's volatility, so a tenor is a multiple: 8.4 for a week and 17.5 for a month (the table above).

What was missing is a placement. The zone choice enters only a range price has crossed within the short lookback, and a range that wide is seldom crossed within a week. In a first timing run, a week-wide range on USDC/WETH 0.05% made three campaigns in 3.7 years. `entry.place: nearest` places the range next to the price whether or not it was crossed, which is how an option seller places a strike.

**Test.**
- One-sided, with `width_vol_multiple` 3.2, 8.4 and 17.5 and `entry.vol_window` 7d. A week's volatility is steadier than a day's for a tenor that long.
- In both value tokens, with and without `after_move_pct`, on the four ETH pools.
- From January 2023, scored walk-forward by month.
- One around-price arm at the month tenor (`entry.shape: around_price`) settles whether their short straddle does any better here than our ±10% ranges did. Their own figures say it will not.

**Why it might differ.**
- A month-tenor one-sided range at 60% volatility is about 5,500 ticks wide. Placed just below the price, it reaches about 42% under it. It turns over rarely and earns little per day.
- Gas falls to almost nothing.
- The question is whether premium beats price over a month, where our shorter tenors lost the race at every width.

### 3. Selling a wing: placement by delta (E8)

**Idea.** Sell an out-of-the-money option at a fixed delta for a chosen tenor, and roll it on a calendar ([puts](https://panoptic.xyz/research/implied-volatility-put-wing-premia), [bull/bear](https://panoptic.xyz/research/bullish-strategy)). On Uniswap that is a one-sided range at a distance from the price set by volatility, not by where price crossed most, which is how the zone round trip places it.

**Build.**
- A placement for `zone_round_trip`:
  - `entry.place: wing` with `entry.wing_delta` (such as 0.1, 0.2, 0.3) and `entry.timescale` (such as 7d or 30d).
  - The strike solves the Black-Scholes delta for that tenor, with σ the realised volatility over `entry.vol_window`.
  - The range is strike/r to strike·r, with r from the tenor, rounded outward to the tick spacing.
- Puts below the price for a dollar value token, calls above it for ETH.
- A calendar roll, `exit.roll_every` (such as 7d or 30d): close back to the value token and place again.
- Or no roll, leaving the patience rule in charge, as now.

**Test.**
- `wing_delta` {0.1, 0.2, 0.3} × `timescale` {7d, 30d} × roll {calendar, always-wait}.
- Against the round-4 fast-move family and the fixed rules, walk-forward from 2023, with gas at the block's price.
- Panoptic's 3.9% a month is gross. Ours will be net, which is the point.

**Expect.** Mostly the trend bet again, at a distance. A 10-delta put gives up little in a fall that stops short of it and loses in one that runs through it. Their own net figures for 30-delta puts on ETH/USDC 0.3%, January 2024 to February 2025, were −21.1% rolled monthly and −1.5% rolled weekly ([bull](https://panoptic.xyz/research/bullish-strategy)). That suggests the roll frequency matters more than the delta, though the post's summary table does not agree with its text.

### 4. A delta hedge, in simulation (E9)

**Idea.** Panoptic's loan hedge: borrow the volatile token and sell it, so the range keeps its fees but loses most of its exposure to the trend. That exposure is what moved our results by 15 to 20 points.

**Build.** In the engine only:
- **The hedge.** The `Intent::Hedge` the design already has: a short of the volatile token sized to the campaign's delta.
- **Its delta.** Taken exactly from the position's token amounts at the block.
- **Rebalancing.** On a band (`hedge.band`, in delta), as their gamma-scalping report did.
- **Its cost.** A borrow rate (`hedge.borrow_apr`) and the swap cost of each rebalance at the pool's fee.

No venue yet.

**Test.** Hedged and unhedged runs of the same rules, from 2023, walk-forward. Expect a smaller swing and a small, steady loss: their report found fees up to 18% short of the cost of hedging on ETH/USDC 0.3%. A hedge earns its place as a risk reducer for a live sleeve, or if the diagnostics of E6 show a class of campaigns where fees beat the hedge's cost.

**Venue.** Which venue (Aave, a Panoptic loan, an exchange perp) is the owner's decision, after the simulation shows whether it is worth one.

### 5. Panoptic as a venue (owner's decision, not scheduled)

What it would add:
- **Selling options instead of providing liquidity.** The same range earns its fees times a spread multiplier that rises with how much of the range buyers hold.
- **A put below a range.** It caps a fall's loss (a put spread), at a premium paid only while price is in the put's range.
- **Loans for the hedge.**

What it costs and risks, per the V2 docs:
- **Commission:** 3 bp of notional, plus 2.5% of realised premium.
- **Force-exercise:** a cost on long legs.
- **Locked liquidity:** a seller cannot withdraw liquidity that buyers hold, except by force-exercising them.
- **Liquidation:** under-collateralised positions can be liquidated.
- **Protocol and oracle risk:** it has a safe mode when its internal oracle disagrees with spot.
- **A missing formula:** the V2 multiplier formula (with `vegoid` 8) is not on the pages.
- **An undocumented layout:** the `TokenId` bit layout is not documented, so integration means reading the contracts' source.

Before deciding:
1. Read the subgraph once for V2 markets on our four ETH pools.
2. Simulate a put spread on our campaigns, with the put's cost taken as the replica's fees over its range times 1. That is a lower bound, needs only our data, and comes from E6's code.

## In the agent mode: what to build and test

### What the look shows (E10)

The look already has, per time scale, the change, high and low, realised volatility per day, swaps and volume against the 30-day average, plus the fee, gas and the position. Add:

- **The fee-implied volatility** of the pool over 24 hours and 7 days, and of the open range's zone. These are separate numbers beside the realised volatility rows, with no ratio and no break-even line. Whether even that is allowed under the arbitrage-loss rule is for the owner to say.
- **Tenor.** For an entry the agent is weighing, and for the open range, the tenor its width is at today's volatility. For example, "−1.8% to −0.2% is about a 6-hour put at today's volatility". For an open range, also its time in range so far.
- **The open position's delta**: the share of it now in the volatile token. It is already known from its amounts.
- **For the run's closed campaigns:** fees against price P&L.

Each addition changes what every panel sees, so it goes in with a wording-test round (E2) on the three models before it reaches a forward panel.

### Wing templates

`agent decide --template wing --delta 0.2 --timescale 7d` resolves at the look into `--lower` and `--upper`, through the same code as E8. The decisions file records the resolved range, as now, plus the template.

A panel then compares:
- an agent that may only choose among templates (or stay out, hold or exit);
- a free agent;
- the frozen rules.

This asks whether models choose better among sound shapes than they draw shapes themselves.

### A wing mandate and an options wording

- **A wing mandate.** Beside `open`, `trend`, `range`, `fade` and `patient`, a `wing` mandate:
  - sell a one-sided range at about 10 to 30 delta for a week to a month;
  - hold it through moves inside it;
  - place it again on its roll date.
- **An options wording** for any mandate. An entry below the price is a short put: the agent is paid fees for agreeing to buy ETH lower, and the width is its tenor. This becomes a candidate for E2's wording test, which measures misreadings first, since a wording that sounds expert can mislead a model as easily as help it.

### Later, if E6 to E8 find anything

Panoptic's regime signals could become rows in the look, but only after a walk-forward check here shows they carry information. Their own evidence for them is best-month figures:
- spot-vol correlation;
- the Hurst exponent of returns;
- the volatility of fee-implied volatility.

## Order

| Step | Code | Test | Gate |
| --- | --- | --- | --- |
| E6 Diagnostics | Columns in `campaigns`, written by the engine | Reruns from 2023 | None: it decides nothing |
| E7 Month tenors | None | YAML sweeps over `width_vol_multiple` and `vol_window` | Beats the fixed rules out of sample |
| E8 Wings | `entry.place: wing`, `exit.roll_every` | Sweep against the round-4 family | Same |
| E9 Hedge, simulated | `Intent::Hedge` in the engine, borrow rate and band | Hedged against unhedged | Same, or a risk case for a live sleeve |
| E10 Agent | Look additions, `--template`, `wing` mandate | Wording test, then a forward panel | The panel's scores against the frozen rules |
| Later | Panoptic as a venue | Market read, then the put-spread simulation | Owner |

## Decisions for the owner

| Decision | Why it is needed |
| --- | --- |
| May implied against realised volatility gate entries, or does it stay a diagnostic? | It is the fees-against-arbitrage-loss break-even, which the settled rule keeps out of decision logic |
| May an agent's look show fee-implied volatility next to realised volatility? | The agent could make the same comparison itself |
| Panoptic as a venue: check markets and simulate, or leave it | It adds a protocol to the Safe's roles policy and its own risks |
| The borrow-rate assumption for the simulated hedge, and later its venue | Aave, a Panoptic loan or an exchange perp differ in cost and risk |

## Sources

- Docs:
  - [Introduction](https://panoptic.xyz/docs/intro)
  - [Streamia](https://panoptic.xyz/docs/panoptic-protocol/streamia)
  - [Timescales](https://panoptic.xyz/docs/product/timescales)
  - [Hedging an LP](https://panoptic.xyz/docs/product/uniswap-lps/hedge)
  - [V2 parameters](https://panoptic.xyz/docs/contracts/parameters)
  - [V2 fees](https://panoptic.xyz/docs/panoptic-protocol/V2/fee-structure)
  - [Deployment addresses](https://panoptic.xyz/docs/contracts/deployment-addresses)
- Research:
  - [Your Uniswap LP is a short option](https://panoptic.xyz/research/uniswap-lp-is-a-short-option)
  - [A new formulation for implied volatility](https://panoptic.xyz/research/new-formulation-implied-volatility)
  - [Uniswap and Deribit implied volatilities](https://panoptic.xyz/research/comparing-uniswap-deribit-implied-volatilities)
  - [Good pools and bad pools](https://panoptic.xyz/research/uniswap-options-lp-analysis)
  - [Optimal LP width](https://panoptic.xyz/research/uniswap-lp-width)
  - [Staying in range](https://panoptic.xyz/research/stay-in-range-uniswap-v3)
  - [Short straddles and strangles](https://panoptic.xyz/research/short-strangle-vs-straddle)
  - [Put wings](https://panoptic.xyz/research/implied-volatility-put-wing-premia)
  - [Gamma scalping backtests](https://panoptic.xyz/research/panoptic-block-scholes-research-gamma-scalping)
  - [Panoptic solves LVR](https://panoptic.xyz/research/panoptic-solves-lvr)
  - [Hedging an LP with options](https://panoptic.xyz/research/hedge-with-panoptic-options)
