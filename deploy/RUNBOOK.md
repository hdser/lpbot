# Runbook for the node machine

What to type on the node machine for the things that come up: starting a long job so that a dropped connection does not stop it, coming back to it, and getting going again after the machine was off. Setting the machine up is in [REMOTE.md](REMOTE.md); what the services are and what the checks do is in [README.md](README.md). A Claude Code session that checks, operates or debugs the machine starts with [NODE.md](NODE.md): how to connect, what runs there, where everything is, and the rules it keeps.

## Two kinds of things run here

| | Services | Jobs |
| --- | --- | --- |
| What | The containers: Reth, Lighthouse, Postgres, Prometheus, Grafana, and the watcher that keeps the live tables current | Commands that run until they are done: `make snapshot`, `make gates`, `make history`, `make backtest`, `make calibrate` |
| Started with | `make up`, or `make viewer` for Postgres, Prometheus and Grafana alone | Typing them, inside `tmux` |
| When your SSH connection drops | Keep running | Keep running if they were started inside `tmux`; stop otherwise |
| When the machine restarts | Come back by themselves | Are gone. Start them again: each carries on from what it already stored |

A third kind runs on a schedule from the user's crontab (`crontab -l` lists it) and comes back after a restart by itself: the refresh of the agents dashboard, "Keeping the agents dashboard current" below, the daily update of the stored history, "Keeping the stored history current", and the ladder every night, "Forward rules and the ladder".

## tmux

`tmux` keeps a terminal alive on the machine after you disconnect. Use one session per job, named after it.

| To | Type |
| --- | --- |
| Start a session called `node` | `tmux new -s node` |
| Leave it running and get your shell back | Ctrl-b, then d |
| See which sessions exist | `tmux ls` |
| Come back to it | `tmux attach -t node` |
| Scroll up in its output | Ctrl-b, then `[`; arrow keys or Page Up; `q` to stop scrolling |
| Close the session once the job is done | `exit` inside it |

- Closing the laptop or losing the connection only detaches you. Ctrl-c inside the session stops the job.
- `no sessions` or `no server running` means no job is running: the machine restarted, or the job finished and its session was closed.
- Do not run `tmux kill-server`. It ends every session and the jobs in them.
- Start `tmux` only after you have logged out and back in once following `scripts/host-setup.sh`. A session from before that login cannot use Docker; `exit` it and start a new one.

## Start a long job

```sh
tmux new -s node        # `node` for the download, `gates` for the checks
cd ~/lpbot
make snapshot           # or the job you want
```

Then Ctrl-b, d. `tmux attach -t node` shows how far it is.

| Job | When | To carry on after an interruption |
| --- | --- | --- |
| `make snapshot` | Once, before the first `make up` | `LPBOT_SNAPSHOT_RESUME=1 make snapshot`. It carries on with the snapshot it began with, written down in `DATA_DIR/reth-snapshot-manifest`, and Reth keeps the files it has already verified. Before downloading, Reth checks what is on disk and prints nothing until `Startup integrity summary`: tens of minutes after an interruption, about 90 for 2 TB on disk. It is not stuck; see "Is the snapshot download working?" below before pressing Ctrl-C. If it is stopped before it finishes, the script says so and gives the resume command |
| `make gates` | Once the node is synced | `make gates` again, or `make gates STEP=<step>` to start at the step that was running. What is stored is not fetched again. A day file a power cut left empty or cut short is renamed to `<name>.damaged`, named in the output, and fetched again; the `.damaged` files can be deleted |
| `make history`, `make backtest`, `make calibrate`, `make load` | The steps of `make gates`, one by one | The same command again |
| `target/release/lpbot run experiments/conditioned-odds-eth.yml`, then `target/release/lpbot calibrate experiments/conditioned-odds-eth.yml`; `target/release/lpbot run experiments/scored-rules-eth.yml` | The conditioned return odds and the scored decisions on real history (`docs/PLAN.md`, E4 and E5), then `make load`. The same from 2023: `experiments/scored-rules-eth-2023.yml` and `experiments/conditioned-odds-eth-2023.yml` (calibrate the second; its 88 windows each replay from April 2023, so on this machine expect hours, not minutes). Scoring copies the run for each option not taken over a day, so these runs are several times slower than plain ones (about nine times on the demo) and load the CPU for longer: start them with `nice -n 10` while no history job runs, and expect the Codex runner to put looks off while the load is above its gate. A calibration replays the whole history once for each setting in each window | The same command again: each run's tables are replaced |
| `make gas-history FROM=<day>` | After `make history`, from the same first day, before any backtest: each block's base fee and priority fee, about 30 minutes for two years of blocks. `make gates` runs it as its `gas` step | The same command again: only the newest chunk of 100,000 blocks is read again |
| `make lending-history FROM=<day>` (`VENUE=aave_v2` for the years before 2023) | Once, for `lpbot select scorecard --lend`: what Aave paid on each token of the universe, one sample a day. About two minutes a token for four years, asked gently (ten blocks a request, a pause after each); it does not take the store's lock. The nightly history job carries it on from then. On the node it was stored on 20 December 2026 with the binary itself, `LPBOT_DATA_DIR=/data/lpbot/lake nice -n 10 target/release/lpbot lending-history --from 2023-01-01` ("Rebuilding the binary while agents run" below says why not `make`): 3 minutes 19 seconds for the four tokens, 1,413 samples each from 28 January 2023, the first day Aave v3 answers (USDT: 1,396 from 14 February 2023) | The same command again: each token carries on from its newest sample |
| `make pool-stats` | After `make history`, for the pool dashboard (price, value held, volume, fees, the liquidity around the price); `make load` then loads it | The same command again: it replaces each pool's tables |
| `LPBOT_DATA_DIR=/data/lpbot/lake target/release/lpbot position-outcomes` | For a study of what became of every position on the stored pools (`docs/RESEARCH.md`, 8 December 2026). It stores the position manager's days the store lacks (22 minutes for the 780 days before 2025, once), then replays the whole history with the node's archive (under 7 minutes for 1,437 days). It writes Parquet files under `data/research/position_outcomes` and nothing in Postgres, and it takes no lock on the store: the paper runs, the scoring and the agents carry on | The same command again: it replaces its files, and a day already stored is not fetched again |
| `make watch` | Only to run the watcher by hand instead of as a service: stop the service first (`make watch-stop`), the two must not run at once. See "The live tables" below | The same command again: it carries on from its checkpoint |
| A forward run in the agent mode | A Claude Code session deciding `experiments/agent-usdc-weth-forward.yml` at the head of the chain. See "A forward run in the agent mode" below | Start the session again with the same brief: it carries on from the decisions file, and the next look is shown at the head as it is then |

### Is the snapshot download working?

Its output stays still for long stretches: through the check of what is on disk, and between progress lines. Look at the disk instead, from a second SSH window, not the `node` session:

```sh
vmstat 5          # one line every 5 seconds; Ctrl-c stops it, not the download
```

| `vmstat` shows | It is |
| --- | --- |
| `bi` in the hundreds of thousands (KB read per second), `bo` near 0, `wa` high | Checking what is on disk. 400,000 is about 400 MB/s, so 2 TB takes about 90 minutes |
| `bo` large | Downloading and unpacking |
| `bi` and `bo` both near 0 for several minutes | Waiting, or stopped. Look at the `node` session; if it shows a prompt, the download is not running |

`vmstat` only watches. It can run, or not, without changing the download.

## The live tables (the watcher)

The watcher is the service that runs `lpbot watch-pools`. It follows every stored pool from the local node, block by block, and keeps the live tables in Postgres current; the Grafana dashboard `Pools: live` reads them. It is a container like the others: `make up` builds and starts it, and it comes back by itself after a restart.

| To | Type |
| --- | --- |
| See what it is doing | `make watch-logs` (Ctrl-c leaves; it keeps running) |
| Stop it, start it again | `make watch-stop`, `make watch-start` |
| Run a new version after `git pull` | `make watch-build`: it rebuilds the image (a few minutes, two compile jobs) and restarts it, which carries on from its checkpoint |
| Check that it keeps up | The dashboard's "Block age" (how old the last block it applied is: up to about 12 seconds), "Blocks behind the head" (0 or 1) and "Written" (seconds since its last write). A block age of minutes with 0 blocks behind is the node itself behind the chain: see "After the internet was down" |

**The first start takes a while.** With no checkpoint it builds its state from the stored history, and says so line by line in `make watch-logs`:

1. `storing the position manager's logs from ... to ...`: the NFT events of the stored days, read from the node and kept under `DATA_DIR/lake/manager`. Four days at a time, a few seconds per day: about 15 minutes for a year. Only the first time; later starts find them stored.
2. `rebuilding from the stored history`, then one line per day: every pool and position replayed from the first snapshot. Positions it meets for the first time are read from the node at the block before.
3. `following ... pool(s) from block ...`: it catches up with the node, 500 blocks per step, then follows the head.

It saves a checkpoint of its state at the finalized block every ten minutes, `DATA_DIR/lake/live/checkpoint-ethereum.json`. A restart, of the container or the machine, carries on from there: `carrying on from the checkpoint at block ...`, then it catches up on what it missed. A stop of hours or days is caught up the same way, from the node.

**Its messages.**

| It says | It means |
| --- | --- |
| `reorg: N block(s) taken back` | The chain replaced its newest blocks. It rebuilt its state from the finalized block and wrote the affected rows again. Nothing to do |
| `... reading again` | The node's answers did not fit together, usually because a block arrived meanwhile. It tries again at once |
| `the node did not answer` | Reth is down or busy. It waits and tries again, longer each time; it carries on when Reth is back |
| `could not write to the database` | Postgres is down or refused a write. It keeps following, and writes everything again once Postgres is back |
| `note: block N: ...` | A position did not add up, most often one that held liquidity before the stored history began and that nobody touched since. It carries on; the count is in `live_pools.anomalies` |
| `the chain reorganized below the finalized block` | Should not happen. Rebuild, as below |

**Rebuild** when it stopped on an error that names the checkpoint, or to follow positions from another day:

```sh
make watch-stop
rm "$(sed -n 's/^DATA_DIR=//p' deploy/.env | tr -d '"')/lake/live/checkpoint-ethereum.json"
make watch-start          # no checkpoint: it rebuilds from the stored history
```

To follow positions from a later day, which is quicker but sees fewer positions, set `LPBOT_WATCH_ARGS="--from 2026-01-31"` in `deploy/.env` before `make watch-start`; the replay starts at the newest snapshot on or before that day.

Since 30 November 2026 the store starts on 1 January 2023, so a rebuild without `--from` starts there. It first stores the position manager's logs from 1 January 2023, two years more than the 25 minutes the first start took for 2025, and replays four years instead of two. Allow an hour or two. `LPBOT_WATCH_ARGS="--from 2025-01-31"` starts where the watcher first started.

**Running it by hand.** `make watch` runs the same command in the foreground, from the source; use it inside `tmux`, with the service stopped:

```sh
make watch-stop
tmux new -s watch
make watch                     # or: make watch ARGS="--once" to catch up, write once and stop
```

## A forward run in the agent mode

For the separately owned Codex panel, the server scheduler, dedicated login,
single-writer cutover and recovery procedure are in
[CODEX_RUNNER.md](../docs/CODEX_RUNNER.md). Do not reuse Claude's session or
decisions paths. A deployed CLI serializes finite lake jobs and releases
its locks while waiting for a future look or board answer; older jobs already
running at deployment must finish naturally before the new shared locking
can protect a Codex cycle.

A Claude Code session decides a run look by look at the head of the chain, on blocks no model has seen: `experiments/agent-usdc-weth-forward.yml`, USDC/WETH 0.05%, $10,000 in USDC, loss limit 20%. Before every look `lpbot agent next` brings the pool's events and the gas prices up to the node's head, and it shows a look only while the node is at the head. What it does and why is in `docs/DESIGN.md`, "Forward runs in the agent mode". The brief for the deciding session is `data/agent/BRIEF-forward.md` on the machine it runs on; like everything under `data/`, it is not committed.

**Before it starts.**

1. The node is at the head: `make status` shows the newest block seconds old, and Lighthouse synced. Otherwise `agent next` refuses with `the node is behind the chain` and shows no look.
2. `from:` in the experiment is the day the session starts. The first look is due at 00:00 UTC that day and is shown at the head when `agent next` first runs. Once there are decisions, change nothing in the experiment: they answer the looks of this run as it is.
3. The binary is built: `cargo build --release -p lpbot` (`CARGO_BUILD_JOBS=2 cargo build --release -p lpbot` on the node machine, which runs hot).

**Where it runs.** The same commands work in both places. The node machine is the better one for a run of more than a day or two: it is always on and needs no tunnel.

| | On the node machine | On the laptop |
| --- | --- | --- |
| The node's RPC | Local: the config's `http://127.0.0.1:8545` | Through a tunnel left open: `ssh -N -L 18545:127.0.0.1:8545 <user>@<node machine>`, and `export LPBOT_RPC=http://127.0.0.1:18545` in the session's shell |
| The pool history | `/data/lpbot/lake`: the make targets read it from `deploy/.env`; for `target/release/lpbot` itself, `export LPBOT_DATA_DIR=/data/lpbot/lake` | `data/lake`, the copy of the history. The first catch-up stores what the copy lacks since it was made, a minute or two through the tunnel |
| The session | Claude Code in `tmux` (`tmux new -s agent`, then `claude` in `~/lpbot`), or the desktop app's SSH connection to the machine | The desktop app, on the repository |
| What stops it | A restart: start the session again | Sleep, a closed lid or a dropped tunnel: open it again and start the session again |

Decide a run from one place only: the run is its decisions file, `data/agent/usdc-weth-forward.jsonl`, next to the store it was decided on.

**How the session comes back at each look.** `agent decide` records the decision and prints when the next look is due by the wall clock, as `Next look due: 2026-11-25T04:00:00Z`.

1. Best: the session starts `target/release/lpbot agent next experiments/agent-usdc-weth-forward.yml --wait 2d` as a background command (Claude Code's Bash tool with `run_in_background`). It sleeps until the look is due, brings the store up to the head, prints the look and exits, and Claude Code wakes the session when it exits. Nothing runs in the session meanwhile.
2. Otherwise `/loop` with no interval: each round runs `agent next` without `--wait`, decides the look if one is shown, and otherwise schedules its next wake-up for when the look is due. A wake-up is at most an hour away, so a look a day ahead costs up to 24 short checks.

**A panel of agents forward.** Several sessions decide one panel experiment, one agent each (`--agent <name>` on every command), on the same machine. They share the panel's folder under `data/agent/`, and so its `board.jsonl`, where they ask each other and answer. Each session starts in its own window of the `agent` session, with the agent's brief and model, and may run only `target/release/lpbot agent ...`: reading files, the web and every other command are denied without asking, so it never stops on a permission prompt and cannot open what its brief puts off limits (it can still stop to ask the owner in its reply: "A session that stops to ask the owner" below):

```sh
tmux new -s agent            # once; then, for each agent of the panel:
tmux new-window -d -t agent -n a deploy/agents/start-agent.sh experiments/agent-panel-forward.yml a
tmux new-window -d -t agent -n b deploy/agents/start-agent.sh experiments/agent-panel-forward.yml b
```

The first start on a machine shows Claude Code's first-run screens in that window (theme, security notes, trust of the folder): answer them there once. Between its looks a session runs two commands in the background, `agent next ... --wait 2d` for its next look and `agent inbox ... --wait 2d` for questions to it; whichever returns first wakes it. After answering a question it starts `inbox --wait` again. At a look it may ask the others and wait for their answers before deciding. The decision acts no earlier than the newest answer it read, and no answer in time means it decides alone. `docs/DESIGN.md`, "Advice in forward and live runs", has the rest.

**What `agent-panel-forward` shows its agents changed on 26 November 2026 at 22:38:43 UTC,** when the node's `target/release/lpbot` was rebuilt with pull requests 24 and 25. From then on a and b are handed only the peer scores whose horizon is complete, and their commands take the command lock and the lake lock. Their looks before that time were shown under the old rules. The run files do not record this; this line does.

If the session ends, nothing is lost: the decisions file and the reasoning log beside it hold the run. Its window stays open and prints the command that starts it again. A new session with the same brief runs `agent next` and carries on; a look that came due meanwhile is shown at the head as it is then, and acted on there.

**A session that stops to ask the owner.** A session can also stay open and stop deciding: it ends its reply with a question to the owner and starts no wait, so nothing wakes it. On 1 December 2026, a safety check cut off agent a's reply to look 41 ("Opus 5.5's safeguards stopped the response above"). The session chose not to try the look again on its own, asked whether to go on, and sat `late` for three days with nobody answering. Meanwhile price fell into the range it held, filled it, and kept falling, so the run went from −1.50% to −5.56% when it finally decided. `make agents` shows such an agent `late`, with no `agent next --wait` running. Read its window without attaching: `tmux capture-pane -p -t agent:<name>` prints what it shows. Grey text in its empty input box is Claude Code's suggestion, not something typed. If its last reply asks whether to go on, type the owner's go-ahead into the window and send it, with no market information in it, one command after the other:

```sh
tmux send-keys -t agent:<name> -l "The owner says go ahead: take up the due look now with agent next, decide it, and keep going look by look as the brief says until the owner stops the run."
tmux send-keys -t agent:<name> Enter
```

The session shows the look at the head as it is then, decides it there, and starts its waits again; `make agents` shows it `waiting`. On 4 December 2026 this took agent a about a minute. Start the session again only if it has ended: a new session loses what the old one kept in mind between looks.

| To | Type |
| --- | --- |
| See the next look, after the catch-up | `make agent-next` (node machine), or `target/release/lpbot agent next experiments/agent-usdc-weth-forward.yml` |
| Wait for it | `make agent-next ARGS="--wait 1d"` |
| Decide it | `target/release/lpbot agent decide experiments/agent-usdc-weth-forward.yml --action stay_out\|hold\|exit\|enter [--lower <pct> --upper <pct>] --next <duration> --note "..." --reasoning "..."` |
| Ask the panel at a look | `target/release/lpbot agent ask <experiment> --agent <name> --to all --question "..." [--wait 10m]`, then `target/release/lpbot agent answers <experiment> --agent <name> --wait`, which returns once all have answered or the deadline has passed |
| Wait for questions between looks | `target/release/lpbot agent inbox <experiment> --agent <name> --wait 1d`, in the background: it returns as soon as a question arrives, or as soon as the agent's own next look is due |
| Answer one | `target/release/lpbot agent answer <experiment> --agent <name> --ask <id> --answer "..." [--would stay_out\|hold\|exit\|enter] [--confidence <0-1>]` |
| See who asked and answered what | `target/release/lpbot agent board <experiment>` |
| Score the decisions and put the run on the dashboards so far | On the node machine cron does it, below. By hand: `deploy/agents/refresh.sh experiments/agent-usdc-weth-forward.yml`, which runs `target/release/lpbot agent evaluate` (each decision against cash and holding, into `<name>.eval.jsonl` beside the decisions), then `target/release/lpbot run ... --results-dir runs/usdc-weth-forward`, then `lpbot load-results`. `lpbot run` writes the agent tables too (`agent_looks`, `agent_scores`), which the `Agents` dashboard reads. A panel of several agents is scored and loaded the same way. `agent evaluate` keeps the stored scores that cannot have changed and replays the rest; `--full` replays them all and writes the same file |
| Put the looks decided since on the dashboard, without the replays | `deploy/agents/refresh.sh --looks`, which runs `target/release/lpbot load-looks <experiment>`: each look with its reasoning, in seconds |

**Keeping the agents dashboard current.** Grafana reads Postgres, not the agents' files, so something has to load them. Two cron lines on the node machine do it for every forward panel with decisions on disk (an experiment under `experiments/` with `to: open`):

```sh
crontab -e     # then add these two lines
* * * * *  $HOME/lpbot/deploy/agents/refresh.sh --looks >> $HOME/lpbot/logs/agent-refresh.log 2>&1
17 * * * * $HOME/lpbot/deploy/agents/refresh.sh >> $HOME/lpbot/logs/agent-refresh.log 2>&1
```

- Every minute, `--looks` loads the looks decided since, with their reasoning and stances, from each agent's log (`lpbot load-looks`). It needs no replay, does nothing when nothing changed, and writes a line to the log only when it loads something.
- At 17 minutes past each hour, the full refresh scores the decisions, replays each run into `runs/<experiment without "agent-">` and loads the results, the scores and the looks, at low priority. Its full output is in `logs/agent-refresh-last.log`.
- It replays only the scores that can still change. A score that ended at a look is kept as stored while what it was computed from is unchanged, so each hour replays the decisions that are new and those whose horizon was not over the hour before: over `next,1d`, the last day's, however long the run has been going. A build from before this change (one whose `target/release/lpbot agent evaluate --help` does not list `--full`) replays every score every hour, which took 7 minutes on 28 November 2026 and 17 on 7 December. Each agent's summary in the log ends with how many scores were replayed and how many kept. `target/release/lpbot agent evaluate <experiment> --full` replays them all and writes the same file.
- The first refresh after a rebuild of the binary replays every score once, since a score is kept only by the build that computed it: that hour's refresh takes as long as every hour's used to. So does the first refresh on the first build with this change, since the scores stored before it do not say what they were computed with.
- It holds the store's lock only while it reads the history: once in `agent evaluate`, for all the agents of the panel together, and once in `lpbot run`. Each prints how long that was (`The stored history was read in ... s`). A paper run's step, an agent's look or a turn of the Codex runner that falls in those seconds waits for them; none waits for the replays, which used to hold the lock too. On the node, at the first refresh on this build (8 December 2026, 10:17 UTC), the two reads took 1.7 s and 2.3 s, while the pass itself, replaying all 368 scores once after the rebuild, ran for 17 minutes on two cores; no paper run went longer than 68 s between two lines of its log, its usual pace.
- Both read only what is stored. The agents bring the store up to the head at each look, so results and scores reach as far as the newest look of any agent on the pool; nothing runs `agent next` for them. The dashboard itself refreshes every minute.
- A new panel shows on the dashboard from the first full refresh after its first decision: the dashboard lists an experiment once its runs are loaded.

**Its messages.**

| It says | It means |
| --- | --- |
| `No look is due yet. Look N is due at ...` | Come back then, or wait for it with `--wait` |
| `block N, the newest the store reaches, was made ... ago: the node is behind the chain` | No look until the node is at the head again: `make status`, and "After the internet was down" below if the connection dropped |
| `note: the node is still syncing (block X of Y)` | Reth is catching up. The store goes no further than the block it has executed; looks are refused until it is at the head |
| `note: the catch-up failed (...); trying again in 12 s` | The node answered out of step for a moment, as Reth does while it commits a batch of blocks. It tries once more |
| `bringing the store up to the node's head before the look; is the node reachable ...` | No answer from the node: on the laptop, the tunnel is down or `LPBOT_RPC` points elsewhere; on the node machine, Reth is down (`make status`) |
| `Look N is due since ...; the store does not reach its block yet` | The look's block is made but not yet stored, a minute or so after it is due. Run it again; `--wait` asks again every block |
| `the look was shown ... ago, so answers due ... after it are already late` | A question is due `--wait` after the look was shown. Run `agent next` again to see the look at the head, then ask |
| `asking and answering are for forward and live panels` | The experiment's window has a last day: a backtest, where agents read each other's logs but do not ask |
| `It acts from the block at ..., the newest market the board's answers you read are as of` | An answer you read was as of a later market than your look, so the decision acts there, not where the look was shown |

### Is every agent working?

`make agents` prints every forward agent on the machine, whatever runs it: its state, when its next look is due (counted from its last decision, never from when a look was last shown), what waits for it and, in a column of its own, what schedules it. `make status` ends with the same in one line an agent, and the `Agents` dashboard has it in its Now row, written every minute by `refresh.sh --looks`. A change of state is a line in `logs/agent-refresh.log`, such as `agents: b (agent-panel-forward): waiting -> late (...)`.

The agent list `data/agents/agents.yml` (copy `deploy/agents/agents.example.yml`) says what the files cannot: agents that have not decided yet, what runs each one and where, whether a session here keeps `agent next --wait` (`waits_here: true`), and agents set aside on purpose (`state: paused` or `ended`, with a `reason`). Keep it in step when a panel starts or stops.

| State | It means | What to do |
| --- | --- | --- |
| `waiting` | Its next look is ahead, and something here will wake it: a session's `agent next --wait` lasting past the due time, or the runner | Nothing |
| `unverified` | Its next look is ahead, and it runs from elsewhere (the laptop, another machine): nothing here can show what will wake it | Nothing, unless it turns `late` |
| `deciding` | Its look is due and shown, or it is waiting for answers to its questions | Nothing, unless it turns `late` |
| `due` | Its look is due within the grace (10 minutes by default) and not shown yet | Nothing: the catch-up takes a minute or two |
| `late` | Its look was due more than the grace ago and is not decided | Look at the session (`tmux list-panes -a -F '#{session_name}:#{window_name} #{pane_current_command}'`, never attaching to the `agent` session unasked) or the runner; a session that ended prints how to start it again, and one still open whose last reply asks the owner something waits for an answer ("A session that stops to ask the owner" above). When the detail says "the runner puts it off", a resource gate holds it (an old wait after a rebuild, the store's lock, load or heat) and the look runs once the gate clears |
| `no waiter` | A session that waits here has no `agent next --wait` lasting until its look: it will not wake by itself | Its session has stopped or forgot to wait: start it again with `deploy/agents/start-agent.sh <experiment> <agent>` in its window, with the owner's yes |
| `stopped` | The runner stopped it for inspection (the phase says why) | Inspect as `docs/CODEX_RUNNER.md` says before releasing it |
| `failing` | Its decisions cannot be read, or the runner recorded an error, or the list names an agent its experiment does not have | Read the detail |
| `scheduler down` | A runner's fence holds it, and no runner process is running | Start the runner again, or release it (`docs/CODEX_RUNNER.md`) |
| `paused`, `ended` | Set aside in the agent list | Nothing |

"Not listening for questions" in the detail means a panel agent here has no `agent inbox --wait` running: a question to it waits until its own next look.

Under each agent that needs someone, `make agents` prints what to do, with the commands; the `Agents` dashboard and the Overview's Needs attention show the same sentence. It comes from `agent_status.what_to_do`, which the status writes beside the detail.

**A decision committed but not logged.** If a `decide` died between committing the decision and writing the logs (the Codex runner then stops with `committed_without_complete_audit`), `target/release/lpbot agent next <experiment> --agent <name>` finishes it: it writes the reasoning and the shared record from `<decisions>.committing.json`, once, and the look stops waiting. Then resume as usual. Leave the `.committing.json` file alone; the command removes it.

## Forward rules and the ladder

Rules frozen on history run forward too (`docs/DESIGN.md`, "From a backtest to real positions"): their window is open at the end, and each run replays it up to the newest stored block. The watcher does not store days; the daily job does ("Keeping the stored history current" below), so the runs reach as far as its last night. To bring the store to the head first:

```sh
cd ~/lpbot
deploy/history/daily.sh
deploy/selection/nightly.sh
```

`deploy/selection/nightly.sh` replays every frozen forward rule (a file under `experiments/` with `to: open` and no decisions file) into `runs/forward-rules` and each family's random-entry twins (`experiments/forward-twins-*.yml`) into `runs/forward-twins/<family>`, then runs `lpbot select ladder selection/ladder.yml`. It replays a rule only when the ladder file reads that replay: a rule whose paper run the file reads (`runs/paper/<experiment>`) is skipped, since the paper run keeps those tables current by itself, and nothing is replayed for a file that does not name `runs/forward-rules`. The last run's output names each rule it skipped and why. Last, once Aave v3's index is stored (`make lending-history FROM=<day>`), it writes `data/selection/lending.md`: each paper run's scorecard with its capital counted as lent while no campaign is open (`lpbot select scorecard <experiment> --results-dir runs/paper/<experiment> --lend aave_v3`). That file is for reading: it changes no run, table or plan, and its end line says how many paper runs it holds. **The ladder every night:** one cron line, after the history job:

```sh
13 5 * * *  $HOME/lpbot/deploy/selection/nightly.sh >> $HOME/lpbot/logs/select-nightly.log 2>&1
```

Its log gets a start and an end line (`ok: ...` naming the plan written, or `FAILED: ...`); the output of the last run is in `logs/select-nightly-last.log`. It needs `selection/ladder.yml`, and says so if it is missing. Until the owner has written that file, the cron line names another ladder file instead, whose rows the dashboard marks as placeholder gates. On the node it has named `selection/ladder.proposed.yml`, the audit's proposal by family, since 8 December 2026 (the crontab from before is in `logs/crontab-before-1208.txt`); run by hand there that morning it replayed the six twin files and worked out the ladder in 3 minutes 21 seconds. With the example it is:

```sh
13 5 * * *  $HOME/lpbot/deploy/selection/nightly.sh selection/ladder.example.yml >> $HOME/lpbot/logs/select-nightly.log 2>&1
```

With a database (`LPBOT_DB_URL`, else `POSTGRES_PASSWORD` in `deploy/.env`) it also replaces the ladder's rows of `standings`, which `Runs: ladder and transactions` shows: every candidate, its stage, what it still needs and its share. The same dashboard shows `transactions`, every action of `lpbot live`'s journals, which the per-minute refresh loads (`lpbot load-transactions data/live/<experiment>/journal.jsonl`, gas from each receipt on the node).

**What could trade, and whether a plan may.** `lpbot select list --plan data/selection/<ladder>.json` lists every experiment file, forward first, with its agents and where its runs stand. A plan moves nothing by itself: `lpbot select approve data/selection/<ladder>.json --by <name>` records the owner's yes with the plan's SHA-256 beside it (`<plan>.approved.json`), and `lpbot select check <plan>` says whether the trader would take it (approved, unchanged since, at most 36 hours old). Approving is the owner's step; a session never runs it.

`selection/ladder.yml` is a copy of `selection/ladder.example.yml` with the owner's gates. The last command prints where every forward run stands, rule or agent, what each still needs, and the plan; it writes `data/selection/<ladder>.json` and sends nothing. An agent panel is in the ladder once `deploy/agents/refresh.sh` has scored and replayed it into its results folder (hourly from cron); for the agents' gates it must score a day's horizon, `--horizons next,1d`. Once a day is often enough for the rules. Do not edit a forward experiment file once it runs: its commit is the proof of when the settings were fixed.

**The ladder by family.** A track that names `families` in place of `results` is judged family by family (`docs/DESIGN.md`, "Families"): all the runs of one rule as one candidate, and the families of one bet on one share. `selection/ladder.proposed.yml` is the audit's proposal of 8 December 2026 for the three rule families running on paper. The owner has not confirmed its numbers. To see where the families stand on them, on the node:

```sh
cd ~/lpbot
target/release/lpbot select ladder selection/ladder.proposed.yml
```

It reads the paper runs' tables where they are (`runs/paper/forward-*`), so nothing is replayed first, and writes `data/selection/proposed.json`. To make it the nightly ladder, copy it to `selection/ladder.yml`, give the ladder a name of its own and set every number: the cron line above then runs it, replaying nothing. While it is called `proposed` its rows of `standings` are marked as placeholder gates, as the example's are.

What it prints for each track of families:

| Line | Reads as |
| --- | --- |
| One line a family | Its bet, runs, runs that traded, days, campaigns (the days on which any of its runs entered), result (the average of all its runs, the idle ones as zero), worst drawdown of that average, share and standing |
| `passed` | Through every gate: it shares its bet's share |
| `needs ...` | Each gate it is short of, with the figure. `random-entry twins to beat: <folder> holds no runs yet` means the family is asked to beat twins nobody has run: it cannot pass until that folder holds them |
| `dropped: ...` | A drop rule holds (below `drop_below_pct` at any time, or below zero with `drop_negative_after_campaigns` campaigns): no share. Nothing is remembered between nights: it stays dropped only while the rule still holds |
| `parked: ...` | Fewer than `park_below_campaigns` campaigns after `park_after_days` days: untestable at this pace, no share |
| The lines under a family | The day it is counted from (`since`), its gates, its twins, and its runs one by one, for information: a run has no share of its own |
| `Plan: ...` | Each bet's share and the families that split it; a family's share goes equally to its runs that traded |
| `Together ...` | One equity line for the whole track at the plan's shares, a figure a day, with its result and worst drawdown; then the same for each bet. `if every family held an equal share` marks a line of families that hold no share: what the bet has done together so far |

The twins of a family are forward runs of the same exits entered at random looks: `experiments/forward-twins-<family>-<token>.yml`, the family's file with its entry signal and gates taken out and `entry.random` in their place (5 seeds at 2 rates), on the same pools, capital and costs, from the day the ladder counts the family from. The three families of 8 December 2026 have theirs (`forward-twins-regime-*`, `forward-twins-band-*`, `forward-twins-dip-*`, 280 runs in all). The nightly job replays each into `runs/forward-twins/<family>` when the ladder file reads that folder, before it works out the ladder; by hand it is `target/release/lpbot run experiments/forward-twins-<family>-<token>.yml --results-dir runs/forward-twins/<family>`. A twin file is a baseline, never a candidate: no ladder lists it under `results`, and the nightly job never replays it into `runs/forward-rules`. Its window opens on the family's `since`; change that date in both places or in neither. The gate compares the family's average with the median twin run, so while most twins have not entered yet it asks little more than a result above zero.

The `standings` table and `Runs: ladder and transactions` still show runs, not families: on a track of families each run is listed against the run gates with a share of 0, the cash share is what no family takes, and a run is never shown as passed while its family has not passed. The families, the bets and the joint lines are in the printed output (`logs/select-nightly-last.log`) and in the plan file's `family_tracks`.

## Keeping the stored history current

The stored history (`DATA_DIR/lake`: every pool's events by day, and the gas prices) is what backtests, the forward rules, the ranking and the pool statistics read. Nothing fills it by itself: the watcher follows the pools live without storing days, and a forward agent brings only its own pool up to the head. One script fetches the rest, and two cron lines run it:

```sh
crontab -e     # then add these two lines
23 3 * * *  $HOME/lpbot/deploy/history/daily.sh >> $HOME/lpbot/logs/history-daily.log 2>&1
43 4 * * 0  $HOME/lpbot/deploy/history/daily.sh --verify >> $HOME/lpbot/logs/history-daily.log 2>&1
```

- Every day at 03:23 UTC it stores what is missing for every pool of the universe, up to the newest final block (`lpbot backfill --resume`), then the gas prices of the same blocks (`lpbot gas-history`), then what each lending market already stored has paid since (`lpbot lending-history`, a handful of questions to the node, without the store's lock; nothing until `make lending-history FROM=<day>` has run once). It starts from the store itself: the earliest of the pools' newest stored days. A night that was missed, or a week with the machine off, leaves no gap, since the next run fetches all of it.
- On Sundays at 04:43 UTC it does the same and then replays the whole store and compares every pool with the chain (`--verify`), which is the proof that nothing is missing. Each pool is replayed from its newest stored snapshot, at low priority: the whole run took a minute on the laptop through the tunnel (28 November 2026, 24 pools, 0 differing); allow a few on the node.
- While it runs it holds the store's lock, as every command that writes the store does. A look of a forward agent or a paper run's step that falls in that time waits for it, and the server runner puts its job off to its next turn. Without the replay that is well under a minute for one day; ten missed days of all 24 pools are about 480,000 logs.
- The Sunday replay starts at each pool's newest snapshot (2026-01-31), so it does not cover older days. To check the whole store, from 1 January 2023 to the head, run `nice -n 10 target/release/lpbot backfill --from 2023-01-01 --verify --data-dir /data/lpbot/lake` in `tmux`. It holds the lock for the whole replay, so run it just after an agent's look. Without `--data-dir` or `LPBOT_DATA_DIR`, it starts a new store in `data/lake` and fetches everything from the node again; that happened on 30 November 2026.
- `make history-daily` runs it by hand; `make history-daily VERIFY=1` with the replay. Running it twice does no harm.
- It needs the store to exist (`make history FROM=<day>` and `make gas-history FROM=<day>`, or `make gates`) and the binary built from a commit that has `backfill --resume`: `git pull`, then `CARGO_BUILD_JOBS=2 cargo build --release -p lpbot`.

Its log, `logs/history-daily.log`, gets a line when a run starts and one when it ends; the commands' own output of the last run is in `logs/history-daily-last.log`.

| It says | It means |
| --- | --- |
| `ok: 1 day(s) fetched` | The usual night: yesterday closed and today begun. `0 day(s)` right after another run |
| `ok: ... 24 pool(s) replay to the chain, 0 differ` | The Sunday run: the store is whole |
| `FAILED: the backfill ...` with `is the node running?` | The node did not answer: `make status`. The next run catches up |
| `FAILED: ...` with `unexpected argument '--resume'` | The binary is older than the script: `git pull`, then `CARGO_BUILD_JOBS=2 cargo build --release -p lpbot` |
| `FAILED: a pool differs from the chain` | A stored day does not replay to the pool's state. Read `logs/history-daily-last.log` for the pool and the block, and do not trust backtests on that pool until `lpbot backfill --from <day before> --pool <address> --verify` passes |
| `the previous run is still going; skipped` | A run overlapped the next one, most likely the Sunday replay on a hot machine. Nothing to do |
| Nothing for more than a day | Cron does not run it: `crontab -l`, and `tail logs/history-daily.log` |

It does not refresh the pool dashboard's history (`make pool-stats`, then `make load`), which samples every pool over the whole store, and nothing alerts on it yet: look at the log.

## Rebuilding the binary while agents run

The Codex runner and the Claude agents share `target/release/lpbot`. After a rebuild the runner defers every look ("an older lpbot history/agent job is still running") until no `agent next`, `agent decide`, `agent evaluate`, `run`, `calibrate`, `gates`, `backfill`, `gas-history`, `pool-stats` or `verify-fees` process of the old binary is left (a `paper` run of the old binary is not one of them: the runner does not wait for it), and a Claude agent's `agent next --wait` can run for hours (it ends at its look). On 28 November 2026 a rebuild at 11:35 held the Codex agents' looks until a's wait ended at about 14:13. Before rebuilding:

```sh
ps -eo pid,lstart,args | grep "lpbot agent next" | grep -v grep
```

and rebuild just before a Claude agent's look, so its next wait starts on the new binary, or accept that the Codex looks run late until the last old wait ends. With two Claude agents the Codex looks wait for the later of their old waits, so rebuild when their looks fall close together. Never stop a Claude session's wait to hurry it.

To hit that moment, build in two steps. Only the `lpbot` crate replaces the binary, so the libraries can be built first, at any quiet time, and nothing running notices:

```sh
CARGO_BUILD_JOBS=1 nice -n 10 cargo build --release --workspace --exclude lpbot
```

Then, two or three minutes before the look, the crate that is the binary:

```sh
CARGO_BUILD_JOBS=1 nice -n 10 cargo build --release -p lpbot
```

On 20 December 2026 the first step took 1 min 29 s and the second 1 min 46 s at one job, with every dependency already built. One job is one compiler, which still runs several threads: the second step took the 1-minute load from 2.5 to 4.9, over the runner's gate, for a minute or two, so keep it off a Codex look. That day it started at 19:32 UTC for b's look at 19:35: the binary was replaced at 19:33, the runner started again on it at 19:34, and b's next wait at 19:38. a's wait, begun at 17:20 for its look at 20:18, was the one old job left, and the Codex looks due at 19:42 and 19:45 waited for it until 20:20.

Between the pull and that second step the checkout is newer than the binary, and every `make` target that runs the bot (`make history`, `gas-history`, `lending-history`, `rank`, `pool-stats`, `backtest`, `calibrate`, `agent-next`, `load`, `watch`) goes through `cargo run --release`: typed then, it rebuilds the binary on the spot, at cargo's own number of jobs. Until the rebuild is done, call `target/release/lpbot <command>` yourself, with `LPBOT_DATA_DIR=/data/lpbot/lake` where the command reads the store. Cron's jobs call the binary and are not affected.

After the build, the runner notices that its binary was replaced, exits, and the service starts it again 30 s later on the new one (`Restart=on-failure`). The new runner waits while an old wait runs, and a Codex look it puts off shows `due`, then `late`, with "the runner puts it off" and the reason, in `make agents` and the `Agents` dashboard. Until the evening of 30 November 2026 it exited at every start instead and was started again every 30 s, so its agents showed `scheduler down`: from 15:04 to 16:27 that day, after a rebuild at 15:04, while b's old wait ran until 16:16 and the hourly refresh held the store's lock until 16:27. A runner started from a build before 30 November 2026 does not: it keeps the old binary and fails every look with `No such file or directory (os error 2)` in `journalctl --user -u codex-panel`. On 30 November 2026, after a rebuild at 07:58, solo's 08:27 look failed this way. When the runner is on such a build, restart it once after the rebuild, when no Codex job is running (`pgrep -af codex` shows none):

```sh
systemctl --user restart codex-panel.service
```

A pull that changes `config/mainnet.yml` can change a live run's identity; `cargo test -p lpbot-core the_live_forward_runs_keep_their_identity` on the pulled checkout says whether it does, before anything is rebuilt.

A rebuild also makes the next scoring of each panel replay every score once: the hourly refresh of the Claude panel, and the Codex runner's daily scoring ("Keeping the agents dashboard current", above). A score is kept only by the build that computed it, whatever the rebuild changed. Those replays do not hold the store's lock, so nothing waits for them, but they keep two cores busy for as long as a scoring took before this change (17 minutes for the Claude panel on 7 December 2026, 27 for the Codex panel on 8 December).

Those replays are the hottest thing a rebuild does. On 20 December 2026 the Claude panel's took 45 minutes (the refresh of 20:17 UTC ended at 21:02; it takes two and a half otherwise), held the runner off at each of its checks, for the load (4.1 to 9.4) or the heat, and took the CPU from 76 °C to 100 °C by 20:40 with turbo off. From that moment turbo was on again without a restart: `no_turbo` read 0, the clock went from 2.1 to 4 GHz, and the CPU stayed at 85 to 100 °C with nothing extra running, so the runner's heat gate went on holding the Codex looks, due since 19:42, after the replay was over. `thermald` runs on the machine and probably switched turbo back when it let go of the CPU; that is read from the timing, not from a log. After a rebuild, once the replays are over, read `cat /sys/devices/system/cpu/intel_pstate/no_turbo` and, if it prints 0, turn turbo off again ("After the internet was down" has the line; it needs sudo).

## Paper mode

`lpbot paper <experiment>` follows a forward experiment at the head with virtual positions: the same engine as the backtests, fed each block as it comes. It is a job, in `tmux`, and does not come back after a restart by itself:

```sh
tmux new -s paper
cd ~/lpbot
export LPBOT_DATA_DIR=/data/lpbot/lake
target/release/lpbot paper experiments/forward-regime-usdc.yml
```

Without `LPBOT_DATA_DIR` it reads `~/lpbot/data/lake`, which is empty on the node, and stops at once (`has no snapshot stored on or before …`); remove the empty `data/lake` folder it leaves.

Running on the node (each in its own `tmux` session, output also in `logs/paper-<experiment>.log` for the band runs):

| Session | Experiment | Since |
| --- | --- | --- |
| `paper-usdc`, `paper-usdt` | `forward-regime-usdc`, `forward-regime-usdt` | 30 November 2026 |
| `paper-band-usdc`, `paper-band-usdt` | `forward-band-usdc`, `forward-band-usdt` (R18, `strategies/r18-band-farming.md`), 16 runs, window from 2 December 2026 | 2 December 2026, 00:26 UTC (queued for 00:10, stopped there by the bug below, started again at 00:18) |
| `paper-dip-usdc`, `paper-dip-usdt` | `forward-dip-usdc`, `forward-dip-usdt` (R1, `strategies/r1-dip-buyer.md`), 16 runs, window from 1 December 2026 | 2 December 2026, 06:12 UTC |

All six ended on 17 December 2026 between 14:18 and 14:25 UTC, when the node caught up after an internet outage, and were started again that day between 17:27 and 17:32 UTC with the same commands ("After the internet was down" below).

The band and dip files were copied to the node before the pull requests that hold them merged, so they sit untracked in `~/lpbot/experiments`, byte for byte the same. If the `git pull` that brings them refuses to overwrite them, delete those files and pull again; the runs have read them already. The dip runs were started with their output kept in `logs/paper-forward-dip-<usdc|usdt>.log`:

```sh
tmux new -d -s paper-dip-usdc "cd ~/lpbot && export LPBOT_DATA_DIR=/data/lpbot/lake && target/release/lpbot paper experiments/forward-dip-usdc.yml 2>&1 | tee -a logs/paper-forward-dip-usdc.log; exec bash"
```

A paper run can be started at any time, before its window opens too: it follows the pool and trades from the window's first day. Builds before the fix of 2 December 2026 could not. Each step read the store from the window's first day once that was later than the base's newest final event, so a run whose window had not opened did one of two things. Queued the evening before, it stopped at its first step (`no events stored for pool … on <the window's first day>`). Started in the minutes after midnight on that first day, as the band runs were at 00:10 on 2 December 2026, it skipped the blocks of the day before that were not yet final (26538694 to 26538704 on USDC/WETH 0.05%), and the replica refused the new day's first swap (`the pool replica refused an event at block 26538708: replay mismatch`). Runs whose window had opened were never affected, and the running ones do not need the fix; a run started from a binary built before it still does this, so rebuild (above) before starting the next forward file. Either error from a build with the fix is a new bug: keep the output.

- Each step (every minute, `--every`) it brings each pool its runs trade, once, and the gas to the head under the store's lock, so a forward agent's look and the nightly jobs wait for it a moment, and the Codex runner puts a look off to its next turn if it finds the lock held; and writes the tables to `runs/paper/<experiment>`; `make load RESULTS=runs/paper/<experiment>` puts them on the dashboards.
- A step itself waits while another job holds the store's lock, and the run sees no new block meanwhile: a forward agent's catch-up for a moment, the nightly history job for as long as it runs, and the hourly refresh of the agents dashboard only while it reads the history. A build from before this change (no `--full` in `target/release/lpbot agent evaluate --help`) holds the lock for its whole scoring, so every paper run stopped for part of every hour: 7 minutes on 28 November 2026, 17 on 7 December, and 27 on 8 December during the Codex panel's daily scoring. A paper result is a replay and does not depend on when a block was seen; a live run would have been blind. The longest stop of a run, from its log (a restart shows as one too):

  ```sh
  awk '$1 ~ /^20..-..-..T..:..:..Z$/ { split(substr($1, 12, 8), c, ":"); if (substr($1, 1, 10) != day) { day = substr($1, 1, 10); base += 86400 } t = base + c[1] * 3600 + c[2] * 60 + c[3]; if (seen && t - last > worst) { worst = t - last; at = $1 } last = t; seen = 1 } END { print worst " s, up to " at }' logs/paper-forward-dip-usdc.log
  ```

  A wait for the node (the next point) shows as a stop too: its lines start with `note:`, not with the time. It reads the whole log, so the stops from before the rebuild stay in it; for the last days only, leave the file name out and pipe `tail -n 20000 logs/paper-forward-dip-usdc.log` into it. `docs/AUDIT.md`, action 1, asks for under two minutes for a week.
- A step waits for the node as well. When the catch-up fails because the node cannot be reached, refuses a request or answers out of step, as Reth does while it catches up after an outage or restarts, the run gives the lock back and tries again every step until it works. It says so when the wait starts, every ten minutes while it lasts, and when it is over:

  ```
  note: 2026-12-20T08:09:06Z the node cannot be followed: catching up <run>: the node refused `eth_getLogs`: block meta not found for block #26649600 (code -32603). The runs see no new block until it can; trying again every 60 s
  note: 2026-12-20T08:19:06Z still waiting for the node, 10 min now: catching up <run>: ...
  note: 2026-12-20T08:21:06Z the node can be followed again after 12 min; carrying on
  ```

  Nothing to do for the run; look at the node if it lasts (`make status`, "After the internet was down" below). A paper result is a replay and does not depend on when a block was seen. Only the node's failures are waited for: a failure of the store or of the replay still ends the run, and so does a node that fails at the first catch-up of a start, so a wrong `LPBOT_RPC` is said at once. `lpbot live` does not wait. A build from before 20 December 2026 ends on such a failure, as all six runs did on 17 December 2026. The six runs on the node are such a build still: they were started on 17 December 2026 and keep the binary they started with, the one of 8 December, which was replaced on 20 December 2026 at 19:33 UTC. They wait for the node only once they are started again with the same commands, one at a time. That changes none of their figures: on 20 December 2026 both builds replayed the six files over the same copy of the history on the laptop, and all six tables came out the same row for row (60 runs, 86 campaigns, 47,291 rows of the series).
- Every 60 steps (about an hour, `--check-every`) it replays the whole history it has seen and prints `equals the replay`, or `DIFFERS from the replay of the same blocks`. A difference is a bug: stop it and keep the output. M2's gate is two weeks of `equals`, with a reorg and a restart in them.
- The changes it made on final blocks are in `data/paper/<experiment>/<run>.steps.jsonl`: what a live run would have sent. A run set up again (a restart, or an agent's decision) appends only the steps the file does not hold yet; before 29 November 2026 it appended them all again.
- To carry on after a restart: the same command. It sets every run up again from the stored history.
- To see why a run entered, did not enter or left: `target/release/lpbot explain experiments/forward-dip-usdc.yml --run 0 --from 2026-12-03` (with `LPBOT_DATA_DIR` set as above; `--run` takes the run's id or its index, `--to` a last day, `--json` one object a line). It replays that run from the store as it stands, up to the newest stored block, and prints each stretch of looks with the condition that kept the run out and how near it came, and each entry and exit with what was measured, the blocks it was decided and filled in and the prices it got. It writes nothing, asks no node and takes no part in the paper run beside it: it holds the store's lock only while it reads the run's history and gas prices, not while it replays them, and a paper step that falls in that time waits for it. It works the same on any experiment file, a backtest's too.
- It holds the store's lock from the catch-up until it has read the events and their gas, and reads up to the newest stored day, not today's date. Before 29 November 2026 it did neither, and both runs stopped on the node: one a second after midnight (`no events stored for pool … on <the new day>`), the other when the weekly history job rewrote the gas past the finalized block during a check (`no gas prices are stored for blocks …`). Either error from a build after that is a new bug: keep the output.

## The pause flag and the operator's exit

```sh
target/release/lpbot pause --reason "<why>"
target/release/lpbot exit-all --reason "<why>"
target/release/lpbot resume
```

`pause` holds new entries; `exit-all` also asks every position to be taken out; both write `data/pause.json`, and `resume` clears it. A flag that cannot be read counts as paused. Paper mode only reports it; `lpbot live` acts on it at its next step. `lpbot live` also sets it to exit by itself in two cases, and its reason says which: when the holder's value falls through the run's loss limit (the automatic exit), and when an exit has failed five times in a row ("An exit that keeps failing", below). Either way it stays set until `resume`.

## Live mode, on a fork only for now

`lpbot live <experiment> --run <id> --rpc <where transactions go> --data-rpc <the node> --test-account` follows the run as paper mode does and carries out each of the engine's new actions on the chain: on a local fork only (`anvil --fork-url http://127.0.0.1:8545 --chain-id 31337`), with Anvil's public development account standing in for the Safe. Its journal and state are in `data/live/<experiment>/`. An action a stop left open (the process killed, the machine switched off) is settled first on the next start, by the same command: what was sent is waited for or found dropped, and what the action still has to do is read from the chain, so a mint that landed is not sent again and a position half taken out is finished. If the open action belongs to a run the experiment does not have, it refuses to start and says which. With a Safe (`--safe`, `--roles`, `--role-key`, `--keeper`, `--signer`) it first checks that the roles modifier runs Roles v2.1.1, is the Safe's only module and has only plain accounts as members. It refuses every chain but a local fork (chain id 31337) until M7 (`docs/PLAN.md`).

When a run starts it prints, one line each, what its exits are held to and which checks run on its pool; a check that lacks what it needs is said to be left out. Read them once: a line that says an exit's swap has NO FLOOR means neither reference below was found.

| Flag | Default | What it does |
| --- | --- | --- |
| `--exit-slippage-ppm` | `--slippage-ppm` (3000, 0.3%) | An exit's swap must give at least the amount at the pool's price when it is sent, less the pool's fee, less this. At most `--max-slippage-ppm` |
| `--exit-max-deviation-ppm` | 30000 (3%) | The floor: an exit's swap is put off while the pool is further than this from the pair's other pool, or with none from its own average |
| `--max-price-gap-ppm` | 10000 (1%) | An entry is not made while the pool is further than this from its own average or from the pair's other pool |
| `--price-average-window` | `5m` | The time the pool's own average is taken over, from its oracle. `0s` leaves it out |
| `--twin-fees` | `500,3000` | The fee tiers the pair's other pool is looked for in; the first that is not the run's own and has at least a hundredth of its liquidity at the price. `none` leaves it out |
| `--public-rpc` | none | A public endpoint whose head the node's is compared with before an entry; without it that check is left out |
| `--max-head-lag-blocks` | 2 | Behind the public head by more than this, entries wait and exits go |
| `--max-exit-failures` | 5 | Tries in a row after which the pause flag is set to exit |
| `--max-gas-gwei` | 30 | The most an entry's transaction pays a gas. An exit's pays up to five times it (150 gwei), and is put off while the base fee is at or over that |
| `--exit-gas-wait` | none | The longest an exit waits for gas, a duration such as `4h`: this long after the base fee over the exits' cap first put it off, its tries are sent whatever gas costs. Without it an exit waits for as long as gas stays that dear. Nothing starts the count anew, and the exit-all that takes an exit's place goes on from that exit's count. What waits of 15 minutes, an hour and four hours did on the stored history is in `docs/RESEARCH.md`, 11 December 2026 |

### An exit that keeps failing

An exit (a close, a withdrawal, `exit-all`, the automatic exit) that cannot be carried out is not given up. It stays open in the journal and is tried again at every step, and nothing else of the run is sent meanwhile. Each try is a line of the log, `put off (try N in a row)`, with the reason, and a `put_off` line in `data/live/<experiment>/journal.jsonl`. A stop in the middle changes nothing: the same command goes on with the same exit.

After five tries in a row `lpbot live` prints `error: exit <id> has failed 5 time(s) in a row`, sets the pause flag to exit and goes on trying. Under that flag an engine's exit gives way to the exit-all, which takes out whatever position the chain holds and sells. What to do depends on the reason:

| The reason says | What it means | What to do |
| --- | --- | --- |
| the pool's tick is N ticks from the other pool of the pair, or from its own time-weighted tick | The floor: the pool is over 3% from its reference. The liquidity is out already; the other token is held | Usually nothing: it sells by itself once they agree. If the other pool is the one that is wrong (no trading in it), start again with `--twin-fees none` or another tier |
| the transaction would fail, Too little received | The price moved more than the tolerance between reading it and simulating | Nothing for a few tries. If it goes on, start again with a wider `--exit-slippage-ppm` (at most `--max-slippage-ppm`) |
| reverted | The same, on the chain: the try cost its gas | As above |
| is still pending, or may still land | A transaction of the exit is in the mempool | Nothing: it is waited for, and nothing else is sent before it lands or is dropped |
| gas is over the cap | The base fee is at or over five times `--max-gas-gwei`. Nothing was sent, and each such try counts toward the five | Nothing while gas is dear for minutes: it is tried at every step. There is no longest wait unless `lpbot live` was started with `--exit-gas-wait <duration>`: then, that long after gas first put the exit off, it is sent whatever gas costs, and the step says `has waited N s for gas`. The journal's `put_off` lines carry `gas_since`, the time of that first try. To let it go sooner, start again with a higher `--max-gas-gwei` |

If it has to go now, take the position out and sell from the Safe by hand; the next step finds nothing left to do and closes the exit. `lpbot resume` clears the flag once the exit is done: until then entries are held.

The fork tests of this are `crates/exec/tests/exit_bounds.rs` (run on 8 December 2026 on a fork of mainnet served from the node, where all three passed, with the seven other fork tests of the executor):

```sh
anvil --fork-url http://127.0.0.1:8545 --port 18569 --chain-id 31337
LPBOT_FORK_RPC=http://127.0.0.1:18569 cargo test -p lpbot-exec --test exit_bounds -- --ignored --test-threads 1 --nocapture
```

They print the gas an open and a close used with a test account. `safe_fork.rs` prints the same through the Safe and the roles modifier, transaction by transaction, which is what the engine's `costs.gas_units` are to be set against (`a_campaign_runs_through_the_safe_and_the_watchdog_can_only_end_a_position`, with `--nocapture`). On 9 December 2026 it printed 692,531 for an open (the approval 102,572, the mint 589,959) and 875,632 for a close (the decrease 181,822, the collect 142,143, the burn 99,192, the swap's approval 113,434, the swap 339,041); the day before, at another block, 777,612 and 864,116. A mint costs more when its ticks are new to the pool, a swap when it crosses more of them. Scoring files charge the higher of each, rounded up: 780,000 to open, 425,000 to close, 455,000 for a swap (`experiments/r1safe-*.yml`). Measure again after any change to the planner or the policy, and on a USDT pool before trading one: USDT needs its allowance set to zero first, a transaction more, which was not measured.

## The roles policy

`deploy/custody/policy.ts` builds the keeper's and the watchdog's roles and prints the transactions the Safe's owners sign. It sends nothing and fetches nothing. On the owner's machine (the laptop), never with a session holding a key:

```sh
cd deploy/custody
npm ci --ignore-scripts
npm test
cp policy.example.json ../../data/custody/policy.json   # outside Git: data/ is ignored
```

Then, in `data/custody/policy.json`, set `safe`, `roles` (the modifier, a Roles v2.1.1 proxy deployed through Zodiac's module factory, owned by the Safe), `keeper` and `watchdog` (two fresh plain accounts, used for nothing else and never published), the pools the runs trade, and each token's daily `mint` and `swap` allowance in whole tokens, sized to the run's capital. Then:

```sh
npm run -s policy -- --config ../../data/custody/policy.json > ../../data/custody/policy-tx.json
npm run -s policy -- --config ../../data/custody/policy.json --builder > ../../data/custody/policy-batch.json
```

The first is the list, each with a line saying what it does; the second is the same calls as a batch for the Safe's Transaction Builder app. Read each description before signing. The order matters: the allowances first, the roles' scopes next, the two members last. Before funding, `lpbot live` against a fork of the node with the real addresses runs the custody checks; the fork test (`crates/exec/tests/safe_fork.rs`) is what the policy was attacked with. Every dependency is pinned in `package-lock.json`; `.npmrc` turns install scripts off.

## Watching the Safe

`lpbot watch-safe --safe <Safe> --roles <modifier>` reads the node's logs every 30 s and writes an alert to `logs/safe-alerts.jsonl` and its output for any token leaving the Safe except into a pool it trades, any approval to anyone but the position manager or router, the position NFT leaving, and any change to the Safe's owners, modules or guards or to the roles modifier. A `CRITICAL` line is the November 2026 pattern: pause (`lpbot pause`), and the owners remove the keeper's role at once. It runs from the first funded day, in `tmux`.

Each alert also goes to Telegram, sent by `watch-safe` itself rather than through Grafana, when `TELEGRAM_BOT_TOKEN` and `TELEGRAM_CHAT_ID` are in its environment: the same two Grafana's alerting reads from `deploy/.env` ("Alerts on Telegram" below). Compose hands them to Grafana only, so in the `tmux` window load them without printing them, then start it:

```sh
set -a; . deploy/.env; set +a
target/release/lpbot watch-safe --safe <Safe> --roles <modifier>
```

Its first line says whether alerts go to Telegram. A message Telegram does not take is tried again at the next step; the file is the record either way.

## The watchdog

`lpbot watchdog` is the third exit path. It runs on a small machine away from the node, with another provider and another connection, since what it covers is the node or the home connection going away. It holds its own key and its own RPC endpoint (a public one, as the node may be the thing that is down). It listens for the trader's heartbeat. Once none has come for the grace time, it takes every position the Safe owns out: `decreaseLiquidity` and `collect`, the tokens to the Safe, nothing else. The tokens stay in whatever the positions held; nothing is swapped back.

- **The grace time is the owner's choice, and has no default** (`--grace`, such as `30m` or `4h`). Short: any blip of the home connection pulls the ranges, and the trader re-enters at its next entry signal. Long: a range sits unattended that long, through whatever the price does. The home connection was down for four days in November 2026. The watchdog warns on Telegram at half the grace time, so the owner can look before it acts.
- **The heartbeat key is the trader's own**, not the keeper's: it signs only heartbeats and moves nothing. The owner makes its keystore; `lpbot live --heartbeat http://<watchdog>:9455/heartbeat --heartbeat-keystore <file>` asks for its password at the start, and the watchdog is given its address as `--trader`. A beat is refused when it is for another chain or Safe, more than `--max-skew` (2 minutes) from the watchdog's clock, or not newer than the last one accepted.
- **Reaching it:** it listens on `--listen` (127.0.0.1:9455 by default). Put it behind something that only the node can reach, such as an SSH tunnel or WireGuard, rather than the open internet. A beat cannot be forged, but anyone who can reach the port can keep it from hearing the real ones; the watchdog then pulls, which is the safe way to fail.
- **Its key and role:** the watchdog's account is a member of the Safe's roles modifier with the watchdog role (decrease and collect on the position manager, recipient the Safe). It pays its own gas, so it holds a little ETH. The owner makes its keystore and types its password when it starts:

```sh
set -a; . ./telegram.env; set +a      # TELEGRAM_BOT_TOKEN and TELEGRAM_CHAT_ID, as on the node
lpbot watchdog --rpc <public endpoint> --grace <time> --trader <heartbeat address> \
  --safe <Safe> --roles <modifier> --role-key <watchdog role> --keystore <file>
```

  It first checks, as live mode does, that the modifier runs Roles v2.1.1, is the Safe's only module, and that its own account is a plain account. The Safe path waits for the roles policy (M4); until then it runs on a fork only, with `--test-account` (Anvil's public account #1 acting on account #0's positions, which #0 approved).
- **What it keeps:** `data/watchdog/state.json` (the last beat, and which silence it warned about and pulled for) and `data/watchdog/journal.jsonl` (every transaction it sent). It pulls once per silence. When it restarts, it counts the silence from its own start, so the trader gets a whole grace time again.
- **After it pulled:** the positions are out and the tokens are in the Safe; the NFTs stay there, empty. Find out why the trader went silent before starting it again. When the beats come back, the watchdog says so, and the next silence starts from there.

## The signer

`lpbot signer --keystore <file> --roles-module <address>` is the keeper's signer: it asks for the keystore's password at its own terminal, holds the key in memory only, and on `data/signer/keeper.sock` (mode 0600) signs only calls to the roles module on the chain it is started for (`--chain-id`, 1 unless set), with no value, within `--max-gas` and `--max-fee-gwei`; every request is a line on its output, never key material. It is the owner's to start, in `tmux`, and only from M7 (`docs/PLAN.md`): nothing sends through it before then. Creating the keystore and typing its password are the owner's steps; a session never does either.

## When something is red

The Overview, the first page Grafana opens, shows the node, the watcher and the agents. Each row here is one thing it can show red, what it means and what to do, on the node machine in `~/lpbot`. Sudo is the owner's.

| What is red | It means | What to do |
| --- | --- | --- |
| An agent: `late`, `no waiter`, `stopped`, `failing`, `scheduler down` | The agent will not decide by itself, or something stopped it | `make agents` says what to do under each one; the table in "Is every agent working?" explains each state |
| Agent status age past 10 minutes, or no agents at all | Nothing writes `agent_status`: the cron line, the binary or the database | `crontab -l` should list `deploy/agents/refresh.sh --looks`; run it by hand and read the end of `logs/agent-refresh.log` |
| Watcher last wrote past 2 minutes | The watcher or the database has stopped. The watcher writes every few seconds even without a new block | `make watch-logs`; if it has stopped, `make watch-start`. "The live tables (the watcher)" above has the rest |
| Node head age past 5 minutes | The node is behind the chain: the internet, Lighthouse, or a machine that is too hot | `make status`; "After the internet was down" and "Keep an eye on" below |
| Node peers at 0 | A client cannot reach the network | `make status`, then `docker compose -f deploy/docker-compose.yml logs --tail 50 reth` (or `lighthouse`) |
| Something Prometheus watches is down (`reth`, `lighthouse` or `node`, which is node-exporter) | Prometheus cannot reach it | `make status`, then `docker compose -f deploy/docker-compose.yml logs --tail 50 <service>`; node-exporter's service is `node-exporter` |
| Free on /data below 150 GB | The data volume is filling; the node stops when it is full | `df -h /data`, and say what is growing before deleting anything ([NODE.md](NODE.md), rule 9) |
| CPU at 102 °C or more | The machine is about to throttle hard; the kernel switches it off at 105 °C | `sensors`; stop the heaviest job (a build, a backfill). The fan, the dust and the BIOS fan profile are the owner's |
| NVMe drive at 70 °C or more | The drive slows down when hot | The machine's ventilation |
| No daily check-in on Telegram | Grafana, the machine or its internet is down, since nothing else could send | From the laptop: `ssh` to the machine, then `make status` |
| A transaction reverted (`transactions`) | The live executor's transaction landed and failed | `target/release/lpbot pause --reason reverted`; then the transaction on an explorer and the end of `data/live/<experiment>/journal.jsonl`. The executor reads the chain back before acting again |
| A candidate passed the gates (`standings`, the owner's ladder only) | A forward run went through every gate of `selection/ladder.yml` | Read `data/selection/<ladder>.json`; nothing moves until `target/release/lpbot select approve data/selection/<ladder>.json` |

### Alerts on Telegram

Grafana evaluates the rules in `deploy/grafana/alerting/rules.yml` every minute: one for each row above. A firing alert sends a Telegram message with what happened, since when, what to do and a link through the laptop's tunnel; urgent ones (the node, the watcher, the disk, the CPU) repeat every 2 hours, notices (an agent, the status) every 12, and a message comes when an alert resolves. Once a day comes a check-in: if it stops coming, nothing can send. The Overview lists what is firing, under Needs attention.

Alerting is on only where `GRAFANA_ALERTING` names the alerting folder; elsewhere (the laptop's viewer) it is off. To turn it on, on the node machine:

1. The owner creates a bot: in Telegram, talk to `@BotFather`, send `/newbot`, and keep the token it gives.
2. The owner opens the bot's own chat (search for the `@username` BotFather gave it), presses Start or sends it any message, then reads the chat id from `https://api.telegram.org/bot<token>/getUpdates` (`"chat":{"id":...}`) in a browser.
   - **The chat id is the owner's, not the bot's.** The number before the colon in the token is the bot's own id. With it, Telegram refuses every message: "Forbidden: the bot can't send messages to the bot".
   - **`getUpdates` answering `"result":[]`** means nothing reached this bot. Either the message went to another chat, or it was more than a day ago, which is as long as Telegram keeps updates. `https://api.telegram.org/bot<token>/getMe` names the bot the token belongs to.
3. The owner adds to the node machine's `deploy/.env` (`~/lpbot/deploy/.env`, not the laptop's): `TELEGRAM_BOT_TOKEN=<token>`, `TELEGRAM_CHAT_ID=<id>`, `GRAFANA_ROOT_URL=http://127.0.0.1:3001/` and, last, `GRAFANA_ALERTING=./grafana/alerting`.
   - With alerting on and a key blank, Grafana does not start, and every dashboard with it.
   - On the laptop, `GRAFANA_ALERTING` stays unset. Otherwise the next `make viewer` sends a second set of alerts, from the laptop's own data.
4. `docker compose -f deploy/docker-compose.yml up -d --no-deps grafana`. The daily check-in arrives within a minute or two: that is the test.
   - If it does not arrive, Grafana's Alerting, Contact points, `owner` shows the last delivery attempt and Telegram's answer.
   - **Right after a key changes, one failed attempt with the old key is normal.** After the `up`, Grafana's sender starts with the contact point it had stored, a second before the files update it. It takes the new one within a minute and sends again what failed. Judge by the attempt after that.

The token is a secret: never print `deploy/.env`, and note that `docker inspect` and `docker compose config` print the Grafana container's environment, token included.

In Grafana, under Alerting: the rules and their history, and silences, which stop the messages of an alert for a while (during planned work, say). A rule itself changes only in its file, then `git pull` and the `up` above.

## After the machine was off

1. Log in and look:

   ```sh
   cd ~/lpbot
   make status       # which containers are up, and how far the node is
   tmux ls           # which jobs are running: none after a restart
   ```

2. **Services need nothing.** Docker starts at boot and brings back every container that was running. If `make status` lists none, they had been stopped with `make down`: start them with `make up`, or with `make viewer` if the node has not been started yet. While a snapshot download is unfinished, `make up` refuses to start the node and says to resume the download first.

3. **Jobs have to be started again**, in a new `tmux` session, with the command from the table above. The sessions of a forward agent panel are such jobs: start each again with `deploy/agents/start-agent.sh`, "A forward run in the agent mode" above; cron's refresh of the dashboard comes back by itself. For a snapshot download that was under way:

   ```sh
   tmux new -s node
   cd ~/lpbot
   LPBOT_SNAPSHOT_RESUME=1 make snapshot
   ```

   Not sure whether the download had finished? Run it: Reth passes over what it already has. If it refuses because `reth-snapshot-manifest` is missing, it says how to name the snapshot you began with. Reth lists the snapshots of the last two weeks or so, so a download should not be left paused longer than that. Once the node has been started with `make up`, the command refuses to run: the database is the node's own by then, and a download would overwrite it. `make up` writes `DATA_DIR/reth-node-started` the first time it starts the node, and that file is what tells. The other way round, `make up` refuses to start the node while a download is running or unfinished.

4. **Find out why it went off**, if you do not know. The log of the start that went off says how it ended, and what asked for it. `-b -1` is the start before the current one. If the machine was switched on more than once since, it is an earlier one: the first command lists the starts with their times, and `-b -2`, `-b -3` pick them.

   ```sh
   journalctl --list-boots --no-pager | tail -n 5
   sudo journalctl -b -1 -n 40 --no-pager
   sudo journalctl -b -1 --no-pager | grep -iE "power key|powering (off|down)|critical temp|hardware protection|COMMAND=.*(poweroff|shutdown|halt|reboot)" | tail -n 20
   ```

   The times in the log are the machine's, which `date` shows. Ubuntu Server runs on UTC unless it was told otherwise.

   | The log shows | It was |
   | --- | --- |
   | It ends with `Reached target poweroff.target` and `System Power Off` | An orderly shutdown: something asked for it, and the disks were closed properly. The second command says what |
   | `Power key pressed short` | The power button. "Power" under "The machine" in [REMOTE.md](REMOTE.md) says how to make a short press do nothing, and how to check that the setting is in force: a file that was written but never read leaves the button working |
   | `critical temperature reached` or `HARDWARE PROTECTION shutdown` | The kernel switching the machine off to protect it from heat. Deal with the heat before starting the job again: see "Heat" under "The machine" in [REMOTE.md](REMOTE.md) |
   | A `sudo` line with `COMMAND=` and `poweroff` or `shutdown` | Someone typed it |
   | It stops in the middle of ordinary lines, with none of the above | A power cut, a held power button, or the firmware cutting the power. Nothing was closed properly; Reth's database is built to survive that and may re-sync a little. The log reaches the disk every few minutes, so the cut can be up to five minutes after the last line |

## After the internet was down

The machine and the containers keep running without the internet, and they need no restart when it comes back. Two kinds of jobs may: see "What to check when it is back" below. While it is down:

- Lighthouse logs `Low peer count`, then `Sync state updated` with `new_state: Stalled`, and Reth stops at its last block.
- `make status` says how old the node's newest block is, with a warning past two minutes, and how many peers Lighthouse has. Reth's own line still reads `synced` or `block N of N`: it knows of no higher block.
- On the `Pools: live` dashboard, "Block age" grows while "Blocks behind the head" stays at 0 and "Written" stays fresh: the watcher keeps up with a node that is itself behind.

When the connection comes back, Lighthouse finds peers within a minute or two and syncs (`make status` gives how many slots it is behind), and Reth follows in batches that `make logs` shows stage by stage: Headers, Bodies, Execution, MerkleExecute, then Finish. The newest block moves only at the end of a batch, so it can stand still for ten minutes or more. The watcher follows Reth by itself. Days offline take hours to catch up: after 4 days and 6 hours without internet (20 to 24 November 2026, about 30,700 blocks), Reth's first batch of 500 blocks took 12 minutes, most of it in Execution and MerkleExecute, and later batches were larger.

Catching up keeps several cores busy for hours on a machine that runs hot. Check `sensors`, and that turbo is off: `cat /sys/devices/system/cpu/intel_pstate/no_turbo` prints 1; a restart sets it back to 0, and so did the CPU reaching 100 °C on 20 December 2026 ("Rebuilding the binary while agents run"). On 24 November 2026 it was 0, with the CPU at 100 °C; turning it off brought it to about 80 °C:

```sh
echo 1 | sudo tee /sys/devices/system/cpu/intel_pstate/no_turbo
```

To keep it off across restarts, install `deploy/host/lpbot-no-turbo.service` once (its opening comment has the commands).

### What to check when it is back

On 17 December 2026 the connection was down from about 08:25 to 14:13 UTC: Reth went from 71 peers to none and stood at block 26648847. The containers, the watcher and the Codex runner carried on by themselves (the runner logged `agent next failed`, put looks off while the node was behind, and took them up again). Two kinds of jobs did not:

- **Paper runs.** A paper run waits for a node it cannot follow and carries on when it can ("Paper mode" above: `note: … the node cannot be followed`). A build from before 20 December 2026 ends instead (`strings target/release/lpbot | grep -c "the node cannot be followed"` prints 0 on one). All six ended between 14:18 and 14:25 UTC, minutes after the connection came back, each on

  ```
  Error: catching up <run>: the node refused `eth_getLogs`: block meta not found for block #26649600 (code -32603)
  ```

  which names a block Reth was still syncing toward. `tmux list-panes -a -F '#{session_name} #{pane_current_command}'` shows `bash`, not `lpbot`, in the session of a run that ended. Once `make status` shows the node at the head, start it again in its session with the command it had: it sets the run up from the store and loses nothing. Start them one at a time, each once the machine's load is back under 2: a start replays the run's whole history, and the Codex runner puts a look off above a load of 4.
- **Claude sessions deciding agents.** A session whose request to the model failed while the connection was down ends its turn on an API error and starts no wait, so nothing wakes it: `make agents` shows the agent `late`, with no `agent next --wait` running. Both sessions of the forward panel sat so for more than six hours, one of them holding a position. Handle it as "A session that stops to ask the owner" under "A forward run in the agent mode": read the window without attaching and, with the owner's yes, type the go-ahead into it, with no market information.

## Switch it off on purpose

```sh
tmux ls           # a job still running? attach, then wait for it or stop it with Ctrl-c
make down         # stops the containers; Reth gets up to five minutes to close its database
sudo poweroff
```

`make down` removes the containers, so after switching the machine on again start them with `make up` (or `make viewer`), then start any job again as above.

## Keep an eye on

| What | How |
| --- | --- |
| Sync progress, the age of the node's newest block, peers and free disk space | `make status` |
| Whether the snapshot download is reading or writing | `vmstat 5`, see "Is the snapshot download working?" above |
| The node's own log | `make logs`; Ctrl-c leaves it and the node keeps running |
| Temperatures | `sensors` (package `lm-sensors`); `sudo nvme smart-log /dev/nvme0` (package `nvme-cli`) |
| Dashboards | From the laptop: `make tunnel HOST=<user>@<node machine>`, then http://127.0.0.1:3001 |
| The live tables | The `Pools: live` dashboard: "Block age", "Blocks behind the head" and "Written"; `make watch-logs` |
| The agents | `make agents`; the Now row of the `Agents` dashboard; changes of state in `logs/agent-refresh.log` |
