//! Where snorlax keeps its files. The single place `dirs` is used.

use std::path::PathBuf;

use crate::error::StoreError;

/// `~/.config/snorlax`.
pub fn config_dir() -> Result<PathBuf, StoreError> {
    dirs::config_dir()
        .map(|dir| dir.join("snorlax"))
        .ok_or(StoreError::NoDirectory("config"))
}

/// `~/.config/snorlax/config.toml`.
pub fn config_file() -> Result<PathBuf, StoreError> {
    Ok(config_dir()?.join("config.toml"))
}

/// `~/.local/share/snorlax`. Also the base for the schema-digest cache, which
/// `snorlax_db::cache` takes as an argument.
pub fn data_dir() -> Result<PathBuf, StoreError> {
    dirs::data_dir()
        .map(|dir| dir.join("snorlax"))
        .ok_or(StoreError::NoDirectory("data"))
}

/// `~/.local/share/snorlax/history.db`.
pub fn history_db() -> Result<PathBuf, StoreError> {
    Ok(data_dir()?.join("history.db"))
}

/// Create the config and data directories if they do not exist.
pub fn ensure_dirs() -> Result<(), StoreError> {
    std::fs::create_dir_all(config_dir()?)?;
    std::fs::create_dir_all(data_dir()?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_db_lives_under_data_dir() {
        let data = data_dir().expect("data dir resolves in test env");
        let history = history_db().expect("history db path resolves");
        assert_eq!(history, data.join("history.db"));
    }

    #[test]
    fn config_file_lives_under_config_dir() {
        let dir = config_dir().expect("config dir resolves in test env");
        let file = config_file().expect("config file path resolves");
        assert_eq!(file, dir.join("config.toml"));
    }
}
