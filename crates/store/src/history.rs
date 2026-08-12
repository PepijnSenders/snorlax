//! The SQLite history database.
//!
//! Two tables: `entries` (one row per turn) and `session_summaries` (one row per past session).
//! Both keyed by profile so several databases can share one file without bleeding context.

use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, params, types::Type};

use snorlax_core::{HistoryEntry, HistoryQuery, NewHistoryEntry, SessionSummary};

use crate::error::StoreError;
use crate::paths;

/// An open history database.
///
/// `rusqlite::Connection` is `Send` but not `Sync` (it caches a prepared-statement scratch
/// buffer internally), so a `Mutex` is what makes `HistoryStore` shareable behind an `Arc` —
/// every method already takes `&self` and needs no more than one connection at a time.
pub struct HistoryStore {
    conn: Mutex<Connection>,
}

impl HistoryStore {
    /// Open (creating and migrating as needed) the database at the default location.
    pub fn open() -> Result<Self, StoreError> {
        paths::ensure_dirs()?;
        Self::open_path(&paths::history_db()?)
    }

    /// Open an explicit path. Used by tests with `:memory:`.
    pub fn open_at(path: &str) -> Result<Self, StoreError> {
        Self::open_path(path)
    }

    fn open_path(path: impl AsRef<std::path::Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path.as_ref()).map_err(|err| {
            StoreError::Schema(format!("open {}: {err}", path.as_ref().display()))
        })?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Lock the connection, recovering from a poisoned mutex rather than panicking: a panic
    /// elsewhere in the process does not leave every subsequent history call unusable, and
    /// sqlite's on-disk state is never left inconsistent by a poisoned guard alone.
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Create tables and indexes if they are missing.
    fn migrate(&self) -> Result<(), StoreError> {
        self.lock()
            .execute_batch(SCHEMA)
            .map_err(|err| StoreError::Schema(err.to_string()))
    }

    /// Append a turn. Returns the new rowid.
    pub fn record(&self, entry: &NewHistoryEntry) -> Result<i64, StoreError> {
        let classification = serde_json::to_string(&entry.classification)?;
        let outcome = serde_json::to_string(&entry.outcome)?;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO entries (profile, session_id, created_at, prompt, sql, classification, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                entry.profile,
                entry.session_id,
                entry.created_at,
                entry.prompt,
                entry.sql,
                classification,
                outcome,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Most recent entries for a profile, newest first. This is what rides in the startup context.
    pub fn recent(&self, profile: &str, limit: usize) -> Result<Vec<HistoryEntry>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, profile, session_id, created_at, prompt, sql, classification, outcome
             FROM entries WHERE profile = ?1 ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![profile, limit as i64], row_to_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Run a [`HistoryQuery`]: filters in SQL, fuzzy ranking in
    /// [`crate::search`].
    pub fn query(&self, query: &HistoryQuery) -> Result<Vec<HistoryEntry>, StoreError> {
        let mut sql = String::from(
            "SELECT id, profile, session_id, created_at, prompt, sql, classification, outcome \
             FROM entries WHERE 1 = 1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(profile) = &query.profile {
            sql.push_str(" AND profile = ?");
            args.push(Box::new(profile.clone()));
        }
        if let Some(before) = query.before {
            sql.push_str(" AND created_at < ?");
            args.push(Box::new(before));
        }
        sql.push_str(" ORDER BY created_at DESC LIMIT ?");
        // When ranking will further narrow the candidates, over-fetch from SQL so the fuzzy
        // matcher has more than `limit` rows to choose the best `limit` from.
        let sql_limit = if query.text.is_some() {
            // Guaranteed >= max(query.limit, 1): a plain min/max chain rather than `.clamp()`,
            // which would panic here if `query.limit` alone ever exceeded the 2_000 cap.
            query
                .limit
                .saturating_mul(20)
                .min(2_000)
                .max(query.limit.max(1))
        } else {
            query.limit
        };
        args.push(Box::new(sql_limit as i64));

        let conn = self.lock();
        let mut stmt = conn.prepare(&sql)?;
        let arg_refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(AsRef::as_ref).collect();
        let candidates = stmt
            .query_map(arg_refs.as_slice(), row_to_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        drop(conn);

        match query.text.as_deref() {
            Some(text) if !text.is_empty() => {
                Ok(crate::search::rank(candidates, text, query.limit)
                    .into_iter()
                    .map(|m| m.entry)
                    .collect())
            }
            _ => Ok(candidates),
        }
    }

    /// Delete one entry (`d` in the history overlay).
    pub fn delete(&self, id: i64) -> Result<(), StoreError> {
        self.lock()
            .execute("DELETE FROM entries WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// How many distinct sessions this profile has, for the startup line.
    pub fn session_count(&self, profile: &str) -> Result<usize, StoreError> {
        let count: i64 = self.lock().query_row(
            "SELECT COUNT(DISTINCT session_id) FROM entries WHERE profile = ?1",
            params![profile],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    /// Store or replace a session summary.
    pub fn upsert_summary(&self, summary: &SessionSummary) -> Result<(), StoreError> {
        self.lock().execute(
            "INSERT INTO session_summaries (profile, session_id, started_at, ended_at, summary, entry_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(session_id) DO UPDATE SET
               profile = excluded.profile,
               started_at = excluded.started_at,
               ended_at = excluded.ended_at,
               summary = excluded.summary,
               entry_count = excluded.entry_count",
            params![
                summary.profile,
                summary.session_id,
                summary.started_at,
                summary.ended_at,
                summary.summary,
                summary.entry_count as i64,
            ],
        )?;
        Ok(())
    }

    /// Summaries for a profile, newest first.
    pub fn summaries(
        &self,
        profile: &str,
        limit: usize,
    ) -> Result<Vec<SessionSummary>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, profile, session_id, started_at, ended_at, summary, entry_count
             FROM session_summaries WHERE profile = ?1 ORDER BY started_at DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![profile, limit as i64], |row| {
                Ok(SessionSummary {
                    id: row.get("id")?,
                    profile: row.get("profile")?,
                    session_id: row.get("session_id")?,
                    started_at: row.get("started_at")?,
                    ended_at: row.get("ended_at")?,
                    summary: row.get("summary")?,
                    entry_count: row.get::<_, i64>("entry_count")? as usize,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

/// Map one `entries` row, decoding `classification`/`outcome` from the JSON text they were
/// stored as. Reusing `Classification`/`HistoryOutcome`'s own (de)serialization keeps this in
/// sync automatically if core ever adds a variant.
fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
    let classification: String = row.get("classification")?;
    let outcome: String = row.get("outcome")?;
    Ok(HistoryEntry {
        id: row.get("id")?,
        profile: row.get("profile")?,
        session_id: row.get("session_id")?,
        created_at: row.get("created_at")?,
        prompt: row.get("prompt")?,
        sql: row.get("sql")?,
        classification: serde_json::from_str(&classification).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(6, Type::Text, Box::new(err))
        })?,
        outcome: serde_json::from_str(&outcome).map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(7, Type::Text, Box::new(err))
        })?,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::Classification;

    fn store() -> HistoryStore {
        HistoryStore::open_at(":memory:").expect("in-memory db opens and migrates")
    }

    fn entry(
        profile: &str,
        session: &str,
        created_at: i64,
        prompt: &str,
        sql: &str,
    ) -> NewHistoryEntry {
        NewHistoryEntry {
            profile: profile.to_string(),
            session_id: session.to_string(),
            created_at,
            prompt: Some(prompt.to_string()),
            sql: Some(sql.to_string()),
            classification: Classification::Read,
            outcome: snorlax_core::HistoryOutcome::Ok {
                rows: 1,
                duration_ms: 1,
            },
        }
    }

    #[test]
    fn record_then_recent_roundtrips_every_field() {
        let store = store();
        let new_entry = NewHistoryEntry {
            profile: "dev".to_string(),
            session_id: "sess-1".to_string(),
            created_at: 1_000,
            prompt: Some("dead orgs from last week".to_string()),
            sql: Some("SELECT * FROM organizations WHERE deleted_at IS NOT NULL".to_string()),
            classification: Classification::Read,
            outcome: snorlax_core::HistoryOutcome::Ok {
                rows: 12,
                duration_ms: 34,
            },
        };

        let id = store.record(&new_entry).expect("record succeeds");
        assert!(id > 0);

        let recent = store.recent("dev", 10).expect("recent succeeds");
        assert_eq!(recent.len(), 1);
        let got = &recent[0];
        assert_eq!(got.id, id);
        assert_eq!(got.profile, new_entry.profile);
        assert_eq!(got.session_id, new_entry.session_id);
        assert_eq!(got.created_at, new_entry.created_at);
        assert_eq!(got.prompt, new_entry.prompt);
        assert_eq!(got.sql, new_entry.sql);
        assert_eq!(got.classification, new_entry.classification);
        assert_eq!(got.outcome, new_entry.outcome);
    }

    #[test]
    fn recent_is_scoped_to_profile_and_newest_first() {
        let store = store();
        store
            .record(&entry("dev", "s1", 1, "first", "SELECT 1"))
            .unwrap();
        store
            .record(&entry("dev", "s1", 2, "second", "SELECT 2"))
            .unwrap();
        store
            .record(&entry("prod", "s2", 3, "other profile", "SELECT 3"))
            .unwrap();

        let dev = store.recent("dev", 10).expect("recent succeeds");
        assert_eq!(dev.len(), 2);
        assert_eq!(dev[0].prompt.as_deref(), Some("second"));
        assert_eq!(dev[1].prompt.as_deref(), Some("first"));

        let prod = store.recent("prod", 10).expect("recent succeeds");
        assert_eq!(prod.len(), 1);
    }

    #[test]
    fn delete_removes_the_entry() {
        let store = store();
        let id = store
            .record(&entry("dev", "s1", 1, "first", "SELECT 1"))
            .unwrap();

        store.delete(id).expect("delete succeeds");
        assert!(store.recent("dev", 10).unwrap().is_empty());
    }

    #[test]
    fn session_count_counts_distinct_sessions() {
        let store = store();
        store
            .record(&entry("dev", "s1", 1, "a", "SELECT 1"))
            .unwrap();
        store
            .record(&entry("dev", "s1", 2, "b", "SELECT 2"))
            .unwrap();
        store
            .record(&entry("dev", "s2", 3, "c", "SELECT 3"))
            .unwrap();

        assert_eq!(store.session_count("dev").expect("counts"), 2);
        assert_eq!(store.session_count("nonexistent").expect("counts"), 0);
    }

    #[test]
    fn upsert_summary_then_summaries_roundtrips_and_replaces() {
        let store = store();
        let mut summary = SessionSummary {
            id: 0,
            profile: "dev".to_string(),
            session_id: "sess-1".to_string(),
            started_at: 10,
            ended_at: None,
            summary: "explored the orgs table".to_string(),
            entry_count: 3,
        };
        store.upsert_summary(&summary).expect("insert succeeds");

        let got = store.summaries("dev", 10).expect("summaries succeeds");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].session_id, "sess-1");
        assert_eq!(got[0].summary, "explored the orgs table");
        assert_eq!(got[0].ended_at, None);

        // Same session_id upserts in place rather than duplicating.
        summary.ended_at = Some(20);
        summary.summary = "explored the orgs table, then the commits table".to_string();
        summary.entry_count = 5;
        store.upsert_summary(&summary).expect("update succeeds");

        let got = store.summaries("dev", 10).expect("summaries succeeds");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].ended_at, Some(20));
        assert_eq!(got[0].entry_count, 5);
    }

    #[test]
    fn query_filters_by_before_for_paging() {
        let store = store();
        store
            .record(&entry("dev", "s1", 1, "first", "SELECT 1"))
            .unwrap();
        store
            .record(&entry("dev", "s1", 2, "second", "SELECT 2"))
            .unwrap();
        store
            .record(&entry("dev", "s1", 3, "third", "SELECT 3"))
            .unwrap();

        let page = store
            .query(&HistoryQuery {
                profile: Some("dev".to_string()),
                text: None,
                limit: 10,
                before: Some(3),
            })
            .expect("query succeeds");

        assert_eq!(page.len(), 2);
        assert!(page.iter().all(|e| e.created_at < 3));
    }

    #[test]
    fn query_with_text_ranks_by_fuzzy_match() {
        let store = store();
        store
            .record(&entry(
                "dev",
                "s1",
                1,
                "dead orgs from yesterday",
                "SELECT * FROM organizations WHERE deleted_at IS NOT NULL",
            ))
            .unwrap();
        store
            .record(&entry("dev", "s1", 2, "list users", "SELECT * FROM users"))
            .unwrap();

        let hits = store
            .query(&HistoryQuery {
                profile: Some("dev".to_string()),
                text: Some("dead orgs".to_string()),
                limit: 10,
                before: None,
            })
            .expect("query succeeds");

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].prompt.as_deref(), Some("dead orgs from yesterday"));
    }
}
