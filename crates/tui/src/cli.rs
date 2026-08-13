//! Argument parsing and startup.
//!
//! `snorlax [profile | postgres://…] [--mode …] [--allow-danger] [--model …] [--no-cache]`.
//! Hand-rolled rather than pulling in clap: the surface is five flags.

use std::path::Path;
use std::sync::Arc;

use snorlax_core::config::ADHOC_PROFILE;
use snorlax_core::{AppCommand, CliOverrides, ConfirmMode, log};
use snorlax_llm::LlmClient;
use snorlax_store::HistoryStore;
use thiserror::Error;

use crate::app::{AppState, Turn};
use crate::bridge::{Bridge, BridgeSetup};

/// Startup failures, printed to stderr before the terminal is ever put into raw mode.
#[derive(Debug, Error)]
pub enum StartupError {
    /// Bad arguments.
    #[error("{0}\n\n{USAGE}")]
    Usage(String),
    /// Config or history could not be loaded.
    #[error(transparent)]
    Store(#[from] snorlax_store::StoreError),
    /// The terminal could not be set up.
    #[error("terminal: {0}")]
    Terminal(#[from] std::io::Error),
    /// The LLM client could not be constructed.
    #[error(transparent)]
    Llm(#[from] snorlax_llm::LlmError),
}

/// `--help` text.
pub const USAGE: &str = "\
usage: snorlax [<profile> | <dsn>] [options]

  <profile>          a profile from ~/.config/snorlax/config.toml
  <dsn>              a raw postgres:// connection string

options:
  --mode <m>         confirm | auto-reads          (default: profile, else confirm)
  --allow-danger     permit statements classified DANGEROUS
  --model <id>       override the model for this session
  --no-cache         rebuild the schema digest even if the catalog is unchanged
  --config <path>    use an alternate config.toml
  -h, --help         this text
  -V, --version      version
";

/// What the command line asked for.
#[derive(Debug, Clone, Default)]
pub struct Args {
    /// Profile name or raw DSN.
    pub target: Option<String>,
    /// Alternate config path.
    pub config_path: Option<String>,
    /// Overrides applied on top of the resolved profile.
    pub overrides: CliOverrides,
}

/// Parse `std::env::args`.
pub fn parse() -> Result<Args, StartupError> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = parse_from(argv)?;
    Ok(args)
}

/// The flag loop, split out so it is testable without touching `std::env`.
///
/// `--help` and `--version` print and exit here; everything else ends up in [`Args`].
pub fn parse_from(argv: Vec<String>) -> Result<Args, StartupError> {
    let mut args = Args::default();
    let mut rest = argv.into_iter().peekable();

    while let Some(argument) = rest.next() {
        // Accept both `--flag value` and `--flag=value`.
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_string(), Some(value.to_string()))
            }
            _ => (argument.clone(), None),
        };
        let mut value = |flag: &str| -> Result<String, StartupError> {
            inline
                .clone()
                .or_else(|| rest.next())
                .ok_or_else(|| StartupError::Usage(format!("{flag} needs a value")))
        };

        match flag.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("snorlax {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--allow-danger" => args.overrides.allow_danger = true,
            "--no-cache" => args.overrides.force_schema_refresh = true,
            "--mode" => args.overrides.mode = Some(parse_mode(&value("--mode")?)?),
            "--model" => args.overrides.model = Some(value("--model")?),
            "--config" => args.config_path = Some(value("--config")?),
            other if other.starts_with('-') => {
                return Err(StartupError::Usage(format!("unknown option {other}")));
            }
            other => {
                if args.target.is_some() {
                    return Err(StartupError::Usage(format!(
                        "unexpected argument {other} — only one profile or dsn is accepted"
                    )));
                }
                args.target = Some(other.to_string());
            }
        }
    }

    Ok(args)
}

fn parse_mode(value: &str) -> Result<ConfirmMode, StartupError> {
    match value {
        "confirm" => Ok(ConfirmMode::Confirm),
        "auto-reads" | "auto" => Ok(ConfirmMode::AutoReads),
        other => Err(StartupError::Usage(format!(
            "unknown mode {other} — expected confirm or auto-reads"
        ))),
    }
}

/// Parse, resolve the profile, set up the terminal, and run the event loop to completion.
///
/// Restores the terminal on every exit path, including errors — a panic mid-draw must not leave
/// the user in raw mode.
pub fn run() -> Result<(), StartupError> {
    let args = parse()?;

    snorlax_store::paths::ensure_dirs()?;
    start_logging();

    let config = match &args.config_path {
        Some(path) => snorlax_store::config::load_from(Path::new(path))?,
        None => snorlax_store::config::load()?,
    };
    let resolved =
        snorlax_store::profile::resolve(&config, args.target.as_deref(), &args.overrides)?;
    log::info(
        "tui",
        format!(
            "start — version {} profile {} model {} dsn {}",
            env!("CARGO_PKG_VERSION"),
            resolved.name,
            resolved.model,
            log::redact_dsn(&resolved.dsn)
        ),
    );

    let store = Arc::new(HistoryStore::open()?);
    let data_dir = snorlax_store::paths::data_dir()?;

    let mut llm_config = config.llm.clone();
    llm_config.model = resolved.model.clone();
    let llm = LlmClient::new(llm_config.clone())?;

    // Everything above can fail loudly on a normal terminal. Only now does the screen change.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let mut state = AppState::new(resolved.policy.clone(), resolved.model.clone());
    state.endpoint = llm_config.endpoint.clone();
    state.force_schema_on_start = args.overrides.force_schema_refresh;
    state.transcript.push(Turn::Info(format!(
        "snorlax {} — profile {} · model {}",
        env!("CARGO_PKG_VERSION"),
        resolved.name,
        resolved.model
    )));
    state.transcript.push(Turn::Tool {
        summary: format!("connect — profile: {}", resolved.name),
        done: false,
        ok: true,
    });

    let mut bridge = Bridge::new(BridgeSetup {
        llm_config,
        llm,
        store,
        profile: resolved.name.clone(),
        persist_model: resolved.name != ADHOC_PROFILE,
        data_dir,
        policy: resolved.policy.clone(),
    });

    install_panic_hook();
    let dsn = resolved.dsn.clone();
    // Everything from here on runs inside the runtime: the bridge spawns a task per command.
    runtime.block_on(async move {
        let mut terminal = init_terminal()?;
        watch_for_termination(bridge.events.clone());
        // The startup sequence is just the first command — connect → schema sync → context
        // restore is chained by `AppState::update`, and each step lands in the transcript.
        bridge.dispatch(AppCommand::Connect { dsn });
        let outcome = crate::bridge::run_loop(&mut terminal, &mut state, &mut bridge).await;
        // Leave the session on screen and put the shell prompt underneath it. The conversation
        // above is ordinary terminal output by now, so it stays scrollable and selectable after
        // snorlax is gone — which is the whole point of rendering inline.
        let bottom = terminal.get_frame().area().bottom();
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::cursor::MoveTo(0, bottom),
            crossterm::style::Print("\n")
        );
        restore_terminal();
        outcome
    })?;
    Ok(())
}

/// Shut the loop down cleanly when the terminal goes away.
///
/// `ctrl+c` never reaches us as a signal (raw mode delivers it as a key), but a closed terminal
/// emulator or a `kill` does, and the alternate screen must still be left behind.
fn watch_for_termination(events: tokio::sync::mpsc::UnboundedSender<snorlax_core::AppEvent>) {
    #[cfg(unix)]
    tokio::spawn(async move {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut hup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) else {
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = hup.recv() => {}
        }
        let _ = events.send(snorlax_core::AppEvent::Quit);
    });
    #[cfg(not(unix))]
    let _ = events;
}

/// Enter the alternate screen and raw mode, plus bracketed paste for the prompt bar.
/// Open the log file for this run: `~/.local/share/snorlax/logs/snorlax.log`, truncated each
/// start, with the previous run kept alongside it as `snorlax.log.1`.
///
/// Failures here are swallowed on purpose — no log is annoying, but refusing to start because
/// of one would be worse.
fn start_logging() {
    let Ok(data_dir) = snorlax_store::paths::data_dir() else {
        return;
    };
    let logs = data_dir.join("logs");
    let current = logs.join("snorlax.log");
    // Keep one generation back: the interesting run is often the one that just crashed.
    let _ = std::fs::create_dir_all(&logs);
    let _ = std::fs::rename(&current, logs.join("snorlax.log.1"));

    let level =
        std::env::var("SNORLAX_LOG").map_or(log::Level::Info, |raw| log::Level::parse(&raw));
    let _ = log::init(&current, level);
}

/// Set up an inline viewport, deliberately *not* the alternate screen.
///
/// The alternate screen makes the whole session a widget: selecting a row with the mouse hands
/// back box-drawing characters and padding, and nothing survives the app exiting. Rendering
/// inline instead lets settled transcript lines become ordinary terminal output above the live
/// area — so the terminal's own selection, scrollback and copy all work on them, and the session
/// is still there afterwards.
fn init_terminal() -> std::io::Result<ratatui::DefaultTerminal> {
    let rows = crossterm::terminal::size().map_or(24, |(_, rows)| rows);
    let terminal = new_terminal(viewport_height(rows))?;
    let _ = crossterm::execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste);
    Ok(terminal)
}

/// Build a terminal whose inline viewport is `height` rows tall.
///
/// Rebuilt rather than resized when the window changes: an inline viewport's height is fixed when
/// the terminal is constructed, and `autoresize` only moves it, never re-sizes it.
pub fn new_terminal(height: u16) -> std::io::Result<ratatui::DefaultTerminal> {
    ratatui::try_init_with_options(ratatui::TerminalOptions {
        viewport: ratatui::Viewport::Inline(height),
    })
}

/// How tall the live area should be on a terminal of `rows` rows: enough for a results table, a
/// card and the prompt, while leaving room on screen for the transcript scrolled above it.
///
/// Never taller than the window — an inline viewport that does not fit has nowhere to render.
#[must_use]
pub fn viewport_height(rows: u16) -> u16 {
    let leaving_room = rows.saturating_sub(8).min(34);
    leaving_room.clamp(1, rows.saturating_sub(1).max(1))
}

/// Put the terminal back exactly as it was found. Safe to call more than once.
fn restore_terminal() {
    let _ = crossterm::execute!(
        std::io::stdout(),
        crossterm::event::DisableBracketedPaste,
        crossterm::cursor::Show
    );
    // Deliberately not `ratatui::restore()`: it leaves the alternate screen, and this app never
    // entered it. On a terminal that has one, that restores the cursor position saved before the
    // session — dropping the shell prompt back into the middle of the conversation.
    let _ = crossterm::terminal::disable_raw_mode();
}

/// Restore the terminal before a panic prints, so the backtrace is readable and the shell is
/// usable afterwards.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        // The panic message scrolls past with the restored screen; the log is what survives.
        log::error("panic", info);
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, StartupError> {
        parse_from(args.iter().map(|a| (*a).to_string()).collect())
    }

    #[test]
    fn a_bare_profile_is_the_target() {
        let args = parse(&["dev"]).expect("a profile name parses");
        assert_eq!(args.target.as_deref(), Some("dev"));
        assert!(!args.overrides.allow_danger);
    }

    #[test]
    fn flags_parse_in_both_spellings() {
        let args = parse(&[
            "postgres://localhost/db",
            "--mode",
            "auto-reads",
            "--model=claude-opus-5",
            "--allow-danger",
            "--no-cache",
            "--config",
            "/tmp/c.toml",
        ])
        .expect("every documented flag parses");
        assert_eq!(args.target.as_deref(), Some("postgres://localhost/db"));
        assert_eq!(args.overrides.mode, Some(ConfirmMode::AutoReads));
        assert_eq!(args.overrides.model.as_deref(), Some("claude-opus-5"));
        assert!(args.overrides.allow_danger);
        assert!(args.overrides.force_schema_refresh);
        assert_eq!(args.config_path.as_deref(), Some("/tmp/c.toml"));
    }

    #[test]
    fn unknown_options_and_modes_are_usage_errors() {
        assert!(matches!(parse(&["--nope"]), Err(StartupError::Usage(_))));
        assert!(matches!(
            parse(&["--mode", "yolo"]),
            Err(StartupError::Usage(_))
        ));
        assert!(matches!(parse(&["--mode"]), Err(StartupError::Usage(_))));
        assert!(matches!(
            parse(&["one", "two"]),
            Err(StartupError::Usage(_))
        ));
    }
}
