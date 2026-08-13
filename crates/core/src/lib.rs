//! `snorlax-core` — the contract every other snorlax crate builds against.
//!
//! This crate is deliberately I/O-free and runtime-free: no tokio, no reqwest, no rusqlite,
//! no ratatui. It holds
//!
//! * the **SQL classifier** ([`classify`]) — the one piece of real logic here, a pure function
//!   over a `sqlparser` AST that decides READ / WRITE / DDL / DANGEROUS,
//! * the **policy kernel** ([`policy`]) — the single place that answers "may this statement run,
//!   and what does the user have to do first?",
//! * the **wire types** the LLM produces ([`plan`]) and the tool traits it calls back through
//!   ([`tools`]),
//! * the **Elm-loop vocabulary** ([`event`]) shared by the TUI and its async workers,
//! * plus config, schema-digest, history and result-set shapes.

pub mod classify;
pub mod config;
pub mod error;
pub mod event;
pub mod history;
pub mod ids;
pub mod keys;
pub mod log;
pub mod plan;
pub mod policy;
pub mod results;
pub mod schema;
pub mod tools;
pub mod write;

pub use classify::{
    Classification, ClassificationReport, DangerReason, StatementClassification, classify,
    classify_report,
};
pub use config::{CliOverrides, Config, ConnectionInfo, LlmConfig, ModelInfo, Profile};
pub use error::{ConfigError, PlanError, PolicyError, ToolError};
pub use event::{AppCommand, AppEvent, PromptRequest, SelectionContext};
pub use history::{
    HistoryEntry, HistoryMatch, HistoryOutcome, HistoryQuery, NewHistoryEntry, SessionSummary,
};
pub use ids::{RequestId, RequestIdGen};
pub use keys::{KeyCode, KeyMods, KeyPress};
pub use plan::{AnswerText, QueryPlan, QueryProposal, extract_json_block};
pub use policy::{ConfirmMode, ExecutionGate, RefusalReason, SessionPolicy, WritePolicy};
pub use results::{ColumnMeta, ResultSet, Row};
pub use schema::{
    ColumnDigest, ColumnRef, EnumDigest, IndexDigest, RelationKind, SchemaDigest, SchemaHash,
    SchemaStats, TableDigest,
};
pub use tools::{
    HistoryTools, MAX_SAMPLE_ROWS, SchemaTools, TOOL_SPECS, ToolCall, ToolContext, ToolResponse,
    ToolSpec,
};
pub use write::{Reversibility, UNLOCK_PHRASE, WriteOutcome, WritePreflight, WriteRequest};

/// Default LLM endpoint (cliproxyapi, Anthropic-compatible).
pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8317/v1/messages";
/// Default model id requested from cliproxyapi.
pub const DEFAULT_MODEL: &str = "claude-sonnet-5";
/// Anthropic API version header value.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
/// Rows fetched eagerly for the results pane before lazy paging kicks in.
pub const DEFAULT_MAX_ROWS: usize = 500;
/// Statement timeout for classified-READ statements.
pub const DEFAULT_READ_TIMEOUT_MS: u64 = 10_000;
/// Statement timeout for armed writes.
pub const DEFAULT_WRITE_TIMEOUT_MS: u64 = 30_000;
