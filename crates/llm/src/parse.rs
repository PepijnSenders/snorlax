//! Structured-output parsing and the single re-prompt.
//!
//! The extraction itself lives in `snorlax_core::plan` (it is contract, and it is unit-tested
//! there); this module owns the retry policy around it.

use snorlax_core::{PlanError, QueryPlan};

/// Parse a finished turn's text into a plan.
pub fn parse_plan(text: &str) -> Result<QueryPlan, PlanError> {
    QueryPlan::from_response_text(text)
}

/// The message sent back when the first attempt did not validate. Sent exactly once; a second
/// failure surfaces as an error line in the transcript.
#[must_use]
pub fn retry_message(error: &PlanError) -> String {
    let _ = error;
    todo!("quote the validation failure and restate the output contract")
}

/// Whether a plan's SQL should be re-classified before it is shown.
///
/// Always true: the model's `classification` field is advisory, and
/// `QueryProposal::verified_classification` is what gates execution.
#[must_use]
pub const fn always_reclassify() -> bool {
    true
}
