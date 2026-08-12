//! Implementations of the `snorlax-core` tool traits, over `snorlax-db` and `snorlax-store`.
//!
//! This module is the reason `snorlax-llm` never depends on either of them: it is the only place
//! the three meet.
//!
//! `snorlax-db` already ships the read-only half as [`snorlax_db::DbSchemaTools`] (it owns the
//! `Connection` and the `DbError → ToolError` mapping), so it is re-exported here rather than
//! reimplemented. The history half needs `tokio::spawn_blocking` (rusqlite is blocking) and the
//! session's profile, neither of which belongs in `store`, so it lives here.

use std::sync::Arc;

use async_trait::async_trait;
use snorlax_core::{HistoryEntry, HistoryQuery, HistoryTools, ToolContext, ToolError};
use snorlax_db::Connection;
use snorlax_store::HistoryStore;

/// `SchemaTools` over a live postgres connection. Every method is read-only, and stays read-only
/// no matter what confirm mode the session is in.
pub use snorlax_db::DbSchemaTools as DbTools;

/// How many candidate entries the fuzzy matcher gets to rank per `search_history` call.
const SEARCH_CANDIDATES: usize = 500;

/// `HistoryTools` over the SQLite store.
pub struct StoreTools {
    /// The shared store. `rusqlite` is blocking, so calls go through `spawn_blocking`.
    pub store: Arc<HistoryStore>,
    /// Profile to scope searches to.
    pub profile: String,
}

#[async_trait]
impl HistoryTools for StoreTools {
    async fn search_history(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, ToolError> {
        let store = Arc::clone(&self.store);
        let request = HistoryQuery {
            profile: Some(self.profile.clone()),
            text: (!query.is_empty()).then(|| query.to_string()),
            limit: limit.max(1),
            before: None,
        };

        tokio::task::spawn_blocking(move || store.query(&request))
            .await
            .map_err(|e| failed(format!("history search task failed: {e}")))?
            .map_err(|e| failed(e.to_string()))
    }
}

/// Wire the two halves together for a turn.
#[must_use]
pub fn tool_context(
    conn: Arc<Connection>,
    store: Arc<HistoryStore>,
    profile: String,
) -> ToolContext {
    ToolContext::new(
        Arc::new(DbTools::new(conn)),
        Arc::new(StoreTools { store, profile }),
    )
}

/// Rank a plain history listing for the `ctrl+r` overlay, which wants the match indices too.
#[must_use]
pub fn rank_history(
    entries: Vec<HistoryEntry>,
    needle: &str,
    limit: usize,
) -> Vec<snorlax_core::HistoryMatch> {
    snorlax_store::search::rank(entries, needle, limit)
}

/// Candidate count for one overlay search.
#[must_use]
pub fn search_candidates() -> usize {
    SEARCH_CANDIDATES
}

fn failed(message: String) -> ToolError {
    ToolError::Failed {
        tool: "search_history".to_string(),
        message,
    }
}
