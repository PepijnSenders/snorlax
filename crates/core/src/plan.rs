//! The model's structured final output.
//!
//! The system prompt instructs the model to end its turn with a single fenced JSON block matching
//! this schema. Parsing is deliberately lenient — [`extract_json_block`] pulls the first balanced
//! object out of whatever prose came with it — and the caller re-prompts once before surfacing an
//! error.

use serde::{Deserialize, Serialize};

use crate::classify::{Classification, classify};
use crate::error::PlanError;

/// Either "here is SQL to run" or "here is an answer in prose".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueryPlan {
    /// The model proposes a statement; the UI renders a confirm (or write-guard) card.
    Query(QueryProposal),
    /// The model answers in prose; the UI renders it in the transcript. Used when the user asks
    /// *about* the current result set rather than for new SQL.
    Answer(AnswerText),
}

impl QueryPlan {
    /// Parse a model response: find the JSON block, deserialize it, then validate.
    pub fn from_response_text(text: &str) -> Result<Self, PlanError> {
        let json = extract_json_block(text).ok_or(PlanError::NoJson)?;
        let plan: QueryPlan = serde_json::from_str(json)?;
        plan.validate()?;
        Ok(plan)
    }

    /// Reject plans that parsed but are unusable.
    pub fn validate(&self) -> Result<(), PlanError> {
        match self {
            QueryPlan::Query(q) if q.sql.trim().is_empty() => {
                Err(PlanError::Invalid("query plan has empty sql".into()))
            }
            QueryPlan::Answer(a) if a.text.trim().is_empty() => {
                Err(PlanError::Invalid("answer plan has empty text".into()))
            }
            _ => Ok(()),
        }
    }

    /// The proposal, when this is a query plan.
    #[must_use]
    pub fn proposal(&self) -> Option<&QueryProposal> {
        match self {
            QueryPlan::Query(q) => Some(q),
            QueryPlan::Answer(_) => None,
        }
    }
}

/// `{"type":"query", ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryProposal {
    /// The statement to run. Streams into the confirm card token by token.
    pub sql: String,
    /// What the model *believes* the classification is. Advisory only — see
    /// [`QueryProposal::verified_classification`].
    #[serde(default)]
    pub classification: Classification,
    /// One or two sentences shown as the agent note on the card.
    #[serde(default)]
    pub explanation: String,
    /// Tables the statement touches, for the card's meta row.
    #[serde(default)]
    pub referenced_tables: Vec<String>,
    /// For writes: how many rows the model expects to change. The armed transaction rolls back
    /// when the real count disagrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_rowcount: Option<i64>,
    /// For writes: a statement that would undo this one, when constructible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse_sql: Option<String>,
}

impl QueryProposal {
    /// A minimal proposal, for tests and for hand-edited SQL that never came from the model.
    #[must_use]
    pub fn from_sql(sql: impl Into<String>) -> Self {
        let sql = sql.into();
        let classification = classify(&sql);
        Self {
            sql,
            classification,
            explanation: String::new(),
            referenced_tables: Vec::new(),
            expected_rowcount: None,
            inverse_sql: None,
        }
    }

    /// The classification that actually gates execution: recomputed locally from the SQL text.
    ///
    /// The model's `classification` field is never trusted — this is layer 2 of the write guard,
    /// and it is re-run after `e` edits the SQL in `$EDITOR`.
    #[must_use]
    pub fn verified_classification(&self) -> Classification {
        classify(&self.sql)
    }

    /// The full per-statement verdict. `sql` may hold several statements when they are all reads.
    #[must_use]
    pub fn report(&self) -> crate::ClassificationReport {
        crate::classify_report(&self.sql)
    }

    /// The statements to execute, in order.
    ///
    /// One element for an ordinary statement. Falls back to the raw text when nothing parsed, so
    /// the error surfaces from Postgres rather than from an empty batch.
    #[must_use]
    pub fn statements(&self) -> Vec<String> {
        let statements = self.report().statements_sql();
        if statements.is_empty() {
            vec![self.sql.clone()]
        } else {
            statements
        }
    }

    /// True when the model under-reported the risk. Worth surfacing on the card.
    #[must_use]
    pub fn model_understated_risk(&self) -> bool {
        self.verified_classification() > self.classification
    }

    /// Replace the SQL (after `$EDITOR`) and re-classify.
    pub fn replace_sql(&mut self, sql: impl Into<String>) {
        self.sql = sql.into();
        self.classification = classify(&self.sql);
    }
}

/// `{"type":"answer", "text": "..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerText {
    /// Prose rendered into the transcript.
    pub text: String,
}

/// Pull the first balanced JSON object out of a model response.
///
/// Skips ahead to a ```` ```json ```` fence when there is one, then brace-matches while respecting
/// string literals and escapes, so SQL containing `{` or `}` inside a string does not derail it.
#[must_use]
pub fn extract_json_block(text: &str) -> Option<&str> {
    let search_from = text.find("```json").map_or(0, |i| i + "```json".len());
    let rest = text.get(search_from..)?;
    let start = search_from + rest.find('{')?;

    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for (i, &c) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_string = false;
            }
            continue;
        }
        match c {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return text.get(start..=i);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_fenced_query_plan() {
        let raw = r#"Sure, here you go:

```json
{"type":"query","sql":"select 1","classification":"read","explanation":"trivial",
 "referenced_tables":[]}
```
"#;
        let plan = QueryPlan::from_response_text(raw).expect("should parse");
        let q = plan.proposal().expect("query variant");
        assert_eq!(q.sql, "select 1");
        assert_eq!(q.classification, Classification::Read);
    }

    #[test]
    fn parses_an_answer_plan() {
        let raw = r#"{"type":"answer","text":"row 3 has a null org_id"}"#;
        assert!(matches!(
            QueryPlan::from_response_text(raw),
            Ok(QueryPlan::Answer(_))
        ));
    }

    #[test]
    fn braces_inside_sql_strings_do_not_break_extraction() {
        let raw = r#"{"type":"query","sql":"select '{\"a\": 1}'::jsonb","classification":"read"}"#;
        let plan = QueryPlan::from_response_text(raw).expect("should parse");
        assert_eq!(
            plan.proposal().map(|q| q.sql.as_str()),
            Some(r#"select '{"a": 1}'::jsonb"#)
        );
    }

    #[test]
    fn missing_json_is_an_error() {
        assert!(matches!(
            QueryPlan::from_response_text("no json here"),
            Err(PlanError::NoJson)
        ));
    }

    #[test]
    fn empty_sql_is_rejected() {
        let raw = r#"{"type":"query","sql":"   ","classification":"read"}"#;
        assert!(matches!(
            QueryPlan::from_response_text(raw),
            Err(PlanError::Invalid(_))
        ));
    }

    #[test]
    fn local_classifier_overrides_a_lying_model() {
        let raw = r#"{"type":"query","sql":"delete from users","classification":"read"}"#;
        let plan = QueryPlan::from_response_text(raw).expect("should parse");
        let q = plan.proposal().expect("query variant");
        assert_eq!(q.verified_classification(), Classification::Dangerous);
        assert!(q.model_understated_risk());
    }
}
