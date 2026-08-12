//! The SQLite history database.
//!
//! Two tables: `entries` (one row per turn) and `session_summaries` (one row per past session).
//! Both keyed by profile so several databases can share one file without bleeding context.

use snorlax_core::{HistoryEntry, HistoryQuery, NewHistoryEntry, SessionSummary};

use crate::error::StoreError;

/// An open history database.
pub struct HistoryStore {
    _private: (),
}

impl HistoryStore {
    /// Open (creating and migrating as needed) the database at the default location.
    pub fn open() -> Result<Self, StoreError> {
        todo!("open paths::history_db(), run migrate()")
    }

    /// Open an explicit path. Used by tests with `:memory:`.
    pub fn open_at(path: &str) -> Result<Self, StoreError> {
        let _ = path;
        todo!("rusqlite::Connection::open, run migrate()")
    }

    /// Create tables and indexes if they are missing.
    #[allow(
        dead_code,
        reason = "called from open()/open_at(), which are still todo!()"
    )]
    fn migrate(&self) -> Result<(), StoreError> {
        todo!(
            "CREATE TABLE IF NOT EXISTS entries / session_summaries + indexes on (profile, created_at)"
        )
    }

    /// Append a turn. Returns the new rowid.
    pub fn record(&self, entry: &NewHistoryEntry) -> Result<i64, StoreError> {
        let _ = entry;
        todo!("INSERT INTO entries, returning last_insert_rowid()")
    }

    /// Most recent entries for a profile, newest first. This is what rides in the startup context.
    pub fn recent(&self, profile: &str, limit: usize) -> Result<Vec<HistoryEntry>, StoreError> {
        let _ = (profile, limit);
        todo!("SELECT ... ORDER BY created_at DESC LIMIT ?")
    }

    /// Run a [`HistoryQuery`]: filters in SQL, fuzzy ranking in
    /// [`crate::search`].
    pub fn query(&self, query: &HistoryQuery) -> Result<Vec<HistoryEntry>, StoreError> {
        let _ = query;
        todo!("apply profile/before/limit in SQL and return candidates for fuzzy ranking")
    }

    /// Delete one entry (`d` in the history overlay).
    pub fn delete(&self, id: i64) -> Result<(), StoreError> {
        let _ = id;
        todo!("DELETE FROM entries WHERE id = ?")
    }

    /// How many distinct sessions this profile has, for the startup line.
    pub fn session_count(&self, profile: &str) -> Result<usize, StoreError> {
        let _ = profile;
        todo!("SELECT count(DISTINCT session_id) FROM entries WHERE profile = ?")
    }

    /// Store or replace a session summary.
    pub fn upsert_summary(&self, summary: &SessionSummary) -> Result<(), StoreError> {
        let _ = summary;
        todo!("INSERT ... ON CONFLICT(session_id) DO UPDATE")
    }

    /// Summaries for a profile, newest first.
    pub fn summaries(
        &self,
        profile: &str,
        limit: usize,
    ) -> Result<Vec<SessionSummary>, StoreError> {
        let _ = (profile, limit);
        todo!("SELECT FROM session_summaries ORDER BY started_at DESC LIMIT ?")
    }
}

/// Schema applied by `migrate`.
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS entries (
  id             INTEGER PRIMARY KEY AUTOINCREMENT,
  profile        TEXT    NOT NULL,
  session_id     TEXT    NOT NULL,
  created_at     INTEGER NOT NULL,
  prompt         TEXT,
  sql            TEXT,
  classification TEXT    NOT NULL,
  outcome        TEXT    NOT NULL
);
CREATE INDEX IF NOT EXISTS entries_profile_created
  ON entries (profile, created_at DESC);

CREATE TABLE IF NOT EXISTS session_summaries (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  profile     TEXT    NOT NULL,
  session_id  TEXT    NOT NULL UNIQUE,
  started_at  INTEGER NOT NULL,
  ended_at    INTEGER,
  summary     TEXT    NOT NULL,
  entry_count INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS summaries_profile_started
  ON session_summaries (profile, started_at DESC);
"#;
