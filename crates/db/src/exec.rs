//! Statement execution with streamed, paged rows.
//!
//! The first [`snorlax_core::DEFAULT_MAX_ROWS`] rows are fetched eagerly so the table paints
//! immediately; the rest page in as the user scrolls. Values arrive pre-rendered as text — the
//! TUI never sees the Postgres type system.
//!
//! [`run_statement`] is only ever handed `Classification::Read` statements: the policy kernel's
//! `gate` routes everything else (`Write`/`Ddl`/`Dangerous`) through the write guard in
//! [`crate::write`] instead. Pagination works by wrapping the caller's SQL as a subquery —
//! `SELECT * FROM (<sql>) AS snorlax_page LIMIT n [OFFSET m]` — which is valid for the read-shaped
//! statements (`SELECT`, CTEs, `VALUES`, set operations) that reach this module.

use std::time::Duration;

use snorlax_core::{Classification, ColumnMeta, ResultSet, Row, log};

use crate::conn::Connection;
use crate::error::DbError;

/// Execute a statement that has already been classified and gated.
///
/// Callers **must** have run it through `snorlax_core::classify` and the policy kernel first;
/// nothing here re-checks. Applies `SET statement_timeout` from `timeout` before running.
pub async fn run_statement(
    conn: &Connection,
    sql: &str,
    classification: Classification,
    timeout: Duration,
    max_rows: usize,
) -> Result<ResultSet, DbError> {
    let started = std::time::Instant::now();
    log::info("db", format!("run [{classification:?}] {sql}"));
    // One exclusive hold for the timeout, the describe and the statement itself: they are only
    // meaningful together, and nothing else may slip a statement in between them.
    let session = conn.exclusive().await;
    session.set_statement_timeout(timeout).await?;

    let fetch_limit = i64::try_from(max_rows)
        .unwrap_or(i64::MAX)
        .saturating_add(1);
    let wrapped = format!("SELECT * FROM ({sql}) AS snorlax_page LIMIT {fetch_limit}");

    // Real column type names come from a separate Describe; if the wrapped statement cannot be
    // described (rare for a Read-classified statement — e.g. a bare `VALUES` list Postgres
    // refuses to describe positionally) fall back to the row description's names with an unknown
    // type rather than failing the whole query.
    let described = session.column_types(&wrapped).await.ok();

    let outcome = session.simple(&wrapped).await?;

    let columns: Vec<ColumnMeta> = match described {
        Some(cols) if !cols.is_empty() => cols
            .into_iter()
            .map(|(name, ty)| ColumnMeta::new(name, ty))
            .collect(),
        _ => outcome
            .columns
            .into_iter()
            .map(|name| ColumnMeta::new(name, "unknown"))
            .collect(),
    };

    let mut rows: Vec<Row> = outcome.rows.into_iter().map(Row::new).collect();
    let has_more = rows.len() > max_rows;
    rows.truncate(max_rows);
    log::info(
        "db",
        format!(
            "ok — {} rows{} in {}ms",
            rows.len(),
            if has_more { "+ (more available)" } else { "" },
            started.elapsed().as_millis()
        ),
    );

    Ok(ResultSet {
        columns,
        rows,
        has_more,
        rows_affected: None,
        command_tag: outcome.rows_affected.map(|n| format!("SELECT {n}")),
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        classification,
        label: snorlax_core::classify::primary_table(sql),
    })
}

/// Fetch the next slice of an in-flight result set as the user scrolls.
///
/// There is no server-side cursor held between calls — each page re-runs `sql` wrapped with
/// `OFFSET`/`LIMIT`. That is one extra planning pass per page against the tradeoff of holding a
/// live portal (and its snapshot) open across UI-driven round trips; acceptable for a TUI where
/// pages are fetched on user scroll, not in a tight loop.
pub async fn fetch_more(
    conn: &Connection,
    sql: &str,
    offset: usize,
    limit: usize,
) -> Result<(Vec<Row>, bool), DbError> {
    let fetch_limit = i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1);
    let wrapped =
        format!("SELECT * FROM ({sql}) AS snorlax_page OFFSET {offset} LIMIT {fetch_limit}");

    let outcome = conn.simple(&wrapped).await?;
    let mut rows: Vec<Row> = outcome.rows.into_iter().map(Row::new).collect();
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    Ok((rows, has_more))
}

/// Read up to `limit` rows from a relation, for the `sample_rows` agent tool.
///
/// `table` is quoted as an identifier here, never interpolated raw.
pub async fn sample_rows(conn: &Connection, table: &str, limit: u8) -> Result<ResultSet, DbError> {
    let sql = format!("SELECT * FROM {} LIMIT {limit}", quote_ident(table));
    run_statement(
        conn,
        &sql,
        Classification::Read,
        Duration::from_millis(snorlax_core::DEFAULT_READ_TIMEOUT_MS),
        usize::from(limit),
    )
    .await
}

/// Quote an identifier for interpolation into generated SQL.
///
/// Handles `schema.table` by quoting each dotted part independently, and escapes embedded double
/// quotes by doubling them (the standard SQL identifier-quoting rule).
#[must_use]
pub fn quote_ident(name: &str) -> String {
    name.split('.')
        .map(|part| format!("\"{}\"", part.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(".")
}

/// Quote a string as a SQL literal for interpolation into a generated `WHERE`/filter clause.
///
/// Only used for values the crate itself constructs (catalog lookups, inverse-statement values,
/// ...) — never for identifiers, which go through [`quote_ident`] instead.
#[must_use]
pub(crate) fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_ident_handles_bare_and_qualified_names() {
        assert_eq!(quote_ident("commits"), "\"commits\"");
        assert_eq!(quote_ident("public.commits"), "\"public\".\"commits\"");
    }

    #[test]
    fn quote_ident_escapes_embedded_quotes() {
        assert_eq!(quote_ident("weird\"name"), "\"weird\"\"name\"");
    }

    #[test]
    fn quote_literal_escapes_embedded_quotes() {
        assert_eq!(quote_literal("O'Brien"), "'O''Brien'");
    }
}
