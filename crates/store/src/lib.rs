//! `snorlax-store` — the persistence layer.
//!
//! SQLite history and session summaries at `~/.local/share/snorlax/history.db`, plus
//! `~/.config/snorlax/config.toml` loading and profile resolution.

pub mod config;
pub mod error;
pub mod history;
pub mod paths;
pub mod profile;
pub mod search;

pub use error::StoreError;
pub use history::HistoryStore;
