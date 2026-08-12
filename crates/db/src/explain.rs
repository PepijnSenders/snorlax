//! `EXPLAIN` for the agent tool. Never `EXPLAIN ANALYZE` — the tool contract is that it does not
//! execute, and `ANALYZE` would.

use snorlax_core::Classification;

use crate::conn::Connection;
use crate::error::DbError;

/// Plan `sql` without running it.
///
/// Rejects input that classifies as anything other than a plain statement it can safely wrap, and
/// always rejects text that already contains `ANALYZE`.
pub async fn explain(conn: &Connection, sql: &str) -> Result<String, DbError> {
    if contains_analyze(sql) {
        return Err(DbError::WriteRefused(
            "EXPLAIN ANALYZE executes the statement; only plain EXPLAIN is allowed here".into(),
        ));
    }

    let classification = snorlax_core::classify(sql);
    if !is_explainable(classification) {
        return Err(DbError::WriteRefused(format!(
            "cannot EXPLAIN a {} statement",
            classification.label()
        )));
    }

    let plan_sql = format!("EXPLAIN (VERBOSE, COSTS) {sql}");
    let outcome = conn.simple(&plan_sql).await?;
    let lines: Vec<String> = outcome
        .rows
        .into_iter()
        .map(|row| row.into_iter().next().flatten().unwrap_or_default())
        .collect();
    Ok(lines.join("\n"))
}

/// Guard used by [`explain`]: true when this statement may be handed to `EXPLAIN`.
///
/// Postgres's `EXPLAIN` only accepts `SELECT`/CTEs/`VALUES` and bounded DML
/// (`INSERT`/`UPDATE`/`DELETE`/`MERGE`) — not `ALTER`/`CREATE`/`DROP`/session-state statements, so
/// `Ddl` and `Dangerous` are refused here even though some individual `Ddl` statements
/// (`CREATE TABLE AS`) technically are explainable; the agent tool only ever needs this for
/// candidate queries it is about to propose, which are `Read` or `Write`.
#[must_use]
pub fn is_explainable(classification: Classification) -> bool {
    matches!(classification, Classification::Read | Classification::Write)
}

fn contains_analyze(sql: &str) -> bool {
    sql.to_uppercase().contains("ANALYZE")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_and_write_statements_are_explainable() {
        assert!(is_explainable(Classification::Read));
        assert!(is_explainable(Classification::Write));
    }

    #[test]
    fn ddl_and_dangerous_statements_are_not_explainable() {
        assert!(!is_explainable(Classification::Ddl));
        assert!(!is_explainable(Classification::Dangerous));
    }

    #[test]
    fn analyze_is_detected_case_insensitively() {
        assert!(contains_analyze("EXPLAIN ANALYZE SELECT 1"));
        assert!(contains_analyze("explain analyze select 1"));
        assert!(!contains_analyze("SELECT 1"));
    }
}
