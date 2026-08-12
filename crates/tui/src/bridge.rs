//! The async bridge.
//!
//! Owns the postgres connection, the LLM client and the history store, and is the only place that
//! awaits anything. Consumes [`AppCommand`]s, emits [`AppEvent`]s. Crossterm's `EventStream` feeds
//! the same event channel, so the Elm loop has exactly one input.

use snorlax_core::{AppCommand, AppEvent};
use tokio::sync::mpsc;

use crate::app::AppState;

/// Handles for the running loop.
pub struct Bridge {
    /// Send side handed to every worker task.
    pub events: mpsc::UnboundedSender<AppEvent>,
    /// Receive side drained by the main loop.
    pub inbox: mpsc::UnboundedReceiver<AppEvent>,
}

impl Bridge {
    /// Wire up the channels and spawn the crossterm reader.
    #[must_use]
    pub fn new() -> Self {
        todo!("create the channel and spawn the EventStream task")
    }

    /// Perform one command, spawning a task when it is long-running.
    pub fn dispatch(&self, command: AppCommand) {
        let _ = command;
        todo!("match the command onto db/llm/store calls, sending AppEvents back")
    }
}

/// Translate a crossterm event into an [`AppEvent`].
///
/// Returns the raw key alongside it when the prompt bar may need to consume it directly.
#[must_use]
pub fn translate(event: crossterm::event::Event) -> Option<AppEvent> {
    let _ = event;
    todo!("map KeyEvent -> snorlax_core::KeyPress, Resize, Paste")
}

/// The main loop: drain events, `update`, dispatch commands, redraw.
pub async fn run_loop(
    terminal: &mut ratatui::DefaultTerminal,
    state: &mut AppState,
    bridge: &mut Bridge,
) -> std::io::Result<()> {
    let _ = (terminal, state, bridge);
    todo!("select over the inbox and the tick timer; redraw when state changed")
}
