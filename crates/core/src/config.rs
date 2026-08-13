//! `~/.config/snorlax/config.toml` shapes, CLI overrides and connection metadata.
//!
//! Loading/saving the file and touching the filesystem is `snorlax-store`'s job; these are the
//! pure shapes plus the pure parts of profile resolution.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::error::ConfigError;
use crate::policy::{ConfirmMode, WritePolicy};
use crate::{
    DEFAULT_ENDPOINT, DEFAULT_MAX_ROWS, DEFAULT_MODEL, DEFAULT_READ_TIMEOUT_MS,
    DEFAULT_WRITE_TIMEOUT_MS,
};

/// Name reported for a session launched with a raw DSN instead of a profile.
pub const ADHOC_PROFILE: &str = "(ad-hoc)";

/// The whole of `config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Profile used when `snorlax` is launched with no argument.
    pub default_profile: Option<String>,
    /// LLM transport settings (cliproxyapi).
    pub llm: LlmConfig,
    /// Named connection profiles, `[profiles.<name>]`.
    pub profiles: BTreeMap<String, Profile>,
}

impl Config {
    /// Look up a profile by name.
    pub fn profile(&self, name: &str) -> Result<&Profile, ConfigError> {
        self.profiles
            .get(name)
            .ok_or_else(|| ConfigError::UnknownProfile(name.to_string()))
    }

    /// Resolve `snorlax [arg]` into a profile name: the argument, else `default_profile`.
    pub fn resolve_profile_name(&self, requested: Option<&str>) -> Result<String, ConfigError> {
        match requested {
            Some(name) => {
                if self.profiles.contains_key(name) {
                    Ok(name.to_string())
                } else {
                    Err(ConfigError::UnknownProfile(name.to_string()))
                }
            }
            None => self
                .default_profile
                .clone()
                .ok_or(ConfigError::NoDefaultProfile),
        }
    }

    /// Model to use for a profile: profile override, else the global default.
    #[must_use]
    pub fn model_for(&self, profile: &Profile) -> String {
        profile
            .model
            .clone()
            .unwrap_or_else(|| self.llm.model.clone())
    }
}

/// `[llm]` — how to reach cliproxyapi.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LlmConfig {
    /// Full URL of the Anthropic-compatible messages endpoint.
    pub endpoint: String,
    /// Sent as `x-api-key`; cliproxyapi ignores the value but the header must be present.
    pub api_key: Option<String>,
    /// Default model id.
    pub model: String,
    /// `max_tokens` on every request.
    pub max_tokens: u32,
    /// Fallback list for the `/model` popup when `GET /v1/models` is unavailable.
    pub models: Vec<String>,
    /// How many tool round-trips the agent loop may take before finalizing.
    ///
    /// The prompt asks the model to verify claims about the data rather than assert them, and
    /// checking two or three columns against a schema it has not seen before genuinely costs
    /// rounds — a budget tight enough to cut that short turns a good answer into an error.
    pub max_tool_rounds: u8,
}

impl LlmConfig {
    /// `{endpoint}` with the trailing `/v1/messages` swapped for `/v1/models`.
    #[must_use]
    pub fn models_url(&self) -> String {
        match self.endpoint.rfind("/v1/messages") {
            Some(idx) => format!("{}/v1/models", &self.endpoint[..idx]),
            None => format!("{}/models", self.endpoint.trim_end_matches('/')),
        }
    }

    /// Value for the `x-api-key` header.
    #[must_use]
    pub fn api_key_header(&self) -> &str {
        self.api_key.as_deref().unwrap_or("dummy")
    }
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            endpoint: DEFAULT_ENDPOINT.to_string(),
            api_key: None,
            model: DEFAULT_MODEL.to_string(),
            max_tokens: 4096,
            models: Vec::new(),
            max_tool_rounds: 14,
        }
    }
}

/// `[profiles.<name>]` — one named connection plus its policy knobs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    /// Literal connection string. Mutually exclusive with `dsn_env`.
    pub dsn: Option<String>,
    /// Name of an environment variable holding the connection string.
    pub dsn_env: Option<String>,
    /// Free-text label for the status bar; defaults to the profile name.
    pub label: Option<String>,
    /// Confirm mode this profile starts in.
    pub default_mode: Option<ConfirmMode>,
    /// Most permissive mode `shift+tab` may reach. `Some(Confirm)` disables auto-reads.
    pub mode_ceiling: Option<ConfirmMode>,
    /// Whether writes may be armed at all.
    pub writes: WritePolicy,
    /// Per-profile model override.
    pub model: Option<String>,
    /// `SET statement_timeout` for reads.
    pub read_timeout_ms: u64,
    /// `SET statement_timeout` for armed writes.
    pub write_timeout_ms: u64,
    /// Rows fetched eagerly into the results pane.
    pub max_rows: usize,
}

impl Profile {
    /// Build the ad-hoc profile used by `snorlax postgres://…`.
    #[must_use]
    pub fn adhoc(dsn: impl Into<String>) -> Self {
        Self {
            dsn: Some(dsn.into()),
            ..Self::default()
        }
    }

    /// Resolve the connection string, reading `dsn_env` through `lookup_env`.
    ///
    /// `lookup_env` is injected so this stays pure and testable; the TUI passes
    /// `|k| std::env::var(k).ok()`.
    pub fn resolve_dsn<F>(&self, profile_name: &str, lookup_env: F) -> Result<String, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
    {
        if let Some(dsn) = &self.dsn {
            return Ok(dsn.clone());
        }
        let Some(var) = &self.dsn_env else {
            return Err(ConfigError::MissingDsn(profile_name.to_string()));
        };
        lookup_env(var).ok_or_else(|| ConfigError::MissingDsnEnv {
            profile: profile_name.to_string(),
            var: var.clone(),
        })
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            dsn: None,
            dsn_env: None,
            label: None,
            default_mode: None,
            mode_ceiling: None,
            writes: WritePolicy::default(),
            model: None,
            read_timeout_ms: DEFAULT_READ_TIMEOUT_MS,
            write_timeout_ms: DEFAULT_WRITE_TIMEOUT_MS,
            max_rows: DEFAULT_MAX_ROWS,
        }
    }
}

/// Flags parsed off the command line that override config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOverrides {
    /// `--mode confirm|auto-reads`.
    pub mode: Option<ConfirmMode>,
    /// `--allow-danger`.
    pub allow_danger: bool,
    /// `--model <id>`.
    pub model: Option<String>,
    /// `--no-cache`: rebuild the schema digest even if the catalog hash matches.
    pub force_schema_refresh: bool,
}

/// What the status bar shows about the live connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionInfo {
    /// Postgres role.
    pub user: String,
    /// Host as dialled.
    pub host: String,
    /// Port as dialled.
    pub port: u16,
    /// Database name.
    pub database: String,
    /// Whether the socket negotiated TLS.
    pub tls: bool,
    /// `server_version` GUC, when readable.
    pub server_version: Option<String>,
    /// Time spent establishing the connection.
    pub connect_ms: u64,
}

impl std::fmt::Display for ConnectionInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}@{}:{}/{}",
            self.user, self.host, self.port, self.database
        )
    }
}

/// One entry of the `/model` popup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Model id sent in the request body.
    pub id: String,
    /// Pretty name, when the endpoint supplies one.
    #[serde(default)]
    pub display_name: Option<String>,
}

impl ModelInfo {
    /// Build from a bare id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            display_name: None,
        }
    }

    /// Text for the popup row.
    #[must_use]
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsn_env_is_resolved_through_the_lookup() {
        let p = Profile {
            dsn_env: Some("PGURL".into()),
            ..Profile::default()
        };
        let got = p.resolve_dsn("dev", |k| {
            (k == "PGURL").then(|| "postgres://x".to_string())
        });
        assert_eq!(got.ok().as_deref(), Some("postgres://x"));
    }

    #[test]
    fn missing_env_is_an_error_not_a_panic() {
        let p = Profile {
            dsn_env: Some("NOPE".into()),
            ..Profile::default()
        };
        assert!(matches!(
            p.resolve_dsn("dev", |_| None),
            Err(ConfigError::MissingDsnEnv { .. })
        ));
    }

    #[test]
    fn models_url_swaps_the_messages_path() {
        let c = LlmConfig::default();
        assert_eq!(c.models_url(), "http://127.0.0.1:8317/v1/models");
    }
}
