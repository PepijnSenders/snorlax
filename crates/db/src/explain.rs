//! `EXPLAIN` for the agent tool. Never `EXPLAIN ANALYZE` — the tool contract is that it does not
//! execute, and `ANALYZE` would.
//!
//! The tool's argument is the least trusted string in the app: it is written by the model, and it
//! reaches Postgres with no card, no keypress and no policy-kernel decision behind it. So it is
//! never handed to the server as typed. It is parsed, required to be exactly one statement,
//! classified, and then *re-rendered from its own AST* — which is what stops
//! `explain("SELECT 1; <anything>")` from smuggling a second statement past a verdict that was
//! only ever reached about the first.

use sqlparser::ast::Statement;
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

use snorlax_core::Classification;

use crate::conn::Connection;
use crate::error::DbError;

/// Plan `sql` without running it.
pub async fn explain(conn: &Connection, sql: &str) -> Result<String, DbError> {
    let plan_sql = plan_statement(sql)?;
    let outcome = conn.simple(&plan_sql).await?;
    let lines: Vec<String> = outcome
        .rows
        .into_iter()
        .map(|row| row.into_iter().next().flatten().unwrap_or_default())
        .collect();
    Ok(lines.join("\n"))
}

/// Turn the model's string into the exact `EXPLAIN` this tool is allowed to run, or refuse it.
///
/// Pure, so the refusals are testable without a database.
fn plan_statement(sql: &str) -> Result<String, DbError> {
    let statement = single_statement(sql)?;

    // `EXPLAIN EXPLAIN` is not valid Postgres anyway, and accepting an EXPLAIN here would mean
    // reasoning about someone else's options list (`EXPLAIN (ANALYSE) …`) instead of building our
    // own. The tool adds the EXPLAIN; the caller supplies the statement.
    if matches!(statement, Statement::Explain { .. }) {
        return Err(DbError::WriteRefused(
            "pass the statement itself; this tool adds the EXPLAIN (and never ANALYZE)".into(),
        ));
    }

    // Re-render from the AST rather than reusing the caller's text: what gets classified and what
    // gets sent are then the same string by construction.
    let rendered = statement.to_string();
    let classification = snorlax_core::classify(&rendered);
    if !is_explainable(classification) {
        return Err(DbError::WriteRefused(format!(
            "cannot EXPLAIN a {} statement",
            classification.label()
        )));
    }

    Ok(format!("EXPLAIN (VERBOSE, COSTS) {rendered}"))
}

/// Parse `sql` and insist it holds exactly one statement.
///
/// Anything that reaches [`crate::conn::Exclusive::simple`] runs under the simple query protocol,
/// which executes every `;`-separated statement in the string. So any SQL this crate did not build
/// itself has to be pinned to a single statement before it gets there.
pub(crate) fn single_statement(sql: &str) -> Result<Statement, DbError> {
    let mut statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).map_err(|err| {
        DbError::WriteRefused(format!("could not be parsed as PostgreSQL: {err}"))
    })?;
    match statements.len() {
        1 => Ok(statements.remove(0)),
        0 => Err(DbError::WriteRefused("no statement to run".into())),
        n => Err(DbError::WriteRefused(format!(
            "expected exactly one statement, got {n} — multi-statement input is never run"
        ))),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn refusal(sql: &str) -> String {
        match plan_statement(sql) {
            Ok(plan) => panic!("expected a refusal for {sql:?}, got {plan:?}"),
            Err(err) => err.to_string(),
        }
    }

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
    fn a_plain_select_is_wrapped_in_explain() {
        assert_eq!(
            plan_statement("select 1").ok().as_deref(),
            Some("EXPLAIN (VERBOSE, COSTS) SELECT 1")
        );
    }

    #[test]
    fn trailing_statements_cannot_ride_along() {
        // Only the first statement would have been prefixed by EXPLAIN; every one after the
        // semicolon would have run for real under the simple query protocol.
        let message =
            refusal("SELECT 1; SELECT set_config('default_transaction_read_only','off',false)");
        assert!(message.contains("one statement"), "{message}");
        assert!(
            refusal("SELECT 1; EXPLAIN (ANALYSE) DELETE FROM users WHERE true")
                .contains("one statement")
        );
    }

    #[test]
    fn analyze_is_refused_in_every_spelling() {
        // Both the British spelling and the parenthesised option form used to slip through a
        // `contains("ANALYZE")` text check.
        for sql in [
            "EXPLAIN ANALYZE DELETE FROM t WHERE id = 1",
            "EXPLAIN (ANALYZE) DELETE FROM t WHERE id = 1",
            "EXPLAIN (ANALYSE) DELETE FROM t WHERE id = 1",
            "explain (format json, analyze) select 1",
        ] {
            let message = refusal(sql);
            assert!(message.contains("this tool adds the EXPLAIN"), "{sql}");
        }
    }

    #[test]
    fn a_table_named_after_analyze_is_not_refused() {
        // The old substring check refused this too, which is the other half of it being wrong.
        assert_eq!(
            plan_statement("select * from analyze_runs").ok().as_deref(),
            Some("EXPLAIN (VERBOSE, COSTS) SELECT * FROM analyze_runs")
        );
    }

    #[test]
    fn dangerous_statements_are_still_refused() {
        assert!(refusal("DROP TABLE users").contains("dangerous"));
        assert!(
            refusal("SELECT set_config('default_transaction_read_only','off',false)")
                .contains("dangerous")
        );
    }

    #[test]
    fn unparseable_input_is_refused_rather_than_forwarded() {
        assert!(refusal("¯\\_(ツ)_/¯").contains("could not be parsed"));
    }
}
