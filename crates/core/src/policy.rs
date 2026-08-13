//! The policy kernel: the single place that decides what happens to a classified statement.
//!
//! Every execution path — model-generated SQL, hand-edited SQL from `$EDITOR`, a rerun out of the
//! history overlay — goes through [`SessionPolicy::gate`]. Nothing else in the codebase is allowed
//! to decide "this may run".

use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::classify::Classification;
use crate::config::{CliOverrides, Profile};

/// How much the app is allowed to run without stopping at a confirm card.
///
/// `shift+tab` cycles through these, Claude Code style. Ordered by permissiveness, so a profile
/// ceiling can be applied with `min`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum ConfirmMode {
    /// Every generated statement stops at the confirm card.
    #[default]
    Confirm,
    /// Statements classified READ run immediately; everything else stops at the card.
    AutoReads,
}

impl ConfirmMode {
    /// All modes, least to most permissive.
    pub const ALL: [ConfirmMode; 2] = [ConfirmMode::Confirm, ConfirmMode::AutoReads];

    /// Next mode in the cycle, wrapping.
    #[must_use]
    pub fn cycle(self) -> Self {
        match self {
            ConfirmMode::Confirm => ConfirmMode::AutoReads,
            ConfirmMode::AutoReads => ConfirmMode::Confirm,
        }
    }

    /// Clamp to a profile-pinned ceiling (`mode_ceiling = "confirm"` on prod).
    #[must_use]
    pub fn clamp(self, ceiling: ConfirmMode) -> Self {
        self.min(ceiling)
    }

    /// Badge text for the status bar.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            ConfirmMode::Confirm => "confirm",
            ConfirmMode::AutoReads => "auto-reads",
        }
    }
}

/// Whether a profile permits writes at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WritePolicy {
    /// Writes may be armed one statement at a time by typing the unlock phrase.
    #[default]
    UnlockPerStatement,
    /// The connection never leaves `default_transaction_read_only = on`.
    Never,
}

/// The effective, resolved policy for one session: profile config merged with CLI overrides,
/// plus the mode the user has cycled to since launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPolicy {
    /// Profile this session was launched with (`"(ad-hoc)"` for a raw DSN).
    pub profile_name: String,
    /// Current confirm mode; always `<= mode_ceiling`.
    pub confirm_mode: ConfirmMode,
    /// Ceiling the profile pins. `shift+tab` cannot exceed this.
    pub mode_ceiling: ConfirmMode,
    /// Whether writes may ever be armed.
    pub writes: WritePolicy,
    /// Set by `--allow-danger`; without it DANGEROUS statements are refused outright.
    pub allow_danger: bool,
    /// `SET statement_timeout` for classified-READ statements.
    pub read_timeout: Duration,
    /// `SET statement_timeout` inside an armed write transaction.
    pub write_timeout: Duration,
    /// Rows fetched eagerly before lazy paging.
    pub max_rows: usize,
}

impl SessionPolicy {
    /// Resolve a profile plus CLI flags into the session's effective policy.
    #[must_use]
    pub fn from_profile(name: impl Into<String>, profile: &Profile, cli: &CliOverrides) -> Self {
        let ceiling = profile.mode_ceiling.unwrap_or(ConfirmMode::AutoReads);
        let requested = cli.mode.or(profile.default_mode).unwrap_or_default();
        Self {
            profile_name: name.into(),
            confirm_mode: requested.clamp(ceiling),
            mode_ceiling: ceiling,
            writes: profile.writes,
            allow_danger: cli.allow_danger && profile.writes != WritePolicy::Never,
            read_timeout: Duration::from_millis(profile.read_timeout_ms),
            write_timeout: Duration::from_millis(profile.write_timeout_ms),
            max_rows: profile.max_rows,
        }
    }

    /// Advance the confirm mode, respecting the ceiling. Returns the new mode.
    pub fn cycle_mode(&mut self) -> ConfirmMode {
        let next = self.confirm_mode.cycle().clamp(self.mode_ceiling);
        // If the cycle landed above the ceiling we wrapped straight back to the floor.
        self.confirm_mode = if next == self.confirm_mode {
            ConfirmMode::Confirm
        } else {
            next
        };
        self.confirm_mode
    }

    /// Decide what has to happen before `classification` may execute.
    ///
    /// This is the whole of layer 2 of the write guard. Writes never auto-run in any mode.
    #[must_use]
    pub fn gate(&self, classification: Classification) -> ExecutionGate {
        match classification {
            Classification::Read => match self.confirm_mode {
                ConfirmMode::AutoReads => ExecutionGate::AutoRun,
                ConfirmMode::Confirm => ExecutionGate::Confirm,
            },
            Classification::Write | Classification::Ddl => {
                if self.writes == WritePolicy::Never {
                    ExecutionGate::Refused(RefusalReason::WritesDisabled)
                } else {
                    ExecutionGate::RequireUnlock
                }
            }
            Classification::Dangerous => {
                if self.writes == WritePolicy::Never {
                    ExecutionGate::Refused(RefusalReason::WritesDisabled)
                } else if !self.allow_danger {
                    ExecutionGate::Refused(RefusalReason::DangerousNotAllowed)
                } else {
                    ExecutionGate::RequireUnlock
                }
            }
        }
    }

    /// Gate a whole proposal, which may hold more than one statement.
    ///
    /// A batch is admissible only when every statement is a read; anything else falls back to the
    /// single-statement rules, so a write can never ride along beside another statement.
    #[must_use]
    pub fn gate_report(&self, report: &crate::ClassificationReport) -> ExecutionGate {
        if report.is_multi_statement() && !report.all_reads() {
            return ExecutionGate::Refused(RefusalReason::MultiStatementNotAllRead);
        }
        self.gate(report.overall)
    }

    /// Statement timeout to apply for a given classification.
    #[must_use]
    pub fn timeout_for(&self, classification: Classification) -> Duration {
        if classification == Classification::Read {
            self.read_timeout
        } else {
            self.write_timeout
        }
    }
}

/// What the UI must do before (or instead of) executing a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionGate {
    /// Run it now; log the SQL to the transcript anyway.
    AutoRun,
    /// Show the confirm card; `enter` runs it.
    Confirm,
    /// Show the write-guard card; the user must literally type `unlock`.
    RequireUnlock,
    /// Do not offer execution at all.
    Refused(RefusalReason),
}

impl ExecutionGate {
    /// True when the statement may not be executed under any keypress.
    #[must_use]
    pub fn is_refused(self) -> bool {
        matches!(self, ExecutionGate::Refused(_))
    }
}

/// Why a statement was refused outright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    /// DANGEROUS without `--allow-danger`.
    DangerousNotAllowed,
    /// Profile sets `writes = "never"`.
    WritesDisabled,
    /// Several statements were proposed and at least one of them is not a read.
    MultiStatementNotAllRead,
}

impl RefusalReason {
    /// One-line message for the transcript.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            RefusalReason::DangerousNotAllowed => {
                "classified DANGEROUS — relaunch with --allow-danger to permit"
            }
            RefusalReason::WritesDisabled => "this profile is read-only (writes = never)",
            RefusalReason::MultiStatementNotAllRead => {
                "several statements were proposed but not all of them are reads — \
                 only a read-only batch may run together"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> SessionPolicy {
        SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default())
    }

    #[test]
    fn reads_auto_run_only_in_auto_reads() {
        let mut p = policy();
        assert_eq!(p.gate(Classification::Read), ExecutionGate::Confirm);
        p.confirm_mode = ConfirmMode::AutoReads;
        assert_eq!(p.gate(Classification::Read), ExecutionGate::AutoRun);
    }

    #[test]
    fn writes_never_auto_run() {
        let mut p = policy();
        p.confirm_mode = ConfirmMode::AutoReads;
        assert_eq!(p.gate(Classification::Write), ExecutionGate::RequireUnlock);
        assert_eq!(p.gate(Classification::Ddl), ExecutionGate::RequireUnlock);
    }

    #[test]
    fn dangerous_needs_allow_danger() {
        let mut p = policy();
        assert_eq!(
            p.gate(Classification::Dangerous),
            ExecutionGate::Refused(RefusalReason::DangerousNotAllowed)
        );
        p.allow_danger = true;
        assert_eq!(
            p.gate(Classification::Dangerous),
            ExecutionGate::RequireUnlock
        );
    }

    #[test]
    fn writes_never_refuses_everything_non_read() {
        let mut p = policy();
        p.writes = WritePolicy::Never;
        p.allow_danger = true;
        assert_eq!(
            p.gate(Classification::Write),
            ExecutionGate::Refused(RefusalReason::WritesDisabled)
        );
        assert_eq!(
            p.gate(Classification::Dangerous),
            ExecutionGate::Refused(RefusalReason::WritesDisabled)
        );
    }

    #[test]
    fn ceiling_pins_the_cycle() {
        let profile = Profile {
            mode_ceiling: Some(ConfirmMode::Confirm),
            ..Profile::default()
        };
        let mut p = SessionPolicy::from_profile("prod", &profile, &CliOverrides::default());
        assert_eq!(p.confirm_mode, ConfirmMode::Confirm);
        assert_eq!(p.cycle_mode(), ConfirmMode::Confirm);
    }

    #[test]
    fn allow_danger_cannot_beat_writes_never() {
        let profile = Profile {
            writes: WritePolicy::Never,
            ..Profile::default()
        };
        let cli = CliOverrides {
            allow_danger: true,
            ..CliOverrides::default()
        };
        let p = SessionPolicy::from_profile("prod", &profile, &cli);
        assert!(!p.allow_danger);
    }
}
