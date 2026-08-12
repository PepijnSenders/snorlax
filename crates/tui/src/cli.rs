//! Argument parsing and startup.
//!
//! `snorlax [profile | postgres://…] [--mode …] [--allow-danger] [--model …] [--no-cache]`.
//! Hand-rolled rather than pulling in clap: the surface is five flags.

use snorlax_core::CliOverrides;
use thiserror::Error;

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
    todo!("hand-roll the flag loop, handling --help/--version by printing and exiting")
}

/// Parse, resolve the profile, set up the terminal, and run the event loop to completion.
///
/// Restores the terminal on every exit path, including errors — a panic mid-draw must not leave
/// the user in raw mode.
pub fn run() -> Result<(), StartupError> {
    todo!("parse args, load config, build the tokio runtime, enter the alt screen, run the loop")
}
