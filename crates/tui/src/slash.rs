//! Slash commands typed into the prompt bar.

use snorlax_core::{AppCommand, ConfirmMode};

use crate::app::{AppState, Overlay, Turn};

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
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let head = parts.next().unwrap_or_default();
    let argument = parts
        .next()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string);

    Some(match head {
        "/model" => Ok(SlashCommand::Model(argument)),
        "/mode" => Ok(SlashCommand::Mode(argument)),
        "/schema" => Ok(SlashCommand::Schema),
        "/help" => Ok(SlashCommand::Help),
        other => Err(format!(
            "unknown command {other} — try {}",
            COMMANDS
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    })
}

/// Apply a command to the state.
pub fn execute(state: &mut AppState, command: SlashCommand) -> Vec<AppCommand> {
    match command {
        SlashCommand::Model(None) => {
            state.overlay = Overlay::ModelPicker(state.models.clone());
            state.prompt.dim("choosing a model…");
            vec![AppCommand::ListModels]
        }
        SlashCommand::Model(Some(id)) => {
            state.model = id.clone();
            state.transcript.push(Turn::Info(format!("model — {id}")));
            vec![AppCommand::SetModel(id)]
        }
        SlashCommand::Mode(argument) => {
            let mode = match argument.as_deref() {
                None => state.policy.cycle_mode(),
                Some("confirm") => {
                    state.policy.confirm_mode =
                        ConfirmMode::Confirm.clamp(state.policy.mode_ceiling);
                    state.policy.confirm_mode
                }
                Some("auto-reads" | "auto") => {
                    state.policy.confirm_mode =
                        ConfirmMode::AutoReads.clamp(state.policy.mode_ceiling);
                    state.policy.confirm_mode
                }
                Some(other) => {
                    state.transcript.push(Turn::Error(format!(
                        "unknown mode {other} — expected confirm or auto-reads"
                    )));
                    return Vec::new();
                }
            };
            state
                .transcript
                .push(Turn::Info(format!("confirm mode — {}", mode.label())));
            Vec::new()
        }
        SlashCommand::Schema => {
            state.transcript.push(Turn::Tool {
                summary: "schema sync — forced rebuild".to_string(),
                done: false,
                ok: true,
            });
            vec![AppCommand::RefreshSchema { force: true }]
        }
        SlashCommand::Help => {
            state.overlay = Overlay::Help;
            state.prompt.dim("help…");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{CliOverrides, Profile, SessionPolicy};

    fn state() -> AppState {
        let policy =
            SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default());
        AppState::new(policy, "claude-sonnet-5".into())
    }

    #[test]
    fn ordinary_prompts_are_not_commands() {
        assert!(parse("show me the orgs").is_none());
    }

    #[test]
    fn commands_parse_with_and_without_arguments() {
        assert_eq!(parse("/model"), Some(Ok(SlashCommand::Model(None))));
        assert_eq!(
            parse("/model  claude-opus-5 "),
            Some(Ok(SlashCommand::Model(Some("claude-opus-5".into()))))
        );
        assert_eq!(parse("/schema"), Some(Ok(SlashCommand::Schema)));
    }

    #[test]
    fn unknown_commands_report_rather_than_run() {
        assert!(matches!(parse("/nope"), Some(Err(_))));
    }

    #[test]
    fn mode_respects_the_profile_ceiling() {
        let mut state = state();
        state.policy.mode_ceiling = ConfirmMode::Confirm;
        execute(&mut state, SlashCommand::Mode(Some("auto-reads".into())));
        assert_eq!(state.policy.confirm_mode, ConfirmMode::Confirm);
    }

    #[test]
    fn model_with_an_id_persists_it() {
        let mut state = state();
        let commands = execute(
            &mut state,
            SlashCommand::Model(Some("claude-opus-5".into())),
        );
        assert!(matches!(commands.as_slice(), [AppCommand::SetModel(id)] if id == "claude-opus-5"));
        assert_eq!(state.model, "claude-opus-5");
    }
}
