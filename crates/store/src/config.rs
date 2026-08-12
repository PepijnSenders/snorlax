//! `config.toml` load and save.

use std::path::Path;

use snorlax_core::{Config, ConfigError};

use crate::error::StoreError;
use crate::paths;

/// Load the config from the default location.
///
/// A missing file is not an error — it yields [`Config::default`], so `snorlax postgres://…`
/// works on a fresh machine. As a side effect, a commented starter file is written so there is
/// something for the user to edit next time.
pub fn load() -> Result<Config, StoreError> {
    let path = paths::config_file()?;
    if !path.exists() {
        scaffold(&path)?;
        return Ok(Config::default());
    }
    load_from(&path)
}

/// Load from an explicit path (`--config`).
pub fn load_from(path: &Path) -> Result<Config, StoreError> {
    let text = std::fs::read_to_string(path)?;
    toml::from_str(&text).map_err(|err| StoreError::ConfigParse {
        path: path.display().to_string(),
        message: err.to_string(),
    })
}

/// Write the config back, creating the directory if needed.
///
/// Used by `/model` (persist the model per profile) and `/mode`.
pub fn save(config: &Config) -> Result<(), StoreError> {
    write_config(&paths::config_file()?, config)
}

/// Persist a model override on one profile.
pub fn set_profile_model(profile: &str, model: &str) -> Result<(), StoreError> {
    let mut config = load()?;
    let target = config
        .profiles
        .get_mut(profile)
        .ok_or_else(|| StoreError::Config(ConfigError::UnknownProfile(profile.to_string())))?;
    target.model = Some(model.to_string());
    save(&config)
}

/// Serialize `config` as TOML and write it atomically (temp file + rename) so a crash mid-write
/// never leaves a half-written `config.toml` behind.
fn write_config(path: &Path, config: &Config) -> Result<(), StoreError> {
    let text = toml::to_string_pretty(config).map_err(|err| StoreError::ConfigParse {
        path: path.display().to_string(),
        message: err.to_string(),
    })?;
    write_atomic(path, &text)
}

/// Write `contents` to `path` via a sibling temp file + rename, creating the parent directory
/// first if needed.
fn write_atomic(path: &Path, contents: &str) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Write the commented starter file for a first run. The config directory is created first.
fn scaffold(path: &Path) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, STARTER_CONFIG)?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use snorlax_core::{LlmConfig, Profile, WritePolicy};

    /// A path under the OS temp dir, unique per test process so parallel `cargo test` runs never
    /// collide, and never touching the real `~/.config/snorlax`.
    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("snorlax-store-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn first_run_scaffold_parses_back_to_defaults() {
        let path = temp_path("scaffold.toml");
        scaffold(&path).expect("scaffold writes the starter file");

        let loaded = load_from(&path).expect("starter config is valid TOML");
        assert_eq!(loaded, Config::default());

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn save_then_load_roundtrips() {
        let path = temp_path("roundtrip.toml");

        let mut profiles = BTreeMap::new();
        profiles.insert(
            "dev".to_string(),
            Profile {
                dsn: Some("postgres://localhost/dev".to_string()),
                writes: WritePolicy::Never,
                model: Some("claude-opus-4".to_string()),
                ..Profile::default()
            },
        );
        profiles.insert(
            "prod".to_string(),
            Profile {
                dsn_env: Some("PROD_DATABASE_URL".to_string()),
                ..Profile::default()
            },
        );
        let config = Config {
            default_profile: Some("dev".to_string()),
            llm: LlmConfig::default(),
            profiles,
        };

        write_config(&path, &config).expect("writes");
        let loaded = load_from(&path).expect("loads");
        assert_eq!(loaded, config);

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn load_from_reports_the_path_on_malformed_toml() {
        let path = temp_path("malformed.toml");
        std::fs::write(&path, "this is not [ valid toml").expect("writes garbage");

        let err = load_from(&path).expect_err("garbage TOML must not parse");
        match err {
            StoreError::ConfigParse { path: reported, .. } => {
                assert_eq!(reported, path.display().to_string());
            }
            other => panic!("expected ConfigParse, got {other:?}"),
        }

        std::fs::remove_file(&path).ok();
    }
}
