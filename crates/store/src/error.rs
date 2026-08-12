//! Errors surfaced into the transcript as error lines.

use thiserror::Error;

/// Anything that can go wrong reading or writing local state.
#[derive(Debug, Error)]
pub enum StoreError {
    /// The config file exists but is not valid TOML, or has the wrong shape.
    #[error("{path}: {message}")]
    ConfigParse {
        /// File that failed to parse.
        path: String,
        /// What was wrong.
        message: String,
    },
    /// Profile resolution failed.
    #[error(transparent)]
    Config(#[from] snorlax_core::ConfigError),
    /// The history database could not be opened or migrated.
    #[error("history db: {0}")]
    Schema(String),
    /// A statement against the history db failed.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// Filesystem error.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Neither `$XDG_CONFIG_HOME` nor a home directory could be determined.
    #[error("could not determine the {0} directory")]
    NoDirectory(&'static str),
    /// A history entry's classification or outcome could not be (de)serialized for storage.
    #[error("history serialization: {0}")]
    Serde(#[from] serde_json::Error),
}
