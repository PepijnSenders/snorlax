//! Connection setup — layer 1 of the write guard.
//!
//! Every session opens with `SET SESSION default_transaction_read_only = on`, so Postgres itself
//! refuses writes regardless of what the model produced. [`Connection::arm_write`] flips the GUC
//! off for exactly one statement and [`Connection::relock`] puts it back; both are called only by
//! [`crate::write::run_armed`].

use std::time::Duration;

use snorlax_core::ConnectionInfo;

use crate::error::DbError;

/// A live Postgres session, pinned read-only.
pub struct Connection {
    _private: (),
}

impl Connection {
    /// Dial `dsn`, negotiate TLS when the DSN asks for it, and pin the session read-only.
    ///
    /// The `tokio_postgres::Connection` half is spawned onto the current runtime; if it dies,
    /// subsequent calls fail with [`DbError::ConnectionLost`].
    pub async fn connect(dsn: &str) -> Result<Self, DbError> {
        let _ = dsn;
        todo!("dial postgres, spawn the connection task, SET default_transaction_read_only = on")
    }

    /// Status-bar metadata: `user@host:port/db`, TLS, server version, connect time.
    #[must_use]
    pub fn info(&self) -> &ConnectionInfo {
        todo!("return the ConnectionInfo captured at connect time")
    }

    /// True while the underlying connection task is alive.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        todo!("check the connection task handle")
    }

    /// `SET statement_timeout`, applied per statement by the exec layer.
    pub async fn set_statement_timeout(&self, timeout: Duration) -> Result<(), DbError> {
        let _ = timeout;
        todo!("SET statement_timeout")
    }

    /// Flip `default_transaction_read_only` off for exactly one statement.
    ///
    /// Only [`crate::write::run_armed`] may call this, and it always pairs with
    /// [`Connection::relock`] on every exit path.
    #[allow(
        dead_code,
        reason = "called from write::run_armed, which is still todo!()"
    )]
    pub(crate) async fn arm_write(&self) -> Result<(), DbError> {
        todo!("SET SESSION default_transaction_read_only = off")
    }

    /// Restore the read-only guard. Infallible from the caller's point of view: a failure here
    /// invalidates the connection rather than leaving it silently writable.
    #[allow(
        dead_code,
        reason = "called from write::run_armed, which is still todo!()"
    )]
    pub(crate) async fn relock(&self) -> Result<(), DbError> {
        todo!("SET SESSION default_transaction_read_only = on, or drop the connection")
    }

    /// True when the session is currently pinned read-only. Asserted after every armed write.
    pub async fn is_read_only(&self) -> Result<bool, DbError> {
        todo!("SHOW default_transaction_read_only")
    }

    /// Close the session.
    pub async fn close(self) -> Result<(), DbError> {
        todo!("drop the client and await the connection task")
    }
}
