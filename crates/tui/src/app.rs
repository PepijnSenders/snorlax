//! The single `AppState` and the Elm `update` function.
//!
//! `update` is synchronous and side-effect free: it mutates state and returns the
//! [`AppCommand`]s the bridge should perform. That is what makes the whole interaction model
//! testable without a terminal or a database.

use std::sync::Arc;

use snorlax_core::{
    AppCommand, AppEvent, Classification, ConnectionInfo, ExecutionGate, HistoryMatch,
    HistoryOutcome, HistoryQuery, ModelInfo, NewHistoryEntry, PromptRequest, QueryPlan,
    QueryProposal, RequestId, RequestIdGen, ResultSet, SchemaDigest, SchemaStats, SessionPolicy,
    WriteOutcome, WritePreflight, WriteRequest,
};

use crate::keymap;

/// How many recent history entries ride along in the LLM context at startup.
pub const CONTEXT_HISTORY_LIMIT: usize = 20;
/// Rows fetched per lazy page-in.
pub const PAGE_SIZE: usize = 200;
/// How close to the end of the buffer the cursor must get before the next page is requested.
pub const PAGE_LOOKAHEAD: usize = 50;
/// Ticks (at ~100ms each) before a first `ctrl+c` stops counting toward a double-tap quit.
const QUIT_ARM_TICKS: usize = 20;

/// Everything the app knows.
pub struct AppState {
    /// Resolved policy; `shift+tab` mutates its confirm mode.
    pub policy: SessionPolicy,
    /// Connection metadata for the status bar; `None` until connected.
    pub connection: Option<ConnectionInfo>,
    /// The schema digest, shared with the prompt builder.
    pub digest: Option<Arc<SchemaDigest>>,
    /// Counts and cache state from the last schema sync.
    pub schema: Option<SchemaStatus>,
    /// Model in use, for the status-bar badge.
    pub model: String,
    /// LLM endpoint, for the status-bar badge.
    pub endpoint: String,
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

    /// Groups this run's history entries.
    pub session_id: String,
    /// Animation counter; drives every spinner.
    pub tick: usize,
    /// Models offered by `/model`.
    pub models: Vec<ModelInfo>,
    /// Highlighted row in the `/model` popup.
    pub model_cursor: usize,
    /// Prior sessions for this profile, from the startup context restore.
    pub sessions: usize,
    /// History entries restored into the LLM context.
    pub restored_entries: usize,
    /// Raw model output accumulated for the current turn, for streaming SQL into the card.
    pub stream: String,
    /// The turn currently being recorded to history.
    pub pending: Option<PendingTurn>,
    /// What `$EDITOR` was opened on, so its result can be routed back.
    pub editor: Option<EditorTarget>,
    /// SQL kept as context by `r` (refine prompt).
    pub refine_sql: Option<String>,
    /// A statement the post-result check proposed, waiting for `ctrl+f`.
    pub suggestion: Option<QueryProposal>,
    /// Prompts this profile has seen, oldest first — restored history plus this session's, for
    /// `↑` recall in the prompt bar.
    pub prompt_history: Vec<String>,
    /// Position in [`AppState::prompt_history`] while recalling; `None` when not browsing.
    pub recall: Option<usize>,
    /// What was typed before recall started, restored by pressing `↓` past the newest entry.
    pub draft: String,
    /// `--no-cache`: force the first schema sync to rebuild.
    pub force_schema_on_start: bool,
    /// True once the startup sequence finished.
    pub startup_done: bool,
    /// Ticks left before `quit_armed` decays.
    quit_ticks: usize,
}

/// First line of a multi-line error, capped — enough to say what happened without a wall of text.
#[must_use]
pub fn first_line(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.trim();
    if line.chars().count() <= 140 {
        return line.to_string();
    }
    let kept: String = line.chars().take(139).collect();
    format!("{kept}…")
}

/// Whether a result is worth a second opinion.
///
/// Two cheap signals, both of which produced real confusion: nothing came back at all, or a
/// column is null in every single row — which is what a `GROUP BY` on an empty column looks like
/// from the outside. Anything else is left alone; the check costs an LLM round trip.
#[must_use]
pub fn looks_unhelpful(result: &ResultSet) -> bool {
    if result.columns.is_empty() {
        return false;
    }
    if result.rows.is_empty() {
        return true;
    }
    (0..result.columns.len()).any(|col| {
        result
            .rows
            .iter()
            .all(|row| row.cells.get(col).is_none_or(Option::is_none))
    })
}

/// Counts from the last successful schema sync, for the status bar and the startup screen.
#[derive(Debug, Clone, Copy)]
pub struct SchemaStatus {
    /// Table / enum / column / index counts.
    pub stats: SchemaStats,
    /// True when the catalog hash matched and introspection was skipped.
    pub cache_hit: bool,
}

/// A turn being tracked so it can be written to history when it resolves.
#[derive(Debug, Clone)]
pub struct PendingTurn {
    /// What the user typed, when the turn started with a prompt.
    pub prompt: Option<String>,
    /// The statement, once one exists.
    pub sql: Option<String>,
    /// Its verified classification.
    pub classification: Classification,
}

/// What the terminal was suspended for.
#[derive(Debug, Clone)]
pub enum EditorTarget {
    /// Editing the SQL on the confirm card; re-classified and re-gated on return.
    Proposal(Box<QueryProposal>),
    /// Editing SQL pulled out of the history overlay.
    History,
}

impl AppState {
    /// Build the initial state from a resolved session.
    #[must_use]
    pub fn new(policy: SessionPolicy, model: String) -> Self {
        Self {
            policy,
            connection: None,
            digest: None,
            schema: None,
            model,
            endpoint: String::new(),
            transcript: Transcript::default(),
            table: TableState::default(),
            prompt: PromptState::default(),
            focus: Focus::Prompt,
            overlay: Overlay::None,
            inflight: None,
            ids: RequestIdGen::new(),
            quit_armed: false,
            should_quit: false,
            session_id: new_session_id(),
            tick: 0,
            models: Vec::new(),
            model_cursor: 0,
            sessions: 0,
            restored_entries: 0,
            stream: String::new(),
            pending: None,
            editor: None,
            refine_sql: None,
            suggestion: None,
            prompt_history: Vec::new(),
            recall: None,
            draft: String::new(),
            force_schema_on_start: false,
            startup_done: false,
            quit_ticks: 0,
        }
    }

    /// The whole state machine. Returns the side effects to perform.
    pub fn update(&mut self, event: AppEvent) -> Vec<AppCommand> {
        match event {
            AppEvent::Tick => {
                self.tick = self.tick.wrapping_add(1);
                if self.quit_armed {
                    self.quit_ticks = self.quit_ticks.saturating_sub(1);
                    if self.quit_ticks == 0 {
                        self.quit_armed = false;
                    }
                }
                Vec::new()
            }
            AppEvent::Key(key) => {
                let (commands, consumed) = keymap::handle(self, key);
                if !consumed {
                    // Editing a recalled prompt makes it the user's own text: stop browsing, so a
                    // later `↓` cannot replace what they just typed.
                    if matches!(
                        key.code,
                        snorlax_core::KeyCode::Char(_)
                            | snorlax_core::KeyCode::Backspace
                            | snorlax_core::KeyCode::Delete
                    ) {
                        self.recall = None;
                    }
                    self.prompt.feed(key);
                }
                commands
            }
            AppEvent::Paste(text) => {
                if self.accepts_typing() {
                    self.prompt.input.insert_str(text.replace('\n', " "));
                }
                Vec::new()
            }
            AppEvent::Resize { .. } => Vec::new(),

            // ── startup ──────────────────────────────────────────────────────────────────
            AppEvent::Connected(info) => {
                // Resolves the "connect — profile: …" spinner the startup sequence opened.
                self.transcript.finish_tool(true);
                self.transcript.push(Turn::Info(format!(
                    "{} ({}, {}ms)",
                    info,
                    if info.tls { "tls" } else { "no tls" },
                    info.connect_ms
                )));
                self.connection = Some(*info);
                self.transcript.push(Turn::Tool {
                    summary: "schema sync — describing pg_catalog".to_string(),
                    done: false,
                    ok: true,
                });
                vec![AppCommand::RefreshSchema {
                    force: self.force_schema_on_start,
                }]
            }
            AppEvent::ConnectFailed(message) => {
                self.transcript.finish_tool(false);
                self.transcript.push(Turn::Error(format!(
                    "could not connect: {message} — check the DSN and that postgres is reachable"
                )));
                self.startup_done = true;
                Vec::new()
            }
            AppEvent::SchemaSyncStarted => {
                if !self.transcript.has_running_tool() {
                    self.transcript.push(Turn::Tool {
                        summary: "schema sync — describing pg_catalog".to_string(),
                        done: false,
                        ok: true,
                    });
                }
                Vec::new()
            }
            AppEvent::SchemaSynced {
                digest,
                cache_hit,
                stats,
            } => {
                self.transcript.finish_tool(true);
                self.transcript.push(Turn::Info(format!(
                    "schema sync — {} tables · {} enums · {} indexes{}",
                    stats.tables,
                    stats.enums,
                    stats.indexes,
                    if cache_hit {
                        " (cache hit — catalog hash unchanged)"
                    } else {
                        " (rebuilt — catalog changed)"
                    }
                )));
                self.digest = Some(digest);
                self.schema = Some(SchemaStatus { stats, cache_hit });
                if self.startup_done {
                    Vec::new()
                } else {
                    vec![AppCommand::RestoreContext {
                        limit: CONTEXT_HISTORY_LIMIT,
                    }]
                }
            }
            AppEvent::SchemaSyncFailed(message) => {
                self.transcript.finish_tool(false);
                self.transcript
                    .push(Turn::Error(format!("schema sync failed: {message}")));
                if self.startup_done {
                    Vec::new()
                } else {
                    vec![AppCommand::RestoreContext {
                        limit: CONTEXT_HISTORY_LIMIT,
                    }]
                }
            }
            AppEvent::HistoryRestored { entries, sessions } => {
                self.sessions = sessions;
                self.restored_entries = entries.len();
                // Entries arrive newest first; recall wants oldest first so `↑` walks backwards
                // through time the way a shell does.
                for prompt in entries.iter().rev().filter_map(|e| e.prompt.clone()) {
                    self.remember_prompt(prompt);
                }
                let last = entries
                    .first()
                    .and_then(|e| e.prompt.clone())
                    .map(|p| format!(" · last: {p:?}"))
                    .unwrap_or_default();
                self.transcript.push(Turn::Info(format!(
                    "context restored — {sessions} prior sessions · {} entries{last}",
                    entries.len()
                )));
                self.transcript.push(Turn::Info(format!(
                    "mode — {} · writes {} · {}",
                    self.policy.confirm_mode.label(),
                    match self.policy.writes {
                        snorlax_core::WritePolicy::Never => "never",
                        snorlax_core::WritePolicy::UnlockPerStatement => "unlock-per-statement",
                    },
                    if self.policy.allow_danger {
                        "danger allowed"
                    } else {
                        "dangerous refused"
                    }
                )));
                self.startup_done = true;
                Vec::new()
            }

            // ── llm ──────────────────────────────────────────────────────────────────────
            AppEvent::LlmStarted(id) => {
                self.inflight = Some(id);
                self.transcript
                    .push(Turn::Thinking("thinking…".to_string()));
                Vec::new()
            }
            AppEvent::LlmDelta { request_id, text } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                self.stream.push_str(&text);
                if let Some(sql) = partial_sql(&self.stream) {
                    self.stream_into_card(request_id, &sql);
                }
                Vec::new()
            }
            AppEvent::LlmToolCall { request_id, call } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                self.transcript.finish_thinking();
                self.transcript.push(Turn::Tool {
                    summary: call.summary(),
                    done: false,
                    ok: true,
                });
                Vec::new()
            }
            AppEvent::LlmToolResult {
                request_id,
                ok,
                detail,
                ..
            } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                self.transcript.finish_tool(ok);
                // The model recovers from a failed tool on its own, so this is not an error line —
                // but it should say what happened rather than leaving a bare red mark.
                if let Some(detail) = detail.filter(|_| !ok) {
                    self.transcript
                        .push(Turn::Info(format!("↳ {}", first_line(&detail))));
                }
                Vec::new()
            }
            AppEvent::LlmPlanReady { request_id, plan } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                self.transcript.finish_thinking();
                self.stream.clear();
                match *plan {
                    QueryPlan::Answer(answer) => {
                        self.overlay = Overlay::None;
                        self.prompt.undim();
                        self.inflight = None;
                        self.transcript.push(Turn::Answer(answer.text));
                        self.record(HistoryOutcome::Answered)
                    }
                    QueryPlan::Query(proposal) => self.gate_proposal(proposal),
                }
            }
            AppEvent::LlmFailed {
                request_id,
                message,
            } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                self.transcript.finish_thinking();
                self.transcript.push(Turn::Error(message.clone()));
                self.inflight = None;
                self.stream.clear();
                self.overlay = Overlay::None;
                self.prompt.undim();
                self.record(HistoryOutcome::Error { message })
            }
            AppEvent::ModelsListed(models) => {
                self.models = models;
                self.model_cursor = self
                    .models
                    .iter()
                    .position(|m| m.id == self.model)
                    .unwrap_or(0);
                if matches!(self.overlay, Overlay::ModelPicker(_)) {
                    self.overlay = Overlay::ModelPicker(self.models.clone());
                }
                Vec::new()
            }

            // ── db ───────────────────────────────────────────────────────────────────────
            AppEvent::QueryStarted {
                sql,
                classification,
                ..
            } => {
                self.transcript.push(Turn::Sql {
                    sql,
                    classification,
                    expanded: false,
                });
                Vec::new()
            }
            AppEvent::QueryFinished {
                request_id,
                index,
                total,
                result,
            } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                let summary = result.summary_line();
                self.transcript.push(Turn::Result(if total > 1 {
                    format!("✓ [{}/{total}] {summary}", index + 1)
                } else {
                    format!("✓ {summary}")
                }));
                let rows = result.rows.len() as u64;
                let elapsed = result.elapsed_ms;
                // The first statement replaces the previous run's results; the rest join it as
                // further tabs.
                if index == 0 {
                    self.table.load(*result, request_id);
                } else {
                    self.table.push_set(*result);
                }
                // Focus stays on the prompt. Results arriving is not a request to explore them,
                // and stealing focus turns the next prompt into table commands: `s` sorts,
                // `space` marks, `a` jumps back to the prompt mid-word.
                if index + 1 < total {
                    // More statements still to run: the turn is not over, so leave `inflight` set
                    // and do not write history yet.
                    return Vec::new();
                }
                self.inflight = None;
                // Before `record`, which consumes the pending turn this needs for the prompt.
                let mut commands = self.maybe_reflect(request_id);
                commands.extend(self.record(HistoryOutcome::Ok {
                    rows,
                    duration_ms: elapsed,
                }));
                commands
            }
            AppEvent::ReflectionReady {
                note,
                suggestion,
                request_id,
            } => {
                // Stale by the time it landed: the user has moved on, so stay quiet.
                if self.table.request_id != request_id {
                    self.transcript.finish_tool(true);
                    return Vec::new();
                }
                self.transcript.finish_tool(true);
                // An empty note means the result stood up; the closed spinner is the whole report.
                if note.trim().is_empty() && suggestion.is_none() {
                    return Vec::new();
                }
                if !note.trim().is_empty() {
                    self.transcript.push(Turn::Info(note));
                }
                if let Some(sql) = suggestion {
                    let proposal = QueryProposal::from_sql(sql);
                    self.transcript.push(Turn::Sql {
                        sql: proposal.sql.clone(),
                        classification: proposal.verified_classification(),
                        expanded: false,
                    });
                    self.transcript
                        .push(Turn::Info("ctrl+f to run this instead".to_string()));
                    self.suggestion = Some(proposal);
                }
                Vec::new()
            }
            AppEvent::QueryPage {
                request_id,
                index,
                rows,
                has_more,
            } => {
                if self.table.request_id != request_id || index != self.table.active {
                    return Vec::new();
                }
                if let Some(results) = self.table.result_mut() {
                    results.rows.extend(rows);
                    results.has_more = has_more;
                }
                self.table.paging = false;
                Vec::new()
            }
            AppEvent::QueryFailed {
                request_id,
                message,
            } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                self.transcript.push(Turn::Error(message.clone()));
                self.inflight = None;
                self.record(HistoryOutcome::Error { message })
            }
            AppEvent::WritePreflightReady {
                request_id,
                preflight,
            } => {
                if let Overlay::Guard(card) = &mut self.overlay {
                    if card.request_id == request_id {
                        card.preflight = Some(preflight);
                    }
                }
                Vec::new()
            }
            AppEvent::WritePreflightFailed {
                request_id,
                message,
            } => {
                // No evidence, no unlock. The card has to go: leaving it up would leave a typed
                // `unlock` one `enter` away from a write nothing measured.
                let ours =
                    matches!(&self.overlay, Overlay::Guard(card) if card.request_id == request_id);
                if !ours {
                    self.transcript.push(Turn::Error(message));
                    return Vec::new();
                }
                self.overlay = Overlay::None;
                self.prompt.undim();
                self.inflight = None;
                self.transcript.push(Turn::Error(message));
                self.transcript.push(Turn::Refused(
                    "pre-flight failed — the unlock is not offered without blast-radius evidence"
                        .to_string(),
                ));
                self.record(HistoryOutcome::Cancelled)
            }
            AppEvent::WriteFinished {
                request_id,
                outcome,
            } => {
                if self.is_stale(request_id) {
                    return Vec::new();
                }
                self.inflight = None;
                match outcome {
                    WriteOutcome::Committed {
                        rows_affected,
                        duration_ms,
                    } => {
                        self.transcript.push(Turn::Result(format!(
                            "✓ committed · {rows_affected} rows affected · {duration_ms}ms · relocked"
                        )));
                        self.record(HistoryOutcome::Ok {
                            rows: rows_affected,
                            duration_ms,
                        })
                    }
                    WriteOutcome::RolledBackMismatch { expected, actual } => {
                        let message = format!(
                            "rolled back — pre-flight expected {expected} rows, statement affected {actual}"
                        );
                        self.transcript.push(Turn::Error(message.clone()));
                        self.record(HistoryOutcome::Error { message })
                    }
                    WriteOutcome::RolledBackError { message } => {
                        let message = format!("rolled back — {message}");
                        self.transcript.push(Turn::Error(message.clone()));
                        self.record(HistoryOutcome::Error { message })
                    }
                }
            }

            // ── store / misc ─────────────────────────────────────────────────────────────
            AppEvent::HistorySearchResults(matches) => {
                if let Overlay::History(overlay) = &mut self.overlay {
                    overlay.cursor = overlay.cursor.min(matches.len().saturating_sub(1));
                    overlay.matches = matches;
                }
                Vec::new()
            }
            AppEvent::EditorClosed(edited) => {
                let target = self.editor.take();
                match (target, edited) {
                    (Some(EditorTarget::Proposal(mut proposal)), Some(sql)) => {
                        proposal.replace_sql(sql);
                        self.gate_proposal(*proposal)
                    }
                    (Some(EditorTarget::History), Some(sql)) => {
                        self.gate_proposal(QueryProposal::from_sql(sql))
                    }
                    (Some(_), None) => {
                        self.transcript
                            .push(Turn::Info("editor closed without saving".to_string()));
                        self.prompt.undim();
                        Vec::new()
                    }
                    (None, _) => Vec::new(),
                }
            }
            AppEvent::Error(message) => {
                self.transcript.push(Turn::Error(message));
                Vec::new()
            }
            AppEvent::Quit => {
                self.should_quit = true;
                Vec::new()
            }
        }
    }

    /// Arm the double-tap quit: a second `ctrl+c` within [`QUIT_ARM_TICKS`] ticks exits.
    pub(crate) fn arm_quit(&mut self) {
        self.quit_armed = true;
        self.quit_ticks = QUIT_ARM_TICKS;
    }

    /// Drop events belonging to superseded work.
    #[must_use]
    pub fn is_stale(&self, id: RequestId) -> bool {
        self.inflight != Some(id)
    }

    /// True when typed characters belong to the prompt bar rather than to a modal.
    #[must_use]
    pub fn accepts_typing(&self) -> bool {
        matches!(self.overlay, Overlay::None) && self.focus == Focus::Prompt
    }

    /// Submit whatever is in the prompt bar, attaching marks and the current results.
    pub(crate) fn submit_prompt(&mut self) -> Vec<AppCommand> {
        let text = self.prompt.text();
        let text = text.trim().to_string();
        if text.is_empty() {
            return Vec::new();
        }
        self.prompt.clear();
        // Slash commands are remembered too: re-running `/model` is as common as re-running a
        // question, and a shell does not filter its history either.
        self.remember_prompt(text.clone());
        self.end_recall();
        // Whatever was suggested was about the previous result; asking something new retires it.
        self.suggestion = None;

        if let Some(parsed) = crate::slash::parse(&text) {
            return match parsed {
                Ok(command) => crate::slash::execute(self, command),
                Err(message) => {
                    self.transcript.push(Turn::Error(message));
                    Vec::new()
                }
            };
        }

        let request_id = self.ids.next();
        self.inflight = Some(request_id);
        self.stream.clear();
        self.transcript.push(Turn::Prompt(text.clone()));

        let selection = self.table.selection();
        let prompt = match self.refine_sql.take() {
            Some(sql) => {
                format!("Refine the statement below. Keep what still applies.\n\n{sql}\n\n{text}")
            }
            None => text.clone(),
        };
        self.pending = Some(PendingTurn {
            prompt: Some(text),
            sql: None,
            classification: Classification::Read,
        });

        vec![AppCommand::SubmitPrompt(Box::new(PromptRequest {
            request_id,
            prompt,
            selection,
            result_context: self.table.result().cloned().map(Box::new),
        }))]
    }

    /// Ask for a second opinion when the result looks like it did not answer the question.
    ///
    /// Gated locally so the extra round trip is rare: a result with rows, none of whose columns
    /// are entirely empty, is taken at face value.
    fn maybe_reflect(&mut self, request_id: RequestId) -> Vec<AppCommand> {
        let Some(result) = self.table.result() else {
            return Vec::new();
        };
        if !looks_unhelpful(result) {
            return Vec::new();
        }
        let Some(pending) = &self.pending else {
            return Vec::new();
        };
        let (Some(prompt), Some(sql)) = (pending.prompt.clone(), pending.sql.clone()) else {
            return Vec::new();
        };

        self.transcript.push(Turn::Tool {
            summary: "checking whether that answered the question".to_string(),
            done: false,
            ok: true,
        });
        vec![AppCommand::Reflect {
            request_id,
            prompt,
            sql,
            result: Box::new(result.clone()),
        }]
    }

    /// Take the suggestion the post-result check offered (`ctrl+f`).
    ///
    /// Routed through the normal gate, so a suggested statement confirms exactly like one the
    /// user asked for.
    pub(crate) fn accept_suggestion(&mut self) -> Vec<AppCommand> {
        let Some(proposal) = self.suggestion.take() else {
            return Vec::new();
        };
        self.transcript
            .push(Turn::Prompt("(suggested follow-up)".to_string()));
        self.pending = Some(PendingTurn {
            prompt: Some("(suggested follow-up)".to_string()),
            sql: Some(proposal.sql.clone()),
            classification: proposal.verified_classification(),
        });
        self.gate_proposal(proposal)
    }

    /// Add a prompt to the recall ring, collapsing an immediate repeat.
    pub(crate) fn remember_prompt(&mut self, prompt: String) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.prompt_history.last() == Some(&prompt) {
            return;
        }
        self.prompt_history.push(prompt);
    }

    /// Stop browsing history, leaving whatever is in the bar alone.
    pub(crate) fn end_recall(&mut self) {
        self.recall = None;
        self.draft.clear();
    }

    /// `↑`: step back through previous prompts.
    ///
    /// The first step stashes whatever was half-typed, so `↓` back past the newest entry returns
    /// it rather than losing it.
    pub(crate) fn recall_previous(&mut self) {
        if self.prompt_history.is_empty() {
            return;
        }
        let next = match self.recall {
            None => {
                self.draft = self.prompt.text();
                self.prompt_history.len() - 1
            }
            Some(0) => return,
            Some(index) => index - 1,
        };
        self.recall = Some(next);
        let text = self.prompt_history[next].clone();
        self.prompt.set_text(&text);
    }

    /// `↓`: step forward again, ending at the stashed draft.
    pub(crate) fn recall_next(&mut self) {
        let Some(index) = self.recall else {
            return;
        };
        if index + 1 < self.prompt_history.len() {
            self.recall = Some(index + 1);
            let text = self.prompt_history[index + 1].clone();
            self.prompt.set_text(&text);
        } else {
            let draft = std::mem::take(&mut self.draft);
            self.prompt.set_text(&draft);
            self.recall = None;
        }
    }

    /// Apply the policy kernel to a proposal and set up the right card.
    pub(crate) fn gate_proposal(&mut self, proposal: QueryProposal) -> Vec<AppCommand> {
        let classification = proposal.verified_classification();
        if let Some(pending) = &mut self.pending {
            pending.sql = Some(proposal.sql.clone());
            pending.classification = classification;
        } else {
            self.pending = Some(PendingTurn {
                prompt: None,
                sql: Some(proposal.sql.clone()),
                classification,
            });
        }

        let request_id = self.inflight.unwrap_or_else(|| self.ids.next());
        self.inflight = Some(request_id);

        match self.policy.gate_report(&proposal.report()) {
            ExecutionGate::AutoRun => {
                self.overlay = Overlay::None;
                self.prompt.undim();
                vec![AppCommand::RunQuery {
                    request_id,
                    statements: proposal.statements(),
                    classification,
                    timeout_ms: timeout_ms(&self.policy, classification),
                }]
            }
            ExecutionGate::Confirm => {
                self.prompt.dim("awaiting confirmation…");
                let timeout = self.timeout_label(classification);
                self.overlay = Overlay::Confirm(Box::new(ConfirmCard {
                    proposal,
                    streaming: false,
                    classification,
                    request_id,
                    timeout,
                }));
                Vec::new()
            }
            ExecutionGate::RequireUnlock => {
                self.prompt.dim("write guard active…");
                let sql = proposal.sql.clone();
                let inverse_sql = proposal.inverse_sql.clone();
                let expected_rowcount = proposal.expected_rowcount;
                self.overlay = Overlay::Guard(Box::new(GuardCard {
                    proposal,
                    preflight: None,
                    typed: String::new(),
                    showing_verification: false,
                    request_id,
                }));
                vec![AppCommand::PreflightWrite {
                    request_id,
                    sql,
                    inverse_sql,
                    expected_rowcount,
                }]
            }
            ExecutionGate::Refused(reason) => {
                self.overlay = Overlay::None;
                self.prompt.undim();
                self.inflight = None;
                self.transcript.push(Turn::Sql {
                    sql: proposal.sql,
                    classification,
                    expanded: false,
                });
                self.transcript
                    .push(Turn::Refused(reason.message().to_string()));
                self.record(HistoryOutcome::Cancelled)
            }
        }
    }

    /// Run the statement on a confirm card, re-gating it first — `enter` never bypasses the
    /// policy kernel.
    pub(crate) fn run_confirmed(&mut self) -> Vec<AppCommand> {
        let Overlay::Confirm(card) = std::mem::take(&mut self.overlay) else {
            return Vec::new();
        };
        let classification = card.proposal.verified_classification();
        match self.policy.gate_report(&card.proposal.report()) {
            ExecutionGate::AutoRun | ExecutionGate::Confirm => {
                self.prompt.undim();
                self.inflight = Some(card.request_id);
                vec![AppCommand::RunQuery {
                    request_id: card.request_id,
                    statements: card.proposal.statements(),
                    classification,
                    timeout_ms: timeout_ms(&self.policy, classification),
                }]
            }
            // The SQL changed class under us (a `$EDITOR` round-trip, a re-classification):
            // fall back through the normal gate rather than running it.
            _ => self.gate_proposal(card.proposal),
        }
    }

    /// Arm a write after the unlock phrase was typed exactly *and* the pre-flight landed.
    ///
    /// The pre-flight is dispatched asynchronously while the card opens, so `enter` can arrive
    /// first — typed fast, pasted, or on a large table where the verification `count(*)` takes
    /// seconds, which is exactly when the blast radius matters most. Arming before it lands would
    /// commit a write nothing measured.
    pub(crate) fn arm_write(&mut self) -> Vec<AppCommand> {
        let Overlay::Guard(card) = &self.overlay else {
            return Vec::new();
        };
        if !card.can_arm() {
            return Vec::new();
        }
        let classification = card.proposal.verified_classification();
        if self.policy.gate(classification) != ExecutionGate::RequireUnlock {
            let card = match std::mem::take(&mut self.overlay) {
                Overlay::Guard(card) => card,
                _ => return Vec::new(),
            };
            return self.gate_proposal(card.proposal);
        }

        // Only the pre-flight's measured rowcount, never the model's self-reported one: the whole
        // point of measuring is to not take the model's word for the blast radius, and falling
        // back to its number would let a wrong prediction validate itself.
        let expected_rowcount = card.preflight.as_ref().and_then(|p| p.matched_rows);
        let request = WriteRequest {
            sql: card.proposal.sql.clone(),
            classification,
            expected_rowcount,
            timeout_ms: self.policy.write_timeout.as_millis() as u64,
        };
        let request_id = card.request_id;
        self.overlay = Overlay::None;
        self.prompt.undim();
        self.inflight = Some(request_id);
        self.transcript.push(Turn::Sql {
            sql: request.sql.clone(),
            classification,
            expanded: false,
        });
        self.transcript.push(Turn::Info(
            "armed — BEGIN → statement → verify rowcount → COMMIT (auto-ROLLBACK on mismatch)"
                .to_string(),
        ));
        vec![AppCommand::RunArmedWrite {
            request_id,
            request: Box::new(request),
        }]
    }

    /// Cancel whatever card is up, recording the turn as cancelled.
    ///
    /// A confirm card can be showing while the model is still streaming, and the guard card while
    /// its pre-flight is still running, so this has to stop the work as well as hide the card —
    /// otherwise `esc` only drops the events on the floor while the turn keeps burning tool calls
    /// in the background. `ctrl+c` has always done this; `esc` now does the same thing.
    pub(crate) fn cancel_card(&mut self) -> Vec<AppCommand> {
        self.overlay = Overlay::None;
        self.prompt.undim();
        let inflight = self.inflight.take();
        self.stream.clear();
        self.transcript.finish_thinking();
        self.transcript.push(Turn::Info("cancelled".to_string()));
        let mut commands = match inflight {
            Some(id) => vec![AppCommand::Cancel(id)],
            None => Vec::new(),
        };
        commands.extend(self.record(HistoryOutcome::Cancelled));
        commands
    }

    /// Emit the `RecordHistory` command for the pending turn, if there is one.
    fn record(&mut self, outcome: HistoryOutcome) -> Vec<AppCommand> {
        let Some(pending) = self.pending.take() else {
            return Vec::new();
        };
        if pending.prompt.is_none() && pending.sql.is_none() {
            return Vec::new();
        }
        vec![AppCommand::RecordHistory(Box::new(NewHistoryEntry {
            profile: self.policy.profile_name.clone(),
            session_id: self.session_id.clone(),
            created_at: now_ms(),
            prompt: pending.prompt,
            sql: pending.sql,
            classification: pending.classification,
            outcome,
        }))]
    }

    /// Grow (or open) the confirm card as SQL streams out of the model.
    fn stream_into_card(&mut self, request_id: RequestId, sql: &str) {
        match &mut self.overlay {
            Overlay::Confirm(card) if card.request_id == request_id && card.streaming => {
                card.proposal.sql = sql.to_string();
                card.classification = card.proposal.verified_classification();
            }
            Overlay::None => {
                self.transcript.finish_thinking();
                self.prompt.dim("generating…");
                let mut proposal = QueryProposal::from_sql(sql);
                proposal.explanation = String::new();
                let classification = proposal.verified_classification();
                let timeout = self.timeout_label(classification);
                self.overlay = Overlay::Confirm(Box::new(ConfirmCard {
                    proposal,
                    streaming: true,
                    classification,
                    request_id,
                    timeout,
                }));
            }
            _ => {}
        }
    }

    /// Open the `ctrl+r` overlay and ask for its first page.
    pub(crate) fn open_history(&mut self) -> Vec<AppCommand> {
        self.overlay = Overlay::History(Box::new(HistoryOverlay::opening()));
        self.prompt.dim("history…");
        vec![AppCommand::SearchHistory(HistoryQuery {
            profile: Some(self.policy.profile_name.clone()),
            text: None,
            limit: 200,
            before: None,
        })]
    }

    /// Re-run the history search with the overlay's current filter.
    pub(crate) fn refresh_history(&self) -> Vec<AppCommand> {
        let Overlay::History(overlay) = &self.overlay else {
            return Vec::new();
        };
        vec![AppCommand::SearchHistory(HistoryQuery {
            profile: Some(self.policy.profile_name.clone()),
            text: (!overlay.filter.is_empty()).then(|| overlay.filter.clone()),
            limit: 200,
            before: None,
        })]
    }

    /// Statement timeout the status bar and the confirm card advertise.
    #[must_use]
    pub fn timeout_label(&self, classification: Classification) -> String {
        let ms = timeout_ms(&self.policy, classification);
        if ms % 1000 == 0 {
            format!("{}s", ms / 1000)
        } else {
            format!("{ms}ms")
        }
    }
}

/// Timeout in milliseconds for a classification under this policy.
#[must_use]
pub fn timeout_ms(policy: &SessionPolicy, classification: Classification) -> u64 {
    policy.timeout_for(classification).as_millis() as u64
}

/// Unix milliseconds, saturating rather than panicking on a pre-epoch clock.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn new_session_id() -> String {
    format!("{:x}", now_ms())
}

/// Pull the `"sql"` field out of a partially-streamed JSON plan.
///
/// The model's final output is one JSON object, so "stream the SQL into the confirm card" means
/// decoding the `sql` string as it arrives — including while its closing quote is still missing.
/// Returns `None` until the field's opening quote has been seen.
#[must_use]
pub fn partial_sql(buffer: &str) -> Option<String> {
    let key = buffer.find("\"sql\"")?;
    let rest = &buffer[key + "\"sql\"".len()..];
    let colon = rest.find(':')?;
    let after = &rest[colon + 1..];
    let quote = after.find('"')?;
    // Everything between the colon and the opening quote must be whitespace, otherwise this is
    // some other structure that happens to mention "sql".
    if !after[..quote].trim().is_empty() {
        return None;
    }

    let mut out = String::new();
    let mut chars = after[quote + 1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => {}
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(c);
                    }
                }
                Some(other) => out.push(other),
                // Trailing backslash: the escape has not arrived yet.
                None => break,
            },
            other => out.push(other),
        }
    }
    Some(out)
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

impl Overlay {
    /// True when a card (not a popup) is up: the prompt bar dims and the results pane yields.
    #[must_use]
    pub fn is_card(&self) -> bool {
        matches!(self, Overlay::Confirm(_) | Overlay::Guard(_))
    }

    /// True when a centred popup is up and the backdrop should be dimmed.
    #[must_use]
    pub fn is_popup(&self) -> bool {
        matches!(
            self,
            Overlay::History(_) | Overlay::ModelPicker(_) | Overlay::Help
        )
    }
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
    /// `SET statement_timeout` this statement would run under, rendered for the meta row.
    pub timeout: String,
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
    ///
    /// This is only the ceremony half; see [`GuardCard::can_arm`] for what actually permits a
    /// write to run.
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.typed == snorlax_core::UNLOCK_PHRASE
    }

    /// True when the write may actually be armed: the phrase is typed *and* the pre-flight
    /// evidence the user is being asked to consent to is on screen.
    ///
    /// "No pre-flight, no unlock offer" — there is nothing to consent to before the blast radius
    /// has been measured, and no measured rowcount for the transaction to verify against.
    #[must_use]
    pub fn can_arm(&self) -> bool {
        self.is_unlocked() && self.preflight.is_some()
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
    /// True while printable keys go to the filter rather than to the row actions.
    pub typing: bool,
}

impl HistoryOverlay {
    /// A freshly opened overlay: filtering, nothing selected yet.
    #[must_use]
    pub fn opening() -> Self {
        Self {
            typing: true,
            ..Self::default()
        }
    }

    /// The highlighted match, when there is one.
    #[must_use]
    pub fn selected(&self) -> Option<&HistoryMatch> {
        self.matches.get(self.cursor)
    }
}

/// The transcript pane.
#[derive(Debug, Default)]
pub struct Transcript {
    /// Turns, oldest first.
    pub turns: Vec<Turn>,
    /// Scroll offset in lines from the bottom.
    pub scroll: usize,
    /// How many turns have been printed into the terminal's scrollback.
    ///
    /// Everything below this index is ordinary terminal output: the user's own mouse selection,
    /// scrollback and copy work on it, which no widget can offer. Only turns still moving — a
    /// spinner, a streaming answer — are drawn live, and they flush once they settle.
    pub flushed: usize,
}

impl Transcript {
    /// Turns that have settled and can be handed to the terminal's scrollback.
    ///
    /// Stops at the first turn still in motion so the printed order never diverges from the order
    /// they happened in: a spinner two turns back holds the ones after it until it resolves.
    #[must_use]
    pub fn ready_to_flush(&self) -> &[Turn] {
        let end = self.turns[self.flushed..]
            .iter()
            .position(|turn| !turn.is_settled())
            .map_or(self.turns.len(), |offset| self.flushed + offset);
        &self.turns[self.flushed..end]
    }

    /// Turns still drawn live, because they have not settled yet.
    #[must_use]
    pub fn live(&self) -> &[Turn] {
        let start = (self.flushed + self.ready_to_flush().len()).min(self.turns.len());
        &self.turns[start..]
    }

    /// Append a line.
    pub fn push(&mut self, turn: Turn) {
        self.turns.push(turn);
        // New output pulls the view back to the bottom, like a shell.
        self.scroll = 0;
    }

    /// True when a tool line is still spinning.
    #[must_use]
    pub fn has_running_tool(&self) -> bool {
        self.turns
            .iter()
            .any(|t| matches!(t, Turn::Tool { done: false, .. }))
    }

    /// Mark the most recent spinner line as finished.
    pub fn finish_tool(&mut self, ok: bool) {
        for turn in self.turns.iter_mut().rev() {
            if let Turn::Tool {
                done, ok: tool_ok, ..
            } = turn
                && !*done
            {
                *done = true;
                *tool_ok = ok;
                return;
            }
        }
    }

    /// Drop the trailing "thinking…" line once the model produced something.
    pub fn finish_thinking(&mut self) {
        if matches!(self.turns.last(), Some(Turn::Thinking(_))) {
            self.turns.pop();
        }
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
        /// False when the tool reported an error to the model.
        ok: bool,
    },
    /// The model is generating; replaced as soon as output arrives.
    Thinking(String),
    /// A startup / status line.
    Info(String),
    /// An error line.
    Error(String),
    /// A policy refusal.
    Refused(String),
}

impl Turn {
    /// True when this turn will not change again, so it can be printed once and forgotten.
    #[must_use]
    pub const fn is_settled(&self) -> bool {
        match self {
            // A spinner still turning, and the placeholder shown while the model is generating,
            // are both replaced in place.
            Turn::Tool { done, .. } => *done,
            Turn::Thinking(_) => false,
            _ => true,
        }
    }
}

/// The results pane.
#[derive(Debug, Default)]
pub struct TableState {
    /// One result set per statement of the last run. A single statement leaves exactly one.
    pub sets: Vec<ResultSet>,
    /// Which set the pane is showing.
    pub active: usize,
    /// Selected row, as an index into [`TableState::visible_rows`].
    pub cursor: usize,
    /// First visible row.
    pub offset: usize,
    /// Selected column.
    pub col: usize,
    /// Marked rows (`space`), by index into `results.rows`.
    pub marks: Vec<usize>,
    /// Client-side filter (`/`).
    pub filter: Option<String>,
    /// True while `/` is being typed.
    pub filtering: bool,
    /// Sort column and direction (`s`).
    pub sort: Option<(usize, SortDirection)>,
    /// Which request owns this result set, for lazy paging.
    pub request_id: RequestId,
    /// True while a page request is outstanding, so scrolling does not stack them up.
    pub paging: bool,
}

impl TableState {
    /// The set currently on screen.
    #[must_use]
    pub fn result(&self) -> Option<&ResultSet> {
        self.sets.get(self.active)
    }

    /// The set currently on screen, mutably (paging appends to it).
    pub fn result_mut(&mut self) -> Option<&mut ResultSet> {
        self.sets.get_mut(self.active)
    }

    /// Adopt a fresh result set, discarding whatever the previous run left.
    pub fn load(&mut self, results: ResultSet, request_id: RequestId) {
        self.sets = vec![results];
        self.active = 0;
        self.request_id = request_id;
        self.reset_view();
    }

    /// Append the next statement's result set to the current batch.
    ///
    /// The pane keeps showing the first one: the batch is presented in the order it was proposed,
    /// and a later statement finishing should not yank the view out from under the reader.
    pub fn push_set(&mut self, results: ResultSet) {
        self.sets.push(results);
    }

    /// Show set `index`, if it exists.
    ///
    /// View state (cursor, marks, filter, sort) is per-pane rather than per-set: switching starts
    /// the new set from the top with nothing marked, which is what "look at the other result"
    /// means in practice.
    pub fn select(&mut self, index: usize) {
        if index < self.sets.len() && index != self.active {
            self.active = index;
            self.reset_view();
        }
    }

    /// Move to the next or previous set, wrapping.
    pub fn cycle(&mut self, delta: isize) {
        if self.sets.len() < 2 {
            return;
        }
        let len = self.sets.len() as isize;
        let next = (self.active as isize + delta).rem_euclid(len);
        self.select(next as usize);
    }

    fn reset_view(&mut self) {
        self.cursor = 0;
        self.offset = 0;
        self.col = 0;
        self.marks.clear();
        self.filter = None;
        self.filtering = false;
        self.sort = None;
        self.paging = false;
    }

    /// Row indices after filtering and sorting, which is what the widget draws.
    #[must_use]
    pub fn visible_rows(&self) -> Vec<usize> {
        let Some(results) = self.result() else {
            return Vec::new();
        };
        let needle = self
            .filter
            .as_deref()
            .filter(|f| !f.is_empty())
            .map(str::to_lowercase);

        let mut indices: Vec<usize> = (0..results.rows.len())
            .filter(|&i| match &needle {
                Some(needle) => results.rows[i]
                    .cells
                    .iter()
                    .any(|c| c.as_deref().unwrap_or("").to_lowercase().contains(needle)),
                None => true,
            })
            .collect();

        if let Some((col, direction)) = self.sort {
            indices.sort_by(|&a, &b| {
                let ordering = compare_cells(
                    results.rows[a].get(col).unwrap_or(""),
                    results.rows[b].get(col).unwrap_or(""),
                );
                match direction {
                    SortDirection::Ascending => ordering,
                    SortDirection::Descending => ordering.reverse(),
                }
            });
        }
        indices
    }

    /// The absolute row index under the cursor.
    #[must_use]
    pub fn current_row(&self) -> Option<usize> {
        self.visible_rows().get(self.cursor).copied()
    }

    /// The marked rows as a selection to attach to the next prompt.
    #[must_use]
    pub fn selection(&self) -> Option<snorlax_core::SelectionContext> {
        let results = self.result()?;
        if self.marks.is_empty() {
            return None;
        }
        let mut marks = self.marks.clone();
        marks.sort_unstable();
        Some(snorlax_core::SelectionContext {
            columns: results.columns.iter().map(|c| c.name.clone()).collect(),
            rows: marks
                .iter()
                .filter_map(|&i| results.rows.get(i).cloned())
                .collect(),
        })
    }

    /// How many rows the filter/sort currently expose.
    #[must_use]
    pub fn visible_len(&self) -> usize {
        self.visible_rows().len()
    }

    /// Toggle the mark on the row under the cursor.
    pub fn toggle_mark(&mut self) {
        let Some(row) = self.current_row() else {
            return;
        };
        match self.marks.iter().position(|&m| m == row) {
            Some(at) => {
                self.marks.remove(at);
            }
            None => self.marks.push(row),
        }
    }

    /// Move the cursor by `delta` rows, clamped.
    pub fn move_cursor(&mut self, delta: isize) {
        let len = self.visible_len();
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let next = self.cursor as isize + delta;
        self.cursor = next.clamp(0, len as isize - 1) as usize;
    }

    /// Cycle the sort on the selected column: none → ascending → descending → none.
    pub fn cycle_sort(&mut self) {
        self.sort = match self.sort {
            Some((col, SortDirection::Ascending)) if col == self.col => {
                Some((col, SortDirection::Descending))
            }
            Some((col, SortDirection::Descending)) if col == self.col => None,
            _ => Some((self.col, SortDirection::Ascending)),
        };
    }

    /// True when the cursor is close enough to the end of the buffer to want another page.
    ///
    /// Measured against the *visible* rows, because that is what `cursor` indexes. Comparing it to
    /// the raw fetched-row count stalls paging the moment a `/` filter narrows the view: the
    /// cursor can then never reach the much larger unfiltered length, so the user would sit at the
    /// bottom of a handful of matches with no way to discover the rest.
    #[must_use]
    pub fn wants_page(&self) -> bool {
        match self.result() {
            Some(results) => {
                results.has_more
                    && !self.paging
                    && self.cursor + PAGE_LOOKAHEAD >= self.visible_len()
            }
            None => false,
        }
    }
}

/// Compare two rendered cells, numerically when both look like numbers.
#[must_use]
pub fn compare_cells(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(x), Ok(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
        _ => a.cmp(b),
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
#[derive(Debug)]
pub struct PromptState {
    /// The editor. Key presses are translated into `tui_textarea::Input` and handed here when the
    /// prompt has focus and nothing modal consumed them first.
    pub input: tui_textarea::TextArea<'static>,
    /// Ghost text shown while a card is up and the bar is dimmed.
    pub ghost: Option<String>,
    /// True while a card or guard has the bar disabled.
    pub dimmed: bool,
}

impl Default for PromptState {
    fn default() -> Self {
        Self {
            input: styled_textarea(Vec::new()),
            ghost: None,
            dimmed: false,
        }
    }
}

/// A textarea dressed in the Poimandres palette.
///
/// The widget is constructed in several places (fresh, cleared, replaced by history), and all of
/// them want the same look, so the styling lives here rather than in the drawing code — `ui` only
/// ever sees `&AppState`.
fn styled_textarea(lines: Vec<String>) -> tui_textarea::TextArea<'static> {
    use ratatui::style::Style;

    let mut input = tui_textarea::TextArea::new(lines);
    input.set_style(Style::default().fg(crate::theme::FG));
    // The default cursor-line style underlines the whole line, which reads as a typo in a prompt.
    input.set_cursor_line_style(Style::default().fg(crate::theme::FG));
    input.set_cursor_style(
        Style::default()
            .bg(crate::theme::ACCENT)
            .fg(crate::theme::BG),
    );
    input.set_placeholder_text("ask about your database…");
    input.set_placeholder_style(Style::default().fg(crate::theme::DIM));
    input
}

impl PromptState {
    /// The whole buffer as one string.
    #[must_use]
    pub fn text(&self) -> String {
        self.input.lines().join("\n")
    }

    /// Empty the buffer.
    pub fn clear(&mut self) {
        self.input = styled_textarea(Vec::new());
    }

    /// True when the cursor sits on the first line, so `↑` means "recall" rather than "move up".
    #[must_use]
    pub fn on_first_line(&self) -> bool {
        self.input.cursor().0 == 0
    }

    /// True when the cursor sits on the last line, the mirror of [`PromptState::on_first_line`].
    #[must_use]
    pub fn on_last_line(&self) -> bool {
        self.input.cursor().0 + 1 >= self.input.lines().len()
    }

    /// Replace the buffer (history `p`, refine).
    pub fn set_text(&mut self, text: &str) {
        self.input = styled_textarea(text.lines().map(str::to_string).collect());
        self.input.move_cursor(tui_textarea::CursorMove::End);
    }

    /// Dim the bar and show ghost text while a card owns the screen.
    pub fn dim(&mut self, ghost: &str) {
        self.dimmed = true;
        self.ghost = Some(ghost.to_string());
    }

    /// Re-enable the bar.
    pub fn undim(&mut self) {
        self.dimmed = false;
        self.ghost = None;
    }

    /// Hand a key press to the textarea.
    pub fn feed(&mut self, key: snorlax_core::KeyPress) {
        if let Some(input) = crate::keymap::to_input(key) {
            self.input.input(input);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{CliOverrides, ColumnMeta, ConfirmMode, Profile, Row, WritePolicy};

    fn state() -> AppState {
        let policy =
            SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default());
        AppState::new(policy, "claude-sonnet-5".into())
    }

    fn results() -> ResultSet {
        ResultSet {
            columns: vec![
                ColumnMeta::new("id", "int4"),
                ColumnMeta::new("name", "text"),
            ],
            rows: vec![
                Row::new(vec![Some("2".into()), Some("beta".into())]),
                Row::new(vec![Some("10".into()), Some("alpha".into())]),
                Row::new(vec![Some("1".into()), None]),
            ],
            ..ResultSet::default()
        }
    }

    #[test]
    fn results_arriving_do_not_steal_focus_from_the_prompt() {
        let mut state = state();
        let request_id = RequestId(1);
        state.inflight = Some(request_id);
        state.update(AppEvent::QueryFinished {
            request_id,
            index: 0,
            total: 1,
            result: Box::new(results()),
        });
        assert_eq!(
            state.focus,
            Focus::Prompt,
            "the next thing typed is a prompt, not a table command"
        );
        assert!(state.table.result().is_some(), "rows still loaded");
    }

    #[test]
    fn an_all_null_column_looks_unhelpful_but_ordinary_results_do_not() {
        // The real case: `GROUP BY author_name` where every author_name is null.
        let collapsed = ResultSet {
            columns: vec![
                ColumnMeta::new("author_name", "text"),
                ColumnMeta::new("commit_count", "int8"),
            ],
            rows: vec![Row::new(vec![None, Some("1842".into())])],
            ..ResultSet::default()
        };
        assert!(looks_unhelpful(&collapsed));

        let empty = ResultSet {
            columns: vec![ColumnMeta::new("id", "int4")],
            rows: vec![],
            ..ResultSet::default()
        };
        assert!(looks_unhelpful(&empty), "no rows is the other signal");

        // A null here and there is normal data, not a dead column.
        let ordinary = ResultSet {
            columns: vec![
                ColumnMeta::new("id", "int4"),
                ColumnMeta::new("name", "text"),
            ],
            rows: vec![
                Row::new(vec![Some("1".into()), None]),
                Row::new(vec![Some("2".into()), Some("beta".into())]),
            ],
            ..ResultSet::default()
        };
        assert!(!looks_unhelpful(&ordinary));
    }

    #[test]
    fn a_suggestion_is_gated_like_any_other_statement() {
        let mut state = state();
        state.table.load(results(), RequestId(1));
        state.update(AppEvent::ReflectionReady {
            request_id: RequestId(1),
            note: "author_name is null for every commit".into(),
            suggestion: Some("select owner_user_id from commits".into()),
        });
        assert!(state.suggestion.is_some(), "held until ctrl+f");

        let commands = state.accept_suggestion();
        assert!(
            matches!(state.overlay, Overlay::Confirm(_)),
            "a suggestion still stops at the confirm card"
        );
        assert!(commands.is_empty(), "nothing runs before confirmation");
        assert!(state.suggestion.is_none(), "consumed");
    }

    #[test]
    fn a_stale_reflection_is_dropped() {
        let mut state = state();
        state.table.load(results(), RequestId(2));
        state.update(AppEvent::ReflectionReady {
            request_id: RequestId(1),
            note: "about a result two questions ago".into(),
            suggestion: Some("select 1".into()),
        });
        assert!(state.suggestion.is_none());
    }

    #[test]
    fn up_recalls_previous_prompts_and_down_returns_the_draft() {
        let mut state = state();
        state.remember_prompt("count the organizations".into());
        state.remember_prompt("show me the newest commits".into());
        state.prompt.set_text("half-typed");

        state.recall_previous();
        assert_eq!(state.prompt.text(), "show me the newest commits");
        state.recall_previous();
        assert_eq!(state.prompt.text(), "count the organizations");
        // Already at the oldest: stay put rather than wrapping or clearing.
        state.recall_previous();
        assert_eq!(state.prompt.text(), "count the organizations");

        state.recall_next();
        assert_eq!(state.prompt.text(), "show me the newest commits");
        state.recall_next();
        assert_eq!(state.prompt.text(), "half-typed", "the draft comes back");
        assert!(state.recall.is_none());
    }

    #[test]
    fn recall_collapses_repeats_and_ignores_blanks() {
        let mut state = state();
        state.remember_prompt("same".into());
        state.remember_prompt("same".into());
        state.remember_prompt("   ".into());
        assert_eq!(state.prompt_history, vec!["same".to_string()]);
    }

    #[test]
    fn submitting_adds_to_recall_history() {
        let mut state = state();
        state.prompt.set_text("count the organizations");
        state.submit_prompt();
        assert_eq!(
            state.prompt_history,
            vec!["count the organizations".to_string()]
        );
    }

    #[test]
    fn a_batch_lands_as_tabs_and_only_completes_on_the_last_statement() {
        let mut state = state();
        let request_id = RequestId(1);
        state.inflight = Some(request_id);

        state.update(AppEvent::QueryFinished {
            request_id,
            index: 0,
            total: 2,
            result: Box::new(results()),
        });
        assert_eq!(state.table.sets.len(), 1);
        assert_eq!(
            state.inflight,
            Some(request_id),
            "the turn is not over while statements remain"
        );

        state.update(AppEvent::QueryFinished {
            request_id,
            index: 1,
            total: 2,
            result: Box::new(results()),
        });
        assert_eq!(state.table.sets.len(), 2, "both result sets are kept");
        assert_eq!(state.table.active, 0, "the view stays on the first");
        assert_eq!(state.inflight, None, "the turn completes on the last one");
    }

    #[test]
    fn tab_selection_wraps_and_resets_the_view() {
        let mut state = state();
        state.table.load(results(), RequestId(1));
        state.table.push_set(results());
        state.table.cursor = 2;
        state.table.marks.push(1);

        state.table.cycle(1);
        assert_eq!(state.table.active, 1);
        assert_eq!(state.table.cursor, 0, "the new set starts at the top");
        assert!(state.table.marks.is_empty(), "marks belong to the old set");

        state.table.cycle(1);
        assert_eq!(state.table.active, 0, "cycling wraps");
    }

    #[test]
    fn a_read_stops_at_the_confirm_card_in_confirm_mode() {
        let mut state = state();
        let commands = state.gate_proposal(QueryProposal::from_sql("select 1"));
        assert!(commands.is_empty());
        assert!(matches!(state.overlay, Overlay::Confirm(_)));
        assert!(state.prompt.dimmed);
    }

    #[test]
    fn a_read_auto_runs_in_auto_reads_mode() {
        let mut state = state();
        state.policy.confirm_mode = ConfirmMode::AutoReads;
        let commands = state.gate_proposal(QueryProposal::from_sql("select 1"));
        assert!(matches!(commands.as_slice(), [AppCommand::RunQuery { .. }]));
        assert!(matches!(state.overlay, Overlay::None));
    }

    #[test]
    fn a_write_opens_the_guard_and_asks_for_preflight() {
        let mut state = state();
        let commands =
            state.gate_proposal(QueryProposal::from_sql("update t set a = 1 where id = 2"));
        assert!(matches!(
            commands.as_slice(),
            [AppCommand::PreflightWrite { .. }]
        ));
        assert!(matches!(state.overlay, Overlay::Guard(_)));
    }

    #[test]
    fn a_dangerous_statement_is_refused_without_allow_danger() {
        let mut state = state();
        let commands = state.gate_proposal(QueryProposal::from_sql("delete from t"));
        assert!(matches!(
            commands.as_slice(),
            [AppCommand::RecordHistory(_)]
        ));
        assert!(matches!(state.overlay, Overlay::None));
        assert!(matches!(
            state.transcript.turns.last(),
            Some(Turn::Refused(_))
        ));
    }

    #[test]
    fn writes_never_refuses_even_after_the_unlock_phrase() {
        let mut state = state();
        state.policy.writes = WritePolicy::Never;
        state.gate_proposal(QueryProposal::from_sql("update t set a = 1 where id = 2"));
        assert!(matches!(state.overlay, Overlay::None));
    }

    /// Land pre-flight evidence on the open guard card, as the bridge would.
    fn land_preflight(state: &mut AppState, matched_rows: Option<i64>) {
        let Overlay::Guard(card) = &state.overlay else {
            panic!("guard card");
        };
        let request_id = card.request_id;
        let sql = card.proposal.sql.clone();
        state.update(AppEvent::WritePreflightReady {
            request_id,
            preflight: Box::new(WritePreflight {
                sql,
                classification: Classification::Write,
                verification_sql: Some("select * from t where id = 2".into()),
                matched_rows,
                sample: None,
                inverse_sql: None,
                reversible: snorlax_core::Reversibility::Unknown,
                notes: Vec::new(),
            }),
        });
    }

    #[test]
    fn arming_requires_the_exact_unlock_phrase() {
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql("update t set a = 1 where id = 2"));
        land_preflight(&mut state, Some(1));
        if let Overlay::Guard(card) = &mut state.overlay {
            card.typed = "unlockk".into();
        }
        assert!(state.arm_write().is_empty());
        if let Overlay::Guard(card) = &mut state.overlay {
            card.typed = "unlock".into();
        }
        assert!(matches!(
            state.arm_write().as_slice(),
            [AppCommand::RunArmedWrite { .. }]
        ));
    }

    #[test]
    fn arming_before_the_preflight_lands_does_nothing() {
        // `enter` can beat the pre-flight round trip — trivially so on a big table, where the
        // blast radius matters most. Arming there would commit a write nothing measured.
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql("update t set a = 1 where id = 2"));
        if let Overlay::Guard(card) = &mut state.overlay {
            card.typed = "unlock".into();
        }
        assert!(state.arm_write().is_empty());
        assert!(matches!(state.overlay, Overlay::Guard(_)), "card stays up");

        land_preflight(&mut state, Some(3));
        let commands = state.arm_write();
        let [AppCommand::RunArmedWrite { request, .. }] = commands.as_slice() else {
            panic!("expected the armed write, got {commands:?}");
        };
        assert_eq!(request.expected_rowcount, Some(3));
    }

    #[test]
    fn the_models_rowcount_never_substitutes_for_a_measured_one() {
        let mut state = state();
        let mut proposal = QueryProposal::from_sql("update t set a = 1 where id = 2");
        proposal.expected_rowcount = Some(1);
        state.gate_proposal(proposal);
        // Pre-flight ran but could not measure anything (no verification select for this shape).
        land_preflight(&mut state, None);
        if let Overlay::Guard(card) = &mut state.overlay {
            card.typed = "unlock".into();
        }
        let commands = state.arm_write();
        let [AppCommand::RunArmedWrite { request, .. }] = commands.as_slice() else {
            panic!("expected the armed write, got {commands:?}");
        };
        assert_eq!(
            request.expected_rowcount, None,
            "the model's own number must not validate the model's own write"
        );
    }

    #[test]
    fn a_failed_preflight_closes_the_guard_instead_of_leaving_it_armable() {
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql("update t set a = 1 where id = 2"));
        let Overlay::Guard(card) = &state.overlay else {
            panic!("guard card");
        };
        let request_id = card.request_id;
        state.update(AppEvent::WritePreflightFailed {
            request_id,
            message: "pre-flight failed: connection lost".into(),
        });
        assert!(matches!(state.overlay, Overlay::None));
        assert!(matches!(
            state.transcript.turns.last(),
            Some(Turn::Refused(_))
        ));
        assert!(state.arm_write().is_empty());
    }

    #[test]
    fn esc_on_a_streaming_card_cancels_the_turn_rather_than_abandoning_it() {
        // The background turn keeps streaming and calling tools otherwise; its events are just
        // dropped as stale, which makes the leak invisible.
        let mut state = state();
        state.inflight = Some(RequestId(9));
        state.update(AppEvent::LlmDelta {
            request_id: RequestId(9),
            text: r#"{"type":"query","sql":"select "#.into(),
        });
        assert!(matches!(state.overlay, Overlay::Confirm(_)));
        let commands = state.update(AppEvent::Key(snorlax_core::KeyPress::plain(
            snorlax_core::KeyCode::Esc,
        )));
        assert!(
            commands
                .iter()
                .any(|c| matches!(c, AppCommand::Cancel(RequestId(9)))),
            "esc must stop the turn, not just hide the card: {commands:?}"
        );
    }

    #[test]
    fn a_filter_does_not_stall_pagination() {
        let mut table = TableState::default();
        table.load(
            ResultSet {
                columns: vec![ColumnMeta::new("id", "int4")],
                rows: (0..PAGE_LOOKAHEAD * 4)
                    .map(|i| Row::new(vec![Some(i.to_string())]))
                    .collect(),
                has_more: true,
                ..ResultSet::default()
            },
            RequestId(1),
        );
        // Unfiltered, at the top: nothing to page in yet.
        assert!(!table.wants_page());

        // A filter that matches a handful of rows caps the cursor far below the raw row count,
        // which used to mean `wants_page` could never fire again.
        table.filter = Some("7".into());
        table.cursor = table.visible_len().saturating_sub(1);
        assert!(table.visible_len() < table.result().unwrap().rows.len());
        assert!(table.wants_page());
    }

    #[test]
    fn editing_sql_reclassifies_before_it_can_run() {
        let mut state = state();
        state.editor = Some(EditorTarget::Proposal(Box::new(QueryProposal::from_sql(
            "select 1",
        ))));
        state.update(AppEvent::EditorClosed(Some(
            "delete from users where id = 1".into(),
        )));
        assert!(matches!(state.overlay, Overlay::Guard(_)));
    }

    #[test]
    fn partial_sql_decodes_an_unterminated_string() {
        let buffer = r#"{"type":"query","sql":"select *\nfrom users where name = \"#;
        assert_eq!(
            partial_sql(buffer).as_deref(),
            Some("select *\nfrom users where name = ")
        );
    }

    #[test]
    fn partial_sql_is_none_before_the_field_arrives() {
        assert_eq!(partial_sql(r#"{"type":"que"#), None);
    }

    #[test]
    fn partial_sql_stops_at_the_closing_quote() {
        let buffer = r#"{"sql":"select 1","classification":"read"}"#;
        assert_eq!(partial_sql(buffer).as_deref(), Some("select 1"));
    }

    #[test]
    fn visible_rows_filter_then_sort() {
        let mut table = TableState::default();
        table.load(results(), RequestId(1));
        table.col = 0;
        table.cycle_sort();
        assert_eq!(table.visible_rows(), vec![2, 0, 1]);

        table.filter = Some("a".into());
        // "alpha" and "beta" match; the NULL row does not.
        assert_eq!(table.visible_rows(), vec![0, 1]);
    }

    #[test]
    fn marks_survive_sorting_and_become_a_selection() {
        let mut table = TableState::default();
        table.load(results(), RequestId(1));
        table.toggle_mark();
        table.move_cursor(1);
        table.toggle_mark();
        let selection = table.selection().expect("two marks");
        assert_eq!(selection.len(), 2);
        assert_eq!(selection.columns, vec!["id", "name"]);
    }

    #[test]
    fn stale_events_are_dropped() {
        let mut state = state();
        state.inflight = Some(RequestId(4));
        assert!(state.is_stale(RequestId(3)));
        let commands = state.update(AppEvent::QueryFailed {
            request_id: RequestId(3),
            message: "boom".into(),
        });
        assert!(commands.is_empty());
        assert!(state.transcript.turns.is_empty());
    }

    #[test]
    fn the_startup_sequence_chains_connect_to_schema_to_context() {
        let mut state = state();
        let commands = state.update(AppEvent::Connected(Box::new(ConnectionInfo {
            user: "postgres".into(),
            host: "localhost".into(),
            port: 5432,
            database: "appdb".into(),
            tls: false,
            server_version: Some("17.2".into()),
            connect_ms: 4,
        })));
        assert!(matches!(
            commands.as_slice(),
            [AppCommand::RefreshSchema { .. }]
        ));
        let commands = state.update(AppEvent::SchemaSynced {
            digest: Arc::new(SchemaDigest {
                profile: "dev".into(),
                database: "appdb".into(),
                hash: snorlax_core::SchemaHash("abc".into()),
                generated_at: 0,
                tables: vec![],
                enums: vec![],
            }),
            cache_hit: true,
            stats: SchemaStats::default(),
        });
        assert!(matches!(
            commands.as_slice(),
            [AppCommand::RestoreContext { .. }]
        ));
        state.update(AppEvent::HistoryRestored {
            entries: vec![],
            sessions: 3,
        });
        assert!(state.startup_done);
        assert_eq!(state.sessions, 3);
    }
}
