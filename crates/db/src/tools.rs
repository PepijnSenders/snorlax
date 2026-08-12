//! Wires a live [`Connection`] up to [`snorlax_core::SchemaTools`] — the read-only half of the
//! agent tool loop (`describe_table`, `sample_rows`, `explain`). `search_history`
//! (`snorlax_core::HistoryTools`) is `snorlax-store`'s to implement; this crate never depends on
//! it.

use std::sync::Arc;

use async_trait::async_trait;
use snorlax_core::{ResultSet, SchemaTools, ToolError};

use crate::conn::Connection;
use crate::error::DbError;
use crate::{exec, explain, introspect};

/// [`SchemaTools`] backed by a live [`Connection`]. Cheap to clone — it only holds an `Arc`.
#[derive(Clone)]
pub struct DbSchemaTools {
    conn: Arc<Connection>,
}

impl DbSchemaTools {
    /// Wrap a connection for the tool loop.
    #[must_use]
    pub fn new(conn: Arc<Connection>) -> Self {
        Self { conn }
    }
}

#[async_trait]
impl SchemaTools for DbSchemaTools {
    async fn describe_table(&self, table: &str) -> Result<String, ToolError> {
        introspect::describe_relation(&self.conn, table)
            .await
            .map_err(|e| tool_err("describe_table", e))
    }

    async fn sample_rows(&self, table: &str, limit: u8) -> Result<ResultSet, ToolError> {
        exec::sample_rows(&self.conn, table, limit)
            .await
            .map_err(|e| tool_err("sample_rows", e))
    }

    async fn explain(&self, sql: &str) -> Result<String, ToolError> {
        explain::explain(&self.conn, sql)
            .await
            .map_err(|e| tool_err("explain", e))
    }
}

fn tool_err(tool: &'static str, err: DbError) -> ToolError {
    ToolError::Failed {
        tool: tool.to_string(),
        message: err.to_string(),
    }
}
