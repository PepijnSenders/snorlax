//! The Elm-loop vocabulary.
//!
//! The TUI is a single `AppState` plus `update(&mut state, AppEvent) -> Vec<AppCommand>` and
//! `draw(&state)`. Everything asynchronous — the LLM stream, postgres, SQLite, `$EDITOR` — runs in
//! a tokio task that consumes [`AppCommand`]s and emits [`AppEvent`]s over an mpsc channel.
//! Crossterm's `EventStream` feeds the same channel.
//!
//! Events carry a [`RequestId`] wherever they belong to in-flight work; the loop drops events whose
//! id is stale, which is how cancellation works without reaching into the workers.

use std::sync::Arc;

use crate::classify::Classification;
use crate::config::{ConnectionInfo, ModelInfo};
use crate::history::{HistoryEntry, HistoryMatch, HistoryQuery, NewHistoryEntry};
use crate::ids::RequestId;
use crate::keys::KeyPress;
use crate::plan::QueryPlan;
use crate::results::{ResultSet, Row};
use crate::schema::{SchemaDigest, SchemaStats};
use crate::tools::ToolCall;
use crate::write::{WriteOutcome, WritePreflight, WriteRequest};

/// Everything that can move the state machine.
#[derive(Debug, Clone)]
pub enum AppEvent {
    // ── terminal ──────────────────────────────────────────────────────────────────────────
    /// Animation tick; drives spinners.
    Tick,
    /// A key, already translated out of crossterm's model.
    Key(KeyPress),
    /// Bracketed paste into the prompt bar.
    Paste(String),
    /// Terminal resized.
    Resize {
        /// New width in cells.
        width: u16,
        /// New height in cells.
        height: u16,
    },

    // ── startup ───────────────────────────────────────────────────────────────────────────
    /// Postgres connection established and set read-only.
    Connected(Box<ConnectionInfo>),
    /// Connection failed; the app stays on the startup screen with an error line.
    ConnectFailed(String),
    /// Introspection began (renders the startup spinner).
    SchemaSyncStarted,
    /// Digest is ready, either rebuilt or loaded from the hash-keyed cache.
    SchemaSynced {
        /// The digest, shared with worker tasks that build prompts.
        digest: Arc<SchemaDigest>,
        /// True when the catalog hash matched and introspection was skipped.
        cache_hit: bool,
        /// Counts for the startup screen.
        stats: SchemaStats,
    },
    /// Introspection failed; the app runs on without a digest.
    SchemaSyncFailed(String),
    /// Recent history loaded for the initial context.
    HistoryRestored {
        /// Entries, newest first.
        entries: Vec<HistoryEntry>,
        /// How many prior sessions exist for this profile.
        sessions: usize,
    },

    // ── llm ───────────────────────────────────────────────────────────────────────────────
    /// The request was accepted; the transcript shows a thinking line.
    LlmStarted(RequestId),
    /// A chunk of the model's prose or of the streamed SQL.
    LlmDelta {
        /// Which request.
        request_id: RequestId,
        /// Text fragment, appended verbatim.
        text: String,
    },
    /// The model asked for a tool; the transcript shows a spinner line.
    LlmToolCall {
        /// Which request.
        request_id: RequestId,
        /// The call.
        call: ToolCall,
    },
    /// A tool round-trip finished.
    LlmToolResult {
        /// Which request.
        request_id: RequestId,
        /// Which tool.
        tool: &'static str,
        /// False when the tool returned an error to the model.
        ok: bool,
        /// What went wrong, when it did. The model recovers on its own, but a silent red mark
        /// leaves no way to tell a refused statement from a broken one.
        detail: Option<String>,
    },
    /// The model finalized; the plan validated.
    LlmPlanReady {
        /// Which request.
        request_id: RequestId,
        /// Query or answer.
        plan: Box<QueryPlan>,
    },
    /// The turn failed (transport, unparseable output after the retry, cancellation).
    LlmFailed {
        /// Which request.
        request_id: RequestId,
        /// Message for the transcript.
        message: String,
    },
    /// `GET /v1/models` came back (or the configured fallback list was used).
    ModelsListed(Vec<ModelInfo>),

    // ── db ────────────────────────────────────────────────────────────────────────────────
    /// A statement started executing.
    QueryStarted {
        /// Which request.
        request_id: RequestId,
        /// The SQL, for the transcript's collapsed line.
        sql: String,
        /// Verified classification.
        classification: Classification,
    },
    /// The first page of one statement's results landed.
    QueryFinished {
        /// Which request.
        request_id: RequestId,
        /// Position of this statement within the batch; `0` for an ordinary single statement.
        index: usize,
        /// How many statements the batch holds. `1` for an ordinary single statement.
        total: usize,
        /// Columns, rows, timing.
        result: Box<ResultSet>,
    },
    /// The model looked at a suspicious result and reported back.
    ReflectionReady {
        /// Which request the reflection belongs to.
        request_id: RequestId,
        /// One line on what looks wrong.
        note: String,
        /// A better statement, when the model could name one.
        suggestion: Option<String>,
    },
    /// A lazily paged-in slice of additional rows.
    QueryPage {
        /// Which request.
        request_id: RequestId,
        /// Which statement of the batch the rows belong to.
        index: usize,
        /// Rows appended to the existing result set.
        rows: Vec<Row>,
        /// Whether postgres still has more.
        has_more: bool,
    },
    /// Execution failed.
    QueryFailed {
        /// Which request.
        request_id: RequestId,
        /// Postgres error text.
        message: String,
    },
    /// Pre-flight evidence for a pending write is ready; the unlock may now be offered.
    WritePreflightReady {
        /// Which request.
        request_id: RequestId,
        /// Blast radius, verification select, inverse statement.
        preflight: Box<WritePreflight>,
    },
    /// Pre-flight failed, so there is no evidence to gate the unlock on and the guard card closes.
    WritePreflightFailed {
        /// Which request.
        request_id: RequestId,
        /// Why, for the transcript.
        message: String,
    },
    /// An armed write finished, one way or another.
    WriteFinished {
        /// Which request.
        request_id: RequestId,
        /// Committed, or rolled back and why.
        outcome: WriteOutcome,
    },

    // ── store / misc ──────────────────────────────────────────────────────────────────────
    /// Results for the `ctrl+r` overlay.
    HistorySearchResults(Vec<HistoryMatch>),
    /// `$EDITOR` closed; `None` when the user aborted without saving.
    EditorClosed(Option<String>),
    /// Something failed outside a request context; rendered as a transcript error line.
    Error(String),
    /// Shut down the loop.
    Quit,
}

/// Side effects the state machine asks its workers to perform.
#[derive(Debug, Clone)]
pub enum AppCommand {
    /// Open the postgres connection and set it read-only.
    Connect {
        /// Connection string.
        dsn: String,
    },
    /// Introspect and (re)build the digest. `force` skips the hash cache (`ctrl+s`, `/schema`).
    RefreshSchema {
        /// Ignore a matching catalog hash.
        force: bool,
    },
    /// Load recent history for this profile into the LLM context, answering with
    /// [`AppEvent::HistoryRestored`]. Issued once during startup, after the schema sync.
    RestoreContext {
        /// How many entries to carry in the prompt context.
        limit: usize,
    },
    /// Send a prompt to the model and run the tool loop.
    SubmitPrompt(Box<PromptRequest>),
    /// Ask the model to look at a result that came back suspicious and say whether the question
    /// was actually answered.
    ///
    /// Dispatched only when a local heuristic flags the result (no rows, or a column that is null
    /// in every row), so an ordinary answer costs no extra round trip.
    Reflect {
        /// Correlates the resulting events.
        request_id: RequestId,
        /// What the user originally asked.
        prompt: String,
        /// The statement that produced the result.
        sql: String,
        /// The result, capped like any other context.
        result: Box<ResultSet>,
    },
    /// Abandon whatever is in flight for this request: the LLM turn if one is streaming, and the
    /// statement on the wire if one is running (a Postgres `CancelRequest`, not just a dropped
    /// wait).
    Cancel(RequestId),
    /// Execute one or more classified statements.
    ///
    /// More than one is only ever dispatched for an all-read batch (see
    /// `SessionPolicy::gate_report`); they run in order, each producing its own result set.
    RunQuery {
        /// Correlates the resulting events.
        request_id: RequestId,
        /// The statements, in the order the model proposed them.
        statements: Vec<String>,
        /// Locally verified classification of the batch as a whole.
        classification: Classification,
        /// `SET statement_timeout` value, applied per statement.
        timeout_ms: u64,
    },
    /// Fetch the next slice of a result set as the user scrolls.
    FetchMoreRows {
        /// Which result set.
        request_id: RequestId,
        /// Which statement of the batch the rows belong to.
        index: usize,
        /// Rows already held.
        offset: usize,
        /// How many more to fetch.
        limit: usize,
    },
    /// Gather blast-radius evidence for a write before offering the unlock.
    PreflightWrite {
        /// Correlates the resulting events.
        request_id: RequestId,
        /// The statement that would run.
        sql: String,
        /// The model's inverse statement, if it proposed one.
        inverse_sql: Option<String>,
        /// The model's predicted rowcount, if any.
        expected_rowcount: Option<i64>,
    },
    /// Run an armed write inside the verified transaction.
    RunArmedWrite {
        /// Correlates the resulting events.
        request_id: RequestId,
        /// The armed statement.
        request: Box<WriteRequest>,
    },
    /// Populate the `/model` popup.
    ListModels,
    /// Switch model for the session and persist it on the profile.
    SetModel(String),
    /// Append a turn to history.
    RecordHistory(Box<NewHistoryEntry>),
    /// Fuzzy search for the `ctrl+r` overlay.
    SearchHistory(HistoryQuery),
    /// Remove a history entry (`d` in the overlay).
    DeleteHistory(i64),
    /// Suspend the terminal and open `$EDITOR` on this SQL.
    OpenEditor(String),
    /// `y` / `Y` yank.
    CopyToClipboard(String),
    /// Tear everything down.
    Quit,
}

/// Everything one prompt turn needs.
#[derive(Debug, Clone)]
pub struct PromptRequest {
    /// Correlates the resulting events.
    pub request_id: RequestId,
    /// What the user typed.
    pub prompt: String,
    /// Marked rows attached with `a` / `space`, when any.
    pub selection: Option<SelectionContext>,
    /// The current result set, capped, so "which of these looks wrong?" resolves.
    pub result_context: Option<Box<ResultSet>>,
}

/// Rows the user marked in the results pane and attached to the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionContext {
    /// Column names, in order.
    pub columns: Vec<String>,
    /// The marked rows.
    pub rows: Vec<Row>,
}

impl SelectionContext {
    /// How many rows are attached; drives the `selection attached ◈` badge.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// True when nothing is marked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}
