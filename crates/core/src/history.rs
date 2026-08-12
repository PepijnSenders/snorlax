//! History and session-summary shapes, persisted by `snorlax-store` in SQLite at
//! `~/.local/share/snorlax/history.db` and keyed by profile.
//!
//! Recent entries ride in the LLM context at startup so "like yesterday's dead-orgs query but for
//! beta" resolves; older ones are reachable through the `search_history` tool and the `ctrl+r`
//! overlay.

use serde::{Deserialize, Serialize};

use crate::classify::Classification;

/// One turn as recorded in history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// SQLite rowid.
    pub id: i64,
    /// Profile this happened under.
    pub profile: String,
    /// Groups entries from one app run.
    pub session_id: String,
    /// Unix milliseconds.
    pub created_at: i64,
    /// The natural-language prompt, when the turn started with one.
    pub prompt: Option<String>,
    /// The SQL that was proposed or run.
    pub sql: Option<String>,
    /// Classification of `sql` at the time it ran.
    pub classification: Classification,
    /// What happened.
    pub outcome: HistoryOutcome,
}

impl HistoryEntry {
    /// The text the fuzzy matcher scores against: prompt and SQL together.
    #[must_use]
    pub fn haystack(&self) -> String {
        match (&self.prompt, &self.sql) {
            (Some(p), Some(s)) => format!("{p}\n{s}"),
            (Some(p), None) => p.clone(),
            (None, Some(s)) => s.clone(),
            (None, None) => String::new(),
        }
    }

    /// `R` / `W` badge for the history overlay.
    #[must_use]
    pub fn badge(&self) -> &'static str {
        match self.classification {
            Classification::Read => "R",
            _ => "W",
        }
    }
}

/// What a recorded turn ended in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryOutcome {
    /// Statement ran.
    Ok {
        /// Rows returned or affected.
        rows: u64,
        /// Wall-clock duration.
        duration_ms: u64,
    },
    /// Statement failed.
    Error {
        /// Postgres or transport error text.
        message: String,
    },
    /// Proposed but never run (user hit `esc`, or the policy refused it).
    Cancelled,
    /// The model replied in prose instead of proposing SQL.
    Answered,
}

impl HistoryOutcome {
    /// Compact stats column for the overlay.
    #[must_use]
    pub fn stats(&self) -> String {
        match self {
            HistoryOutcome::Ok { rows, duration_ms } => format!("{rows} rows · {duration_ms}ms"),
            HistoryOutcome::Error { .. } => "error".to_string(),
            HistoryOutcome::Cancelled => "cancelled".to_string(),
            HistoryOutcome::Answered => "answer".to_string(),
        }
    }
}

/// Insert-side shape: everything but the rowid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewHistoryEntry {
    /// Profile this happened under.
    pub profile: String,
    /// Groups entries from one app run.
    pub session_id: String,
    /// Unix milliseconds.
    pub created_at: i64,
    /// The natural-language prompt, when the turn started with one.
    pub prompt: Option<String>,
    /// The SQL that was proposed or run.
    pub sql: Option<String>,
    /// Classification of `sql`.
    pub classification: Classification,
    /// What happened.
    pub outcome: HistoryOutcome,
}

/// Filter for [`crate::HistoryTools::search_history`] and the `ctrl+r` overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryQuery {
    /// Restrict to one profile; `None` searches every profile.
    pub profile: Option<String>,
    /// Fuzzy needle over prompt + SQL; `None` returns the most recent entries.
    pub text: Option<String>,
    /// Maximum entries to return.
    pub limit: usize,
    /// Only entries older than this unix-ms timestamp (paging).
    pub before: Option<i64>,
}

impl Default for HistoryQuery {
    fn default() -> Self {
        Self {
            profile: None,
            text: None,
            limit: 50,
            before: None,
        }
    }
}

impl HistoryQuery {
    /// Most recent `limit` entries for one profile.
    #[must_use]
    pub fn recent(profile: impl Into<String>, limit: usize) -> Self {
        Self {
            profile: Some(profile.into()),
            limit,
            ..Self::default()
        }
    }
}

/// A scored search hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMatch {
    /// The entry.
    pub entry: HistoryEntry,
    /// Fuzzy score; higher is better. Callers sort descending.
    pub score: i64,
    /// Byte offsets in [`HistoryEntry::haystack`] that matched, for highlighting.
    pub indices: Vec<usize>,
}

/// A rolled-up summary of one past session, kept so old context stays cheap to carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    /// SQLite rowid.
    pub id: i64,
    /// Profile the session ran under.
    pub profile: String,
    /// Session this summarizes.
    pub session_id: String,
    /// Unix ms.
    pub started_at: i64,
    /// Unix ms; `None` while the session is live.
    pub ended_at: Option<i64>,
    /// Model-written prose summary.
    pub summary: String,
    /// How many entries it covers.
    pub entry_count: usize,
}
