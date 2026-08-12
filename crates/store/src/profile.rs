//! Turning a command line into a resolved profile, DSN and session policy.

use snorlax_core::config::ADHOC_PROFILE;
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
    if let Some(dsn) = target.filter(|t| looks_like_dsn(t)) {
        let profile = Profile::adhoc(dsn);
        let policy = SessionPolicy::from_profile(ADHOC_PROFILE, &profile, cli);
        let model = cli
            .model
            .clone()
            .unwrap_or_else(|| config.model_for(&profile));
        return Ok(ResolvedProfile {
            name: ADHOC_PROFILE.to_string(),
            dsn: dsn.to_string(),
            policy,
            model,
            profile,
        });
    }

    let name = config.resolve_profile_name(target)?;
    let profile = config.profile(&name)?.clone();
    let dsn = profile.resolve_dsn(&name, |var| std::env::var(var).ok())?;
    let policy = SessionPolicy::from_profile(name.clone(), &profile, cli);
    let model = cli
        .model
        .clone()
        .unwrap_or_else(|| config.model_for(&profile));

    Ok(ResolvedProfile {
        name,
        profile,
        dsn,
        policy,
        model,
    })
}

/// True when `target` looks like a connection string rather than a profile name.
#[must_use]
pub fn looks_like_dsn(target: &str) -> bool {
    target.starts_with("postgres://") || target.starts_with("postgresql://")
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::ConfigError;
    use std::collections::BTreeMap;

    #[test]
    fn a_raw_dsn_target_needs_no_profile_at_all() {
        let config = Config::default();
        let resolved = resolve(
            &config,
            Some("postgres://user@localhost/db"),
            &CliOverrides::default(),
        )
        .expect("a bare DSN always resolves");

        assert_eq!(resolved.name, ADHOC_PROFILE);
        assert_eq!(resolved.dsn, "postgres://user@localhost/db");
        assert_eq!(resolved.model, config.llm.model);
    }

    #[test]
    fn a_named_profile_resolves_its_literal_dsn() {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "dev".to_string(),
            Profile {
                dsn: Some("postgres://localhost/dev".to_string()),
                ..Profile::default()
            },
        );
        let config = Config {
            default_profile: None,
            profiles,
            ..Config::default()
        };

        let resolved = resolve(&config, Some("dev"), &CliOverrides::default())
            .expect("named profile with a literal dsn resolves");

        assert_eq!(resolved.name, "dev");
        assert_eq!(resolved.dsn, "postgres://localhost/dev");
    }

    #[test]
    fn no_target_falls_back_to_default_profile() {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "dev".to_string(),
            Profile {
                dsn: Some("postgres://localhost/dev".to_string()),
                ..Profile::default()
            },
        );
        let config = Config {
            default_profile: Some("dev".to_string()),
            profiles,
            ..Config::default()
        };

        let resolved =
            resolve(&config, None, &CliOverrides::default()).expect("default_profile is used");
        assert_eq!(resolved.name, "dev");
    }

    #[test]
    fn unknown_profile_name_is_a_config_error() {
        let config = Config::default();
        let err = resolve(&config, Some("ghost"), &CliOverrides::default())
            .expect_err("no such profile exists");
        assert!(matches!(
            err,
            StoreError::Config(ConfigError::UnknownProfile(name)) if name == "ghost"
        ));
    }

    #[test]
    fn no_target_and_no_default_profile_is_a_config_error() {
        let config = Config::default();
        let err =
            resolve(&config, None, &CliOverrides::default()).expect_err("nothing to fall back to");
        assert!(matches!(
            err,
            StoreError::Config(ConfigError::NoDefaultProfile)
        ));
    }

    #[test]
    fn a_profile_with_neither_dsn_nor_dsn_env_is_a_config_error() {
        let mut profiles = BTreeMap::new();
        profiles.insert("dev".to_string(), Profile::default());
        let config = Config {
            default_profile: None,
            profiles,
            ..Config::default()
        };

        let err = resolve(&config, Some("dev"), &CliOverrides::default())
            .expect_err("profile has no dsn source");
        assert!(matches!(
            err,
            StoreError::Config(ConfigError::MissingDsn(name)) if name == "dev"
        ));
    }

    #[test]
    fn cli_model_override_wins_over_profile_and_default() {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "dev".to_string(),
            Profile {
                dsn: Some("postgres://localhost/dev".to_string()),
                model: Some("profile-model".to_string()),
                ..Profile::default()
            },
        );
        let config = Config {
            default_profile: None,
            profiles,
            ..Config::default()
        };
        let cli = CliOverrides {
            model: Some("cli-model".to_string()),
            ..CliOverrides::default()
        };

        let resolved = resolve(&config, Some("dev"), &cli).expect("resolves");
        assert_eq!(resolved.model, "cli-model");
    }

    #[test]
    fn looks_like_dsn_recognizes_both_schemes() {
        assert!(looks_like_dsn("postgres://x"));
        assert!(looks_like_dsn("postgresql://x"));
        assert!(!looks_like_dsn("dev"));
        assert!(!looks_like_dsn(""));
    }
}
