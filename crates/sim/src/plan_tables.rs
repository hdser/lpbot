//! The two tables of the way to real positions (`docs/PLAN.md`, piece 9),
//! added at the owner's request on 29 November 2026:
//!
//! - `standings`: the ladder's last result, one row a candidate of a
//!   track: where it stands, what it still needs, its share. Written by
//!   `lpbot select ladder --load`; each pass replaces every row of its
//!   ladder, as `agent_status` is replaced, so a run that left the ladder
//!   leaves the table.
//! - `transactions`: the executor's journal, one row an action: what the
//!   engine decided, what was sent and what landed, the gas it paid and
//!   what it moved. Written by `lpbot load-transactions`; each load
//!   replaces the rows of the runs it read. It is also the ledger export
//!   the design asks for.
//!
//! Amounts on chain are in the token's smallest unit, as text, since they
//! do not fit a 64-bit number; gas is in wei and, summed, in ETH.

use crate::loader::{identifier, schema_sql, LoadError};
use crate::tables::{Column, Table};

/// The ladder's candidates as it last stood.
pub const STANDINGS: &str = "standings";
/// The executor's actions and their transactions.
pub const TRANSACTIONS: &str = "transactions";

/// One candidate of one track of a ladder.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StandingRow {
    /// The ladder's name (`ladder:` in its file).
    pub ladder: String,
    /// When the ladder was worked out, Unix seconds.
    pub as_of: i64,
    /// Whether the gates are the example file's placeholders rather than
    /// the owner's own.
    pub placeholder_gates: bool,
    /// The gates, in one line.
    pub gates: String,
    pub track: String,
    /// What the track shares out, if the ladder says.
    pub track_capital_usd: Option<f64>,
    /// The share of the track no candidate takes.
    pub cash_share: f64,
    pub run_id: String,
    pub experiment: String,
    /// What sets it apart from the other runs of its experiment.
    pub what: String,
    pub pool: String,
    pub value_token: String,
    /// `practice`, `forward` or `passed`.
    pub stage: String,
    /// What it still needs, `; ` between; empty once it passed.
    pub missing: String,
    pub days: f64,
    pub campaigns: i64,
    /// Its result over holding the value token, in percent.
    pub result_pct: f64,
    pub result_pct_usd: f64,
    pub hold_usd_pct: f64,
    pub max_drawdown_pct: f64,
    /// Agents only: decisions scored over the ladder's horizon.
    pub agent_decisions: Option<i64>,
    /// Agents only: their mean edge over cash a decision, in percent.
    pub agent_edge_vs_cash_pct: Option<f64>,
    /// Its share of the track's capital: 0 unless it passed.
    pub share: f64,
    pub capital_usd: Option<f64>,
}

/// One action of the executor's journal.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransactionRow {
    pub run_id: String,
    pub experiment: String,
    /// The action's id in the journal: block, campaign and name.
    pub id: String,
    pub campaign: i64,
    /// The engine's name for it: `enter`, `close`, `flip` and so on.
    pub action: String,
    /// The steps it takes, in order: `mint`, `burn`, `swap`, `, ` between.
    pub steps: String,
    /// The block and time the engine decided it on.
    pub decided_block: Option<i64>,
    pub decided_time: Option<i64>,
    /// How far it got: `intent`, `planned`, `simulated`, `sent`,
    /// `confirmed`, `reconciled`, `reverted`, `abandoned`, or `put_off`
    /// for an exit that failed and is still being tried.
    pub state: String,
    /// Why it was abandoned or put off, what the simulation or the
    /// read-back said.
    pub note: Option<String>,
    /// Where the transaction went.
    pub target: Option<String>,
    pub nonce: Option<i64>,
    /// Transactions sent for it: more than one is a replacement.
    pub sends: i64,
    /// The transaction that landed, or the last sent.
    pub hash: Option<String>,
    pub block: Option<i64>,
    pub success: Option<bool>,
    pub gas_used: Option<i64>,
    pub effective_gas_price_wei: Option<String>,
    /// Gas used times its price, in ETH.
    pub gas_eth: Option<f64>,
    /// What the engine counted it would move, in each token's smallest
    /// unit: put into the position, taken out (principal), the fees
    /// collected, and a swap's amounts.
    pub put_in0: Option<String>,
    pub put_in1: Option<String>,
    pub taken_out0: Option<String>,
    pub taken_out1: Option<String>,
    pub fees0: Option<String>,
    pub fees1: Option<String>,
    pub swap_zero_for_one: Option<bool>,
    pub swap_in: Option<String>,
    pub swap_out: Option<String>,
    /// The position as read back.
    pub token_id: Option<String>,
    pub liquidity: Option<String>,
    /// The journal it came from.
    pub journal: String,
}

fn texts<R>(rows: &[R], f: impl Fn(&R) -> Option<String>) -> Column {
    Column::Text(rows.iter().map(f).collect())
}

fn ints<R>(rows: &[R], f: impl Fn(&R) -> Option<i64>) -> Column {
    Column::Int(rows.iter().map(f).collect())
}

fn floats<R>(rows: &[R], f: impl Fn(&R) -> Option<f64>) -> Column {
    Column::Float(rows.iter().map(f).collect())
}

fn flags<R>(rows: &[R], f: impl Fn(&R) -> Option<bool>) -> Column {
    Column::Flag(rows.iter().map(f).collect())
}

fn table(name: &str, columns: Vec<(&str, Column)>) -> Table {
    Table {
        name: name.to_string(),
        columns: columns
            .into_iter()
            .map(|(name, column)| (name.to_string(), column))
            .collect(),
    }
}

/// The ladder's candidates as the `standings` table.
pub fn standings_table(rows: &[StandingRow]) -> Table {
    table(
        STANDINGS,
        vec![
            ("ladder", texts(rows, |r| Some(r.ladder.clone()))),
            ("as_of", ints(rows, |r| Some(r.as_of))),
            (
                "placeholder_gates",
                flags(rows, |r| Some(r.placeholder_gates)),
            ),
            ("gates", texts(rows, |r| Some(r.gates.clone()))),
            ("track", texts(rows, |r| Some(r.track.clone()))),
            ("track_capital_usd", floats(rows, |r| r.track_capital_usd)),
            ("cash_share", floats(rows, |r| Some(r.cash_share))),
            ("run_id", texts(rows, |r| Some(r.run_id.clone()))),
            ("experiment", texts(rows, |r| Some(r.experiment.clone()))),
            ("what", texts(rows, |r| Some(r.what.clone()))),
            ("pool", texts(rows, |r| Some(r.pool.clone()))),
            ("value_token", texts(rows, |r| Some(r.value_token.clone()))),
            ("stage", texts(rows, |r| Some(r.stage.clone()))),
            ("missing", texts(rows, |r| Some(r.missing.clone()))),
            ("days", floats(rows, |r| Some(r.days))),
            ("campaigns", ints(rows, |r| Some(r.campaigns))),
            ("result_pct", floats(rows, |r| Some(r.result_pct))),
            ("result_pct_usd", floats(rows, |r| Some(r.result_pct_usd))),
            ("hold_usd_pct", floats(rows, |r| Some(r.hold_usd_pct))),
            (
                "max_drawdown_pct",
                floats(rows, |r| Some(r.max_drawdown_pct)),
            ),
            ("agent_decisions", ints(rows, |r| r.agent_decisions)),
            (
                "agent_edge_vs_cash_pct",
                floats(rows, |r| r.agent_edge_vs_cash_pct),
            ),
            ("share", floats(rows, |r| Some(r.share))),
            ("capital_usd", floats(rows, |r| r.capital_usd)),
        ],
    )
}

/// The journal's actions as the `transactions` table.
pub fn transactions_table(rows: &[TransactionRow]) -> Table {
    table(
        TRANSACTIONS,
        vec![
            ("run_id", texts(rows, |r| Some(r.run_id.clone()))),
            ("experiment", texts(rows, |r| Some(r.experiment.clone()))),
            ("id", texts(rows, |r| Some(r.id.clone()))),
            ("campaign", ints(rows, |r| Some(r.campaign))),
            ("action", texts(rows, |r| Some(r.action.clone()))),
            ("steps", texts(rows, |r| Some(r.steps.clone()))),
            ("decided_block", ints(rows, |r| r.decided_block)),
            ("decided_time", ints(rows, |r| r.decided_time)),
            ("state", texts(rows, |r| Some(r.state.clone()))),
            ("note", texts(rows, |r| r.note.clone())),
            ("target", texts(rows, |r| r.target.clone())),
            ("nonce", ints(rows, |r| r.nonce)),
            ("sends", ints(rows, |r| Some(r.sends))),
            ("hash", texts(rows, |r| r.hash.clone())),
            ("block", ints(rows, |r| r.block)),
            ("success", flags(rows, |r| r.success)),
            ("gas_used", ints(rows, |r| r.gas_used)),
            (
                "effective_gas_price_wei",
                texts(rows, |r| r.effective_gas_price_wei.clone()),
            ),
            ("gas_eth", floats(rows, |r| r.gas_eth)),
            ("put_in0", texts(rows, |r| r.put_in0.clone())),
            ("put_in1", texts(rows, |r| r.put_in1.clone())),
            ("taken_out0", texts(rows, |r| r.taken_out0.clone())),
            ("taken_out1", texts(rows, |r| r.taken_out1.clone())),
            ("fees0", texts(rows, |r| r.fees0.clone())),
            ("fees1", texts(rows, |r| r.fees1.clone())),
            ("swap_zero_for_one", flags(rows, |r| r.swap_zero_for_one)),
            ("swap_in", texts(rows, |r| r.swap_in.clone())),
            ("swap_out", texts(rows, |r| r.swap_out.clone())),
            ("token_id", texts(rows, |r| r.token_id.clone())),
            ("liquidity", texts(rows, |r| r.liquidity.clone())),
            ("journal", texts(rows, |r| Some(r.journal.clone()))),
        ],
    )
}

/// The two tables, empty, for the schema file.
pub fn empty_plan_tables() -> Vec<Table> {
    vec![standings_table(&[]), transactions_table(&[])]
}

/// The columns that make a row of the table unique.
pub fn unique_key(table: &str) -> Option<&'static str> {
    match table {
        STANDINGS => Some("ladder, track, run_id"),
        TRANSACTIONS => Some("run_id, id"),
        _ => None,
    }
}

/// Statements that make sure one of the two tables exists with every
/// column and its unique key.
pub fn plan_schema_sql(table: &Table) -> Result<Vec<String>, LoadError> {
    let name = identifier(&table.name)?;
    let key = unique_key(name).ok_or_else(|| LoadError::BadName(name.to_string()))?;
    let mut statements = schema_sql(table)?;
    statements.push(format!(
        "CREATE UNIQUE INDEX IF NOT EXISTS {name}_key ON {name} ({key})"
    ));
    Ok(statements)
}

/// The two tables as SQL, for the schema file.
pub fn plan_schema() -> String {
    let mut sql = String::new();
    for table in empty_plan_tables() {
        sql.push('\n');
        for statement in plan_schema_sql(&table).expect("the plan tables have plain names") {
            sql.push_str(&statement);
            sql.push_str(";\n");
        }
    }
    sql
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_of_a_standing_is_a_column() {
        let row = StandingRow {
            ladder: "example".into(),
            as_of: 1_795_900_000,
            placeholder_gates: true,
            gates: "30 days, 5 campaigns".into(),
            track: "dollars".into(),
            cash_share: 1.0,
            run_id: "forward-regime-usdc-013-59b6cc24".into(),
            experiment: "forward-regime-usdc".into(),
            stage: "forward".into(),
            missing: "28 more day(s) forward".into(),
            days: 2.4,
            campaigns: 2,
            agent_decisions: None,
            ..StandingRow::default()
        };
        let table = standings_table(std::slice::from_ref(&row));
        assert_eq!(table.name, "standings");
        assert_eq!(table.rows(), 1);
        assert_eq!(table.columns.len(), 24);
        assert_eq!(table.columns[0].0, "ladder");
        assert_eq!(
            table.column("placeholder_gates"),
            Some(&Column::Flag(vec![Some(true)]))
        );
        assert_eq!(
            table.column("agent_decisions"),
            Some(&Column::Int(vec![None]))
        );
    }

    #[test]
    fn every_field_of_a_transaction_is_a_column() {
        let row = TransactionRow {
            run_id: "r".into(),
            id: "26523730-1-enter".into(),
            campaign: 1,
            action: "enter".into(),
            steps: "mint".into(),
            state: "reconciled".into(),
            sends: 2,
            gas_used: Some(412_345),
            gas_eth: Some(0.0012),
            put_in0: Some("340282366920938463463374607431768211455".into()),
            ..TransactionRow::default()
        };
        let table = transactions_table(std::slice::from_ref(&row));
        assert_eq!(table.name, "transactions");
        assert_eq!(table.columns.len(), 31);
        assert_eq!(table.columns[0].0, "run_id");
        assert_eq!(
            table.column("put_in0"),
            Some(&Column::Text(vec![Some(
                "340282366920938463463374607431768211455".into()
            )]))
        );
        assert_eq!(table.column("sends"), Some(&Column::Int(vec![Some(2)])));
    }

    #[test]
    fn the_schema_keys_standings_by_ladder_and_transactions_by_run() {
        let sql = plan_schema();
        assert!(sql.contains("CREATE TABLE IF NOT EXISTS standings (ladder text NOT NULL);"));
        assert!(sql.contains(
            "CREATE UNIQUE INDEX IF NOT EXISTS standings_key ON standings (ladder, track, run_id);"
        ));
        assert!(sql.contains("CREATE TABLE IF NOT EXISTS transactions (run_id text NOT NULL);"));
        assert!(sql.contains(
            "CREATE UNIQUE INDEX IF NOT EXISTS transactions_key ON transactions (run_id, id);"
        ));
        assert!(sql.contains(
            "ALTER TABLE transactions ADD COLUMN IF NOT EXISTS gas_eth double precision;"
        ));
    }
}
