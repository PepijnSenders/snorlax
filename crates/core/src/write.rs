//! Write-guard types: the agentic pre-flight evidence shown on the guard card, and the shape of
//! an armed write.
//!
//! Layer 1 (postgres `default_transaction_read_only = on`) and layer 3 (the verified transaction)
//! both live in `snorlax-db`; these are the values that travel between it and the TUI.

use serde::{Deserialize, Serialize};

use crate::classify::Classification;
use crate::results::ResultSet;

/// What the user must literally type into the write-guard card.
pub const UNLOCK_PHRASE: &str = "unlock";

/// Evidence gathered before the unlock is offered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WritePreflight {
    /// The statement that would run.
    pub sql: String,
    /// Locally verified classification.
    pub classification: Classification,
    /// The read-only `SELECT` used to compute the blast radius; shown by `v`.
    pub verification_sql: Option<String>,
    /// How many rows that select matched.
    pub matched_rows: Option<i64>,
    /// A capped sample of the rows (current values) that would change.
    pub sample: Option<ResultSet>,
    /// A statement that would undo this one, when constructible.
    pub inverse_sql: Option<String>,
    /// Reversibility verdict for the card.
    pub reversible: Reversibility,
    /// Extra lines to show as evidence ("touches 3 FK children", "no WHERE clause", ...).
    pub notes: Vec<String>,
}

impl WritePreflight {
    /// Blast-radius line for the guard card.
    #[must_use]
    pub fn blast_radius(&self) -> String {
        match self.matched_rows {
            Some(n) => format!("{n} rows"),
            None => "unknown — verification select could not be built".to_string(),
        }
    }
}

/// How recoverable a write is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reversibility {
    /// An exact inverse statement was constructed.
    Reversible,
    /// Some of the change can be undone (e.g. values captured, but not deleted children).
    PartiallyReversible,
    /// Nothing can be put back (`DROP`, `TRUNCATE`).
    Irreversible,
    /// Could not be determined.
    #[default]
    Unknown,
}

impl Reversibility {
    /// Label for the guard card.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Reversibility::Reversible => "reversible",
            Reversibility::PartiallyReversible => "partially reversible",
            Reversibility::Irreversible => "IRREVERSIBLE",
            Reversibility::Unknown => "reversibility unknown",
        }
    }
}

/// An armed write, handed to `snorlax-db` after the user typed the unlock phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRequest {
    /// The statement to run.
    pub sql: String,
    /// Locally verified classification.
    pub classification: Classification,
    /// Rowcount the pre-flight predicted. A mismatch rolls the transaction back.
    pub expected_rowcount: Option<i64>,
    /// `SET statement_timeout` inside the transaction, in milliseconds.
    pub timeout_ms: u64,
}

/// The result of running an armed write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WriteOutcome {
    /// `BEGIN → stmt → verify → COMMIT` all succeeded.
    Committed {
        /// Rows postgres reported affected.
        rows_affected: u64,
        /// Wall-clock duration.
        duration_ms: u64,
    },
    /// Rolled back because the rowcount did not match the pre-flight prediction.
    RolledBackMismatch {
        /// Rowcount the pre-flight predicted.
        expected: i64,
        /// Rowcount postgres reported.
        actual: u64,
    },
    /// Rolled back because the statement itself errored.
    RolledBackError {
        /// Postgres error text.
        message: String,
    },
}
