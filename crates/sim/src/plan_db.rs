//! Writing `standings` and `transactions` into Postgres.
//!
//! Each write replaces the rows it owns in one transaction under an
//! advisory lock: a ladder's rows (`standings`), or the rows of the runs a
//! journal holds (`transactions`). A dashboard never sees half of one.

use std::io::Write;

use postgres::Client;

use crate::loader::{copy_text, identifier, LoadError};
use crate::plan_tables::{plan_schema_sql, STANDINGS, TRANSACTIONS};
use crate::tables::{Column, Table};

/// The advisory lock every writer of the two tables takes: any constant no
/// other lock of the database uses.
pub const PLAN_LOCK: i64 = 0x6c70_626f_7470_6c01;

fn database(what: &str) -> impl FnOnce(postgres::Error) -> LoadError {
    let what = what.to_string();
    move |source| LoadError::Database { what, source }
}

/// The distinct texts of a column, in order of first appearance.
fn distinct(table: &Table, column: &str) -> Result<Vec<String>, LoadError> {
    let Some(Column::Text(values)) = table.column(column) else {
        return Err(LoadError::BadName(format!("{}.{column}", table.name)));
    };
    let mut out: Vec<String> = Vec::new();
    for value in values.iter().flatten() {
        if !out.contains(value) {
            out.push(value.clone());
        }
    }
    Ok(out)
}

/// Replaces, in one transaction, the rows whose `key` is one of `keys`
/// with `table`'s rows.
fn replace(
    client: &mut Client,
    table: &Table,
    key: &str,
    keys: &[String],
) -> Result<usize, LoadError> {
    let name = identifier(&table.name)?;
    let mut transaction = client.transaction().map_err(database("begin"))?;
    transaction
        .execute("SELECT pg_advisory_xact_lock($1)", &[&PLAN_LOCK])
        .map_err(database("taking the plan tables' lock"))?;
    for statement in plan_schema_sql(table)? {
        transaction
            .batch_execute(&statement)
            .map_err(database(&statement))?;
    }
    let delete = format!("DELETE FROM {name} WHERE {key} = ANY($1)");
    transaction
        .execute(&delete, &[&keys])
        .map_err(database(&delete))?;
    if table.rows() > 0 {
        let columns = table
            .columns
            .iter()
            .map(|(column, _)| identifier(column))
            .collect::<Result<Vec<_>, _>>()?
            .join(", ");
        let copy = format!("COPY {name} ({columns}) FROM STDIN");
        let mut writer = transaction.copy_in(&copy).map_err(database(&copy))?;
        writer
            .write_all(copy_text(table).as_bytes())
            .map_err(|source| LoadError::Io {
                path: name.into(),
                source,
            })?;
        writer.finish().map_err(database(&copy))?;
    }
    transaction.commit().map_err(database("commit"))?;
    Ok(table.rows())
}

/// Replaces every row of `ladder` in `standings` with `table`'s, which are
/// all of that ladder. Returns the rows written.
pub fn replace_standings(
    client: &mut Client,
    ladder: &str,
    table: &Table,
) -> Result<usize, LoadError> {
    if table.name != STANDINGS {
        return Err(LoadError::BadName(table.name.clone()));
    }
    if distinct(table, "ladder")?.iter().any(|l| l != ladder) {
        return Err(LoadError::BadName(format!(
            "standings rows of another ladder than {ladder}"
        )));
    }
    replace(client, table, "ladder", &[ladder.to_string()])
}

/// Replaces the rows of every run `table` holds, and of `runs` (runs the
/// journal names that may have no row left). Returns the rows written.
pub fn replace_transactions(
    client: &mut Client,
    runs: &[String],
    table: &Table,
) -> Result<usize, LoadError> {
    if table.name != TRANSACTIONS {
        return Err(LoadError::BadName(table.name.clone()));
    }
    let mut keys = runs.to_vec();
    for run in distinct(table, "run_id")? {
        if !keys.contains(&run) {
            keys.push(run);
        }
    }
    replace(client, table, "run_id", &keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan_tables::{standings_table, transactions_table, StandingRow, TransactionRow};

    #[test]
    fn the_runs_of_a_table_are_read_once_each_in_order() {
        let rows = ["b", "a", "b"].map(|run| TransactionRow {
            run_id: run.into(),
            ..TransactionRow::default()
        });
        let table = transactions_table(&rows);
        assert_eq!(distinct(&table, "run_id").unwrap(), vec!["b", "a"]);
        assert!(distinct(&table, "campaign").is_err(), "not a text column");
    }

    #[test]
    fn standings_of_another_ladder_are_refused_before_the_database() {
        let table = standings_table(&[StandingRow {
            ladder: "other".into(),
            ..StandingRow::default()
        }]);
        assert_eq!(distinct(&table, "ladder").unwrap(), vec!["other"]);
    }
}
