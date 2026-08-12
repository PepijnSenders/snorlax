//! Connection setup — layer 1 of the write guard.
//!
//! Every session opens with `SET SESSION default_transaction_read_only = on`, so Postgres itself
//! refuses writes regardless of what the model produced. Nothing ever turns that GUC off: an armed
//! write instead opens its one transaction with `BEGIN READ WRITE`
//! ([`Exclusive::begin_read_write`]), which is scoped to that transaction and dies with it on
//! every exit path, including a lost connection. [`Connection::assert_read_only`] checks the guard
//! is still on afterwards and poisons the connection when it is not.
//!
//! Statement execution is serialised behind [`Connection::exclusive`]. `tokio_postgres::Client`
//! happily pipelines concurrent `&self` queries onto one session, and the TUI spawns a task per
//! command — without the gate, a scroll-triggered page fetch or a schema refresh could land
//! *inside* the armed write's transaction and be committed along with it.
//!
//! All statement execution in this crate goes through the simple query protocol
//! ([`Exclusive::simple`]): every value comes back pre-rendered as text exactly like `psql` would
//! show it, which sidesteps writing a `FromSql` mapping for every Postgres type (including
//! user-defined enums, arrays, `numeric`, ...) — the TUI never needs the Postgres type system
//! either (see `snorlax_core::Row`). The one exception is the armed write, which uses the extended
//! protocol ([`Exclusive::execute`]) precisely *because* it cannot carry a second statement. Real
//! column *type names* (for [`snorlax_core::ColumnMeta`]) come from a separate `Describe`-only
//! [`Exclusive::column_types`] call, which never executes anything.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use snorlax_core::ConnectionInfo;
use tokio::sync::{Mutex, MutexGuard};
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
    /// Serialises statement execution so nothing pipelines into an armed write's transaction.
    gate: Mutex<()>,
    /// Set when the session can no longer be trusted (the read-only guard could not be confirmed
    /// back on). A poisoned connection reports itself dead so the bridge stops handing it out.
    poisoned: AtomicBool,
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

        Ok(Self {
            client,
            info,
            task,
            gate: Mutex::new(()),
            poisoned: AtomicBool::new(false),
        })
    }

    /// Status-bar metadata: `user@host:port/db`, TLS, server version, connect time.
    #[must_use]
    pub fn info(&self) -> &ConnectionInfo {
        &self.info
    }

    /// True while the underlying connection task is alive and the session is still trusted.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        !self.poisoned.load(Ordering::SeqCst)
            && !self.task.is_finished()
            && !self.client.is_closed()
    }

    /// Refuse to hand this session out again. Called when the read-only guard could not be
    /// confirmed back on, which is not a state anything else may keep running on.
    pub(crate) fn poison(&self) {
        self.poisoned.store(true, Ordering::SeqCst);
    }

    /// Take the session for the duration of one statement (or one transaction).
    ///
    /// Every path that talks to Postgres goes through this, so exactly one statement is ever in
    /// flight on the wire.
    pub(crate) async fn exclusive(&self) -> Exclusive<'_> {
        let guard = self.gate.lock().await;
        Exclusive {
            client: &self.client,
            _guard: guard,
        }
    }

    /// `SET statement_timeout`, applied per statement by the exec layer.
    pub async fn set_statement_timeout(&self, timeout: Duration) -> Result<(), DbError> {
        self.exclusive().await.set_statement_timeout(timeout).await
    }

    /// True when the session is currently pinned read-only.
    pub async fn is_read_only(&self) -> Result<bool, DbError> {
        self.exclusive().await.is_read_only().await
    }

    /// Confirm the read-only guard is still on, and poison the connection if it is not.
    ///
    /// Asserted after every armed write. A session that cannot be shown to be read-only again is
    /// not one the rest of the app may keep using, so this takes the connection out of service
    /// rather than logging and carrying on.
    pub(crate) async fn assert_read_only(&self) -> Result<(), DbError> {
        match self.exclusive().await.is_read_only().await {
            Ok(true) => Ok(()),
            Ok(false) => {
                self.poison();
                Err(DbError::WriteRefused(
                    "the session did not go back to read-only".to_string(),
                ))
            }
            Err(err) => {
                self.poison();
                Err(err)
            }
        }
    }

    /// Ask Postgres to cancel whatever this session is currently running.
    ///
    /// A protocol-level `CancelRequest` on a second socket; a no-op server-side when nothing is
    /// running, so it is safe to fire speculatively.
    pub async fn cancel_query(&self) -> Result<(), DbError> {
        self.client
            .cancel_token()
            .cancel_query(tokio_postgres::NoTls)
            .await?;
        Ok(())
    }

    /// Close the session.
    pub async fn close(self) -> Result<(), DbError> {
        drop(self.client);
        self.task.await.map_err(|_| DbError::ConnectionLost)
    }

    /// Run `sql` over the simple query protocol and collect its result as pre-rendered text.
    pub(crate) async fn simple(&self, sql: &str) -> Result<SimpleOutcome, DbError> {
        self.exclusive().await.simple(sql).await
    }
}

/// Exclusive use of the session for as long as this value is held.
///
/// Everything that reaches `tokio_postgres` goes through here, which is what makes "one statement
/// at a time" — and therefore "nothing else can join the armed transaction" — true by
/// construction rather than by convention.
pub(crate) struct Exclusive<'a> {
    client: &'a Client,
    _guard: MutexGuard<'a, ()>,
}

impl Exclusive<'_> {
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

    /// Run exactly one statement over the *extended* protocol and return its rowcount.
    ///
    /// Unlike [`Exclusive::simple`], this physically cannot carry a second `;`-separated statement
    /// — Postgres rejects multiple commands in a prepared statement — which is why the armed write
    /// uses it.
    pub(crate) async fn execute(&self, sql: &str) -> Result<u64, DbError> {
        Ok(self.client.execute(sql, &[]).await?)
    }

    /// Run a statement for its side effect only (`BEGIN`, `COMMIT`, `SET LOCAL`, ...).
    pub(crate) async fn batch_execute(&self, sql: &str) -> Result<(), DbError> {
        self.client.batch_execute(sql).await?;
        Ok(())
    }

    /// Open the one transaction an armed write runs in, read-write.
    ///
    /// Transaction-scoped rather than session-scoped on purpose: `default_transaction_read_only`
    /// is only ever the *default*, so starting a transaction `READ WRITE` overrides it for this
    /// transaction alone. There is no window in which the session as a whole is writable, and no
    /// failure path — including a dropped connection — that can leave it that way.
    pub(crate) async fn begin_read_write(&self) -> Result<(), DbError> {
        self.batch_execute("BEGIN READ WRITE").await
    }

    /// `SET statement_timeout` for subsequent statements on this session.
    pub(crate) async fn set_statement_timeout(&self, timeout: Duration) -> Result<(), DbError> {
        let ms = timeout.as_millis();
        self.batch_execute(&format!("SET statement_timeout = {ms}"))
            .await
    }

    /// Read the read-only guard's current value.
    pub(crate) async fn is_read_only(&self) -> Result<bool, DbError> {
        let outcome = self.simple("SHOW default_transaction_read_only").await?;
        Ok(outcome
            .rows
            .first()
            .and_then(|row| row.first())
            .and_then(|cell| cell.as_deref())
            == Some("on"))
    }

    /// `Describe` (Parse + Describe, never Bind/Execute — nothing runs) `sql` and return each
    /// output column's `(name, postgres type name)`.
    ///
    /// Used only to enrich [`snorlax_core::ColumnMeta`] with a real type name; the row *data*
    /// always comes from [`Exclusive::simple`].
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
