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
    /// The connection task died.
    #[error("connection lost")]
    ConnectionLost,
    /// Underlying driver error that does not fit the cases above.
    #[error(transparent)]
    Postgres(#[from] tokio_postgres::Error),
    /// Filesystem error while handling the digest cache.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
