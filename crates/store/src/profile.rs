//! Turning a command line into a resolved profile, DSN and session policy.

use snorlax_core::{CliOverrides, Config, Profile, SessionPolicy};

use crate::error::StoreError;

/// What `snorlax [target]` resolved to.
#[derive(Debug, Clone)]
pub struct ResolvedProfile {
    /// Profile name, or `snorlax_core::config::ADHOC_PROFILE` for a raw DSN.
    pub name: String,
    /// The profile itself.
    pub profile: Profile,
    /// The connection string, with `dsn_env` already expanded.
    pub dsn: String,
    /// Effective policy for the session.
    pub policy: SessionPolicy,
    /// Model to use, after applying profile and CLI overrides.
    pub model: String,
}

/// Resolve the launch target.
///
/// `target` is a profile name, a `postgres://…` / `postgresql://…` DSN, or `None` for
/// `default_profile`. Environment lookups go through `std::env::var`.
pub fn resolve(
    config: &Config,
    target: Option<&str>,
    cli: &CliOverrides,
) -> Result<ResolvedProfile, StoreError> {
    let _ = (config, target, cli);
    todo!("detect a raw DSN, else resolve the profile name, expand dsn_env, build SessionPolicy")
}

/// True when `target` looks like a connection string rather than a profile name.
#[must_use]
pub fn looks_like_dsn(target: &str) -> bool {
    target.starts_with("postgres://") || target.starts_with("postgresql://")
}
