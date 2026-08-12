//! `config.toml` load and save.

use std::path::Path;

use snorlax_core::Config;

use crate::error::StoreError;

/// Load the config from the default location.
///
/// A missing file is not an error — it yields [`Config::default`], so `snorlax postgres://…`
/// works on a fresh machine.
pub fn load() -> Result<Config, StoreError> {
    todo!("read paths::config_file(), default when absent, parse as TOML")
}

/// Load from an explicit path (`--config`).
pub fn load_from(path: &Path) -> Result<Config, StoreError> {
    let _ = path;
    todo!("read and parse, reporting the path in ConfigParse errors")
}

/// Write the config back, creating the directory if needed.
///
/// Used by `/model` (persist the model per profile) and `/mode`.
pub fn save(config: &Config) -> Result<(), StoreError> {
    let _ = config;
    todo!("serialize to TOML and write atomically via temp file + rename")
}

/// Persist a model override on one profile.
pub fn set_profile_model(profile: &str, model: &str) -> Result<(), StoreError> {
    let _ = (profile, model);
    todo!("load, mutate profiles[profile].model, save")
}

/// The commented starter config written on first run.
pub const STARTER_CONFIG: &str = r#"# ~/.config/snorlax/config.toml
# default_profile = "dev"

[llm]
endpoint = "http://127.0.0.1:8317/v1/messages"
model = "claude-sonnet-5"

# [profiles.dev]
# dsn = "postgres://postgres@localhost:5432/postgres"
#
# [profiles.prod]
# dsn_env = "PROD_DATABASE_URL"
# writes = "never"          # or "unlock-per-statement"
# mode_ceiling = "confirm"  # disables auto-reads entirely
"#;
