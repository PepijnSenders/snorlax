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
    format!(
        "Your last response did not produce a valid plan: {error}\n\n\
         Respond again with exactly one fenced ```json block matching the QueryPlan schema — \
         either {{\"type\":\"query\",\"sql\":...}} or {{\"type\":\"answer\",\"text\":...}} — and \
         nothing after it. Do not repeat the explanation in prose outside the block."
    )
}

/// Whether a plan's SQL should be re-classified before it is shown.
///
/// Always true: the model's `classification` field is advisory, and
/// `QueryProposal::verified_classification` is what gates execution.
#[must_use]
pub const fn always_reclassify() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_clean_unfenced_answer() {
        let raw = r#"{"type":"answer","text":"row 3 looks wrong"}"#;
        let plan = parse_plan(raw).expect("parses");
        assert!(matches!(plan, QueryPlan::Answer(_)));
    }

    #[test]
    fn parses_a_fenced_query_with_surrounding_prose() {
        let raw = "Here's the query:\n\n```json\n{\"type\":\"query\",\"sql\":\"select 1\",\"classification\":\"read\"}\n```\n\nLet me know if you want changes.";
        let plan = parse_plan(raw).expect("parses");
        let q = plan.proposal().expect("query variant");
        assert_eq!(q.sql, "select 1");
    }

    #[test]
    fn malformed_output_is_an_error() {
        assert!(parse_plan("not even json").is_err());
        assert!(parse_plan(r#"{"type":"query","sql":""}"#).is_err());
    }

    #[test]
    fn retry_message_quotes_the_failure_and_restates_the_contract() {
        let err = PlanError::NoJson;
        let msg = retry_message(&err);
        assert!(msg.contains("no JSON object found"));
        assert!(msg.contains("```json"));
        assert!(msg.contains("\"type\":\"query\""));
        assert!(msg.contains("\"type\":\"answer\""));
    }

    #[test]
    fn retry_path_recovers_after_a_malformed_first_attempt() {
        let first_attempt = "sure, one sec...";
        let err = parse_plan(first_attempt).expect_err("no json yet");
        let retry_prompt = retry_message(&err);
        assert!(!retry_prompt.is_empty());

        // Simulate the model complying on the second attempt.
        let second_attempt = "```json\n{\"type\":\"answer\",\"text\":\"got it\"}\n```";
        let plan = parse_plan(second_attempt).expect("second attempt parses");
        assert!(matches!(plan, QueryPlan::Answer(_)));
    }

    #[test]
    fn always_reclassify_is_true() {
        assert!(always_reclassify());
    }
}
