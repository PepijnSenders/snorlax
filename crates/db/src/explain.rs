//! `EXPLAIN` for the agent tool. Never `EXPLAIN ANALYZE` — the tool contract is that it does not
//! execute, and `ANALYZE` would.
//!
//! The tool's argument is the least trusted string in the app: it is written by the model, and it
//! reaches Postgres with no card, no keypress and no policy-kernel decision behind it. So it is
//! never handed to the server as typed. Every statement in it is parsed, classified, and then
//! *re-rendered from its own AST* into its own `EXPLAIN` — which is what stops
//! `explain("SELECT 1; <anything>")` from smuggling a second statement past a verdict that was
//! only ever reached about the first.

use sqlparser::ast::Statement;
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

use snorlax_core::Classification;

use crate::conn::Connection;
use crate::error::DbError;

/// Plan `sql` without running it.
///
/// Accepts a read-only batch as well as a single statement, because that is a shape the model is
/// now asked to produce: refusing to explain what it was told to propose sent it round in circles.
/// Each statement is parsed, classified and re-rendered independently, so the batch gets exactly
/// the per-statement guarantee a lone statement gets — never a verdict about one applied to
/// another.
pub async fn explain(conn: &Connection, sql: &str) -> Result<String, DbError> {
    let plans = plan_statements(sql)?;
    let multiple = plans.len() > 1;

    let mut out = String::new();
    for (index, plan_sql) in plans.into_iter().enumerate() {
        let outcome = conn.simple(&plan_sql).await?;
        if multiple {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(&format!("-- statement {}\n", index + 1));
        }
        for row in outcome.rows {
            out.push_str(&row.into_iter().next().flatten().unwrap_or_default());
            out.push('\n');
        }
    }
    Ok(out.trim_end().to_string())
}

/// Turn the model's string into one `EXPLAIN` per statement, or refuse the whole thing.
fn plan_statements(sql: &str) -> Result<Vec<String>, DbError> {
    let statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).map_err(|err| {
        DbError::WriteRefused(format!("could not be parsed as PostgreSQL: {err}"))
    })?;
    if statements.is_empty() {
        return Err(DbError::WriteRefused("no statement to plan".into()));
    }
    statements.into_iter().map(plan_one).collect()
}

/// Turn one parsed statement into the exact `EXPLAIN` this tool is allowed to run, or refuse it.
///
/// Pure, so the refusals are testable without a database.
fn plan_one(statement: Statement) -> Result<String, DbError> {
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
        match plan_statements(sql) {
            Ok(plan) => panic!("expected a refusal for {sql:?}, got {plan:?}"),
            Err(err) => err.to_string(),
        }
    }

    #[track_caller]
    fn plan_statement(sql: &str) -> Result<String, DbError> {
        let mut plans = plan_statements(sql)?;
        assert_eq!(plans.len(), 1, "expected a single statement for {sql:?}");
        Ok(plans.remove(0))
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
    fn every_statement_of_a_batch_is_judged_on_its_own() {
        // A batch is explainable, but a verdict reached about the first statement is never
        // extended to the second: each is parsed, classified and re-rendered by itself.
        let message =
            refusal("SELECT 1; SELECT set_config('default_transaction_read_only','off',false)");
        assert!(message.contains("dangerous"), "{message}");
        assert!(
            refusal("SELECT 1; EXPLAIN (ANALYSE) DELETE FROM users WHERE true")
                .contains("this tool adds the EXPLAIN")
        );
        assert!(refusal("SELECT 1; DROP TABLE users").contains("dangerous"));
    }

    #[test]
    fn a_read_only_batch_becomes_one_explain_per_statement() {
        // The shape the model is now asked to produce; refusing it sent it round in circles.
        let plans =
            plan_statements("SELECT 1; SELECT 2").expect("a read-only batch is explainable");
        assert_eq!(
            plans,
            vec![
                "EXPLAIN (VERBOSE, COSTS) SELECT 1".to_string(),
                "EXPLAIN (VERBOSE, COSTS) SELECT 2".to_string(),
            ]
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
