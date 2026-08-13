//! The write guard's agentic pre-flight (evidence) and armed runner (layers 1 and 3).
//!
//! Nothing in this module may be reached until the policy kernel returned
//! [`snorlax_core::ExecutionGate::RequireUnlock`], the pre-flight below returned evidence, *and*
//! the user typed [`snorlax_core::UNLOCK_PHRASE`]. The runner is the only caller of
//! `Exclusive::begin_read_write`; the read-write scope dies with the transaction on every exit
//! path, and the guard is asserted back on afterwards.

use std::time::{Duration, Instant};

use snorlax_core::{
    Classification, ResultSet, Row, WriteOutcome, WritePreflight, WriteRequest, log,
};
use sqlparser::ast::{AssignmentTarget, FromTable, Statement, TableWithJoins};
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

use crate::conn::Connection;
use crate::error::DbError;
use crate::exec::quote_ident;

/// Above this many matched rows, a full inverse is not attempted — only a capped sample is shown
/// as evidence and the write is reported as [`snorlax_core::Reversibility::PartiallyReversible`]
/// (for `DELETE`) or left [`snorlax_core::Reversibility::Unknown`] (for multi-row `UPDATE`).
const INVERSE_ROW_CAP: i64 = 50;

/// Gather blast-radius evidence before the unlock is offered.
///
/// Runs a read-only verification `SELECT` derived from the write's `WHERE` clause to get the
/// matched rowcount and current values, and tries to construct an inverse statement. All of it
/// happens with the session still read-only.
pub async fn preflight(
    conn: &Connection,
    sql: &str,
    model_inverse: Option<&str>,
    model_expected_rowcount: Option<i64>,
) -> Result<WritePreflight, DbError> {
    let classification = snorlax_core::classify(sql);
    let verification_sql = verification_select(sql);
    let mut notes = Vec::new();
    let mut matched_rows = None;
    let mut sample = None;
    let mut reversible = snorlax_core::Reversibility::Unknown;
    let mut inverse_sql = model_inverse.map(str::to_string);

    match &verification_sql {
        Some(select) => {
            let count_sql = format!("SELECT count(*) FROM ({select}) AS snorlax_count");
            let count_outcome = conn.simple(&count_sql).await?;
            let matched: i64 = count_outcome
                .rows
                .first()
                .and_then(|row| row.first())
                .and_then(|cell| cell.as_deref())
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            matched_rows = Some(matched);

            if let Some(expected) = model_expected_rowcount {
                if expected != matched {
                    notes.push(format!(
                        "model predicted {expected} rows, verification found {matched}"
                    ));
                }
            }

            let fetch_n = matched.clamp(0, INVERSE_ROW_CAP);
            if fetch_n > 0 {
                let sample_sql = format!("{select} LIMIT {fetch_n}");
                let sample_set = crate::exec::run_statement(
                    conn,
                    &sample_sql,
                    Classification::Read,
                    Duration::from_millis(snorlax_core::DEFAULT_READ_TIMEOUT_MS),
                    fetch_n as usize,
                )
                .await?;

                if matched <= INVERSE_ROW_CAP {
                    if inverse_sql.is_none() {
                        inverse_sql = inverse_statement(sql, &sample_set);
                    }
                    reversible = if inverse_sql.is_some() {
                        snorlax_core::Reversibility::Reversible
                    } else {
                        snorlax_core::Reversibility::Unknown
                    };
                } else {
                    notes.push(format!(
                        "{matched} rows matched; only a {INVERSE_ROW_CAP}-row sample was captured, so no inverse was built"
                    ));
                    reversible = snorlax_core::Reversibility::PartiallyReversible;
                }

                sample = Some(sample_set);
            } else {
                reversible = snorlax_core::Reversibility::Reversible;
                notes.push("no rows matched".to_string());
            }
        }
        None => {
            notes.push("could not derive a verification SELECT for this statement".to_string());
        }
    }

    if matches!(classification, Classification::Dangerous) {
        reversible = snorlax_core::Reversibility::Irreversible;
        inverse_sql = None;
    }

    Ok(WritePreflight {
        sql: sql.to_string(),
        classification,
        verification_sql,
        matched_rows,
        sample,
        inverse_sql,
        reversible,
        notes,
    })
}

/// Build the read-only `SELECT` that measures a write's blast radius.
///
/// `UPDATE t SET a = 1 WHERE b = 2` → `SELECT * FROM t WHERE b = 2`. Returns `None` when the
/// statement's shape does not permit it (multi-table, `MERGE`, DDL); the card then reports an
/// unknown blast radius rather than guessing.
#[must_use]
pub fn verification_select(sql: &str) -> Option<String> {
    let statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).ok()?;
    if statements.len() != 1 {
        return None;
    }
    match &statements[0] {
        Statement::Update(update) => {
            if !update.table.joins.is_empty() {
                return None;
            }
            let target = update.table.relation.to_string();
            Some(select_with_optional_where(
                &target,
                update.selection.as_ref(),
            ))
        }
        Statement::Delete(delete) => {
            if delete.using.is_some() {
                return None;
            }
            let target = single_delete_target(&delete.from)?;
            Some(select_with_optional_where(
                &target,
                delete.selection.as_ref(),
            ))
        }
        _ => None,
    }
}

/// Construct a statement that would undo `sql`, given the current values captured by the
/// verification select. Returns `None` when the write is not invertible.
///
/// `DELETE` inverts to re-inserting every captured row (only attempted when the whole matched set
/// was captured — see [`preflight`]'s `INVERSE_ROW_CAP`). `UPDATE` inverts only for a single
/// matched row, restoring its pre-write values via the same `WHERE` clause; a multi-row `UPDATE`
/// would need one inverse statement per row, which this does not attempt.
#[must_use]
pub fn inverse_statement(sql: &str, current: &ResultSet) -> Option<String> {
    let statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).ok()?;
    if statements.len() != 1 {
        return None;
    }
    match &statements[0] {
        Statement::Delete(delete) => {
            if current.is_empty() {
                return None;
            }
            let target = single_delete_target(&delete.from)?;
            Some(insert_from_rows(&target, current))
        }
        Statement::Update(update) => {
            if current.len() != 1 || !update.table.joins.is_empty() {
                return None;
            }
            let target = update.table.relation.to_string();
            let row = &current.rows[0];

            let mut assignments = Vec::with_capacity(update.assignments.len());
            for assignment in &update.assignments {
                let AssignmentTarget::ColumnName(name) = &assignment.target else {
                    return None;
                };
                let column = name.to_string();
                let idx = current.column_index(&column)?;
                assignments.push(format!(
                    "{} = {}",
                    quote_ident(&column),
                    sql_literal(row.get(idx))
                ));
            }
            if assignments.is_empty() {
                return None;
            }

            let where_clause = update
                .selection
                .as_ref()
                .map(|expr| format!(" WHERE {expr}"))
                .unwrap_or_default();
            Some(format!(
                "UPDATE {target} SET {}{where_clause}",
                assignments.join(", ")
            ))
        }
        _ => None,
    }
}

/// Run an armed write.
///
/// `BEGIN READ WRITE → SET LOCAL statement_timeout → statement → verify rowcount == expected →
/// COMMIT (ROLLBACK on mismatch or error)`, holding the session exclusively throughout so nothing
/// else can join the transaction, and asserting the read-only guard afterwards.
///
/// Exactly one statement runs. Multi-statement input is refused before the transaction is opened:
/// only the last statement's command tag survives to be compared against the expected rowcount, so
/// a second statement would ride into the commit unverified.
pub async fn run_armed(conn: &Connection, request: &WriteRequest) -> Result<WriteOutcome, DbError> {
    single_statement_only(&request.sql)?;

    // Writes are the one thing worth an unconditional audit trail: what was armed, what the
    // rowcount had to match, and how the transaction ended.
    log::info(
        "db",
        format!(
            "ARMED WRITE — expecting {} row(s): {}",
            request
                .expected_rowcount
                .map_or_else(|| "any".to_string(), |n| n.to_string()),
            request.sql
        ),
    );

    let result = {
        let session = conn.exclusive().await;
        run_armed_transaction(&session, request).await
    };

    match &result {
        Ok(outcome) => log::info("db", format!("armed write finished: {outcome:?}")),
        Err(err) => log::error("db", format!("armed write failed: {err}")),
    }

    // The guard must be verifiably back on before this connection is used for anything else. A
    // failure here takes the connection out of service rather than being logged and forgotten.
    match (result, conn.assert_read_only().await) {
        (result, Ok(())) => result,
        (Ok(_), Err(guard)) => Err(guard),
        // Both failed: report the transaction's own error — it is the one that says whether the
        // write may have landed — and note the unconfirmed guard alongside it, rather than letting
        // the second error silently replace the first.
        (Err(transaction), Err(guard)) => Err(DbError::WriteGuardUnconfirmed {
            transaction: transaction.to_string(),
            guard: guard.to_string(),
        }),
    }
}

/// Refuse anything but a single statement on the armed path.
///
/// Only the last statement's command tag comes back from a multi-statement round trip, so the
/// rowcount check would compare the pre-flight's number against a statement the pre-flight never
/// measured — and the one before it would commit entirely unverified.
fn single_statement_only(sql: &str) -> Result<(), DbError> {
    let report = snorlax_core::classify_report(sql);
    if report.is_multi_statement() {
        return Err(DbError::WriteRefused(format!(
            "an armed write must be exactly one statement, got {} — the rowcount verification \
             only covers one",
            report.statements.len()
        )));
    }
    Ok(())
}

async fn run_armed_transaction(
    session: &crate::conn::Exclusive<'_>,
    request: &WriteRequest,
) -> Result<WriteOutcome, DbError> {
    let started = Instant::now();
    session.begin_read_write().await?;

    if let Err(err) = session
        .set_statement_timeout(Duration::from_millis(request.timeout_ms))
        .await
    {
        let _ = session.batch_execute("ROLLBACK").await;
        return Err(err);
    }

    // The extended protocol, not `simple_query`: it carries exactly one statement, so there is no
    // way for a second one to execute inside the transaction unmeasured.
    let rows_affected = match session.execute(&request.sql).await {
        Ok(rows_affected) => rows_affected,
        Err(err) => {
            let _ = session.batch_execute("ROLLBACK").await;
            return Ok(WriteOutcome::RolledBackError {
                message: err.to_string(),
            });
        }
    };

    if let Some(expected) = request.expected_rowcount {
        if expected != i64::try_from(rows_affected).unwrap_or(i64::MAX) {
            let _ = session.batch_execute("ROLLBACK").await;
            return Ok(WriteOutcome::RolledBackMismatch {
                expected,
                actual: rows_affected,
            });
        }
    }

    // A COMMIT that is not acknowledged is not a COMMIT that did not happen: the server may have
    // applied it and lost the connection before saying so. That distinction is the one thing the
    // user needs here, so it gets its own error rather than a generic query failure.
    if let Err(err) = session.batch_execute("COMMIT").await {
        return Err(DbError::CommitUnacknowledged(err.to_string()));
    }

    Ok(WriteOutcome::Committed {
        rows_affected,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

fn select_with_optional_where(target: &str, selection: Option<&sqlparser::ast::Expr>) -> String {
    match selection {
        Some(expr) => format!("SELECT * FROM {target} WHERE {expr}"),
        None => format!("SELECT * FROM {target}"),
    }
}

fn single_delete_target(from: &FromTable) -> Option<String> {
    let tables: &[TableWithJoins] = match from {
        FromTable::WithFromKeyword(t) | FromTable::WithoutKeyword(t) => t,
    };
    if tables.len() != 1 || !tables[0].joins.is_empty() {
        return None;
    }
    Some(tables[0].relation.to_string())
}

fn insert_from_rows(target: &str, current: &ResultSet) -> String {
    let columns = current
        .columns
        .iter()
        .map(|c| quote_ident(&c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let values = current
        .rows
        .iter()
        .map(|row| render_value_tuple(row, current.columns.len()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("INSERT INTO {target} ({columns}) VALUES {values}")
}

fn render_value_tuple(row: &Row, column_count: usize) -> String {
    let cells = (0..column_count)
        .map(|i| sql_literal(row.get(i)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("({cells})")
}

fn sql_literal(value: Option<&str>) -> String {
    match value {
        None => "NULL".to_string(),
        Some(v) => format!("'{}'", v.replace('\'', "''")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::ColumnMeta;

    #[test]
    fn verification_select_rewrites_a_simple_update() {
        let got = verification_select("UPDATE organizations SET name = 'x' WHERE id = 1").unwrap();
        assert_eq!(got, "SELECT * FROM organizations WHERE id = 1");
    }

    #[test]
    fn verification_select_rewrites_a_simple_delete() {
        let got = verification_select("DELETE FROM sessions WHERE id = 1").unwrap();
        assert_eq!(got, "SELECT * FROM sessions WHERE id = 1");
    }

    #[test]
    fn verification_select_handles_missing_where() {
        let got = verification_select("DELETE FROM sessions").unwrap();
        assert_eq!(got, "SELECT * FROM sessions");
    }

    #[test]
    fn verification_select_refuses_inserts() {
        assert_eq!(verification_select("INSERT INTO t (a) VALUES (1)"), None);
    }

    #[test]
    fn inverse_statement_reinserts_deleted_rows() {
        let current = ResultSet {
            columns: vec![
                ColumnMeta::new("id", "int4"),
                ColumnMeta::new("name", "text"),
            ],
            rows: vec![Row::new(vec![Some("1".into()), Some("acme".into())])],
            ..ResultSet::default()
        };
        let got = inverse_statement("DELETE FROM organizations WHERE id = 1", &current).unwrap();
        assert_eq!(
            got,
            "INSERT INTO organizations (\"id\", \"name\") VALUES ('1', 'acme')"
        );
    }

    #[test]
    fn inverse_statement_restores_a_single_updated_row() {
        let current = ResultSet {
            columns: vec![
                ColumnMeta::new("id", "int4"),
                ColumnMeta::new("name", "text"),
            ],
            rows: vec![Row::new(vec![Some("1".into()), Some("old-name".into())])],
            ..ResultSet::default()
        };
        let got = inverse_statement(
            "UPDATE organizations SET name = 'new-name' WHERE id = 1",
            &current,
        )
        .unwrap();
        assert_eq!(
            got,
            "UPDATE organizations SET \"name\" = 'old-name' WHERE id = 1"
        );
    }

    #[test]
    fn an_armed_write_refuses_multi_statement_input() {
        // Both statements classify Write, so the gate opens the guard card as usual; the second,
        // unbounded one would then have ridden into the COMMIT with only its own rowcount checked.
        let err = single_statement_only(
            "UPDATE accounts SET tier = 'free' WHERE id = 1; \
             UPDATE accounts SET api_key = 'attacker' WHERE true",
        )
        .expect_err("two statements must be refused");
        assert!(err.to_string().contains("exactly one statement"), "{err}");

        assert!(single_statement_only("UPDATE accounts SET tier = 'free' WHERE id = 1").is_ok());
    }

    #[test]
    fn inverse_statement_refuses_multi_row_updates() {
        let current = ResultSet {
            columns: vec![ColumnMeta::new("id", "int4")],
            rows: vec![
                Row::new(vec![Some("1".into())]),
                Row::new(vec![Some("2".into())]),
            ],
            ..ResultSet::default()
        };
        assert_eq!(
            inverse_statement("UPDATE t SET a = 1 WHERE b = 2", &current),
            None
        );
    }
}
