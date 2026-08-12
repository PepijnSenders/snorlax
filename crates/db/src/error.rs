//! Errors surfaced into the transcript as error lines. Never a panic.

use thiserror::Error;

/// Anything that can go wrong talking to Postgres.
#[derive(Debug, Error)]
pub enum DbError {
    /// The DSN could not be parsed or the server could not be reached.
    #[error("could not connect: {0}")]
    Connect(String),
    /// A statement failed. Carries the postgres message verbatim.
    #[error("{message}")]
    Query {
        /// Postgres error message.
        message: String,
        /// SQLSTATE, when the server supplied one.
        code: Option<String>,
    },
    /// `statement_timeout` fired.
    #[error("statement timed out after {0}ms")]
    Timeout(u64),
    /// Introspection returned something the digest builder cannot make sense of.
    #[error("schema introspection failed: {0}")]
    Introspect(String),
    /// The digest cache could not be read or written. Non-fatal; the caller rebuilds.
    #[error("schema cache: {0}")]
    Cache(String),
    /// A write was refused before it reached the server.
    #[error("write refused: {0}")]
    WriteRefused(String),
    /// The armed transaction was rolled back.
    #[error("rolled back: {0}")]
    RolledBack(String),
    /// `COMMIT` was sent but never acknowledged, so the write may or may not have been applied.
    #[error(
        "the COMMIT was not acknowledged — the write may or may not have been applied; check \
         before retrying ({0})"
    )]
    CommitUnacknowledged(String),
    /// An armed write failed *and* the read-only guard could not be confirmed back on afterwards.
    #[error(
        "{transaction} — and the read-only guard could not be confirmed afterwards ({guard}); \
         the connection has been taken out of service, restart snorlax"
    )]
    WriteGuardUnconfirmed {
        /// What the armed transaction itself reported.
        transaction: String,
        /// Why the guard could not be confirmed.
        guard: String,
    },
    /// The connection task died.
    #[error("connection lost")]
    ConnectionLost,
    /// Underlying driver error that does not fit the cases above.
    #[error("{}", pg_message(.0))]
    Postgres(#[from] tokio_postgres::Error),
    /// Filesystem error while handling the digest cache.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Render a driver error the way the transcript needs it.
///
/// `tokio_postgres::Error`'s own `Display` is the literal string `"db error"` — the message,
/// detail, hint and SQLSTATE all live one level down, in the `DbError` it wraps. Surfacing that
/// wrapper verbatim would make every failed statement in the TUI read `db error`, so unwrap it
/// here, once, for every path that produces one.
fn pg_message(error: &tokio_postgres::Error) -> String {
    let Some(db) = error.as_db_error() else {
        return match std::error::Error::source(error) {
            Some(source) => format!("{error}: {source}"),
            None => error.to_string(),
        };
    };

    let mut out = db.message().to_string();
    if let Some(detail) = db.detail() {
        out.push_str(&format!(" — {detail}"));
    }
    if let Some(hint) = db.hint() {
        out.push_str(&format!(" (hint: {hint})"));
    }
    format!("{out} [{}]", db.code().code())
}
