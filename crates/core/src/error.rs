//! Error types owned by `core`. Every other crate defines its own `thiserror` enum and, where
//! useful, converts from these.

use thiserror::Error;

/// Failures while turning a model response into a [`crate::QueryPlan`].
#[derive(Debug, Error)]
pub enum PlanError {
    /// No JSON object could be located in the model's response text.
    #[error("no JSON object found in model response")]
    NoJson,
    /// The JSON was found but did not match the QueryPlan schema.
    #[error("plan JSON did not match the schema: {0}")]
    Schema(#[from] serde_json::Error),
    /// The plan parsed but is unusable (empty SQL, empty answer, ...).
    #[error("invalid plan: {0}")]
    Invalid(String),
}

/// Failures while loading or resolving configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// `snorlax <name>` was given a profile that is not in config.toml.
    #[error("unknown profile `{0}`")]
    UnknownProfile(String),
    /// Profile has neither `dsn` nor `dsn_env`.
    #[error("profile `{0}` defines neither `dsn` nor `dsn_env`")]
    MissingDsn(String),
    /// `dsn_env` points at an environment variable that is not set.
    #[error("profile `{profile}` reads its DSN from ${var}, which is not set")]
    MissingDsnEnv {
        /// Profile name.
        profile: String,
        /// Environment variable name.
        var: String,
    },
    /// No profile was named and no `default_profile` is configured.
    #[error("no profile given and no `default_profile` configured")]
    NoDefaultProfile,
    /// The config file is not valid TOML or has the wrong shape.
    #[error("config file is malformed: {0}")]
    Malformed(String),
}

/// A statement was refused by the policy kernel.
#[derive(Debug, Error)]
pub enum PolicyError {
    /// Statement classified DANGEROUS without `--allow-danger`.
    #[error("refused: statement is classified DANGEROUS (relaunch with --allow-danger to permit)")]
    DangerousNotAllowed,
    /// Profile pins `writes = "never"`.
    #[error("refused: profile `{0}` disallows writes entirely")]
    WritesDisabled(String),
    /// The user typed something other than the unlock phrase.
    #[error("write not armed: unlock phrase was not typed")]
    NotUnlocked,
    /// Pre-flight expected N rows, the statement touched M.
    #[error("rolled back: expected {expected} rows, statement affected {actual}")]
    RowcountMismatch {
        /// Rowcount the pre-flight verification select predicted.
        expected: i64,
        /// Rowcount postgres actually reported.
        actual: i64,
    },
}

/// Failures inside an agent tool call. These are reported back to the model as `tool_result`
/// content with `is_error: true` rather than aborting the turn.
#[derive(Debug, Error)]
pub enum ToolError {
    /// Model asked for a tool that is not in [`crate::TOOL_SPECS`].
    #[error("unknown tool `{0}`")]
    UnknownTool(String),
    /// Tool input JSON did not match the tool's schema.
    #[error("bad input for tool `{tool}`: {message}")]
    BadInput {
        /// Tool name.
        tool: String,
        /// What was wrong.
        message: String,
    },
    /// The tool ran but the underlying resource failed (db down, table missing, ...).
    #[error("tool `{tool}` failed: {message}")]
    Failed {
        /// Tool name.
        tool: String,
        /// Underlying error, already stringified so `core` stays dependency-free.
        message: String,
    },
    /// The tool would have executed something that is not read-only.
    #[error("tool refused: tools are strictly read-only, `{0}` is not")]
    NotReadOnly(String),
}
