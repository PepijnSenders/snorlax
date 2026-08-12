//! Statement execution with streamed, paged rows.
//!
//! The first [`snorlax_core::DEFAULT_MAX_ROWS`] rows are fetched eagerly so the table paints
//! immediately; the rest page in as the user scrolls. Values arrive pre-rendered as text — the
//! TUI never sees the Postgres type system.

use std::time::Duration;

use snorlax_core::{Classification, ResultSet, Row};
use tokio_postgres::Row as PgRow;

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
    let _ = (conn, sql, classification, timeout, max_rows);
    todo!("set the timeout, open a portal, fetch max_rows, render cells, build the ResultSet")
}

/// Fetch the next slice of an in-flight result set as the user scrolls.
pub async fn fetch_more(
    conn: &Connection,
    sql: &str,
    offset: usize,
    limit: usize,
) -> Result<(Vec<Row>, bool), DbError> {
    let _ = (conn, sql, offset, limit);
    todo!("continue the portal (or re-run with OFFSET/LIMIT) and return rows plus has_more")
}

/// Read up to `limit` rows from a relation, for the `sample_rows` agent tool.
///
/// `table` is quoted as an identifier here, never interpolated raw.
pub async fn sample_rows(conn: &Connection, table: &str, limit: u8) -> Result<ResultSet, DbError> {
    let _ = (conn, table, limit);
    todo!("SELECT * FROM <quoted table> LIMIT $1")
}

/// Render one driver row into the pre-stringified [`Row`] the TUI holds.
#[must_use]
pub fn render_row(row: &PgRow) -> Row {
    let _ = row;
    todo!("format each column by its postgres type, NULL -> None")
}

/// Quote an identifier for interpolation into generated SQL.
#[must_use]
pub fn quote_ident(name: &str) -> String {
    let _ = name;
    todo!("double-quote and escape embedded quotes, handling schema.table")
}
