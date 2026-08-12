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
    let _ = (conn, sql);
    todo!("classify, refuse EXPLAIN ANALYZE, run `EXPLAIN (VERBOSE, COSTS)` and join the rows")
}

/// Guard used by [`explain`]: true when this statement may be handed to `EXPLAIN`.
#[must_use]
pub fn is_explainable(classification: Classification) -> bool {
    let _ = classification;
    todo!("permit anything EXPLAIN can plan without side effects")
}
