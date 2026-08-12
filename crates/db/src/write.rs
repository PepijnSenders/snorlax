//! The write guard's agentic pre-flight (evidence) and armed runner (layers 1 and 3).
//!
//! Nothing in this module may be reached until the policy kernel returned
//! [`snorlax_core::ExecutionGate::RequireUnlock`] *and* the user typed
//! [`snorlax_core::UNLOCK_PHRASE`]. The runner is the only caller of
//! `Connection::arm_write`/`relock`, and it relocks on every exit path including panics-as-errors.

use snorlax_core::{WriteOutcome, WritePreflight, WriteRequest};

use crate::conn::Connection;
use crate::error::DbError;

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
    let _ = (conn, sql, model_inverse, model_expected_rowcount);
    todo!("derive the verification select, count matches, sample current values, build the inverse")
}

/// Build the read-only `SELECT` that measures a write's blast radius.
///
/// `UPDATE t SET a = 1 WHERE b = 2` → `SELECT * FROM t WHERE b = 2`. Returns `None` when the
/// statement's shape does not permit it (multi-table, `MERGE`, DDL); the card then reports an
/// unknown blast radius rather than guessing.
#[must_use]
pub fn verification_select(sql: &str) -> Option<String> {
    let _ = sql;
    todo!("rewrite the write's target + WHERE into a SELECT using the sqlparser AST")
}

/// Construct a statement that would undo `sql`, given the current values captured by the
/// verification select. Returns `None` when the write is not invertible.
#[must_use]
pub fn inverse_statement(sql: &str, current: &snorlax_core::ResultSet) -> Option<String> {
    let _ = (sql, current);
    todo!("build the inverse UPDATE/INSERT from the captured rows")
}

/// Run an armed write.
///
/// `arm → BEGIN → SET LOCAL statement_timeout → statement → verify rowcount == expected →
/// COMMIT (ROLLBACK on mismatch or error) → relock`. The relock happens on every path.
pub async fn run_armed(conn: &Connection, request: &WriteRequest) -> Result<WriteOutcome, DbError> {
    let _ = (conn, request);
    todo!("arm, run inside a transaction, verify the rowcount, commit or roll back, always relock")
}
