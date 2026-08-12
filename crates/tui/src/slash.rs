//! Slash commands typed into the prompt bar.

use snorlax_core::AppCommand;

use crate::app::AppState;

/// Every slash command, for `/help` and for completion.
pub const COMMANDS: &[(&str, &str)] = &[
    (
        "/model",
        "pick a model (lists what cliproxyapi offers); persisted per profile",
    ),
    ("/mode", "cycle the confirm mode, same as shift+tab"),
    ("/schema", "force a schema digest refresh"),
    ("/help", "show this list"),
];

/// A parsed slash command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCommand {
    /// `/model [id]` — with an argument it switches directly, without it opens the popup.
    Model(Option<String>),
    /// `/mode [confirm|auto-reads]`.
    Mode(Option<String>),
    /// `/schema`.
    Schema,
    /// `/help`.
    Help,
}

/// Parse prompt-bar text as a slash command. `None` when it is an ordinary prompt.
#[must_use]
pub fn parse(input: &str) -> Option<Result<SlashCommand, String>> {
    let _ = input;
    todo!("match the first word against COMMANDS, returning Err for an unknown /command")
}

/// Apply a command to the state.
pub fn execute(state: &mut AppState, command: SlashCommand) -> Vec<AppCommand> {
    let _ = (state, command);
    todo!("open the relevant popup or apply the change directly")
}
