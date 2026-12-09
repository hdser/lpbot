# Strategy cards

One file per family of candidates, rule or agent setup: stage S0 of the pipeline (`docs/PIPELINE.md`). A card is written before the family's first run and kept up to date as it moves through the stages. Results stay in `docs/RESEARCH.md`; the card says where the family stands and links there.

A card has these parts, in this order:

- **Bet.** What the family wins on: fees, direction, or a mispricing. A family that wins on direction says which way.
- **Why it might earn.** The mechanism in two or three sentences, and the source (our data, a paper, a protocol's documentation, the chain), with a link.
- **Rule.** The rule in figures, as settings of an existing strategy (`config/mainnet.yml`), or the code it needs (`docs/PIPELINE.md`, "What to build").
- **Benchmark.** What it must beat besides its random-entry twin: holding the value token, the other token, or half of each.
- **Kill.** What result ends the family, written before the first run.
- **Ledger.** Every grid run, with its experiment file and how many settings it tried. The bar at S3 rises with the total.
- **Stage.** S0 to S5, with the date it got there and the entry in `docs/RESEARCH.md` that says why.

The family's scorecard, the one table every family is read with, comes from its stored runs: `lpbot select scorecard <family> --results-dir <runs> --experiment <prefix>`, with `--split` for the periods, `--benchmark` for lending and `--twins` for its random-entry twins (`docs/DESIGN.md`, "The scorecard, for any family"). A file written from 9 December 2026 charges the gas a campaign uses through the Safe (`costs.gas_units: { open: 780000, close: 425000, swap: 455000 }` in its `set` block, as in `experiments/r1safe-usdc-2k.yml`), and its twins the same; the card says under its first line what its runs were charged.

Name a card after its family's letter and number in `docs/PIPELINE.md` (`r1-dip-buyer.md`, `a3-agent-filter.md`). An idea that is not on that list gets the next free number and a line there.
