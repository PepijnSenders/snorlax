//! The agent tool loop.
//!
//! The model may call these mid-generation before finalizing its plan. They are **strictly
//! read-only regardless of confirm mode** — `explain` never executes, `sample_rows` is capped, and
//! nothing here can arm a write.
//!
//! `snorlax-llm` depends only on these traits; the implementations are wired up in the TUI over
//! `snorlax-db` and `snorlax-store`, which is how `llm` stays decoupled from both.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::error::ToolError;
use crate::history::HistoryEntry;
use crate::results::ResultSet;

/// Hard cap on `sample_rows`, enforced here rather than trusting the model's `limit`.
pub const MAX_SAMPLE_ROWS: u8 = 5;

/// Read-only schema/database access exposed to the model.
#[async_trait]
pub trait SchemaTools: Send + Sync {
    /// Full detail for one relation: columns, types, constraints, indexes, comments.
    async fn describe_table(&self, table: &str) -> Result<String, ToolError>;

    /// Up to [`MAX_SAMPLE_ROWS`] real rows so the model can see value shapes.
    async fn sample_rows(&self, table: &str, limit: u8) -> Result<ResultSet, ToolError>;

    /// `EXPLAIN` (never `ANALYZE`) for a candidate statement.
    async fn explain(&self, sql: &str) -> Result<String, ToolError>;
}

/// Read-only history access exposed to the model.
#[async_trait]
pub trait HistoryTools: Send + Sync {
    /// Fuzzy search over past prompts and SQL.
    async fn search_history(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, ToolError>;
}

/// A tool invocation the model asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum ToolCall {
    /// `describe_table(name)`.
    DescribeTable {
        /// Relation name, optionally schema-qualified.
        name: String,
    },
    /// `sample_rows(table, limit)`.
    SampleRows {
        /// Relation name.
        table: String,
        /// Requested row count; clamped to [`MAX_SAMPLE_ROWS`].
        #[serde(default = "default_sample_limit")]
        limit: u8,
    },
    /// `explain(sql)`.
    Explain {
        /// Candidate statement.
        sql: String,
    },
    /// `search_history(query)`.
    SearchHistory {
        /// Fuzzy needle.
        query: String,
        /// Maximum hits.
        #[serde(default = "default_history_limit")]
        limit: usize,
    },
}

fn default_sample_limit() -> u8 {
    MAX_SAMPLE_ROWS
}

fn default_history_limit() -> usize {
    10
}

impl ToolCall {
    /// Build a call from the Anthropic `tool_use` block's `name` and `input`.
    pub fn from_parts(name: &str, input: &serde_json::Value) -> Result<Self, ToolError> {
        let bad = |message: String| ToolError::BadInput {
            tool: name.to_string(),
            message,
        };
        let field = |key: &str| -> Result<String, ToolError> {
            input
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| bad(format!("missing string field `{key}`")))
        };
        match name {
            "describe_table" => Ok(ToolCall::DescribeTable {
                name: field("name")?,
            }),
            "sample_rows" => Ok(ToolCall::SampleRows {
                table: field("table")?,
                limit: input
                    .get("limit")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(u64::from(MAX_SAMPLE_ROWS))
                    .min(u64::from(MAX_SAMPLE_ROWS)) as u8,
            }),
            "explain" => Ok(ToolCall::Explain { sql: field("sql")? }),
            "search_history" => Ok(ToolCall::SearchHistory {
                query: field("query")?,
                limit: input
                    .get("limit")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(10)
                    .min(50) as usize,
            }),
            other => Err(ToolError::UnknownTool(other.to_string())),
        }
    }

    /// The tool name, for the transcript's spinner line and the `tool_result` block.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            ToolCall::DescribeTable { .. } => "describe_table",
            ToolCall::SampleRows { .. } => "sample_rows",
            ToolCall::Explain { .. } => "explain",
            ToolCall::SearchHistory { .. } => "search_history",
        }
    }

    /// Human-readable one-liner: `describe_table(commits)`.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            ToolCall::DescribeTable { name } => format!("describe_table({name})"),
            ToolCall::SampleRows { table, limit } => format!("sample_rows({table}, {limit})"),
            // The statement is the whole point of an explain: seeing which one the model is
            // weighing is what makes the tool line worth reading at all.
            ToolCall::Explain { sql } => format!("explain({})", one_line(sql, 96)),
            ToolCall::SearchHistory { query, .. } => format!("search_history({query:?})"),
        }
    }
}

/// Collapse SQL onto one line and cap it, for a transcript line that must not wrap.
fn one_line(sql: &str, max: usize) -> String {
    let flat = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let kept: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// What goes back to the model as a `tool_result` content block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResponse {
    /// Anthropic's `tool_use_id`.
    pub call_id: String,
    /// Rendered text content.
    pub content: String,
    /// Sets `is_error` on the block; the model gets a chance to recover.
    pub is_error: bool,
}

/// Declaration of one tool, rendered into the Anthropic `tools` array by `snorlax-llm`.
#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    /// Tool name.
    pub name: &'static str,
    /// Description shown to the model.
    pub description: &'static str,
    /// JSON Schema for the tool input, as a JSON literal.
    pub input_schema: &'static str,
}

/// Every tool the agent loop offers, v1.
pub const TOOL_SPECS: &[ToolSpec] = &[
    ToolSpec {
        name: "describe_table",
        description: "Full detail for one table or view: columns with types, nullability and \
                      defaults, primary/foreign/unique keys, indexes and comments. Use when the \
                      compact digest is not specific enough.",
        input_schema: r#"{"type":"object","properties":{"name":{"type":"string","description":"Table name, optionally schema-qualified"}},"required":["name"]}"#,
    },
    ToolSpec {
        name: "sample_rows",
        description: "Read up to 5 real rows from a table so you can see actual value shapes \
                      (enum spellings, id formats, timestamp ranges).",
        input_schema: r#"{"type":"object","properties":{"table":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":5}},"required":["table"]}"#,
    },
    ToolSpec {
        name: "explain",
        description: "Run EXPLAIN (never EXPLAIN ANALYZE, never executes) on a candidate \
                      statement to check the plan before proposing it.",
        input_schema: r#"{"type":"object","properties":{"sql":{"type":"string"}},"required":["sql"]}"#,
    },
    ToolSpec {
        name: "search_history",
        description: "Fuzzy search the user's past prompts and SQL for this database. Use when \
                      the user refers to an earlier query you cannot see in the recent context.",
        input_schema: r#"{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":50}},"required":["query"]}"#,
    },
];

/// The tool implementations wired together, handed to `snorlax-llm` for the duration of a turn.
#[derive(Clone)]
pub struct ToolContext {
    /// Schema/database access.
    pub schema: Arc<dyn SchemaTools>,
    /// History access.
    pub history: Arc<dyn HistoryTools>,
}

impl std::fmt::Debug for ToolContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ToolContext")
    }
}

impl ToolContext {
    /// Wire up a context.
    #[must_use]
    pub fn new(schema: Arc<dyn SchemaTools>, history: Arc<dyn HistoryTools>) -> Self {
        Self { schema, history }
    }

    /// Run one tool call and render its result as the text the model will see.
    ///
    /// Clamping (`limit`) happens here, not in the implementations, so every caller gets it.
    pub async fn dispatch(&self, call: &ToolCall) -> Result<String, ToolError> {
        match call {
            ToolCall::DescribeTable { name } => self.schema.describe_table(name).await,
            ToolCall::SampleRows { table, limit } => {
                let limit = (*limit).clamp(1, MAX_SAMPLE_ROWS);
                let rows = self.schema.sample_rows(table, limit).await?;
                Ok(rows.to_context_block(usize::from(limit), 8_000))
            }
            ToolCall::Explain { sql } => self.schema.explain(sql).await,
            ToolCall::SearchHistory { query, limit } => {
                let hits = self.history.search_history(query, *limit).await?;
                if hits.is_empty() {
                    return Ok("no matching history".to_string());
                }
                Ok(hits
                    .iter()
                    .map(|h| {
                        format!(
                            "[{}] {}\n{}",
                            h.badge(),
                            h.prompt.as_deref().unwrap_or("(no prompt)"),
                            h.sql.as_deref().unwrap_or("(no sql)")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n---\n"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sample_rows_limit_is_clamped_at_parse_time() {
        let call = ToolCall::from_parts("sample_rows", &json!({"table":"commits","limit":9000}))
            .expect("parses");
        assert_eq!(
            call,
            ToolCall::SampleRows {
                table: "commits".into(),
                limit: MAX_SAMPLE_ROWS
            }
        );
    }

    #[test]
    fn unknown_tool_is_rejected() {
        let err = ToolCall::from_parts("drop_everything", &json!({}));
        assert!(matches!(err, Err(ToolError::UnknownTool(_))));
    }

    #[test]
    fn missing_field_is_reported_not_defaulted() {
        assert!(matches!(
            ToolCall::from_parts("explain", &json!({})),
            Err(ToolError::BadInput { .. })
        ));
    }
}
