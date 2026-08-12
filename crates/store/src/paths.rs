//! Where snorlax keeps its files. The single place `dirs` is used.

use std::path::PathBuf;

use crate::error::StoreError;

/// `~/.config/snorlax`.
pub fn config_dir() -> Result<PathBuf, StoreError> {
    todo!("dirs::config_dir()/snorlax, or NoDirectory(\"config\")")
}

/// `~/.config/snorlax/config.toml`.
pub fn config_file() -> Result<PathBuf, StoreError> {
    todo!("config_dir()/config.toml")
}

/// `~/.local/share/snorlax`. Also the base for the schema-digest cache, which
/// `snorlax_db::cache` takes as an argument.
pub fn data_dir() -> Result<PathBuf, StoreError> {
    todo!("dirs::data_dir()/snorlax, or NoDirectory(\"data\")")
}

/// `~/.local/share/snorlax/history.db`.
pub fn history_db() -> Result<PathBuf, StoreError> {
    todo!("data_dir()/history.db")
}

/// Create the config and data directories if they do not exist.
pub fn ensure_dirs() -> Result<(), StoreError> {
    todo!("create_dir_all both directories")
}
