//! The async bridge.
//!
//! Owns the postgres connection, the LLM client and the history store, and is the only place that
//! awaits anything. Consumes [`AppCommand`]s, emits [`AppEvent`]s. Crossterm's `EventStream` is
//! selected over alongside the event channel in [`run_loop`], so the Elm loop still has exactly
//! one place where input arrives.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::StreamExt;
use snorlax_core::{
    AppCommand, AppEvent, HistoryEntry, HistoryQuery, LlmConfig, ModelInfo, SessionPolicy, log,
};
use snorlax_db::Connection;
use snorlax_llm::{LlmClient, TurnUpdate};
use snorlax_store::HistoryStore;
use tokio::sync::{RwLock, mpsc, oneshot};

use crate::app::AppState;

/// Everything the bridge needs to own, handed over once at startup.
pub struct BridgeSetup {
    /// LLM transport settings, for `/v1/models` and the fallback list.
    pub llm_config: LlmConfig,
    /// The configured client.
    pub llm: LlmClient,
    /// History store, shared with the `search_history` tool.
    pub store: Arc<HistoryStore>,
    /// Profile name; scopes history and names the digest cache file.
    pub profile: String,
    /// False for an ad-hoc DSN session, which has no profile to persist a model on.
    pub persist_model: bool,
    /// `~/.local/share/snorlax`, where the digest cache lives.
    pub data_dir: PathBuf,
    /// Effective session policy, kept in sync so prompts state what may be proposed.
    pub policy: SessionPolicy,
}

/// Handles for the running loop.
pub struct Bridge {
    /// Send side handed to every worker task.
    pub events: mpsc::UnboundedSender<AppEvent>,
    /// Receive side drained by the main loop.
    pub inbox: mpsc::UnboundedReceiver<AppEvent>,
    shared: Arc<Shared>,
}

struct Shared {
    events: mpsc::UnboundedSender<AppEvent>,
    conn: RwLock<Option<Arc<Connection>>>,
    llm: RwLock<LlmClient>,
    llm_config: LlmConfig,
    store: Arc<HistoryStore>,
    profile: String,
    persist_model: bool,
    data_dir: PathBuf,
    policy: RwLock<SessionPolicy>,
    digest_text: RwLock<Option<String>>,
    recent: RwLock<Vec<HistoryEntry>>,
    /// The statements of the last run, indexed as the results pane indexes its tabs — lazy paging
    /// re-runs one of them with a new `OFFSET`.
    last_sql: RwLock<Vec<String>>,
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    /// How many statements are on the wire, so `ctrl+c` only sends a Postgres `CancelRequest`
    /// when there is something to cancel.
    statements: AtomicUsize,
}

/// Counts one statement as in flight for as long as it is held.
struct Busy(Arc<Shared>);

impl Busy {
    fn new(shared: &Arc<Shared>) -> Self {
        shared.statements.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(shared))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.statements.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Shared {
    /// The live connection, or an error string ready for the transcript.
    async fn connection(&self) -> Result<Arc<Connection>, String> {
        match self.conn.read().await.as_ref() {
            Some(conn) if conn.is_alive() => Ok(Arc::clone(conn)),
            Some(_) => Err("connection lost — restart snorlax".to_string()),
            None => Err("not connected yet".to_string()),
        }
    }

    fn send(&self, event: AppEvent) {
        match &event {
            // Failures are the reason the log exists: never hide them behind a level.
            AppEvent::Error(message) => log::error("event", message),
            AppEvent::ConnectFailed(message) => log::error("event", format!("connect: {message}")),
            AppEvent::SchemaSyncFailed(message) => {
                log::error("event", format!("schema sync: {message}"));
            }
            other if log::enabled(log::Level::Debug) => {
                log::debug("event", summarize(&format!("{other:?}")));
            }
            _ => {}
        }
        // The receiver only goes away when the app is already shutting down.
        let _ = self.events.send(event);
    }
}

impl Bridge {
    /// Wire up the channels. Worker tasks are spawned per command in [`Bridge::dispatch`].
    #[must_use]
    pub fn new(setup: BridgeSetup) -> Self {
        let (events, inbox) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            events: events.clone(),
            conn: RwLock::new(None),
            llm: RwLock::new(setup.llm),
            llm_config: setup.llm_config,
            store: setup.store,
            profile: setup.profile,
            persist_model: setup.persist_model,
            data_dir: setup.data_dir,
            policy: RwLock::new(setup.policy),
            digest_text: RwLock::new(None),
            recent: RwLock::new(Vec::new()),
            last_sql: RwLock::new(Vec::new()),
            cancel: Mutex::new(None),
            statements: AtomicUsize::new(0),
        });
        Self {
            events,
            inbox,
            shared,
        }
    }

    /// Keep the worker-side copy of the policy in step with `shift+tab` / `/mode`.
    pub fn sync_policy(&self, policy: &SessionPolicy) {
        let shared = Arc::clone(&self.shared);
        let policy = policy.clone();
        tokio::spawn(async move {
            *shared.policy.write().await = policy;
        });
    }

    /// Perform one command, spawning a task when it is long-running.
    pub fn dispatch(&self, command: AppCommand) {
        if log::enabled(log::Level::Debug) {
            log::debug("command", summarize(&format!("{command:?}")));
        }
        let shared = Arc::clone(&self.shared);
        match command {
            AppCommand::Connect { dsn } => {
                tokio::spawn(async move {
                    match Connection::connect(&dsn).await {
                        Ok(conn) => {
                            let info = conn.info().clone();
                            *shared.conn.write().await = Some(Arc::new(conn));
                            shared.send(AppEvent::Connected(Box::new(info)));
                        }
                        Err(err) => shared.send(AppEvent::ConnectFailed(err.to_string())),
                    }
                });
            }
            AppCommand::RefreshSchema { force } => {
                tokio::spawn(async move { refresh_schema(&shared, force).await });
            }
            AppCommand::RestoreContext { limit } => {
                tokio::spawn(async move { restore_context(&shared, limit).await });
            }
            AppCommand::SubmitPrompt(request) => {
                tokio::spawn(async move { submit_prompt(&shared, *request).await });
            }
            AppCommand::Reflect {
                request_id,
                prompt,
                sql,
                result,
            } => {
                tokio::spawn(async move {
                    reflect(&shared, request_id, &prompt, &sql, *result).await;
                });
            }
            AppCommand::Cancel(_) => {
                let cancel = shared
                    .cancel
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(cancel) = cancel {
                    let _ = cancel.send(());
                }
                // Dropping the wait does not stop Postgres: a statement keeps running until it
                // finishes or its `statement_timeout` fires. Send a real protocol-level
                // CancelRequest so "cancelled" is true of the statement too, not just of the UI.
                tokio::spawn(async move {
                    if shared.statements.load(Ordering::SeqCst) == 0 {
                        return;
                    }
                    let Ok(conn) = shared.connection().await else {
                        return;
                    };
                    if let Err(err) = conn.cancel_query().await {
                        shared.send(AppEvent::Error(format!(
                            "could not cancel the running statement: {err}"
                        )));
                    }
                });
            }
            AppCommand::RunQuery {
                request_id,
                statements,
                classification,
                timeout_ms,
            } => {
                tokio::spawn(async move {
                    let conn = match shared.connection().await {
                        Ok(conn) => conn,
                        Err(message) => {
                            shared.send(AppEvent::QueryFailed {
                                request_id,
                                message,
                            });
                            return;
                        }
                    };
                    *shared.last_sql.write().await = statements.clone();

                    let _busy = Busy::new(&shared);
                    let max_rows = shared.policy.read().await.max_rows;
                    let total = statements.len();

                    for (index, sql) in statements.into_iter().enumerate() {
                        shared.send(AppEvent::QueryStarted {
                            request_id,
                            sql: sql.clone(),
                            classification,
                        });
                        match snorlax_db::exec::run_statement(
                            &conn,
                            &sql,
                            classification,
                            Duration::from_millis(timeout_ms),
                            max_rows,
                        )
                        .await
                        {
                            Ok(result) => shared.send(AppEvent::QueryFinished {
                                request_id,
                                index,
                                total,
                                result: Box::new(result),
                            }),
                            // Stop the batch on the first failure: the later statements were
                            // proposed as one answer, and half of one is more confusing than none.
                            Err(err) => {
                                shared.send(AppEvent::QueryFailed {
                                    request_id,
                                    message: err.to_string(),
                                });
                                return;
                            }
                        }
                    }
                });
            }
            AppCommand::FetchMoreRows {
                request_id,
                index,
                offset,
                limit,
            } => {
                tokio::spawn(async move {
                    let (Ok(conn), Some(sql)) = (
                        shared.connection().await,
                        shared.last_sql.read().await.get(index).cloned(),
                    ) else {
                        return;
                    };
                    match snorlax_db::exec::fetch_more(&conn, &sql, offset, limit).await {
                        Ok((rows, has_more)) => shared.send(AppEvent::QueryPage {
                            request_id,
                            index,
                            rows,
                            has_more,
                        }),
                        Err(err) => shared.send(AppEvent::Error(err.to_string())),
                    }
                });
            }
            AppCommand::PreflightWrite {
                request_id,
                sql,
                inverse_sql,
                expected_rowcount,
            } => {
                tokio::spawn(async move {
                    let conn = match shared.connection().await {
                        Ok(conn) => conn,
                        Err(message) => {
                            shared.send(AppEvent::Error(message));
                            return;
                        }
                    };
                    match snorlax_db::write::preflight(
                        &conn,
                        &sql,
                        inverse_sql.as_deref(),
                        expected_rowcount,
                    )
                    .await
                    {
                        Ok(preflight) => shared.send(AppEvent::WritePreflightReady {
                            request_id,
                            preflight: Box::new(preflight),
                        }),
                        // This closes the guard card, which is what makes the message true: the
                        // unlock really is not offered.
                        Err(err) => shared.send(AppEvent::WritePreflightFailed {
                            request_id,
                            message: format!("pre-flight failed: {err}"),
                        }),
                    }
                });
            }
            AppCommand::RunArmedWrite {
                request_id,
                request,
            } => {
                tokio::spawn(async move {
                    let conn = match shared.connection().await {
                        Ok(conn) => conn,
                        Err(message) => {
                            shared.send(AppEvent::QueryFailed {
                                request_id,
                                message,
                            });
                            return;
                        }
                    };
                    let _busy = Busy::new(&shared);
                    match snorlax_db::write::run_armed(&conn, &request).await {
                        Ok(outcome) => shared.send(AppEvent::WriteFinished {
                            request_id,
                            outcome,
                        }),
                        Err(err) => shared.send(AppEvent::QueryFailed {
                            request_id,
                            message: err.to_string(),
                        }),
                    }
                });
            }
            AppCommand::ListModels => {
                tokio::spawn(async move {
                    let models = match snorlax_llm::models::list_models(&shared.llm_config).await {
                        Ok(models) if !models.is_empty() => models,
                        // The endpoint may not implement the route at all; that is not an error.
                        _ => {
                            let mut fallback =
                                snorlax_llm::models::fallback_models(&shared.llm_config);
                            let current = shared.llm.read().await.model().to_string();
                            if !fallback.iter().any(|m| m.id == current) {
                                fallback.insert(0, ModelInfo::new(current));
                            }
                            fallback
                        }
                    };
                    shared.send(AppEvent::ModelsListed(models));
                });
            }
            AppCommand::SetModel(model) => {
                tokio::spawn(async move {
                    shared.llm.write().await.set_model(model.clone());
                    if shared.persist_model {
                        let profile = shared.profile.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            snorlax_store::config::set_profile_model(&profile, &model)
                        })
                        .await;
                        if let Ok(Err(err)) = result {
                            shared.send(AppEvent::Error(format!(
                                "could not persist the model choice: {err}"
                            )));
                        }
                    }
                });
            }
            AppCommand::RecordHistory(entry) => {
                tokio::spawn(async move {
                    let store = Arc::clone(&shared.store);
                    let to_write = (*entry).clone();
                    let written =
                        tokio::task::spawn_blocking(move || store.record(&to_write)).await;
                    match written {
                        Ok(Ok(id)) => {
                            // Keep the in-memory context in step so the next turn sees this turn.
                            let mut recent = shared.recent.write().await;
                            recent.insert(
                                0,
                                HistoryEntry {
                                    id,
                                    profile: entry.profile.clone(),
                                    session_id: entry.session_id.clone(),
                                    created_at: entry.created_at,
                                    prompt: entry.prompt.clone(),
                                    sql: entry.sql.clone(),
                                    classification: entry.classification,
                                    outcome: entry.outcome.clone(),
                                },
                            );
                            recent.truncate(crate::app::CONTEXT_HISTORY_LIMIT);
                        }
                        Ok(Err(err)) => {
                            shared.send(AppEvent::Error(format!("history write failed: {err}")));
                        }
                        Err(err) => {
                            shared.send(AppEvent::Error(format!("history task failed: {err}")));
                        }
                    }
                });
            }
            AppCommand::SearchHistory(query) => {
                tokio::spawn(async move { search_history(&shared, query).await });
            }
            AppCommand::DeleteHistory(id) => {
                tokio::spawn(async move {
                    let store = Arc::clone(&shared.store);
                    let deleted = tokio::task::spawn_blocking(move || store.delete(id)).await;
                    if let Ok(Err(err)) = deleted {
                        shared.send(AppEvent::Error(format!("history delete failed: {err}")));
                    }
                });
            }
            // Handled by `run_loop`, which owns the terminal.
            AppCommand::OpenEditor(_) => {}
            AppCommand::CopyToClipboard(text) => copy_to_clipboard(&text),
            AppCommand::Quit => shared.send(AppEvent::Quit),
        }
    }
}

/// Introspect and (re)build the digest, honouring the hash cache unless `force`.
async fn refresh_schema(shared: &Arc<Shared>, force: bool) {
    let conn = match shared.connection().await {
        Ok(conn) => conn,
        Err(message) => {
            shared.send(AppEvent::SchemaSyncFailed(message));
            return;
        }
    };
    shared.send(AppEvent::SchemaSyncStarted);

    let hash = match snorlax_db::introspect::catalog_hash(&conn).await {
        Ok(hash) => hash,
        Err(err) => {
            shared.send(AppEvent::SchemaSyncFailed(err.to_string()));
            return;
        }
    };

    let cached = if force {
        let _ = snorlax_db::cache::invalidate(&shared.data_dir, &shared.profile);
        None
    } else {
        snorlax_db::cache::load(&shared.data_dir, &shared.profile, &hash)
    };

    let (digest, cache_hit) = match cached {
        Some(digest) => (digest, true),
        None => {
            let catalog = match snorlax_db::introspect::load_catalog(&conn).await {
                Ok(catalog) => catalog,
                Err(err) => {
                    shared.send(AppEvent::SchemaSyncFailed(err.to_string()));
                    return;
                }
            };
            let digest = snorlax_db::digest::build_digest(&shared.profile, hash, &catalog);
            if let Err(err) = snorlax_db::cache::store(&shared.data_dir, &digest) {
                // A cache write failure only costs a rebuild next launch.
                shared.send(AppEvent::Error(format!("schema cache not written: {err}")));
            }
            (digest, false)
        }
    };

    *shared.digest_text.write().await = Some(snorlax_db::digest::render_digest(&digest));
    let stats = digest.stats();
    shared.send(AppEvent::SchemaSynced {
        digest: Arc::new(digest),
        cache_hit,
        stats,
    });
}

/// Load recent history for this profile into both the transcript and the prompt context.
async fn restore_context(shared: &Arc<Shared>, limit: usize) {
    let store = Arc::clone(&shared.store);
    let profile = shared.profile.clone();
    let loaded = tokio::task::spawn_blocking(move || {
        let entries = store.recent(&profile, limit)?;
        let sessions = store.session_count(&profile)?;
        Ok::<_, snorlax_store::StoreError>((entries, sessions))
    })
    .await;

    match loaded {
        Ok(Ok((entries, sessions))) => {
            *shared.recent.write().await = entries.clone();
            shared.send(AppEvent::HistoryRestored { entries, sessions });
        }
        Ok(Err(err)) => {
            shared.send(AppEvent::Error(format!("history unavailable: {err}")));
            shared.send(AppEvent::HistoryRestored {
                entries: Vec::new(),
                sessions: 0,
            });
        }
        Err(err) => {
            shared.send(AppEvent::Error(format!("history task failed: {err}")));
            shared.send(AppEvent::HistoryRestored {
                entries: Vec::new(),
                sessions: 0,
            });
        }
    }
}

/// Run one prompt turn: build the context, start the tool loop, relay its updates.
/// Ask the model whether a suspicious result actually answered the question.
///
/// Deliberately quieter than a normal turn: no `LlmStarted`, no deltas streaming into a card, and
/// no cancel slot — this runs after the user already has their answer, and must not look like new
/// work in flight. Any failure is swallowed; an unavailable second opinion is not an error worth
/// interrupting them with.
async fn reflect(
    shared: &Arc<Shared>,
    request_id: snorlax_core::RequestId,
    prompt: &str,
    sql: &str,
    result: snorlax_core::ResultSet,
) {
    // Every exit path has to report something: the transcript is already showing a spinner for
    // this, and a silent return leaves it turning forever.
    let quiet = |shared: &Arc<Shared>| {
        shared.send(AppEvent::ReflectionReady {
            request_id,
            note: String::new(),
            suggestion: None,
        });
    };

    let Ok(conn) = shared.connection().await else {
        quiet(shared);
        return;
    };
    let context = snorlax_llm::prompt::PromptContext {
        prompt: snorlax_llm::prompt::reflection_message(prompt, sql),
        schema_digest: shared.digest_text.read().await.clone(),
        recent_history: Vec::new(),
        current_results: Some(result),
        selection: None,
        policy: shared.policy.read().await.clone(),
    };
    let tools =
        crate::wiring::tool_context(conn, Arc::clone(&shared.store), shared.profile.clone());

    let client = shared.llm.read().await.clone();
    let Ok(mut turn) = client.start_turn(context, tools).await else {
        quiet(shared);
        return;
    };

    while let Some(update) = turn.updates.recv().await {
        match update {
            TurnUpdate::Plan(plan) => {
                let (note, suggestion) = match *plan {
                    snorlax_core::QueryPlan::Answer(answer) => (answer.text, None),
                    snorlax_core::QueryPlan::Query(proposal) => {
                        (proposal.explanation.clone(), Some(proposal.sql))
                    }
                };
                // "OK" is the contract's way of saying the result stands: report nothing, but
                // still close the spinner the transcript is showing.
                let stands = suggestion.is_none()
                    && note.trim().trim_end_matches('.').eq_ignore_ascii_case("ok");
                shared.send(AppEvent::ReflectionReady {
                    request_id,
                    note: if stands { String::new() } else { note },
                    suggestion,
                });
                return;
            }
            TurnUpdate::Failed(message) => {
                log::debug("reflect", format!("gave up: {message}"));
                quiet(shared);
                return;
            }
            _ => {}
        }
    }
    // The channel closed without a plan — cancelled, or nothing usable came back.
    quiet(shared);
}

async fn submit_prompt(shared: &Arc<Shared>, request: snorlax_core::PromptRequest) {
    let request_id = request.request_id;
    let conn = match shared.connection().await {
        Ok(conn) => conn,
        Err(message) => {
            shared.send(AppEvent::LlmFailed {
                request_id,
                message,
            });
            return;
        }
    };

    let context = snorlax_llm::prompt::PromptContext {
        prompt: request.prompt,
        schema_digest: shared.digest_text.read().await.clone(),
        recent_history: shared.recent.read().await.clone(),
        current_results: request.result_context.map(|r| *r),
        selection: request.selection,
        policy: shared.policy.read().await.clone(),
    };
    let tools =
        crate::wiring::tool_context(conn, Arc::clone(&shared.store), shared.profile.clone());

    let client = shared.llm.read().await.clone();
    let mut turn = match client.start_turn(context, tools).await {
        Ok(turn) => turn,
        Err(err) => {
            shared.send(AppEvent::LlmFailed {
                request_id,
                message: err.to_string(),
            });
            return;
        }
    };

    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    *shared.cancel.lock().unwrap_or_else(PoisonError::into_inner) = Some(cancel_tx);
    shared.send(AppEvent::LlmStarted(request_id));

    let mut cancelled = false;
    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                cancelled = true;
                break;
            }
            update = turn.updates.recv() => {
                let Some(update) = update else { break };
                match update {
                    TurnUpdate::Delta(text) => {
                        shared.send(AppEvent::LlmDelta { request_id, text });
                    }
                    TurnUpdate::ToolCall(call) => {
                        shared.send(AppEvent::LlmToolCall { request_id, call });
                    }
                    TurnUpdate::ToolResult { tool, ok, detail } => {
                        shared.send(AppEvent::LlmToolResult {
                            request_id,
                            tool,
                            ok,
                            detail,
                        });
                    }
                    TurnUpdate::Plan(plan) => {
                        shared.send(AppEvent::LlmPlanReady { request_id, plan });
                        break;
                    }
                    TurnUpdate::Failed(message) => {
                        shared.send(AppEvent::LlmFailed { request_id, message });
                        break;
                    }
                }
            }
        }
    }

    if cancelled {
        turn.cancel();
    }
    *shared.cancel.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Fill the `ctrl+r` overlay: fetch candidates, then rank them so the match indices survive.
async fn search_history(shared: &Arc<Shared>, query: HistoryQuery) {
    let store = Arc::clone(&shared.store);
    let limit = query.limit;
    let needle = query.text.clone().unwrap_or_default();
    let candidates = HistoryQuery {
        text: None,
        limit: crate::wiring::search_candidates(),
        ..query
    };

    let found = tokio::task::spawn_blocking(move || store.query(&candidates)).await;
    match found {
        Ok(Ok(entries)) => {
            let matches = if needle.is_empty() {
                entries
                    .into_iter()
                    .take(limit)
                    .map(|entry| snorlax_core::HistoryMatch {
                        entry,
                        score: 0,
                        indices: Vec::new(),
                    })
                    .collect()
            } else {
                crate::wiring::rank_history(entries, &needle, limit)
            };
            shared.send(AppEvent::HistorySearchResults(matches));
        }
        Ok(Err(err)) => shared.send(AppEvent::Error(format!("history search failed: {err}"))),
        Err(err) => shared.send(AppEvent::Error(format!("history task failed: {err}"))),
    }
}

/// Copy through OSC 52, which works over ssh and needs no clipboard crate.
/// Keep the inline viewport exactly as tall as what it has to show.
///
/// An inline viewport's height is fixed when the terminal is constructed and `autoresize` only
/// moves it, so growing or shrinking the live area means building a new one. Without this the
/// viewport keeps whatever height it started with, and a session with no results paints the
/// difference as a blank hole between the status bar and the prompt.
/// Rebuild the viewport at the height a window of `rows` calls for.
///
/// Only ever driven by a resize. Building an inline viewport asks the terminal where the cursor is
/// and waits for the reply on stdin, which crossterm's reader thread will swallow if it gets there
/// first — so this is kept to the one moment where it is unavoidable, rather than run whenever the
/// content changes shape.
fn rebuild_viewport(terminal: &mut ratatui::DefaultTerminal, rows: u16) -> std::io::Result<()> {
    let wanted = crate::cli::viewport_height(rows);
    if wanted == terminal.get_frame().area().height {
        return Ok(());
    }
    // Erase the old live area and flush it: the replacement draws itself at the cursor, and an
    // unflushed clear leaves the previous frame behind as a second copy.
    terminal.clear()?;
    ratatui::backend::Backend::flush(terminal.backend_mut())?;
    *terminal = crate::cli::new_terminal(wanted)?;
    Ok(())
}

/// Print settled transcript turns above the viewport, into the terminal's own scrollback.
///
/// This is what makes the conversation selectable with the mouse: once printed, those lines are
/// ordinary terminal output, not a widget being redrawn.
fn flush_transcript(
    terminal: &mut ratatui::DefaultTerminal,
    state: &mut AppState,
) -> std::io::Result<()> {
    let width = terminal.size()?.width;
    let ready = state.transcript.ready_to_flush();
    if ready.is_empty() {
        return Ok(());
    }

    let mut lines: Vec<ratatui::text::Line<'static>> = Vec::new();
    for turn in ready {
        lines.extend(crate::ui::transcript::render_turn(turn, width, 0));
    }
    let count = ready.len();

    // `insert_before` wants the block's height up front, and refuses one taller than the screen.
    let height = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let max = terminal.size()?.height.saturating_sub(1).max(1);
    for chunk in lines.chunks(max as usize) {
        let chunk: Vec<_> = chunk.to_vec();
        let chunk_height = u16::try_from(chunk.len()).unwrap_or(max).min(max);
        terminal.insert_before(chunk_height, |buf| {
            ratatui::widgets::Widget::render(
                ratatui::widgets::Paragraph::new(chunk),
                buf.area,
                buf,
            );
        })?;
    }
    let _ = height;

    state.transcript.flushed += count;
    Ok(())
}

/// One-line form of a `Debug` rendering: result sets and schema digests are far too big to log
/// whole, and the discriminant plus a little context is what makes the log readable.
fn summarize(debug: &str) -> String {
    const LIMIT: usize = 240;
    let flattened = debug.split_whitespace().collect::<Vec<_>>().join(" ");
    if flattened.len() <= LIMIT {
        return flattened;
    }
    let cut = flattened
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|i| *i <= LIMIT)
        .last()
        .unwrap_or(0);
    format!("{}… ({} bytes)", &flattened[..cut], flattened.len())
}

fn copy_to_clipboard(text: &str) {
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();

    // OSC 52 is best-effort: it only reaches the system clipboard if every layer between here
    // and the human forwards it (tmux `set-clipboard`, the terminal emulator, and — over SSH —
    // whatever is on the far end). None of that is observable from in here, so the yank also
    // goes to a file, which always works and gives the text somewhere to be shared from.
    if let Ok(path) = yank_file() {
        match std::fs::write(&path, text) {
            Ok(()) => log::info("yank", format!("{} bytes → {}", text.len(), path.display())),
            Err(err) => log::warn("yank", format!("could not write {}: {err}", path.display())),
        }
    }
}

/// `~/.local/share/snorlax/yank.txt` — the last yanked value, overwritten each time.
fn yank_file() -> Result<std::path::PathBuf, snorlax_store::StoreError> {
    Ok(snorlax_store::paths::data_dir()?.join("yank.txt"))
}

/// Minimal standard base64 (no line wrapping), for the OSC 52 payload.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let indices = [n >> 18 & 63, n >> 12 & 63, n >> 6 & 63, n & 63];
        for (i, index) in indices.iter().enumerate() {
            if i <= chunk.len() {
                out.push(ALPHABET[*index as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Translate a crossterm event into an [`AppEvent`].
#[must_use]
pub fn translate(event: crossterm::event::Event) -> Option<AppEvent> {
    use crossterm::event::{Event, KeyEventKind};
    use snorlax_core::{KeyCode, KeyMods, KeyPress};

    match event {
        Event::Key(key) => {
            // Windows reports both press and release; only presses move the state machine.
            if key.kind == KeyEventKind::Release {
                return None;
            }
            let mods = KeyMods {
                ctrl: key
                    .modifiers
                    .contains(crossterm::event::KeyModifiers::CONTROL),
                alt: key.modifiers.contains(crossterm::event::KeyModifiers::ALT),
                shift: key
                    .modifiers
                    .contains(crossterm::event::KeyModifiers::SHIFT),
            };
            let code = match key.code {
                crossterm::event::KeyCode::Char(c) => KeyCode::Char(c),
                crossterm::event::KeyCode::Enter => KeyCode::Enter,
                crossterm::event::KeyCode::Esc => KeyCode::Esc,
                crossterm::event::KeyCode::Tab => KeyCode::Tab,
                crossterm::event::KeyCode::BackTab => KeyCode::BackTab,
                crossterm::event::KeyCode::Backspace => KeyCode::Backspace,
                crossterm::event::KeyCode::Delete => KeyCode::Delete,
                crossterm::event::KeyCode::Insert => KeyCode::Insert,
                crossterm::event::KeyCode::Left => KeyCode::Left,
                crossterm::event::KeyCode::Right => KeyCode::Right,
                crossterm::event::KeyCode::Up => KeyCode::Up,
                crossterm::event::KeyCode::Down => KeyCode::Down,
                crossterm::event::KeyCode::Home => KeyCode::Home,
                crossterm::event::KeyCode::End => KeyCode::End,
                crossterm::event::KeyCode::PageUp => KeyCode::PageUp,
                crossterm::event::KeyCode::PageDown => KeyCode::PageDown,
                crossterm::event::KeyCode::F(n) => KeyCode::F(n),
                _ => KeyCode::Unknown,
            };
            Some(AppEvent::Key(KeyPress { code, mods }))
        }
        Event::Paste(text) => Some(AppEvent::Paste(text)),
        Event::Resize(width, height) => Some(AppEvent::Resize { width, height }),
        Event::FocusGained | Event::FocusLost | Event::Mouse(_) => None,
    }
}

/// The main loop: drain events, `update`, dispatch commands, redraw.
pub async fn run_loop(
    terminal: &mut ratatui::DefaultTerminal,
    state: &mut AppState,
    bridge: &mut Bridge,
) -> std::io::Result<()> {
    let mut input = crossterm::event::EventStream::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        flush_transcript(terminal, state)?;
        terminal.draw(|frame| crate::ui::draw(frame, state))?;

        let event = tokio::select! {
            Some(event) = bridge.inbox.recv() => event,
            Some(Ok(event)) = input.next() => {
                match translate(event) {
                    Some(event) => event,
                    None => continue,
                }
            }
            _ = ticker.tick() => AppEvent::Tick,
        };

        let mut queue = vec![event];
        // Drain whatever else already arrived so a burst of stream deltas costs one redraw.
        while let Ok(event) = bridge.inbox.try_recv() {
            queue.push(event);
        }

        for event in queue {
            // An inline viewport's height is fixed at construction, so a window that changed size
            // needs a new one — otherwise the live area keeps the old height and ends up stranded
            // off-screen or overlapping the transcript.
            if let AppEvent::Resize { height, .. } = event {
                rebuild_viewport(terminal, height)?;
            }
            for command in state.update(event) {
                match command {
                    AppCommand::OpenEditor(sql) => {
                        // The editor needs the terminal and stdin to itself.
                        drop(input);
                        let edited = edit_in_editor(terminal, &sql);
                        input = crossterm::event::EventStream::new();
                        terminal.clear()?;
                        let event = match edited {
                            Ok(edited) => AppEvent::EditorClosed(edited),
                            Err(err) => AppEvent::Error(format!("$EDITOR failed: {err}")),
                        };
                        for command in state.update(event) {
                            bridge.dispatch(command);
                        }
                    }
                    other => bridge.dispatch(other),
                }
            }
            bridge.sync_policy(&state.policy);
            if state.should_quit {
                return Ok(());
            }
        }
    }
}

/// Suspend the TUI, open `$EDITOR` on `sql`, and come back with whatever was saved.
///
/// Returns `Ok(None)` when the editor exited non-zero or the buffer came back empty, which the
/// state machine treats as "aborted, keep the original".
fn edit_in_editor(
    terminal: &mut ratatui::DefaultTerminal,
    sql: &str,
) -> std::io::Result<Option<String>> {
    ratatui::restore();

    let result = (|| -> std::io::Result<Option<String>> {
        let path = std::env::temp_dir().join(format!(
            "snorlax-{}-{}.sql",
            std::process::id(),
            crate::app::now_ms()
        ));
        std::fs::write(&path, sql)?;

        let editor = std::env::var("SNORLAX_EDITOR")
            .or_else(|_| std::env::var("VISUAL"))
            .or_else(|_| std::env::var("EDITOR"))
            .unwrap_or_else(|_| "vi".to_string());
        // `EDITOR` may carry flags ("code --wait"), so split it rather than exec'ing it whole.
        let mut parts = editor.split_whitespace();
        let program = parts.next().unwrap_or("vi");
        let status = std::process::Command::new(program)
            .args(parts)
            .arg(&path)
            .status();

        let edited = std::fs::read_to_string(&path).ok();
        let _ = std::fs::remove_file(&path);

        Ok(match status {
            Ok(status) if status.success() => edited.filter(|text| !text.trim().is_empty()),
            _ => None,
        })
    })();

    *terminal = ratatui::try_init()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_reference_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn key_events_translate_into_the_core_model() {
        use crossterm::event::{Event, KeyCode as CtCode, KeyEvent, KeyModifiers};
        let event = Event::Key(KeyEvent::new(CtCode::Char('r'), KeyModifiers::CONTROL));
        let Some(AppEvent::Key(key)) = translate(event) else {
            panic!("expected a key event");
        };
        assert_eq!(
            key,
            snorlax_core::KeyPress::ctrl(snorlax_core::KeyCode::Char('r'))
        );
    }

    #[test]
    fn mouse_and_focus_events_are_ignored() {
        assert!(translate(crossterm::event::Event::FocusGained).is_none());
    }
}
