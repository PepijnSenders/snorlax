//! The single `AppState` and the Elm `update` function.
//!
//! `update` is synchronous and side-effect free: it mutates state and returns the
//! [`AppCommand`]s the bridge should perform. That is what makes the whole interaction model
//! testable without a terminal or a database.

use std::sync::Arc;

use snorlax_core::{
    AppCommand, AppEvent, Classification, ConnectionInfo, HistoryMatch, ModelInfo, QueryProposal,
    RequestId, RequestIdGen, ResultSet, SchemaDigest, SessionPolicy, WritePreflight,
};

/// Everything the app knows.
pub struct AppState {
    /// Resolved policy; `shift+tab` mutates its confirm mode.
    pub policy: SessionPolicy,
    /// Connection metadata for the status bar; `None` until connected.
    pub connection: Option<ConnectionInfo>,
    /// The schema digest, shared with the prompt builder.
    pub digest: Option<Arc<SchemaDigest>>,
    /// Model in use, for the status-bar badge.
    pub model: String,
    /// Scrollback.
    pub transcript: Transcript,
    /// The results pane.
    pub table: TableState,
    /// The prompt bar.
    pub prompt: PromptState,
    /// Which pane has focus.
    pub focus: Focus,
    /// The modal currently up, if any.
    pub overlay: Overlay,
    /// In-flight work, so stale events can be dropped.
    pub inflight: Option<RequestId>,
    /// Id source.
    pub ids: RequestIdGen,
    /// Set by the first `ctrl+c`; a second one within the window quits.
    pub quit_armed: bool,
    /// True once the loop should stop.
    pub should_quit: bool,
}

impl AppState {
    /// Build the initial state from a resolved session.
    #[must_use]
    pub fn new(policy: SessionPolicy, model: String) -> Self {
        let _ = (policy, model);
        todo!("initialise every pane empty, focus on the prompt")
    }

    /// The whole state machine. Returns the side effects to perform.
    pub fn update(&mut self, event: AppEvent) -> Vec<AppCommand> {
        let _ = event;
        todo!("dispatch on the event, delegating keys to keymap::handle")
    }

    /// Drop events belonging to superseded work.
    #[must_use]
    pub fn is_stale(&self, id: RequestId) -> bool {
        let _ = id;
        todo!("compare against self.inflight")
    }

    /// Submit whatever is in the prompt bar, attaching marks and the current results.
    fn submit_prompt(&mut self) -> Vec<AppCommand> {
        todo!("build a PromptRequest, clear the prompt bar, push a transcript turn")
    }

    /// Apply the policy kernel to a proposal and set up the right card.
    fn gate_proposal(&mut self, proposal: QueryProposal) -> Vec<AppCommand> {
        let _ = proposal;
        todo!("classify locally, call policy.gate, open confirm/guard/refusal accordingly")
    }
}

/// Which pane takes keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The prompt bar.
    Prompt,
    /// The results table.
    Table,
}

/// The modal layer. Only one at a time; `esc` closes it.
#[derive(Debug, Default)]
pub enum Overlay {
    /// Nothing modal.
    #[default]
    None,
    /// The confirm card for a generated statement.
    Confirm(Box<ConfirmCard>),
    /// The write guard, awaiting the typed unlock phrase.
    Guard(Box<GuardCard>),
    /// `ctrl+r` history.
    History(Box<HistoryOverlay>),
    /// `/model` selector.
    ModelPicker(Vec<ModelInfo>),
    /// `/help`.
    Help,
}

/// State of the confirm card.
#[derive(Debug)]
pub struct ConfirmCard {
    /// The proposal; its SQL grows as tokens stream in.
    pub proposal: QueryProposal,
    /// True while the model is still streaming.
    pub streaming: bool,
    /// Locally verified classification.
    pub classification: Classification,
    /// Correlates the run command.
    pub request_id: RequestId,
}

/// State of the write-guard card.
#[derive(Debug)]
pub struct GuardCard {
    /// The proposal being guarded.
    pub proposal: QueryProposal,
    /// Evidence, once pre-flight returned.
    pub preflight: Option<Box<WritePreflight>>,
    /// What the user has typed into the unlock field.
    pub typed: String,
    /// True when `v` toggled the verification select into view.
    pub showing_verification: bool,
    /// Correlates the run command.
    pub request_id: RequestId,
}

impl GuardCard {
    /// True when the typed text matches [`snorlax_core::UNLOCK_PHRASE`] exactly.
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.typed == snorlax_core::UNLOCK_PHRASE
    }
}

/// State of the `ctrl+r` overlay.
#[derive(Debug, Default)]
pub struct HistoryOverlay {
    /// The fuzzy needle.
    pub filter: String,
    /// Ranked results.
    pub matches: Vec<HistoryMatch>,
    /// Highlighted row.
    pub cursor: usize,
    /// `tab` expanded the SQL preview.
    pub expanded: bool,
}

/// The transcript pane.
#[derive(Debug, Default)]
pub struct Transcript {
    /// Turns, oldest first.
    pub turns: Vec<Turn>,
    /// Scroll offset in lines from the bottom.
    pub scroll: usize,
}

impl Transcript {
    /// Append a line.
    pub fn push(&mut self, turn: Turn) {
        let _ = turn;
        todo!("append and stick to the bottom unless the user has scrolled up")
    }
}

/// One entry in the scrollback.
#[derive(Debug)]
pub enum Turn {
    /// `❯ prompt`.
    Prompt(String),
    /// Dimmed collapsed SQL, expandable.
    Sql {
        /// The statement.
        sql: String,
        /// Its class, for the badge.
        classification: Classification,
        /// Whether the user expanded it.
        expanded: bool,
    },
    /// `✓ 12 rows · 34ms · read`.
    Result(String),
    /// A prose answer from the model.
    Answer(String),
    /// A tool call in progress or finished.
    Tool {
        /// `describe_table(commits)`.
        summary: String,
        /// False while it is still running (renders a spinner).
        done: bool,
    },
    /// An error line.
    Error(String),
    /// A policy refusal.
    Refused(String),
}

/// The results pane.
#[derive(Debug, Default)]
pub struct TableState {
    /// The current result set.
    pub results: Option<ResultSet>,
    /// Selected row index.
    pub cursor: usize,
    /// First visible row.
    pub offset: usize,
    /// Marked rows (`space`), by index.
    pub marks: Vec<usize>,
    /// Client-side filter (`/`).
    pub filter: Option<String>,
    /// Sort column and direction (`s`).
    pub sort: Option<(usize, SortDirection)>,
    /// Which request owns this result set, for lazy paging.
    pub request_id: RequestId,
}

impl TableState {
    /// Row indices after filtering and sorting, which is what the widget draws.
    #[must_use]
    pub fn visible_rows(&self) -> Vec<usize> {
        todo!("apply the filter, then the sort, returning indices into results.rows")
    }

    /// The marked rows as a selection to attach to the next prompt.
    #[must_use]
    pub fn selection(&self) -> Option<snorlax_core::SelectionContext> {
        todo!("collect marked rows plus the column names")
    }
}

/// Sort direction for the results pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// The prompt bar.
#[derive(Debug, Default)]
pub struct PromptState {
    /// The editor. Crossterm key events are handed to it directly when the prompt has focus,
    /// which is why the TUI keeps the raw event alongside the translated `KeyPress`.
    pub input: tui_textarea::TextArea<'static>,
    /// Ghost text shown while a card is up and the bar is dimmed.
    pub ghost: Option<String>,
    /// True while a card or guard has the bar disabled.
    pub dimmed: bool,
}
