//! The `lpbot` command line.
//!
//! Working today: `plan` (resolve an experiment file into its runs), `iv`
//! (implied volatility from fee, volume and in-range liquidity), `pools`
//! (list the universe's pools from the node), `verify-pool` (check the
//! replica against a deployed pool), `rank` (rank the pools by implied
//! volatility), `zones` (a pool's zone map), `backfill` and `demo-data` (fill
//! the data folder), `run` (backtest an experiment on the stored history)
//! and `gates` (every check against real chain data, in order, then the
//! backtest, the load and the calibration). `watch-pools` keeps the live
//! tables current from the node, block by block.

mod agent_basis;
mod agent_board;
mod agent_brief;
mod agent_cmd;
mod agent_eval;
mod agent_lock;
mod agent_log;
mod agent_peers;
mod agent_rows;
mod agent_runner;
mod backfill_cmd;
mod chain_cmd;
mod codex_worker;
mod demo_cmd;
mod explain_cmd;
mod fees_cmd;
mod gas_history_cmd;
mod gates_cmd;
mod lending_history_cmd;
mod live_cmd;
mod load_cmd;
mod load_looks_cmd;
mod lp_positions_cmd;
mod paper_cmd;
mod pool_stats_cmd;
mod position_outcomes_cmd;
mod rank_cmd;
mod run_cmd;
mod select_cmd;
mod select_family;
mod select_lending;
mod select_ops;
mod select_scorecard;
mod supervisor_list;
mod supervisor_procs;
mod supervisor_status;
mod telegram;
mod transactions_cmd;
mod watch_cmd;
mod watch_safe_cmd;
mod watchdog_cmd;
mod zones_cmd;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use lpbot_core::metrics::{implied_vol_annual, l_sqrt_p_from_depth_1pct};
use lpbot_core::{resolve_experiment, Autonomy, ResolvedRun, RunOverrides};

#[derive(Parser)]
#[command(
    name = "lpbot",
    version,
    about = "Autonomous Uniswap v3 liquidity-provision bot"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the isolated Codex forward-panel coordinator on this host.
    AgentRunner(agent_runner::Args),
    #[command(hide = true)]
    RunnerJob { spec: PathBuf },
    #[command(hide = true)]
    RunnerModelJob { spec: PathBuf },
    /// Resolve an experiment file and list the runs it expands into.
    Plan(ExperimentArgs),
    /// Run an experiment file (backtest, paper or live, as the file says).
    Run(RunArgs),
    /// Why a run entered, did not enter and left: replays one run of an
    /// experiment from the stored history and prints, in order, each stretch
    /// of looks that made no entry with the first condition that stopped it
    /// and how near it came, and each action with what was measured when it
    /// was decided, the blocks it was decided and filled in and the prices
    /// it got. Reads only: no tables are written and no node is asked.
    Explain(ExplainArgs),
    /// Fit the adaptive patience decision walk-forward and score it
    /// against the fixed rules.
    Calibrate(CalibrateArgs),
    /// Implied volatility from fee tier, daily volume and in-range liquidity.
    Iv(IvArgs),
    /// List every Uniswap v3 pool whose two tokens are both in the universe.
    Pools(ChainArgs),
    /// Replay a pool's recent events and compare the replica with the chain.
    VerifyPool(VerifyArgs),
    /// Rank the universe's pools by implied volatility.
    Rank(RankArgs),
    /// Store pool history from the node in the local data folder.
    Backfill(BackfillArgs),
    /// Compare the replica's fees with what real positions collected.
    VerifyFees(VerifyFeesArgs),
    /// Load the result tables into Postgres, where the viewer reads them.
    LoadResults(LoadArgs),
    /// Load each agent's decided looks, with their reasoning, from its log
    /// into Postgres at once, without replays, for the agents dashboard.
    /// Safe to run every minute: runs whose looks are loaded are left alone.
    /// Results and scores still need `lpbot run` and `lpbot load-results`.
    LoadLooks(LoadLooksArgs),
    /// The executor's journals into the `transactions` table, one row an
    /// action, with each landed transaction's gas read from its receipt.
    /// Replaces the rows of every run a journal names, so it is safe to run
    /// every minute.
    LoadTransactions(LoadTransactionsArgs),
    /// Once the node is synced: every check against real chain data, then
    /// the backtest, the load and the calibration. Stops at the first
    /// step that fails.
    Gates(GatesArgs),
    /// Write a simulated pool history, to try the pipeline without a node.
    DemoData(DemoArgs),
    /// Show a pool's zone map: how often price crosses each candidate range.
    Zones(ZonesArgs),
    /// Sample the stored pools: price, liquidity, value locked, volume and
    /// fees over time, and the liquidity around the price, as the two pool
    /// tables for the pool dashboard.
    PoolStats(PoolStatsArgs),
    /// A liquidity provider's positions on the stored pools, from the
    /// node's position manager records, one row per stretch with liquidity
    /// in place: what a backtest can follow (`strategy.follow`).
    LpPositions(LpPositionsCli),
    /// What became of every position on the stored pools: one row per
    /// position emptied, with what it put in, took out and collected at
    /// the price of each block, against holding its deposit. Files for
    /// study, written as Parquet; nothing loads them into the database.
    PositionOutcomes(PositionOutcomesArgs),
    /// Store each block's base fee and median priority fee from the node's
    /// fee history, so backtests charge gas at the price of the block an
    /// action lands in.
    GasHistory(GasHistoryArgs),
    /// Store what a lending market paid on each token of the universe: its
    /// supply index about once a day, read from the node. `lpbot select
    /// scorecard --lend` counts with it what lending a run's idle capital
    /// would have added. No run reads it.
    LendingHistory(LendingHistoryArgs),
    /// Decide a run look by look, as a person or a session would: `next`
    /// shows the pool at the first look without a decision, `decide`
    /// writes one. The experiment's strategy names the decisions file
    /// (`agent.decisions`).
    #[command(subcommand)]
    Agent(AgentCommand),
    /// Follow the stored pools live from the node, block by block, and keep
    /// the live tables in Postgres current: price, liquidity, swaps, minute
    /// rows and every position. Runs until stopped.
    WatchPools(WatchPoolsArgs),
    /// Watch the agents: what every forward agent is doing now and whether
    /// anything will wake it for its next look.
    #[command(subcommand)]
    Supervisor(SupervisorCommand),
    /// Choose what trades: score a rule's settings walk-forward, and hold
    /// forward runs, rules and agents alike, against the gates to real
    /// positions.
    #[command(subcommand)]
    Select(SelectCommand),
    /// Follow a forward experiment at the chain's head with virtual
    /// positions: the same engine as a backtest, fed each block as it comes,
    /// checked against a replay of the same blocks. Runs until stopped.
    Paper(PaperArgs),
    /// Watch the Safe from the node: any token leaving it except into a
    /// pool it trades, any approval to a stranger, the position NFT leaving,
    /// and any change to the Safe or its roles modifier.
    WatchSafe(WatchSafeArgs),
    /// Follow a forward experiment at the head as paper mode does, and carry
    /// out each of the engine's actions on the chain: on a local fork with
    /// --test-account, or through the owner's Safe and roles modifier.
    Live(Box<LiveArgs>),
    /// Hold new entries: set the pause flag. Open positions stay under their
    /// own rules.
    Pause(PauseArgs),
    /// Take every position out and hold new entries: the operator's exit.
    ExitAll(PauseArgs),
    /// Clear the pause flag.
    Resume(ResumeArgs),
    /// The keeper's signer: opens the keystore with a password typed here,
    /// then signs, over a local socket, only calls to the roles module.
    Signer(SignerArgs),
    /// The third exit path, for a machine away from the node: listens for
    /// the trader's signed heartbeat and, once it has been silent for the
    /// grace time, takes every position out (decrease and collect only).
    Watchdog(WatchdogArgs),
}

#[derive(Subcommand)]
enum SelectCommand {
    /// Over the runs of a results folder: each period trades the setting
    /// that made most over the periods before it, and is scored on what
    /// that setting then made, against cash, the average setting and the
    /// best one chosen with hindsight.
    WalkForward(WalkForwardArgs),
    /// Hold every forward run of a ladder file against its gates and share
    /// each track's capital among those that pass. Writes the plan; sends
    /// nothing.
    Ladder(LadderArgs),
    /// A family's runs on the table every family is read with: by capital
    /// and gas, the result and what it is made of (fees, gas, price, and
    /// the part of price a hedge would have offset), how concentrated it
    /// is, its parts by period, and the benchmarks over the same days.
    Scorecard(ScorecardArgs),
    /// Every experiment file, rule or agent panel: forward or practice, its
    /// agents, and with --plan where each of its runs stands.
    List(ListArgs),
    /// Record the owner's yes to a plan `ladder` wrote, with its SHA-256:
    /// the trader takes only an approved plan whose bytes are unchanged.
    /// The owner's step.
    Approve(ApproveArgs),
    /// Whether the trader would take a plan: approved, unchanged since, and
    /// recent enough.
    Check(CheckArgs),
}

#[derive(Args)]
struct CheckArgs {
    /// The plan, such as data/selection/dollars.json.
    plan: PathBuf,
    /// The oldest plan the trader takes, as a duration.
    #[arg(long, default_value = "36h")]
    max_age: String,
}

#[derive(Args)]
struct ListArgs {
    /// Folder of experiment files.
    #[arg(long, default_value = "experiments")]
    experiments: PathBuf,
    /// A plan `lpbot select ladder` wrote, such as data/selection/dollars.json.
    #[arg(long)]
    plan: Option<PathBuf>,
}

#[derive(Args)]
struct ApproveArgs {
    /// The plan, such as data/selection/dollars.json.
    plan: PathBuf,
    /// Who approves, for the record.
    #[arg(long)]
    by: String,
}

#[derive(Args)]
struct WalkForwardArgs {
    /// Folder the runs were written to.
    #[arg(long, default_value = "runs")]
    results_dir: PathBuf,
    /// Only experiments whose name starts with this.
    #[arg(long)]
    experiment: Option<String>,
    /// Length of a period, such as 30d or 7d.
    #[arg(long, default_value = "30d")]
    fold: String,
    /// What a pick is fitted on: numbers of periods before it, or `all`
    /// for every period so far, separated by commas.
    #[arg(long, default_value = "3,6,all")]
    fit: String,
    /// Periods `all` needs before its first pick.
    #[arg(long, default_value_t = 3)]
    min_fit: usize,
    /// Choose among the values of a swept setting, such as `regime`, each
    /// judged on the average of the runs that share it, instead of among
    /// single runs.
    #[arg(long)]
    by: Option<String>,
    /// Compare over every pool at once instead of pool by pool. Use it
    /// with --experiment so only one value token is in.
    #[arg(long)]
    across_pools: bool,
}

#[derive(Args)]
struct ScorecardArgs {
    /// The family's name, for the heading: R1, or "band farming".
    family: String,
    /// Folder the runs were written to. Repeat for several.
    #[arg(long = "results-dir", default_value = "runs")]
    results_dirs: Vec<PathBuf>,
    /// Only experiments whose name starts with this. Repeat for several.
    #[arg(long = "experiment")]
    experiments: Vec<String>,
    /// Only runs with this swept setting, as <setting>=<value>, such as
    /// exit.max_loss_pct=5. Repeat to ask for several at once.
    #[arg(long = "where")]
    settings: Vec<String>,
    /// The first day of a new period, as YYYY-MM-DD. Repeat for several.
    #[arg(long = "split")]
    splits: Vec<String>,
    /// A benchmark the result tables do not hold, as
    /// "<name>=<percent>[,<percent of each period>...]", such as
    /// "Lending USDC=19.2,12.4,1.3,4.7". Repeat for several.
    #[arg(long = "benchmark")]
    benchmarks: Vec<String>,
    /// The family's random-entry twins: experiments whose name starts
    /// with this. Repeat for several.
    #[arg(long = "twins")]
    twins: Vec<String>,
    /// Count the capital as lent on this market while no campaign is
    /// open: aave_v3, or aave_v2 for the years before it. The runs are
    /// not changed. Needs the market's index stored (`lpbot
    /// lending-history`).
    #[arg(long)]
    lend: Option<String>,
    /// Gas lending is charged to supply and to withdraw, as
    /// <supply>,<withdraw>. Defaults to 350000,250000: an estimate of
    /// what they cost through the Safe, not a measurement.
    #[arg(long)]
    lend_gas: Option<String>,
    /// How long the capital is idle before it is supplied, such as 1h,
    /// or 0s for at once.
    #[arg(long, default_value = select_lending::LEND_AFTER)]
    lend_after: String,
    /// The chain the runs trade, for --lend.
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Data folder with the lending index and the gas prices, for --lend.
    /// Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

#[derive(Args)]
struct LadderArgs {
    /// The ladder file, such as selection/ladder.example.yml.
    file: PathBuf,
    /// Folder the plan is written to, as <ladder>.json.
    #[arg(long, default_value = "data/selection")]
    out: PathBuf,
    /// Also replace the ladder's rows of the `standings` table.
    #[arg(long)]
    load: bool,
    /// Database to load into, as postgres://user:password@host:port/name.
    /// Defaults to LPBOT_DB_URL.
    #[arg(long)]
    db: Option<String>,
}

#[derive(Subcommand)]
enum SupervisorCommand {
    /// Every forward agent on this machine: its state, its next look,
    /// what waits for it and what schedules it. `--load` writes the
    /// agent_status table for the agents dashboard.
    Status(supervisor_status::Args),
}

#[derive(Args)]
struct WatchPoolsArgs {
    #[command(flatten)]
    chain: ChainArgs,
    /// Pool to follow, by address; repeat for several. Default: every
    /// stored pool.
    #[arg(long = "pool")]
    pools: Vec<String>,
    /// Data folder with the stored history. Defaults to LPBOT_DATA_DIR,
    /// then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Database, as postgres://user:password@host:port/name. Defaults to
    /// LPBOT_DB_URL.
    #[arg(long)]
    db: Option<String>,
    /// Follow positions from this day, as YYYY-MM-DD: the replay starts at
    /// the newest stored snapshot on or before it. Default: the earliest
    /// snapshot, which sees the most positions and takes the longest.
    #[arg(long)]
    from: Option<String>,
    /// The checkpoint file. Default: <data dir>/live/checkpoint-<chain>.json.
    #[arg(long)]
    state: Option<PathBuf>,
    /// Leave the checkpoint aside and replay the stored history again.
    #[arg(long)]
    rebuild: bool,
    /// How often to ask the node for a new block.
    #[arg(long, default_value = "2s")]
    poll: String,
    /// The shortest time between two writes to the database.
    #[arg(long, default_value = "10s")]
    every: String,
    /// How often positions in range are written again, for their fees.
    #[arg(long, default_value = "1m")]
    refresh: String,
    /// How often the finalized state is saved as the checkpoint.
    #[arg(long, default_value = "10m")]
    checkpoint_every: String,
    /// How long swaps and minute rows stay in the tables.
    #[arg(long, default_value = "7d")]
    keep: String,
    /// How long closed positions stay in the table.
    #[arg(long, default_value = "90d")]
    keep_closed: String,
    /// Connections that read positions from the node at once.
    #[arg(long, default_value_t = 4)]
    threads: usize,
    /// Stop once at the head, after one write: for a try or a catch-up.
    #[arg(long)]
    once: bool,
}

#[derive(Args)]
struct GatesArgs {
    #[command(flatten)]
    experiment: ExperimentArgs,
    /// Which chain of the config to use.
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Node endpoint. Defaults to LPBOT_RPC, then the config's local endpoint.
    #[arg(long)]
    rpc: Option<String>,
    /// Data folder for the pool history. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Folder the result tables are written to.
    #[arg(long, default_value = "runs")]
    results_dir: PathBuf,
    /// Database to load the results into, as postgres://user:password@host:port/name.
    /// Defaults to LPBOT_DB_URL; without one the load is left out.
    #[arg(long)]
    db: Option<String>,
    /// Step to start at: node, pools, replica, history, fees, backtest,
    /// load or calibrate. The steps before it are left out.
    #[arg(long)]
    start_at: Option<String>,
    /// Steps to leave out, separated by commas.
    #[arg(long, value_delimiter = ',')]
    skip: Vec<String>,
    /// First day of history to store, as YYYY-MM-DD. Defaults to the longest
    /// zone lookback before the experiment's window.
    #[arg(long)]
    history_from: Option<String>,
    /// Blocks the replica check replays for every pool.
    #[arg(long, default_value_t = 2_000)]
    blocks: u64,
    /// Blocks per log request. Shrinks by itself when the node refuses.
    #[arg(long, default_value_t = 2_000)]
    log_chunk: u64,
    /// Emptied and fully collected positions the fee check needs to pass.
    #[arg(long, default_value_t = 20)]
    positions: usize,
    /// Days to fit on. Defaults to calibration.fit_window in the config.
    #[arg(long)]
    fit: Option<u32>,
    /// Days to score on. Defaults to calibration.score_window in the config.
    #[arg(long)]
    score: Option<u32>,
}

#[derive(Args)]
struct LoadArgs {
    /// Folder the result tables were written to.
    #[arg(long, default_value = "runs")]
    results_dir: PathBuf,
    /// Database to load into, as postgres://user:password@host:port/name.
    /// Defaults to LPBOT_DB_URL.
    #[arg(long)]
    db: Option<String>,
}

#[derive(Args)]
struct LoadLooksArgs {
    #[command(flatten)]
    experiment: ExperimentArgs,
    /// Database to load into, as postgres://user:password@host:port/name.
    /// Defaults to LPBOT_DB_URL.
    #[arg(long)]
    db: Option<String>,
}

#[derive(Args)]
struct LoadTransactionsArgs {
    /// Journals of `lpbot live`, such as data/live/<experiment>/journal.jsonl.
    #[arg(required = true)]
    journals: Vec<PathBuf>,
    /// The experiment the runs belong to. Defaults to each journal's folder.
    #[arg(long)]
    experiment: Option<String>,
    /// Database to load into, as postgres://user:password@host:port/name.
    /// Defaults to LPBOT_DB_URL.
    #[arg(long)]
    db: Option<String>,
    /// The node the receipts' gas is read from.
    #[command(flatten)]
    chain: ChainArgs,
    /// Leave the gas columns empty instead of asking the node.
    #[arg(long)]
    no_receipts: bool,
}

#[derive(Args)]
struct VerifyFeesArgs {
    /// Address of a pool with stored history.
    pool: String,
    /// The node that says which positions started empty and what the pool
    /// still owes them; an archive node for a history older than its state.
    #[command(flatten)]
    chain: ChainArgs,
    /// Data folder. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Emptied and fully collected positions needed to pass.
    #[arg(long, default_value_t = 20)]
    positions: usize,
}

#[derive(Args)]
struct DemoArgs {
    /// Base config; the demo pool uses its USDC and WETH.
    #[arg(long, default_value = "config/mainnet.yml")]
    config: PathBuf,
    /// Which chain of the config to use.
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Folder for the demo data. Keep it apart from real history.
    #[arg(long, default_value = "data/demo")]
    data_dir: PathBuf,
    /// Days of history to simulate.
    #[arg(long, default_value_t = 30)]
    days: u32,
    /// The same seed always gives the same history.
    #[arg(long, default_value_t = 1)]
    seed: u64,
}

#[derive(Args)]
struct BackfillArgs {
    #[command(flatten)]
    chain: ChainArgs,
    /// Pool to backfill. Repeat for several; none means the whole universe.
    #[arg(long = "pool")]
    pools: Vec<String>,
    /// First day to store, as YYYY-MM-DD. Overrides --days.
    #[arg(long)]
    from: Option<String>,
    /// Days of history to store, counted back from today.
    #[arg(long, default_value_t = 90)]
    days: u32,
    /// Carry on from where the stored history ends: the earliest of the
    /// pools' newest stored days. For a job that runs on a schedule.
    #[arg(long, conflicts_with = "from")]
    resume: bool,
    /// Data folder. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Blocks per log request. Shrinks by itself when the node refuses.
    #[arg(long, default_value_t = 2_000)]
    log_chunk: u64,
    /// After storing, replay the stored history and compare with the chain.
    #[arg(long)]
    verify: bool,
}

#[derive(Args)]
struct ZonesArgs {
    /// Address of the pool.
    pool: String,
    #[command(flatten)]
    chain: ChainArgs,
    /// Lookbacks in days.
    #[arg(long, value_delimiter = ',', default_value = "7,30,90")]
    days: Vec<u32>,
    /// Range widths to try, as multiples of the pool's tick spacing.
    #[arg(long, value_delimiter = ',', default_value = "1,2,4,8,16")]
    widths: Vec<u32>,
    /// Ranges to show per lookback.
    #[arg(long, default_value_t = 15)]
    top: usize,
    /// Read the node instead of the data folder.
    #[arg(long)]
    node: bool,
    /// Data folder. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Blocks per log request. Shrinks by itself when the node refuses.
    #[arg(long, default_value_t = 2_000)]
    log_chunk: u64,
}

#[derive(Args)]
struct PoolStatsArgs {
    /// Pool to sample, by address; repeat for several. Default: every
    /// stored pool.
    #[arg(long = "pool")]
    pools: Vec<String>,
    #[command(flatten)]
    chain: ChainArgs,
    /// First day to sample, as YYYY-MM-DD. Default: the first stored day.
    #[arg(long)]
    from: Option<String>,
    /// Time between rows of the series, such as 1h.
    #[arg(long, default_value = "1h")]
    every: String,
    /// Time between liquidity distributions, such as 1d.
    #[arg(long, default_value = "1d")]
    liquidity_every: String,
    /// How far the distribution reaches on each side of the price, in
    /// percent. Stablecoin pairs use at most 0.5.
    #[arg(long, default_value_t = 20.0)]
    span_pct: f64,
    /// Width of a distribution bucket, in percent of the price, widened to
    /// the pool's tick spacing. Stablecoin pairs use at most 0.01.
    #[arg(long, default_value_t = 0.5)]
    bucket_pct: f64,
    /// Data folder with the stored history. Defaults to LPBOT_DATA_DIR,
    /// then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Folder the pool tables are written to, beside the run tables.
    #[arg(long, default_value = "runs")]
    results_dir: PathBuf,
}

#[derive(Args)]
struct PositionOutcomesArgs {
    #[command(flatten)]
    chain: ChainArgs,
    /// Pool to follow, by address; repeat for several. Default: every
    /// stored pool.
    #[arg(long = "pool")]
    pools: Vec<String>,
    /// Data folder with the stored history. Defaults to LPBOT_DATA_DIR,
    /// then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Folder the files go to, under `position_outcomes/`. Files of an
    /// earlier run there are replaced.
    #[arg(long, default_value = "data/research")]
    out: PathBuf,
    /// Start at the newest stored snapshot on or before this day, as
    /// YYYY-MM-DD. Default: the earliest snapshot.
    #[arg(long)]
    from: Option<String>,
    /// The last day to replay, as YYYY-MM-DD. Default: the last day every
    /// pool has stored.
    #[arg(long)]
    to: Option<String>,
    /// Do not ask a node. The position manager's days must be stored
    /// already, and a position first met in a range others hold is not
    /// counted as followed whole.
    #[arg(long)]
    offline: bool,
    /// Connections to the node at once, for reading positions and the
    /// position manager's days.
    #[arg(long, default_value_t = 4)]
    threads: usize,
}

#[derive(Args)]
struct LpPositionsCli {
    /// A position's NFT id, such as one seen on revert.finance; its owner's
    /// positions are read. Repeat for several.
    #[arg(long = "nft")]
    nfts: Vec<String>,
    /// An owner's address. Repeat for several.
    #[arg(long = "account")]
    accounts: Vec<String>,
    #[command(flatten)]
    chain: ChainArgs,
    /// First day to read, as YYYY-MM-DD.
    #[arg(long)]
    from: String,
    /// Data folder with the stored pools. Defaults to LPBOT_DATA_DIR, then
    /// data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// File the positions are written to, as CSV.
    #[arg(long, default_value = "data/follow/positions.csv")]
    out: PathBuf,
    /// Blocks per log request; the node refuses more than 100,000.
    #[arg(long, default_value_t = 100_000)]
    log_chunk: u64,
}

#[derive(Subcommand)]
enum AgentCommand {
    /// Replay the run to its first look without a decision and show the
    /// pool there, with the peers' records up to that look. A forward run
    /// (window `to: open`) is first brought up to the node's head.
    Next(NextArgs),
    /// Write the decision for the look `next` showed, then show the next.
    Decide(Box<DecideArgs>),
    /// Show again every record of the run's peers up to the look waiting
    /// for a decision.
    Peers(AgentArgs),
    /// Score every decision against what happened and the actions not
    /// taken, for one agent's run or every agent of the experiment.
    Evaluate(EvaluateArgs),
    /// Print the brief for a session acting as one agent of the experiment.
    Brief(AgentArgs),
    /// A forward or live panel: ask other agents a question at the waiting
    /// look, on the panel's board.
    Ask(AskArgs),
    /// The open questions to the agent; with --wait, wait for one to arrive.
    Inbox(InboxArgs),
    /// Answer a question on the board.
    Answer(AnswerArgs),
    /// The answers to the agent's questions at the waiting look; with
    /// --wait, wait until all have answered or the deadline has passed.
    Answers(AnswersArgs),
    /// The panel's board: every agent's questions and answers so far.
    Board(AgentArgs),
}

#[derive(Args)]
struct AskArgs {
    #[command(flatten)]
    agent: AgentArgs,
    /// Who to ask: names of the panel's other agents, comma-separated, or all.
    #[arg(long)]
    to: String,
    /// The question, as long as it needs to be.
    #[arg(long)]
    question: String,
    /// How long they have to answer, counted from when the look was shown.
    #[arg(long, default_value = "10m")]
    wait: String,
}

#[derive(Args)]
struct InboxArgs {
    #[command(flatten)]
    agent: AgentArgs,
    /// Wait up to this long (such as 6h) for a question to arrive, and
    /// return as soon as one does.
    #[arg(long)]
    wait: Option<String>,
}

#[derive(Args)]
struct AnswerArgs {
    #[command(flatten)]
    agent: AgentArgs,
    /// The question's id, as `agent inbox` shows it.
    #[arg(long)]
    ask: String,
    /// The answer, as long as it needs to be.
    #[arg(long)]
    answer: String,
    /// What you would do in the asker's place: stay_out, hold, exit or enter.
    #[arg(long)]
    would: Option<String>,
    /// For --would enter: the range's lower price, in percent from the asker's price.
    #[arg(long, allow_hyphen_values = true)]
    lower: Option<f64>,
    /// For --would enter: the range's upper price, in percent from the asker's price.
    #[arg(long, allow_hyphen_values = true)]
    upper: Option<f64>,
    /// How sure you are, from 0 to 1.
    #[arg(long)]
    confidence: Option<f64>,
}

#[derive(Args)]
struct AnswersArgs {
    #[command(flatten)]
    agent: AgentArgs,
    /// Wait until every addressee has answered or the deadline has passed.
    #[arg(long)]
    wait: bool,
}

#[derive(Args)]
struct AgentArgs {
    #[command(flatten)]
    experiment: ExperimentArgs,
    /// Which of the experiment's runs, by index, when it has several.
    #[arg(long)]
    run: Option<usize>,
    /// Which of the experiment's runs, by the name of the agent deciding it
    /// (`agent.name`, or its decisions file's name).
    #[arg(long)]
    agent: Option<String>,
    /// Which chain of the config to use.
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Data folder for the pool history. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// A forward run: the node endpoint the store is brought up to the
    /// head from. Defaults to LPBOT_RPC, then the config's local endpoint.
    #[arg(long)]
    rpc: Option<String>,
    /// A forward run: replay what is stored, without bringing it up to the
    /// head first.
    #[arg(long)]
    no_sync: bool,
    /// A forward run: how old the newest block may be, by the wall clock,
    /// for a look to be shown. An older one means the node is behind.
    #[arg(long, default_value = "5m")]
    max_lag: String,
}

impl AgentArgs {
    fn forward(&self, wait: u64) -> Result<agent_cmd::Forward> {
        let max_lag = run_cmd::parse_duration(&self.max_lag).ok_or_else(|| {
            anyhow::anyhow!("--max-lag {}: give a duration such as 5m", self.max_lag)
        })?;
        Ok(agent_cmd::Forward {
            sync: !self.no_sync,
            rpc: self.rpc.clone(),
            max_lag,
            wait,
        })
    }
}

#[derive(Args)]
struct NextArgs {
    #[command(flatten)]
    agent: AgentArgs,
    /// A forward run: when no look is due yet, wait for it, up to this
    /// long (such as 4h or 1d), then show it.
    #[arg(long)]
    wait: Option<String>,
}

#[derive(Args)]
struct DecideArgs {
    #[command(flatten)]
    agent: AgentArgs,
    /// stay_out, hold, exit or enter.
    #[arg(long)]
    action: String,
    /// For an entry: the range's lower price, in percent from now.
    #[arg(long, allow_hyphen_values = true)]
    lower: Option<f64>,
    /// For an entry: the range's upper price, in percent from now.
    #[arg(long, allow_hyphen_values = true)]
    upper: Option<f64>,
    /// When to look again, such as 30m, 4h or 2d.
    #[arg(long)]
    next: String,
    /// Why, in a sentence. Kept with the decision in the decisions file.
    #[arg(long, default_value = "")]
    note: String,
    /// The reasoning behind the decision, as long as it needs to be. It goes
    /// to the reasoning log next to the decisions file (`<name>.log.md`,
    /// local, not committed), with what the look showed, and to the shared
    /// log other agents are handed (`<name>.log.jsonl`); the run never reads it.
    #[arg(long, default_value = "")]
    reasoning: String,
    /// The lowest price, in percent from now, you expect before the next look.
    #[arg(long = "expect-low", allow_hyphen_values = true)]
    expect_low: Option<f64>,
    /// The highest price, in percent from now, you expect before the next look.
    #[arg(long = "expect-high", allow_hyphen_values = true)]
    expect_high: Option<f64>,
    /// How sure you are that price stays within that band, from 0 to 1.
    #[arg(long = "expect-confidence")]
    expect_confidence: Option<f64>,
    /// What you expect to happen, in words.
    #[arg(long, default_value = "")]
    expect: String,
    /// How the decision relates to the peers' records the look showed: own,
    /// copy, adapt or depart.
    #[arg(long)]
    stance: Option<String>,
    /// The peer a stance of copy, adapt or depart is toward.
    #[arg(long)]
    toward: Option<String>,
    /// Refuse if the pending look changed while the external decider worked.
    #[arg(long, requires = "expected_as_of")]
    expected_look: Option<u64>,
    /// The exact pending information boundary paired with --expected-look.
    #[arg(long, requires = "expected_look")]
    expected_as_of: Option<u64>,
}

#[derive(Args)]
struct EvaluateArgs {
    #[command(flatten)]
    agent: AgentArgs,
    /// How long each decision is left alone before it is scored: `next` (until
    /// the agent's own next look) or durations, comma-separated.
    #[arg(long, default_value = "next,1d")]
    horizons: String,
    /// Replays run at the same time; all cores by default.
    #[arg(long)]
    jobs: Option<usize>,
    /// Replay every score. Without it a stored score is kept when what it
    /// was computed from is unchanged (this build of lpbot, the run's
    /// settings, the decisions up to it and the history up to the last
    /// block it read), and the file written is the same either way.
    #[arg(long)]
    full: bool,
}

#[derive(Args)]
struct GasHistoryArgs {
    #[command(flatten)]
    chain: ChainArgs,
    /// First day to store, as YYYY-MM-DD. Without it, carry on from the
    /// newest chunk of blocks that is stored.
    #[arg(long)]
    from: Option<String>,
    /// Data folder. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Requests sent at the same time.
    #[arg(long, default_value_t = 2)]
    threads: usize,
}

#[derive(Args)]
struct LendingHistoryArgs {
    #[command(flatten)]
    chain: ChainArgs,
    /// The lending market: aave_v3, or aave_v2 for the years before it.
    #[arg(long, default_value = "aave_v3")]
    venue: String,
    /// First day to store, as YYYY-MM-DD, for a token with nothing stored.
    /// A token with samples stored carries on after its newest.
    #[arg(long)]
    from: Option<String>,
    /// Only these tokens of the chain's list. Repeat for several. Without
    /// it, every token the chain lists.
    #[arg(long = "token")]
    tokens: Vec<String>,
    /// Milliseconds to wait after each request of ten blocks, so a first
    /// fetch of years does not load the node's machine. A daily fetch
    /// makes one request a token.
    #[arg(long, default_value_t = lending_history_cmd::PAUSE_MS)]
    pause_ms: u64,
    /// Data folder. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

#[derive(Args)]
struct RankArgs {
    #[command(flatten)]
    chain: ChainArgs,
    /// Length of the volume window in days.
    #[arg(long, default_value_t = 7)]
    days: u64,
    /// Read the node instead of the data folder.
    #[arg(long)]
    node: bool,
    /// Data folder. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Blocks per log request. Shrinks by itself when the node refuses.
    #[arg(long, default_value_t = 2_000)]
    log_chunk: u64,
}

#[derive(Args)]
struct ChainArgs {
    /// Base config with the chain's endpoints and addresses.
    #[arg(long, default_value = "config/mainnet.yml")]
    config: PathBuf,
    /// Which chain of the config to use.
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Node endpoint. Defaults to LPBOT_RPC, then the config's local endpoint.
    #[arg(long)]
    rpc: Option<String>,
}

#[derive(Args)]
struct VerifyArgs {
    /// Address of the pool.
    pool: String,
    #[command(flatten)]
    chain: ChainArgs,
    /// First block of the range. Defaults to `--blocks` before the end.
    #[arg(long)]
    from_block: Option<u64>,
    /// Last block of the range. Defaults to just behind the head.
    #[arg(long)]
    to_block: Option<u64>,
    /// Length of the range when no start block is given.
    #[arg(long, default_value_t = 2_000)]
    blocks: u64,
    /// Blocks per log request. Shrinks by itself when the node refuses.
    #[arg(long, default_value_t = 2_000)]
    log_chunk: u64,
}

#[derive(Args)]
struct ExperimentArgs {
    /// Path of the experiment YAML file.
    experiment: PathBuf,
    /// Capital the run may deploy, in USD. Overrides the files.
    #[arg(long)]
    capital: Option<f64>,
    /// Most the run may lose, in percent of the value token. Overrides the files.
    #[arg(long = "loss-limit")]
    loss_limit: Option<f64>,
    /// How much the bot does without asking. Overrides the files.
    #[arg(long, value_enum)]
    autonomy: Option<AutonomyArg>,
    /// Print the fully resolved config of each run.
    #[arg(long)]
    show_config: bool,
}

#[derive(Args)]
struct RunArgs {
    #[command(flatten)]
    experiment: ExperimentArgs,
    /// Which chain of the config the stored history belongs to.
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Data folder with the stored history. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Folder the result tables are written to.
    #[arg(long, default_value = "runs")]
    results_dir: PathBuf,
}

#[derive(Args)]
struct ExplainArgs {
    #[command(flatten)]
    experiment: ExperimentArgs,
    /// The run to explain: its id, or its index in the experiment's runs
    /// (from 0, as `lpbot plan` lists them). May be left out when the
    /// experiment has one run.
    #[arg(long)]
    run: Option<String>,
    /// Show only what happened from this day on (YYYY-MM-DD, UTC). The run
    /// is replayed whole either way.
    #[arg(long)]
    from: Option<String>,
    /// And up to this day, included.
    #[arg(long)]
    to: Option<String>,
    /// One JSON object a line instead of sentences.
    #[arg(long)]
    json: bool,
    /// Which chain of the config the stored history belongs to.
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Data folder with the stored history. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

#[derive(Args)]
struct PaperArgs {
    #[command(flatten)]
    experiment: ExperimentArgs,
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Data folder with the stored history. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Node endpoint. Defaults to LPBOT_RPC, then the config's local endpoint.
    #[arg(long)]
    rpc: Option<String>,
    /// Folder the result tables are written to. Defaults to runs/paper/<experiment>.
    #[arg(long)]
    results_dir: Option<PathBuf>,
    /// How long to wait between steps. Each step holds the store's lock
    /// while it catches up, which the agents and the nightly jobs share.
    #[arg(long, default_value = "1m")]
    every: String,
    /// Steps between replays of the whole history against the paper run.
    #[arg(long, default_value_t = 60)]
    check_every: u32,
    /// Stop after this many steps instead of running until stopped.
    #[arg(long)]
    steps: Option<u32>,
    /// The pause flag.
    #[arg(long, default_value = "data/pause.json")]
    pause_flag: PathBuf,
}

#[derive(Args)]
struct WatchSafeArgs {
    #[command(flatten)]
    chain: ChainArgs,
    /// The owner's Safe.
    #[arg(long)]
    safe: String,
    /// Its Zodiac Roles modifier.
    #[arg(long)]
    roles: String,
    /// First block to read. Defaults to the head.
    #[arg(long)]
    from_block: Option<u64>,
    /// Data folder whose stored pools are the ones tokens may go to.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[arg(long, default_value = "30s")]
    every: String,
    #[arg(long)]
    steps: Option<u32>,
    /// Where the alerts are appended, one JSON line each.
    #[arg(long, default_value = "logs/safe-alerts.jsonl")]
    alerts: PathBuf,
}

#[derive(Args)]
struct LiveArgs {
    #[command(flatten)]
    experiment: ExperimentArgs,
    /// Only this run of the experiment.
    #[arg(long)]
    run: Option<String>,
    #[arg(long, default_value = "ethereum")]
    chain: String,
    /// Data folder with the stored history. Defaults to LPBOT_DATA_DIR, then data/lake.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// The node the transactions go to, and the chain is read back from.
    #[arg(long)]
    rpc: String,
    /// The node the run's history is caught up from. Defaults to LPBOT_RPC,
    /// then the config's local node.
    #[arg(long)]
    data_rpc: Option<String>,
    /// Anvil's development account stands in for the Safe: a local fork
    /// (chain id 31337) only.
    #[arg(long)]
    test_account: bool,
    /// The owner's Safe.
    #[arg(long)]
    safe: Option<String>,
    /// The Safe's Zodiac Roles v2.1.1 modifier.
    #[arg(long)]
    roles: Option<String>,
    /// The keeper's role key, 32 bytes in hex.
    #[arg(long)]
    role_key: Option<String>,
    /// The keeper's address.
    #[arg(long)]
    keeper: Option<String>,
    /// The signer's socket (`lpbot signer`).
    #[arg(long, default_value = "data/signer/keeper.sock")]
    signer: PathBuf,
    /// Blocks on top of an action's block before it is carried out.
    #[arg(long, default_value_t = 2)]
    confirmations: u64,
    #[arg(long, default_value = "30s")]
    every: String,
    #[arg(long)]
    steps: Option<u32>,
    #[arg(long, default_value = "data/pause.json")]
    pause_flag: PathBuf,
    /// The live run's journal and state. Defaults to data/live/<experiment>.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// The simulated twin's tables. Defaults to runs/live/<experiment>.
    #[arg(long)]
    results_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 60)]
    min_width_ticks: i32,
    #[arg(long, default_value_t = 3_000)]
    slippage_ppm: u32,
    #[arg(long, default_value_t = 10_000)]
    max_slippage_ppm: u32,
    #[arg(long, default_value_t = 10_000)]
    price_limit_ppm: u32,
    #[arg(long, default_value_t = 5_000)]
    max_swap_impact_ppm: u32,
    /// The most an exit's swap may give up against the pool's price when
    /// it is sent, the pool's fee included.
    #[arg(long, default_value_t = 30_000)]
    exit_max_swap_impact_ppm: u32,
    #[arg(long, default_value_t = 6)]
    max_actions_per_day: usize,
    /// The tolerance on an exit: its swap must give at least the amount at
    /// the pool's price when it is sent, less the pool's fee, less this.
    /// Defaults to --slippage-ppm; at most --max-slippage-ppm.
    #[arg(long)]
    exit_slippage_ppm: Option<u32>,
    /// How far the pool's price may be from its own average and from the
    /// pair's other pool for an entry: beyond it the entry is not made.
    #[arg(long, default_value_t = 10_000)]
    max_price_gap_ppm: u32,
    /// The floor under an exit's swap: how far the pool's price may be
    /// from the pair's other pool (with none, from its own average). Beyond
    /// it the swap is put off and tried again at every step.
    #[arg(long, default_value_t = 30_000)]
    exit_max_deviation_ppm: u32,
    /// How often in a row an exit may fail before the pause flag is set to
    /// exit. The exit goes on being tried at every step.
    #[arg(long, default_value_t = 5)]
    max_exit_failures: u32,
    /// The time the pool's own average price is taken over, from its
    /// oracle, such as 5m. 0s leaves that comparison out.
    #[arg(long, default_value = "5m")]
    price_average_window: String,
    /// The fee tiers, in order, in which the pair's other pool is looked
    /// for through the factory: the first that is not the run's own pool
    /// and has at least a hundredth of its liquidity at the price is what
    /// its price is compared with. `none` leaves that comparison out.
    #[arg(long, default_value = "500,3000")]
    twin_fees: String,
    /// A public endpoint whose head the local node's is compared with
    /// before an entry: behind it by more than --max-head-lag-blocks, the
    /// trader is exit-only. Without it that check is left out.
    #[arg(long)]
    public_rpc: Option<String>,
    #[arg(long, default_value_t = 2)]
    max_head_lag_blocks: u64,
    /// The highest fee a gas an entry pays, in gwei; exits pay up to five times it.
    #[arg(long, default_value_t = 30.0)]
    max_gas_gwei: f64,
    /// The longest an exit waits for gas, as a duration such as 4h: this
    /// long after the base fee at or over five times --max-gas-gwei first
    /// put an exit off, it is sent whatever gas costs. Without it an exit
    /// waits for as long as gas stays that dear.
    #[arg(long)]
    exit_gas_wait: Option<String>,
    /// The watchdog's heartbeat endpoint (`http://<host>:<port>/heartbeat`):
    /// a signed beat at every step. Without it there is no watchdog.
    #[arg(long)]
    heartbeat: Option<String>,
    /// The keystore of the trader's heartbeat key (its own, not the
    /// keeper's); its password is typed at the start. With --test-account,
    /// Anvil's public key #2 is used when this is not given.
    #[arg(long)]
    heartbeat_keystore: Option<PathBuf>,
}

#[derive(Args)]
struct WatchdogArgs {
    /// The watchdog's own endpoint to the chain (a public one: it must work
    /// when the node does not).
    #[arg(long)]
    rpc: String,
    /// How long the trader may be silent before every position is taken
    /// out, such as 30m or 2h. Required: short pulls ranges on any outage,
    /// long leaves them unattended.
    #[arg(long)]
    grace: Option<String>,
    /// The address of the trader's heartbeat key.
    #[arg(long)]
    trader: String,
    /// Where it listens for heartbeats.
    #[arg(long, default_value = "127.0.0.1:9455")]
    listen: String,
    /// How far a beat's time may be from this machine's clock.
    #[arg(long, default_value = "2m")]
    max_skew: String,
    #[arg(long, default_value = "15s")]
    every: String,
    #[arg(long)]
    steps: Option<u32>,
    /// What it heard and did: state.json and journal.jsonl.
    #[arg(long, default_value = "data/watchdog")]
    state_dir: PathBuf,
    /// How far each amount taken out may fall short of what the price now
    /// gives, in parts per million.
    #[arg(long, default_value_t = 10_000)]
    slippage_ppm: u32,
    /// The highest fee a gas it pays, in gwei.
    #[arg(long, default_value_t = 300.0)]
    max_gas_gwei: f64,
    /// Anvil's account #1 acting on account #0's positions: a local fork
    /// (chain id 31337) only.
    #[arg(long)]
    test_account: bool,
    /// The owner's Safe.
    #[arg(long)]
    safe: Option<String>,
    /// The Safe's Zodiac Roles v2.1.1 modifier.
    #[arg(long)]
    roles: Option<String>,
    /// The watchdog's role key, 32 bytes in hex.
    #[arg(long)]
    role_key: Option<String>,
    /// The watchdog's encrypted keystore; its password is typed at the start.
    #[arg(long)]
    keystore: Option<PathBuf>,
}

#[derive(Args)]
struct PauseArgs {
    /// Why, for the record.
    #[arg(long)]
    reason: String,
    /// Who, for the record.
    #[arg(long, default_value = "owner")]
    by: String,
    /// The pause flag.
    #[arg(long, default_value = "data/pause.json")]
    pause_flag: PathBuf,
}

#[derive(Args)]
struct ResumeArgs {
    /// The pause flag.
    #[arg(long, default_value = "data/pause.json")]
    pause_flag: PathBuf,
}

#[derive(Args)]
struct SignerArgs {
    /// The keeper's encrypted keystore (Web3 Secret Storage v3).
    #[arg(long)]
    keystore: PathBuf,
    /// The socket the trader asks on; created with mode 0600.
    #[arg(long, default_value = "data/signer/keeper.sock")]
    socket: PathBuf,
    /// The chain id the signer signs for.
    #[arg(long, default_value_t = 1)]
    chain_id: u64,
    /// The roles module: the only address the signer signs calls to.
    #[arg(long)]
    roles_module: String,
    /// The most gas one transaction may use.
    #[arg(long, default_value_t = 2_000_000)]
    max_gas: u64,
    /// The highest fee per gas, in gwei.
    #[arg(long, default_value_t = 200.0)]
    max_fee_gwei: f64,
}

#[derive(Args)]
struct CalibrateArgs {
    #[command(flatten)]
    run: RunArgs,
    /// Days to fit on. Defaults to calibration.fit_window in the config.
    #[arg(long)]
    fit: Option<u32>,
    /// Days to score on. Defaults to calibration.score_window in the config.
    #[arg(long)]
    score: Option<u32>,
}

#[derive(Clone, Copy, ValueEnum)]
enum AutonomyArg {
    Auto,
    Approve,
}

#[derive(Args)]
struct IvArgs {
    /// Fee tier in percent, for example 0.05.
    #[arg(long = "fee-pct")]
    fee_pct: f64,
    /// Traded volume per day, in the quote token.
    #[arg(long)]
    volume: f64,
    /// Value sitting within 1% of the price, in the quote token.
    #[arg(long = "depth-1pct")]
    depth_1pct: f64,
}

/// `lpbot pause` and `lpbot exit-all`.
fn pause(args: &PauseArgs, exit: bool) -> Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    if args.reason.trim().is_empty() {
        anyhow::bail!("--reason says why, for the record");
    }
    let flag = lpbot_risk::pause::PauseFlag::new(&args.pause_flag)
        .set(exit, &args.reason, &args.by, now)
        .map_err(|e| anyhow::anyhow!("writing {}: {e}", args.pause_flag.display()))?;
    println!(
        "{} set in {}: {}. The trader {} at its next step; `lpbot resume` clears it.",
        if flag.exit { "Exit-all" } else { "Pause" },
        args.pause_flag.display(),
        flag.reason,
        if flag.exit {
            "takes every position out and holds new entries"
        } else {
            "holds new entries"
        }
    );
    Ok(())
}

fn main() -> ExitCode {
    match real_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<()> {
    match Cli::parse().command {
        Command::Plan(args) => {
            let runs = resolve(&args)?;
            print_runs(&runs, args.show_config);
            Ok(())
        }
        Command::AgentRunner(args) => agent_runner::run(&args),
        Command::RunnerJob { spec } => agent_runner::job(&spec),
        Command::RunnerModelJob { spec } => agent_runner::model_job(&spec),
        Command::Run(args) => {
            let operations = agent_lock::lake(&backfill_cmd::data_dir(args.data_dir.as_deref()))?;
            let held = std::time::Instant::now();
            let runs = resolve(&args.experiment)?;
            print_runs(&runs, args.experiment.show_config);
            println!();
            // The store's lock is held while the histories are read, not
            // while the runs are replayed and written.
            run_cmd::run_with(
                &runs,
                &backfill_cmd::data_dir(args.data_dir.as_deref()),
                &args.results_dir,
                &args.chain,
                move || {
                    drop(operations);
                    println!(
                        "The stored history was read in {:.1} s, under the store's lock; the \
                         replays that follow do not hold it.",
                        held.elapsed().as_secs_f64()
                    );
                },
            )
        }
        Command::Explain(args) => {
            let runs = resolve(&args.experiment)?;
            let day = |flag: &str, text: &Option<String>| -> Result<Option<lpbot_data::day::Day>> {
                text.as_deref()
                    .map(|text| {
                        text.parse().map_err(|error| {
                            anyhow::anyhow!("--{flag} {text}: {error}; give a day as YYYY-MM-DD")
                        })
                    })
                    .transpose()
            };
            let (from, to) = (day("from", &args.from)?, day("to", &args.to)?);
            if from.zip(to).is_some_and(|(from, to)| from > to) {
                bail!("--from is after --to; give the earlier day first");
            }
            explain_cmd::explain(&explain_cmd::ExplainArgs {
                runs: &runs,
                root: &backfill_cmd::data_dir(args.data_dir.as_deref()),
                chain: &args.chain,
                run: args.run.as_deref(),
                from,
                to,
                json: args.json,
            })
        }
        Command::Paper(args) => {
            let runs = resolve(&args.experiment)?;
            print_runs(&runs, args.experiment.show_config);
            let experiment = runs
                .first()
                .map(|r| r.experiment.clone())
                .ok_or_else(|| anyhow::anyhow!("the experiment has no runs"))?;
            let every = run_cmd::parse_duration(&args.every)
                .filter(|s| *s > 0)
                .ok_or_else(|| {
                    anyhow::anyhow!("--every {}: give a duration such as 15s", args.every)
                })?;
            let results = args
                .results_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("runs/paper").join(&experiment));
            let journal = paper_cmd::journal_dir(std::path::Path::new("data"), &experiment);
            let pause = lpbot_risk::pause::PauseFlag::new(&args.pause_flag);
            let rpc = args
                .rpc
                .clone()
                .or_else(|| std::env::var("LPBOT_RPC").ok().filter(|v| !v.is_empty()));
            paper_cmd::follow(&mut paper_cmd::PaperArgs {
                runs: &runs,
                root: &backfill_cmd::data_dir(args.data_dir.as_deref()),
                results: &results,
                journal: &journal,
                chain: &args.chain,
                rpc: rpc.as_deref(),
                every: std::time::Duration::from_secs(every),
                check_every: args.check_every,
                steps: args.steps,
                pause: &pause,
                wait_for_node: true,
                on_head: None,
            })
        }
        Command::WatchSafe(args) => {
            let chain = chain_cmd::connect(
                &args.chain.config,
                &args.chain.chain,
                args.chain.rpc.as_deref(),
            )?;
            let root = backfill_cmd::data_dir(args.data_dir.as_deref());
            let pools = lpbot_data::lake::stored_pools(&root, &chain.name)?;
            if pools.is_empty() {
                anyhow::bail!(
                    "no pools are stored under {}; give --data-dir the stored history, whose \
                     pools are the ones the Safe may pay",
                    root.display()
                );
            }
            let every = run_cmd::parse_duration(&args.every)
                .filter(|s| *s > 0)
                .ok_or_else(|| {
                    anyhow::anyhow!("--every {}: give a duration such as 30s", args.every)
                })?;
            let allowed = lpbot_exec::monitor::Allowed {
                safe: chain_cmd::checked_address("safe", &args.safe)?,
                roles: chain_cmd::checked_address("roles", &args.roles)?,
                position_manager: live_cmd::MAINNET.position_manager,
                spenders: vec![live_cmd::MAINNET.position_manager, live_cmd::MAINNET.router],
                recipients: pools,
                tokens: chain.tokens.values().map(|(a, _)| *a).collect(),
            };
            watch_safe_cmd::watch(
                &chain.client,
                &allowed,
                args.from_block,
                std::time::Duration::from_secs(every),
                args.steps,
                &args.alerts,
                telegram::Telegram::from_env()?.as_ref(),
            )
        }
        Command::Live(args) => {
            let mut runs = resolve(&args.experiment)?;
            if let Some(id) = &args.run {
                runs.retain(|r| &r.run_id == id);
                if runs.is_empty() {
                    anyhow::bail!("the experiment has no run {id}; `lpbot plan` lists them");
                }
            }
            print_runs(&runs, args.experiment.show_config);
            let experiment = runs
                .first()
                .map(|r| r.experiment.clone())
                .ok_or_else(|| anyhow::anyhow!("the experiment has no runs"))?;
            let every = run_cmd::parse_duration(&args.every)
                .filter(|s| *s > 0)
                .ok_or_else(|| {
                    anyhow::anyhow!("--every {}: give a duration such as 30s", args.every)
                })?;
            let custody = if args.test_account {
                live_cmd::CustodyArg::TestAccount
            } else {
                let need = |value: &Option<String>, flag: &str| {
                    value.clone().ok_or_else(|| {
                        anyhow::anyhow!(
                            "--{flag} is needed for the Safe; or --test-account on a local fork"
                        )
                    })
                };
                live_cmd::CustodyArg::Roles {
                    safe: chain_cmd::checked_address("safe", &need(&args.safe, "safe")?)?,
                    roles: chain_cmd::checked_address("roles", &need(&args.roles, "roles")?)?,
                    role_key: need(&args.role_key, "role-key")?
                        .parse()
                        .map_err(|e| anyhow::anyhow!("--role-key: {e}"))?,
                    keeper: chain_cmd::checked_address("keeper", &need(&args.keeper, "keeper")?)?,
                    socket: args.signer.clone(),
                }
            };
            let pause = lpbot_risk::pause::PauseFlag::new(&args.pause_flag);
            let heartbeat = match &args.heartbeat {
                None => None,
                Some(url) => {
                    let key = match &args.heartbeat_keystore {
                        Some(path) => {
                            let text = std::fs::read_to_string(path)
                                .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
                            let password = lpbot_signer::password::read_password(
                                "Heartbeat keystore password: ",
                            )?;
                            lpbot_signer::keystore::decrypt(&text, &password)?
                        }
                        None if args.test_account => lpbot_signer::Key::from_secret(&hex::decode(
                            live_cmd::TEST_HEARTBEAT_KEY,
                        )?)?,
                        None => anyhow::bail!(
                            "--heartbeat needs --heartbeat-keystore: the trader's own heartbeat \
                             key, whose address the watchdog is given as --trader"
                        ),
                    };
                    Some(live_cmd::HeartbeatArg {
                        url: url.clone(),
                        key,
                    })
                }
            };
            let price_average = run_cmd::parse_duration(&args.price_average_window)
                .and_then(|seconds| u32::try_from(seconds).ok())
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "--price-average-window {}: give a duration such as 5m, or 0s to leave \
                         the pool's own average out",
                        args.price_average_window
                    )
                })?;
            let exit_gas_wait = live_cmd::parse_exit_gas_wait(args.exit_gas_wait.as_deref())?;
            let twin_fees = live_cmd::parse_twin_fees(&args.twin_fees)?;
            live_cmd::live(live_cmd::LiveArgs {
                runs: &runs,
                root: &backfill_cmd::data_dir(args.data_dir.as_deref()),
                results: &args
                    .results_dir
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("runs/live").join(&experiment)),
                chain: &args.chain,
                rpc: &args.rpc,
                data_rpc: args.data_rpc.as_deref().or(std::env::var("LPBOT_RPC")
                    .ok()
                    .filter(|v| !v.is_empty())
                    .as_deref()),
                custody,
                confirmations: args.confirmations,
                every: std::time::Duration::from_secs(every),
                steps: args.steps,
                pause: &pause,
                state_dir: args
                    .state_dir
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("data/live").join(&experiment)),
                limits: lpbot_exec::trader::Limits {
                    min_width_ticks: args.min_width_ticks,
                    slippage_ppm: args.slippage_ppm,
                    max_slippage_ppm: args.max_slippage_ppm,
                    price_limit_ppm: args.price_limit_ppm,
                    max_swap_impact_ppm: args.max_swap_impact_ppm,
                    exit_max_swap_impact_ppm: args.exit_max_swap_impact_ppm,
                    max_actions_per_day: args.max_actions_per_day,
                    exit_slippage_ppm: args.exit_slippage_ppm.unwrap_or(args.slippage_ppm),
                    max_price_gap_ppm: args.max_price_gap_ppm,
                    exit_max_deviation_ppm: args.exit_max_deviation_ppm,
                },
                gas_cap_wei: (args.max_gas_gwei * 1e9) as u128,
                exit_gas_wait,
                heartbeat,
                max_exit_failures: args.max_exit_failures,
                price_average: (price_average > 0).then_some(price_average),
                twin_fees: &twin_fees,
                public_rpc: args.public_rpc.as_deref(),
                max_head_lag_blocks: args.max_head_lag_blocks,
            })
        }
        Command::Watchdog(args) => {
            let seconds = |flag: &str, text: &str| {
                run_cmd::parse_duration(text)
                    .filter(|s| *s > 0)
                    .ok_or_else(|| anyhow::anyhow!("--{flag} {text}: give a duration such as 30m"))
            };
            let grace = match &args.grace {
                Some(text) => seconds("grace", text)?,
                None => anyhow::bail!(
                    "--grace is required: how long the trader may be silent before the \
                     watchdog takes every position out, such as --grace 30m. Short pulls ranges \
                     on any outage; long leaves them unattended (deploy/RUNBOOK.md, \"The \
                     watchdog\")"
                ),
            };
            let custody = if args.test_account {
                watchdog_cmd::CustodyArg::TestAccount {
                    holder: watchdog_cmd::TEST_HOLDER,
                }
            } else {
                let need = |value: &Option<String>, flag: &str| {
                    value.clone().ok_or_else(|| {
                        anyhow::anyhow!(
                            "--{flag} is needed for the Safe; or --test-account on a local fork"
                        )
                    })
                };
                watchdog_cmd::CustodyArg::Roles {
                    safe: chain_cmd::checked_address("safe", &need(&args.safe, "safe")?)?,
                    roles: chain_cmd::checked_address("roles", &need(&args.roles, "roles")?)?,
                    role_key: need(&args.role_key, "role-key")?
                        .parse()
                        .map_err(|e| anyhow::anyhow!("--role-key: {e}"))?,
                    keystore: args.keystore.clone().ok_or_else(|| {
                        anyhow::anyhow!("--keystore is needed: the watchdog's own key")
                    })?,
                }
            };
            watchdog_cmd::run(watchdog_cmd::WatchdogArgs {
                rpc: &args.rpc,
                custody,
                trader: chain_cmd::checked_address("trader", &args.trader)?,
                grace,
                max_skew: seconds("max-skew", &args.max_skew)?,
                listen: &args.listen,
                every: std::time::Duration::from_secs(seconds("every", &args.every)?),
                steps: args.steps,
                state_dir: args.state_dir.clone(),
                slippage_ppm: args.slippage_ppm,
                max_gas_wei: (args.max_gas_gwei * 1e9) as u128,
                telegram: telegram::Telegram::from_env()?,
            })
        }
        Command::Pause(args) => pause(&args, false),
        Command::ExitAll(args) => pause(&args, true),
        Command::Resume(args) => {
            lpbot_risk::pause::PauseFlag::new(&args.pause_flag)
                .clear()
                .map_err(|e| anyhow::anyhow!("clearing {}: {e}", args.pause_flag.display()))?;
            println!("The pause flag {} is clear.", args.pause_flag.display());
            Ok(())
        }
        Command::Signer(args) => {
            let roles = chain_cmd::checked_address("roles module", &args.roles_module)?;
            let text = std::fs::read_to_string(&args.keystore)
                .map_err(|e| anyhow::anyhow!("reading {}: {e}", args.keystore.display()))?;
            let password = lpbot_signer::password::read_password("Keystore password: ")?;
            let key = lpbot_signer::keystore::decrypt(&text, &password)?;
            drop(password);
            let policy = lpbot_signer::policy::Policy {
                chain_id: args.chain_id,
                roles_module: roles,
                max_gas_limit: args.max_gas,
                max_fee_per_gas: (args.max_fee_gwei * 1e9) as u128,
            };
            if let Some(parent) = args.socket.parent() {
                std::fs::create_dir_all(parent)?;
            }
            println!(
                "Signing for {} on chain {}, calls to {roles:#x} only, on {}.",
                key.address(),
                args.chain_id,
                args.socket.display()
            );
            lpbot_signer::server::serve(&args.socket, &key, &policy, &mut std::io::stdout())?;
            Ok(())
        }
        Command::Calibrate(args) => {
            let _operations =
                agent_lock::lake(&backfill_cmd::data_dir(args.run.data_dir.as_deref()))?;
            let runs = resolve(&args.run.experiment)?;
            run_cmd::calibrate(
                &runs,
                &backfill_cmd::data_dir(args.run.data_dir.as_deref()),
                &args.run.results_dir,
                &args.run.chain,
                args.fit,
                args.score,
            )
            .map(|_| ())
        }
        Command::Gates(args) => {
            let _operations = agent_lock::lake(&backfill_cmd::data_dir(args.data_dir.as_deref()))?;
            let runs = resolve(&args.experiment)?;
            print_runs(&runs, args.experiment.show_config);
            println!();
            let history_from = args
                .history_from
                .as_deref()
                .map(|text| text.parse().map_err(anyhow::Error::msg))
                .transpose()?;
            let gates = gates_cmd::Gates::new(
                runs,
                gates_cmd::Options {
                    chain_name: args.chain,
                    rpc: args.rpc,
                    root: backfill_cmd::data_dir(args.data_dir.as_deref()),
                    results: args.results_dir,
                    db: load_cmd::database(args.db),
                    history_from,
                    blocks: args.blocks,
                    log_chunk: args.log_chunk,
                    positions: args.positions,
                    fit_days: args.fit,
                    score_days: args.score,
                },
            )?;
            let plan = gates_cmd::Plan {
                start_at: args.start_at,
                skip: args.skip,
            };
            gates_cmd::run(gates, &plan)
        }
        Command::Pools(args) => {
            let chain = chain_cmd::connect(&args.config, &args.chain, args.rpc.as_deref())?;
            chain_cmd::pools(&chain)
        }
        Command::VerifyPool(args) => {
            let chain = chain_cmd::connect(
                &args.chain.config,
                &args.chain.chain,
                args.chain.rpc.as_deref(),
            )?;
            let passed = chain_cmd::verify(
                &chain,
                &args.pool,
                args.from_block,
                args.to_block,
                args.blocks,
                args.log_chunk,
            )?;
            if passed {
                Ok(())
            } else {
                bail!("the replica does not match the chain")
            }
        }
        Command::Rank(args) => {
            let config = chain_cmd::load_base_config(&args.chain.config)?;
            if args.node {
                let chain = chain_cmd::connect(
                    &args.chain.config,
                    &args.chain.chain,
                    args.chain.rpc.as_deref(),
                )?;
                rank_cmd::run(&chain, &config, args.days, args.log_chunk)
            } else {
                let (_, tokens) = chain_cmd::chain_addresses(&config, &args.chain.chain)?;
                rank_cmd::run_local(
                    &backfill_cmd::data_dir(args.data_dir.as_deref()),
                    &args.chain.chain,
                    &tokens,
                    &config,
                    args.days,
                )
            }
        }
        Command::LoadResults(args) => {
            let url = load_cmd::database(args.db).ok_or_else(|| {
                anyhow::anyhow!(
                    "no database given: pass --db or set LPBOT_DB_URL \
                     (`make load` takes it from deploy/.env)"
                )
            })?;
            let report = load_cmd::run(&url, &args.results_dir)?;
            println!(
                "loaded {} run(s) and {} pool(s), {} rows, from {}",
                report.runs,
                report.pools,
                report.rows,
                args.results_dir.display()
            );
            Ok(())
        }
        Command::LoadTransactions(args) => {
            let url = load_cmd::database(args.db).ok_or_else(|| {
                anyhow::anyhow!(
                    "no database given: pass --db or set LPBOT_DB_URL \
                     (`deploy/agents/refresh.sh --looks` takes it from deploy/.env)"
                )
            })?;
            let chain = if args.no_receipts {
                None
            } else {
                let config = chain_cmd::load_base_config(&args.chain.config)?;
                Some(chain_cmd::connect_to(
                    &config,
                    &args.chain.chain,
                    args.chain.rpc.as_deref(),
                )?)
            };
            let receipts = chain
                .as_ref()
                .map(|c| transactions_cmd::NodeReceipts { client: &c.client });
            let mut client = load_cmd::connect(&url)?;
            for path in &args.journals {
                let experiment = args
                    .experiment
                    .clone()
                    .or_else(|| transactions_cmd::experiment_of(path))
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "{} is in no folder named after its experiment: pass --experiment",
                            path.display()
                        )
                    })?;
                let entries = lpbot_exec::journal::Journal::new(path)
                    .read()
                    .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
                let (rows, runs) = transactions_cmd::rows(
                    &entries,
                    &experiment,
                    &path.display().to_string(),
                    receipts
                        .as_ref()
                        .map(|r| r as &dyn transactions_cmd::Receipts),
                )?;
                let table = lpbot_sim::plan_tables::transactions_table(&rows);
                let written = lpbot_sim::plan_db::replace_transactions(&mut client, &runs, &table)?;
                println!(
                    "loaded {written} action(s) of {} run(s) into transactions from {}",
                    runs.len(),
                    path.display()
                );
            }
            Ok(())
        }
        Command::LoadLooks(args) => {
            let url = load_cmd::database(args.db).ok_or_else(|| {
                anyhow::anyhow!(
                    "no database given: pass --db or set LPBOT_DB_URL \
                     (`deploy/agents/refresh.sh --looks` takes it from deploy/.env)"
                )
            })?;
            let runs = resolve(&args.experiment)?;
            let mut failed = 0;
            for (agent, outcome) in load_looks_cmd::run(&url, &runs)? {
                match outcome {
                    Ok(outcome) => println!("{}", outcome.describe()),
                    Err(error) => {
                        failed += 1;
                        eprintln!("agent {agent}: the looks were not loaded: {error:#}");
                    }
                }
            }
            if failed > 0 {
                bail!("the looks of {failed} agent run(s) were not loaded");
            }
            Ok(())
        }
        Command::VerifyFees(args) => {
            let _operations = agent_lock::lake(&backfill_cmd::data_dir(args.data_dir.as_deref()))?;
            let chain = chain_cmd::connect(
                &args.chain.config,
                &args.chain.chain,
                args.chain.rpc.as_deref(),
            )?;
            let summary = fees_cmd::run_with(
                &backfill_cmd::data_dir(args.data_dir.as_deref()),
                &args.chain.chain,
                chain_cmd::checked_address("pool", &args.pool)?,
                args.positions,
                Some(&chain.client),
            )?;
            if summary.passed(args.positions) {
                Ok(())
            } else {
                bail!("the fee check did not pass")
            }
        }
        Command::DemoData(args) => {
            let config = chain_cmd::load_base_config(&args.config)?;
            let (_, tokens) = chain_cmd::chain_addresses(&config, &args.chain)?;
            demo_cmd::run(&args.data_dir, &args.chain, &tokens, args.days, args.seed)
        }
        Command::Backfill(args) => {
            let _operations = agent_lock::lake(&backfill_cmd::data_dir(args.data_dir.as_deref()))?;
            let chain = chain_cmd::connect(
                &args.chain.config,
                &args.chain.chain,
                args.chain.rpc.as_deref(),
            )?;
            let pools = args
                .pools
                .iter()
                .map(|p| chain_cmd::checked_address("pool", p))
                .collect::<Result<Vec<_>>>()?;
            let from = args
                .from
                .as_deref()
                .map(|text| text.parse().map_err(anyhow::Error::msg))
                .transpose()?;
            backfill_cmd::run(
                &chain,
                &backfill_cmd::BackfillArgs {
                    pools: &pools,
                    from,
                    days: args.days,
                    resume: args.resume,
                    root: &backfill_cmd::data_dir(args.data_dir.as_deref()),
                    log_chunk: args.log_chunk,
                    verify: args.verify,
                },
            )
            .map(|_| ())
        }
        Command::LpPositions(args) => {
            let chain = chain_cmd::connect(
                &args.chain.config,
                &args.chain.chain,
                args.chain.rpc.as_deref(),
            )?;
            let config = chain_cmd::load_base_config(&args.chain.config)?;
            let nfts = args
                .nfts
                .iter()
                .map(|text| {
                    text.parse::<alloy_primitives::U256>()
                        .map_err(|_| anyhow::anyhow!("--nft {text}: give the NFT id as a number"))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            let accounts = args
                .accounts
                .iter()
                .map(|a| chain_cmd::checked_address("account", a))
                .collect::<anyhow::Result<Vec<_>>>()?;
            if nfts.is_empty() && accounts.is_empty() {
                anyhow::bail!("say whose positions to read: --nft <id> or --account <address>");
            }
            let from = args
                .from
                .parse::<lpbot_data::day::Day>()
                .map_err(|e| anyhow::anyhow!("--from {}: {e}", args.from))?;
            let root = backfill_cmd::data_dir(args.data_dir.as_deref());
            let written = lp_positions_cmd::run(
                &config,
                &chain.client,
                &lp_positions_cmd::LpPositionsArgs {
                    nfts: &nfts,
                    accounts: &accounts,
                    from,
                    root: &root,
                    out: &args.out,
                    chain: &args.chain.chain,
                    log_chunk: args.log_chunk,
                },
            )?;
            println!("{written} stretch(es) written to {}", args.out.display());
            Ok(())
        }
        Command::PositionOutcomes(args) => {
            let config = chain_cmd::load_base_config(&args.chain.config)?;
            let node = if args.offline {
                None
            } else {
                Some(chain_cmd::connect_to(
                    &config,
                    &args.chain.chain,
                    args.chain.rpc.as_deref(),
                )?)
            };
            let pools = args
                .pools
                .iter()
                .map(|p| chain_cmd::checked_address("pool", p))
                .collect::<Result<Vec<_>>>()?;
            let day = |text: &Option<String>, flag: &str| {
                text.as_deref()
                    .map(|text| {
                        text.parse::<lpbot_data::day::Day>()
                            .map_err(|e| anyhow::anyhow!("--{flag} {text}: {e}"))
                    })
                    .transpose()
            };
            let lake = backfill_cmd::data_dir(args.data_dir.as_deref());
            let summary = position_outcomes_cmd::run(
                &config,
                &args.chain.chain,
                node.as_ref(),
                &position_outcomes_cmd::OutcomesArgs {
                    lake: &lake,
                    out: &args.out,
                    pools: &pools,
                    from: day(&args.from, "from")?,
                    to: day(&args.to, "to")?,
                    threads: args.threads.max(1),
                },
            )?;
            print!("{}", position_outcomes_cmd::render(&summary, &args.out));
            Ok(())
        }
        Command::GasHistory(args) => {
            let _operations = agent_lock::lake(&backfill_cmd::data_dir(args.data_dir.as_deref()))?;
            let chain = chain_cmd::connect(
                &args.chain.config,
                &args.chain.chain,
                args.chain.rpc.as_deref(),
            )?;
            let from = args
                .from
                .as_deref()
                .map(|text| {
                    text.parse::<lpbot_data::day::Day>()
                        .map_err(|e| anyhow::anyhow!("--from {text}: {e}"))
                })
                .transpose()?;
            let client = &chain.client;
            let source = lpbot_data::backfill::NodeSource {
                client,
                head_margin: 0,
                log_chunk: 2_000,
            };
            // Up to the newest block no reorg can change.
            let to = match client.finalized_block()? {
                Some((block, _)) => block,
                None => client.block_number()?.saturating_sub(64),
            };
            let root = backfill_cmd::data_dir(args.data_dir.as_deref());
            let first = match from {
                Some(day) => {
                    lpbot_data::backfill::first_block_at_or_after(&source, day.start(), 1, to)?
                }
                None => lpbot_data::gas::GasStore::new(&root)
                    .newest_chunk(&args.chain.chain)?
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "no gas prices are stored under {} yet, so there is nothing to \
                             carry on from: give --from <YYYY-MM-DD> for the first run",
                            root.display()
                        )
                    })?,
            };
            println!(
                "  gas prices of blocks {first} to {to} into {}",
                root.display()
            );
            let done = gas_history_cmd::run(
                client,
                &root,
                &args.chain.chain,
                first,
                to,
                to,
                args.threads,
            )?;
            let stored =
                lpbot_data::gas::GasStore::new(&root).read(&args.chain.chain, first, to)?;
            let average = stored
                .as_ref()
                .and_then(|fees| fees.summary())
                .map_or(String::new(), |(_, wei)| {
                    format!(", {:.3} gwei a block on average", wei / 1e9)
                });
            println!(
                "{} chunk(s) read from the node, {} already stored{average}",
                done.chunks, done.kept
            );
            Ok(())
        }
        Command::LendingHistory(args) => {
            let chain = chain_cmd::connect(
                &args.chain.config,
                &args.chain.chain,
                args.chain.rpc.as_deref(),
            )?;
            let venue = lpbot_data::lending::venue(&args.chain.chain, &args.venue)?;
            let root = backfill_cmd::data_dir(args.data_dir.as_deref());
            let store = lpbot_data::lending::LendingStore::new(&root);
            let tokens: Vec<(String, alloy_primitives::Address)> = if args.tokens.is_empty() {
                let all: Vec<(String, alloy_primitives::Address)> = chain
                    .tokens
                    .iter()
                    .map(|(symbol, (address, _))| (symbol.clone(), *address))
                    .collect();
                // With a first day, every token of the universe; without
                // one, those already stored, which is all it can carry on.
                if args.from.is_some() {
                    all
                } else {
                    lending_history_cmd::stored_tokens(&store, &args.chain.chain, &venue, &all)?
                }
            } else {
                args.tokens
                    .iter()
                    .map(|symbol| {
                        chain
                            .tokens
                            .get(symbol)
                            .map(|(address, _)| (symbol.clone(), *address))
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "--token {symbol}: {} lists no such token; it lists {}",
                                    args.chain.chain,
                                    chain.tokens.keys().cloned().collect::<Vec<_>>().join(", ")
                                )
                            })
                    })
                    .collect::<Result<_>>()?
            };
            let client = &chain.client;
            // Up to the newest block no reorg can change.
            let to = match client.finalized_block()? {
                Some((block, _)) => block,
                None => client.block_number()?.saturating_sub(64),
            };
            let from = args
                .from
                .as_deref()
                .map(|text| -> Result<u64> {
                    let day = text
                        .parse::<lpbot_data::day::Day>()
                        .map_err(|e| anyhow::anyhow!("--from {text}: {e}"))?;
                    let source = lpbot_data::backfill::NodeSource {
                        client,
                        head_margin: 0,
                        log_chunk: 2_000,
                    };
                    Ok(lpbot_data::backfill::first_block_at_or_after(
                        &source,
                        day.start(),
                        1,
                        to,
                    )?)
                })
                .transpose()?;
            println!(
                "  the supply index of {} on {} up to block {to} into {}",
                tokens
                    .iter()
                    .map(|(symbol, _)| symbol.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                venue.title,
                root.display()
            );
            // The store's lock is not taken: no run or look reads these
            // files, and a fetch asks the node a handful of light questions.
            let done = lending_history_cmd::run(
                &lending_history_cmd::Paced {
                    client,
                    blocks: lending_history_cmd::BLOCKS_A_REQUEST,
                    pause: std::time::Duration::from_millis(args.pause_ms),
                },
                &store,
                &args.chain.chain,
                &venue,
                &tokens,
                from,
                to,
            )?;
            print!("{}", lending_history_cmd::render(&venue, &done));
            Ok(())
        }
        Command::Agent(command) => {
            let args = match &command {
                AgentCommand::Next(args) => &args.agent,
                AgentCommand::Peers(args)
                | AgentCommand::Brief(args)
                | AgentCommand::Board(args) => args,
                AgentCommand::Decide(args) => &args.agent,
                AgentCommand::Evaluate(args) => &args.agent,
                AgentCommand::Ask(args) => &args.agent,
                AgentCommand::Inbox(args) => &args.agent,
                AgentCommand::Answer(args) => &args.agent,
                AgentCommand::Answers(args) => &args.agent,
            };
            let runs = resolve(&args.experiment)?;
            let root = backfill_cmd::data_dir(args.data_dir.as_deref());
            // Every agent of the experiment: the panel that shares a board.
            let panel: Vec<agent_log::Identity> = runs
                .iter()
                .filter_map(|r| r.config.strategies.first())
                .map(agent_log::identity)
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect();
            let duration = |flag: &str, text: &str| {
                run_cmd::parse_duration(text)
                    .filter(|s| *s > 0)
                    .ok_or_else(|| {
                        anyhow::anyhow!("--{flag} {text}: give a duration such as 10m, 6h or 1h30m")
                    })
            };
            let poll = std::time::Duration::from_secs(5);
            if let AgentCommand::Board(_) = &command {
                print!("{}", agent_board::summary(&panel)?);
                return Ok(());
            }
            if let AgentCommand::Evaluate(e) = &command {
                let scoring = agent_eval::Scoring {
                    horizons: agent_eval::parse_horizons(&e.horizons)?,
                    jobs: e.jobs.unwrap_or_else(|| {
                        std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
                    }),
                    full: e.full,
                };
                let chosen: Vec<&ResolvedRun> = if args.run.is_some() || args.agent.is_some() {
                    vec![pick_run(&runs, args.run, args.agent.as_deref())?]
                } else {
                    runs.iter().collect()
                };
                // The store's lock is held in here and nowhere after it:
                // the replays work on what was read.
                let loads = agent_eval::load(&chosen, &root, &args.chain)?;
                if loads.agents.is_empty() {
                    bail!("no run of the experiment is decided by an agent (agent.decisions)");
                }
                print!("{}", loads.describe());
                let mut reports = Vec::new();
                for loaded in loads.agents {
                    let report = agent_eval::score(&loaded, &args.chain, &scoring)?;
                    print!("{}{}", report.describe(), report.work());
                    reports.push(report);
                }
                if reports.len() > 1 {
                    println!();
                    print!("{}", agent_eval::compare(&reports));
                }
                return Ok(());
            }
            let run = pick_run(&runs, args.run, args.agent.as_deref())?;
            let _command = if matches!(&command, AgentCommand::Brief(_) | AgentCommand::Next(_)) {
                None
            } else if matches!(&command, AgentCommand::Inbox(_) | AgentCommand::Answers(_)) {
                // Waiting for the board must not exclude the same agent's
                // concurrent next/answer process for up to two days.
                drop(agent_lock::command(
                    &agent_cmd::identity_of(run)?.decisions,
                )?);
                None
            } else {
                Some(agent_lock::command(
                    &agent_cmd::identity_of(run)?.decisions,
                )?)
            };
            if let AgentCommand::Decide(d) = &command {
                if let (Some(look), Some(at)) = (d.expected_look, d.expected_as_of) {
                    let pending = agent_cmd::read_pending(&agent_cmd::identity_of(run)?.decisions)?;
                    agent_cmd::verify_pending_context(
                        &pending,
                        look,
                        at,
                        agent_log::now_unix(),
                        args.forward(0)?.max_lag,
                    )?;
                }
            }
            match &command {
                AgentCommand::Next(n) => {
                    let wait = match &n.wait {
                        None => 0,
                        Some(text) => run_cmd::parse_duration(text).ok_or_else(|| {
                            anyhow::anyhow!(
                                "--wait {text}: give a duration such as 4h, 4h30m or 1d"
                            )
                        })?,
                    };
                    agent_cmd::next(run, &root, &args.chain, &args.forward(wait)?).map(|_| ())
                }
                AgentCommand::Peers(_) => agent_cmd::peers(run),
                AgentCommand::Brief(_) => {
                    let who = agent_cmd::identity_of(run)?;
                    let others: Vec<String> = panel
                        .iter()
                        .filter(|p| {
                            p.name != who.name
                                && agent_board::board_path(&p.decisions)
                                    == agent_board::board_path(&who.decisions)
                        })
                        .map(|p| p.name.clone())
                        .collect();
                    print!(
                        "{}",
                        agent_brief::brief(&args.experiment.experiment, run, &who, &others)?
                    );
                    Ok(())
                }
                AgentCommand::Ask(a) => {
                    let wait = duration("wait", &a.wait)?;
                    let ask = agent_board::ask_at(
                        run,
                        &panel,
                        &a.to,
                        &a.question,
                        wait,
                        agent_log::now_unix(),
                    )?;
                    let to: Vec<&str> = ask["to"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|t| t.as_str())
                        .collect();
                    println!(
                        "Asked {} (question {}). Answers are due by {}. `lpbot agent answers                          <experiment> --agent {} --wait` returns once all have answered or the                          deadline has passed; then decide, with or without them.",
                        to.join(", "),
                        ask["id"].as_str().unwrap_or_default(),
                        agent_cmd::clock(ask["deadline"].as_u64().unwrap_or_default()),
                        ask["agent"].as_str().unwrap_or_default()
                    );
                    Ok(())
                }
                AgentCommand::Inbox(i) => {
                    let wait = match &i.wait {
                        None => 0,
                        Some(text) => duration("wait", text)?,
                    };
                    agent_board::inbox(run, wait, poll).map(|_| ())
                }
                AgentCommand::Answer(a) => {
                    let would = a.would.as_ref().map(|action| agent_board::Would {
                        action: action.clone(),
                        lower_pct: a.lower,
                        upper_pct: a.upper,
                    });
                    if would.is_none() && (a.lower.is_some() || a.upper.is_some()) {
                        bail!("--lower and --upper go with --would enter");
                    }
                    let answer = agent_board::answer_at(
                        run,
                        &a.ask,
                        &a.answer,
                        would.as_ref(),
                        a.confidence,
                        agent_log::now_unix(),
                    )?;
                    println!(
                        "Answered {}{}.",
                        a.ask,
                        if answer["late"] == true {
                            ", after its deadline: it is kept and marked late"
                        } else {
                            ", in time"
                        }
                    );
                    Ok(())
                }
                AgentCommand::Answers(a) => agent_board::answers(run, a.wait, poll),
                AgentCommand::Board(_) => unreachable!("handled above"),
                AgentCommand::Decide(d) => agent_cmd::decide(
                    run,
                    &root,
                    &args.chain,
                    &agent_cmd::Decision {
                        action: &d.action,
                        lower_pct: d.lower,
                        upper_pct: d.upper,
                        next: &d.next,
                        note: &d.note,
                        reasoning: &d.reasoning,
                        expect: agent_log::Expectation {
                            low_pct: d.expect_low,
                            high_pct: d.expect_high,
                            confidence: d.expect_confidence,
                            text: d.expect.clone(),
                        },
                        stance: d.stance.as_deref(),
                        toward: d.toward.as_deref(),
                    },
                    &args.forward(0)?,
                ),
                AgentCommand::Evaluate(_) => unreachable!("handled above"),
            }
        }
        Command::PoolStats(args) => {
            let _operations = agent_lock::lake(&backfill_cmd::data_dir(args.data_dir.as_deref()))?;
            let config = chain_cmd::load_base_config(&args.chain.config)?;
            let pools = args
                .pools
                .iter()
                .map(|p| chain_cmd::checked_address("pool", p))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let from = args
                .from
                .as_deref()
                .map(|text| {
                    text.parse::<lpbot_data::day::Day>()
                        .map_err(|e| anyhow::anyhow!("--from {text}: {e}"))
                })
                .transpose()?;
            let every = |text: &str, flag: &str| {
                run_cmd::parse_duration(text)
                    .filter(|s| *s > 0)
                    .ok_or_else(|| {
                        anyhow::anyhow!("--{flag} {text}: give a duration such as 1h or 1d")
                    })
            };
            let root = backfill_cmd::data_dir(args.data_dir.as_deref());
            let written = pool_stats_cmd::run(
                &config,
                &pool_stats_cmd::PoolStatsArgs {
                    pools: &pools,
                    from,
                    every: every(&args.every, "every")?,
                    liquidity_every: every(&args.liquidity_every, "liquidity-every")?,
                    span_pct: args.span_pct,
                    bucket_pct: args.bucket_pct,
                    root: &root,
                    results: &args.results_dir,
                    chain: &args.chain.chain,
                },
            )?;
            println!(
                "{written} pool(s) written to {}; `lpbot load-results` puts them in the viewer",
                args.results_dir.display()
            );
            Ok(())
        }
        Command::Supervisor(SupervisorCommand::Status(args)) => supervisor_status::run(&args),
        Command::Select(SelectCommand::WalkForward(args)) => {
            let fold = run_cmd::parse_duration(&args.fold)
                .filter(|seconds| *seconds >= 86_400)
                .ok_or_else(|| {
                    anyhow::anyhow!("--fold must be a duration of a day or more, such as 30d")
                })?;
            let fits = select_cmd::parse_fits(&args.fit)?;
            print!(
                "{}",
                select_cmd::walk_forward_report(&select_cmd::WalkForwardArgs {
                    results: &args.results_dir,
                    experiment: args.experiment.as_deref(),
                    fold,
                    fits: &fits,
                    min_fit: args.min_fit,
                    by: args.by.as_deref(),
                    across_pools: args.across_pools,
                })?
            );
            Ok(())
        }
        Command::Select(SelectCommand::Scorecard(args)) => {
            let data_dir = backfill_cmd::data_dir(args.data_dir.as_deref());
            let lend = args
                .lend
                .as_deref()
                .map(|venue| -> Result<select_lending::LendArgs> {
                    let (supply_units, withdraw_units) = match args.lend_gas.as_deref() {
                        None => (select_lending::SUPPLY_UNITS, select_lending::WITHDRAW_UNITS),
                        Some(text) => text
                            .split_once(',')
                            .and_then(|(supply, withdraw)| {
                                Some((
                                    supply.trim().parse::<u64>().ok()?,
                                    withdraw.trim().parse::<u64>().ok()?,
                                ))
                            })
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "--lend-gas takes the gas to supply and to withdraw as \
                                     <supply>,<withdraw>, such as 350000,250000: got `{text}`"
                                )
                            })?,
                    };
                    let after = run_cmd::parse_duration(&args.lend_after).ok_or_else(|| {
                        anyhow::anyhow!(
                            "--lend-after takes a duration such as 1h, 30m or 0s: got `{}`",
                            args.lend_after
                        )
                    })?;
                    Ok(select_lending::LendArgs {
                        venue,
                        chain: &args.chain,
                        data_dir: &data_dir,
                        rules: select_lending::LendRules {
                            supply_units,
                            withdraw_units,
                            after,
                        },
                    })
                })
                .transpose()?;
            print!(
                "{}",
                select_scorecard::scorecard_report(&select_scorecard::ScorecardArgs {
                    family: &args.family,
                    results: &args.results_dirs,
                    experiments: &args.experiments,
                    settings: &args.settings,
                    splits: &args.splits,
                    benchmarks: &args.benchmarks,
                    twins: &args.twins,
                    lend,
                })?
            );
            Ok(())
        }
        Command::Select(SelectCommand::List(args)) => {
            let plan = args
                .plan
                .as_deref()
                .map(|path| -> Result<select_cmd::Plan> {
                    let bytes = std::fs::read(path)
                        .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
                    serde_json::from_slice(&bytes).map_err(|e| {
                        anyhow::anyhow!(
                            "{} is not a plan `lpbot select ladder` wrote: {e}",
                            path.display()
                        )
                    })
                })
                .transpose()?;
            let entries = select_ops::entries(&args.experiments, plan.as_ref())?;
            print!("{}", select_ops::list_text(&entries, plan.as_ref()));
            Ok(())
        }
        Command::Select(SelectCommand::Approve(args)) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let approval = select_ops::approve(&args.plan, &args.by, now)?;
            println!(
                "Approved ladder `{}` as of {} (sha256 {}) by {}, written to {}.",
                approval.ladder,
                approval.as_of,
                approval.sha256,
                approval.approved_by,
                select_ops::approval_path(&args.plan).display()
            );
            Ok(())
        }
        Command::Select(SelectCommand::Check(args)) => {
            let max_age = run_cmd::parse_duration(&args.max_age).ok_or_else(|| {
                anyhow::anyhow!("--max-age {}: give a duration such as 36h", args.max_age)
            })?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let (plan, approval) = select_ops::approved_plan(&args.plan, max_age, now)?;
            // On a track of families the shares are the families'.
            let (taken, families) = select_cmd::read_ladder_plan(&args.plan)?.with_a_share();
            let families = families
                .map(|count| format!(" and {count} family(ies)"))
                .unwrap_or_default();
            println!(
                "The trader takes {}: ladder `{}` as of {}, approved by {}, {taken} \
                 candidate(s){families} with a share.",
                args.plan.display(),
                plan.ladder,
                plan.as_of,
                approval.approved_by
            );
            Ok(())
        }
        Command::Select(SelectCommand::Ladder(args)) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let (text, plan) = select_cmd::run_ladder(&args.file, &args.out, now)?;
            print!("{text}");
            if args.load {
                let url = load_cmd::database(args.db.clone()).ok_or_else(|| {
                    anyhow::anyhow!(
                        "no database given: pass --db or set LPBOT_DB_URL \
                         (`deploy/selection/nightly.sh` takes it from deploy/.env)"
                    )
                })?;
                let mut client = load_cmd::connect(&url)?;
                let table =
                    lpbot_sim::plan_tables::standings_table(&select_cmd::standing_rows(&plan));
                let written =
                    lpbot_sim::plan_db::replace_standings(&mut client, &plan.ladder, &table)?;
                println!(
                    "loaded {written} row(s) of ladder {} into standings",
                    plan.ladder
                );
            }
            Ok(())
        }
        Command::WatchPools(args) => {
            let config = chain_cmd::load_base_config(&args.chain.config)?;
            let chain =
                chain_cmd::connect_to(&config, &args.chain.chain, args.chain.rpc.as_deref())?;
            let pools = args
                .pools
                .iter()
                .map(|p| chain_cmd::checked_address("pool", p))
                .collect::<Result<Vec<_>>>()?;
            let from = args
                .from
                .as_deref()
                .map(|text| {
                    text.parse::<lpbot_data::day::Day>()
                        .map_err(|e| anyhow::anyhow!("--from {text}: {e}"))
                })
                .transpose()?;
            let seconds = |text: &str, flag: &str| {
                run_cmd::parse_duration(text)
                    .filter(|s| *s > 0)
                    .ok_or_else(|| {
                        anyhow::anyhow!("--{flag} {text}: give a duration such as 10s, 5m or 7d")
                    })
            };
            let duration =
                |text: &str, flag: &str| seconds(text, flag).map(std::time::Duration::from_secs);
            let db = load_cmd::database(args.db).ok_or_else(|| {
                anyhow::anyhow!(
                    "no database given: pass --db or set LPBOT_DB_URL \
                     (`make watch` takes it from deploy/.env)"
                )
            })?;
            let lake = backfill_cmd::data_dir(args.data_dir.as_deref());
            let state_file = args.state.unwrap_or_else(|| {
                lake.join("live")
                    .join(format!("checkpoint-{}.json", args.chain.chain))
            });
            watch_cmd::run(
                &config,
                &chain,
                &watch_cmd::WatchArgs {
                    lake: &lake,
                    db_url: &db,
                    pools: &pools,
                    from,
                    state_file,
                    rebuild: args.rebuild,
                    poll: duration(&args.poll, "poll")?,
                    every: duration(&args.every, "every")?,
                    refresh: duration(&args.refresh, "refresh")?,
                    checkpoint_every: duration(&args.checkpoint_every, "checkpoint-every")?,
                    keep: seconds(&args.keep, "keep")?,
                    keep_closed: seconds(&args.keep_closed, "keep-closed")?,
                    threads: args.threads.max(1),
                    once: args.once,
                },
            )
        }
        Command::Zones(args) => {
            let config = chain_cmd::load_base_config(&args.chain.config)?;
            let zone_args = zones_cmd::ZonesArgs {
                pool: chain_cmd::checked_address("pool", &args.pool)?,
                lookbacks: &args.days,
                width_steps: &args.widths,
                top: args.top,
                log_chunk: args.log_chunk,
            };
            let input = if args.node {
                let chain = chain_cmd::connect(
                    &args.chain.config,
                    &args.chain.chain,
                    args.chain.rpc.as_deref(),
                )?;
                zones_cmd::load_from_node(&chain, &config, &zone_args)?
            } else {
                let (_, tokens) = chain_cmd::chain_addresses(&config, &args.chain.chain)?;
                zones_cmd::load_local(
                    &backfill_cmd::data_dir(args.data_dir.as_deref()),
                    &args.chain.chain,
                    &tokens,
                    &config,
                    &zone_args,
                )?
            };
            zones_cmd::print(&input, &zone_args)
        }
        Command::Iv(args) => {
            let l_sqrt_p = l_sqrt_p_from_depth_1pct(args.depth_1pct);
            match implied_vol_annual(args.fee_pct / 100.0, args.volume, l_sqrt_p) {
                Some(iv) => {
                    println!("implied volatility: {:.1}% a year", iv * 100.0);
                    Ok(())
                }
                None => bail!("fee, volume and depth must all be positive numbers"),
            }
        }
    }
}

/// The run an agent command acts on: by index, by the agent deciding it, or
/// the only one.
fn pick_run<'a>(
    runs: &'a [ResolvedRun],
    index: Option<usize>,
    agent: Option<&str>,
) -> Result<&'a ResolvedRun> {
    match (index, agent, runs.len()) {
        (Some(_), Some(_), _) => bail!("say which run with --run or --agent, not both"),
        (Some(i), None, n) => runs
            .get(i)
            .ok_or_else(|| anyhow::anyhow!("--run {i}: the experiment has {n} run(s)")),
        (None, Some(name), _) => {
            let mut names = Vec::new();
            for run in runs {
                if let Some(who) = run
                    .config
                    .strategies
                    .first()
                    .map(agent_log::identity)
                    .transpose()?
                    .flatten()
                {
                    if who.name == name {
                        return Ok(run);
                    }
                    names.push(who.name);
                }
            }
            if names.is_empty() {
                bail!("--agent {name}: no run of the experiment is decided by an agent")
            }
            bail!(
                "--agent {name}: the experiment's agents are {}",
                names.join(", ")
            )
        }
        (None, None, 1) => Ok(&runs[0]),
        (None, None, n) => {
            bail!("the experiment has {n} runs; say which with --agent <name> or --run <index>")
        }
    }
}

fn resolve(args: &ExperimentArgs) -> Result<Vec<ResolvedRun>> {
    let overrides = RunOverrides {
        capital_usd: args.capital,
        loss_limit_pct: args.loss_limit,
        autonomy: args.autonomy.map(|a| match a {
            AutonomyArg::Auto => Autonomy::Auto,
            AutonomyArg::Approve => Autonomy::Approve,
        }),
    };
    resolve_experiment(&args.experiment, &overrides)
}

fn print_runs(runs: &[ResolvedRun], show_config: bool) {
    let Some(first) = runs.first() else {
        println!("no runs");
        return;
    };
    let run = &first.config.run;
    println!("experiment: {}", first.experiment);
    println!("mode:       {:?}", first.config.mode);
    if let Some(w) = &first.config.window {
        println!("window:     {} to {}", w.from, w.to);
    }
    println!(
        "run inputs: capital {} USD, loss limit {}%, autonomy {:?}",
        run.capital_usd.unwrap_or_default(),
        run.loss_limit_pct.unwrap_or_default(),
        run.autonomy
    );
    println!("runs:       {}", runs.len());
    println!();
    for r in runs {
        let point: Vec<String> = r
            .sweep_point
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        println!("{}  {}", r.run_id, point.join("  "));
        if show_config {
            println!("---\n{}", r.config_yaml);
        }
    }
}
