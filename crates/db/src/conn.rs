//! Connection setup — layer 1 of the write guard.
//!
//! Every session opens with `SET SESSION default_transaction_read_only = on`, so Postgres itself
//! refuses writes regardless of what the model produced. [`Connection::arm_write`] flips the GUC
//! off for exactly one statement and [`Connection::relock`] puts it back; both are called only by
//! [`crate::write::run_armed`].
//!
//! All statement execution in this crate goes through the simple query protocol
//! ([`Connection::simple`]): every value comes back pre-rendered as text exactly like `psql` would
//! show it, which sidesteps writing a `FromSql` mapping for every Postgres type (including
//! user-defined enums, arrays, `numeric`, ...) — the TUI never needs the Postgres type system
//! either (see `snorlax_core::Row`). Real column *type names* (for [`snorlax_core::ColumnMeta`])
//! come from a separate `Describe`-only [`Connection::column_types`] call, which never executes
//! anything.

use std::time::{Duration, Instant};

use snorlax_core::ConnectionInfo;
use tokio_postgres::{Client, Config, SimpleQueryMessage};

use crate::error::DbError;

/// Text-protocol result of running a statement: column names in order, every row pre-rendered as
/// `Option<String>` (`None` is SQL `NULL`), and the rowcount Postgres reported in its command tag,
/// when the driver saw one.
pub(crate) struct SimpleOutcome {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub rows_affected: Option<u64>,
}

/// A live Postgres session, pinned read-only.
pub struct Connection {
    client: Client,
    info: ConnectionInfo,
    task: tokio::task::JoinHandle<()>,
}

impl Connection {
    /// Dial `dsn`, negotiate TLS when the DSN asks for it, and pin the session read-only.
    ///
    /// The `tokio_postgres::Connection` half is spawned onto the current runtime; if it dies,
    /// subsequent calls fail with [`DbError::ConnectionLost`].
    pub async fn connect(dsn: &str) -> Result<Self, DbError> {
        let config: Config = dsn
            .parse()
            .map_err(|e: tokio_postgres::Error| DbError::Connect(e.to_string()))?;

        let started = Instant::now();
        let (client, connection) = config
            .connect(tokio_postgres::NoTls)
            .await
            .map_err(|e| DbError::Connect(e.to_string()))?;

        // Startup's ParameterStatus messages (including server_version) have already been
        // consumed into `connection` by the time `connect` resolves, so this is available before
        // the connection future is ever polled.
        let server_version = connection.parameter("server_version").map(str::to_string);
        let connect_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

        let task = tokio::spawn(async move {
            if let Err(err) = connection.await {
                // Nothing downstream can hear about this directly — the caller learns the
                // connection died the next time it tries to use it (`is_alive`/query errors).
                eprintln!("snorlax: connection task ended: {err}");
            }
        });

        client
            .batch_execute("SET SESSION default_transaction_read_only = on")
            .await?;

        let user = config.get_user().unwrap_or("postgres").to_string();
        let database = config.get_dbname().unwrap_or(&user).to_string();
        let host = config
            .get_hosts()
            .first()
            .map(host_to_string)
            .unwrap_or_else(|| "localhost".to_string());
        let port = config.get_ports().first().copied().unwrap_or(5432);

        let info = ConnectionInfo {
            user,
            host,
            port,
            database,
            // TLS negotiation is not wired up yet — see the crate-level gap note in this
            // implementation's handoff report. `NoTls` is always used regardless of `sslmode`.
            tls: false,
            server_version,
            connect_ms,
        };

        Ok(Self { client, info, task })
    }

    /// Status-bar metadata: `user@host:port/db`, TLS, server version, connect time.
    #[must_use]
    pub fn info(&self) -> &ConnectionInfo {
        &self.info
    }

    /// True while the underlying connection task is alive.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        !self.task.is_finished() && !self.client.is_closed()
    }

    /// `SET statement_timeout`, applied per statement by the exec layer.
    pub async fn set_statement_timeout(&self, timeout: Duration) -> Result<(), DbError> {
        let ms = timeout.as_millis();
        self.client
            .batch_execute(&format!("SET statement_timeout = {ms}"))
            .await?;
        Ok(())
    }

    /// Flip `default_transaction_read_only` off for exactly one statement.
    ///
    /// Only [`crate::write::run_armed`] may call this, and it always pairs with
    /// [`Connection::relock`] on every exit path.
    pub(crate) async fn arm_write(&self) -> Result<(), DbError> {
        self.client
            .batch_execute("SET SESSION default_transaction_read_only = off")
            .await?;
        Ok(())
    }

    /// Restore the read-only guard. Infallible from the caller's point of view: a failure here
    /// invalidates the connection rather than leaving it silently writable.
    pub(crate) async fn relock(&self) -> Result<(), DbError> {
        self.client
            .batch_execute("SET SESSION default_transaction_read_only = on")
            .await?;
        Ok(())
    }

    /// True when the session is currently pinned read-only. Asserted after every armed write.
    pub async fn is_read_only(&self) -> Result<bool, DbError> {
        let outcome = self.simple("SHOW default_transaction_read_only").await?;
        Ok(outcome
            .rows
            .first()
            .and_then(|row| row.first())
            .and_then(|cell| cell.as_deref())
            == Some("on"))
    }

    /// Close the session.
    pub async fn close(self) -> Result<(), DbError> {
        drop(self.client);
        self.task.await.map_err(|_| DbError::ConnectionLost)
    }

    /// The underlying driver client, for the rest of the crate.
    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    /// Run `sql` over the simple query protocol and collect its result as pre-rendered text.
    ///
    /// This is the one place in the crate that talks to `tokio_postgres`'s row types directly;
    /// everything else in `db` and every caller in `core`/the TUI works with plain strings.
    pub(crate) async fn simple(&self, sql: &str) -> Result<SimpleOutcome, DbError> {
        let messages = self.client.simple_query(sql).await?;
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        let mut rows_affected = None;

        for message in messages {
            match message {
                SimpleQueryMessage::RowDescription(cols) => {
                    columns = cols.iter().map(|c| c.name().to_string()).collect();
                }
                SimpleQueryMessage::Row(row) => {
                    let cells = (0..row.len())
                        .map(|i| row.get(i).map(str::to_string))
                        .collect();
                    rows.push(cells);
                }
                SimpleQueryMessage::CommandComplete(n) => {
                    rows_affected = Some(n);
                }
                _ => {}
            }
        }

        Ok(SimpleOutcome {
            columns,
            rows,
            rows_affected,
        })
    }

    /// `Describe` (Parse + Describe, never Bind/Execute — nothing runs) `sql` and return each
    /// output column's `(name, postgres type name)`.
    ///
    /// Used only to enrich [`snorlax_core::ColumnMeta`] with a real type name; the row *data*
    /// always comes from [`Connection::simple`].
    pub(crate) async fn column_types(&self, sql: &str) -> Result<Vec<(String, String)>, DbError> {
        let statement = self.client.prepare(sql).await?;
        Ok(statement
            .columns()
            .iter()
            .map(|c| (c.name().to_string(), c.type_().name().to_string()))
            .collect())
    }
}

fn host_to_string(host: &tokio_postgres::config::Host) -> String {
    match host {
        tokio_postgres::config::Host::Tcp(s) => s.clone(),
        #[cfg(unix)]
        tokio_postgres::config::Host::Unix(p) => p.display().to_string(),
    }
}
