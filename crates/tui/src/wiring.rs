//! Implementations of the `snorlax-core` tool traits, over `snorlax-db` and `snorlax-store`.
//!
//! This module is the reason `snorlax-llm` never depends on either of them: it is the only place
//! the three meet.

use std::sync::Arc;

use async_trait::async_trait;
use snorlax_core::{HistoryEntry, HistoryTools, ResultSet, SchemaTools, ToolError};
use snorlax_db::Connection;
use snorlax_store::HistoryStore;

/// `SchemaTools` over a live postgres connection. Every method is read-only, and stays read-only
/// no matter what confirm mode the session is in.
pub struct DbTools {
    /// The shared connection.
    pub conn: Arc<Connection>,
}

#[async_trait]
impl SchemaTools for DbTools {
    async fn describe_table(&self, table: &str) -> Result<String, ToolError> {
        let _ = table;
        todo!("snorlax_db::introspect::describe_relation, mapping DbError into ToolError::Failed")
    }

    async fn sample_rows(&self, table: &str, limit: u8) -> Result<ResultSet, ToolError> {
        let _ = (table, limit);
        todo!("snorlax_db::exec::sample_rows with the limit already clamped by ToolContext")
    }

    async fn explain(&self, sql: &str) -> Result<String, ToolError> {
        let _ = sql;
        todo!("snorlax_db::explain::explain; refuse anything that would execute")
    }
}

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
        let _ = (query, limit);
        todo!("spawn_blocking over HistoryStore::query + search::rank, scoped to self.profile")
    }
}
