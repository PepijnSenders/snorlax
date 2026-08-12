//! Bridging `snorlax_core::TOOL_SPECS` to the Anthropic wire format, and running one round of
//! tool calls.

use snorlax_core::{ToolCall, ToolContext, ToolResponse};

use crate::error::LlmError;

/// Render [`snorlax_core::TOOL_SPECS`] as the request body's `tools` array.
///
/// Each spec's `input_schema` is a `&'static str` literal, so malformed JSON here is a bug in
/// `core`, not something a caller can trigger at runtime. A unit test below asserts every entry
/// parses; if one somehow doesn't, that entry is dropped rather than panicking the request path
/// (see `no unwrap/expect outside tests`).
#[must_use]
pub fn tools_array() -> serde_json::Value {
    serde_json::Value::Array(
        snorlax_core::TOOL_SPECS
            .iter()
            .filter_map(|spec| {
                let schema: serde_json::Value = serde_json::from_str(spec.input_schema).ok()?;
                Some(serde_json::json!({
                    "name": spec.name,
                    "description": spec.description,
                    "input_schema": schema,
                }))
            })
            .collect(),
    )
}

/// Parse a `tool_use` content block into a call.
pub fn parse_tool_use(
    name: &str,
    input: &serde_json::Value,
) -> Result<ToolCall, snorlax_core::ToolError> {
    ToolCall::from_parts(name, input)
}

/// Run every call the model asked for and build the `tool_result` blocks.
///
/// A failing tool becomes a `tool_result` with `is_error: true` rather than aborting the turn —
/// the model gets a chance to recover (wrong table name, unparseable SQL in `explain`).
pub async fn run_round(
    tools: &ToolContext,
    calls: &[(String, ToolCall)],
) -> Result<Vec<ToolResponse>, LlmError> {
    let mut responses = Vec::with_capacity(calls.len());
    for (call_id, call) in calls {
        let (content, is_error) = match tools.dispatch(call).await {
            Ok(text) => (text, false),
            Err(err) => (err.to_string(), true),
        };
        responses.push(ToolResponse {
            call_id: call_id.clone(),
            content,
            is_error,
        });
    }
    Ok(responses)
}

/// Render `tool_result` blocks as the `content` of the next user message.
#[must_use]
pub fn tool_results_message(responses: &[ToolResponse]) -> serde_json::Value {
    serde_json::json!({
        "role": "user",
        "content": responses
            .iter()
            .map(|r| {
                serde_json::json!({
                    "type": "tool_result",
                    "tool_use_id": r.call_id,
                    "content": r.content,
                    "is_error": r.is_error,
                })
            })
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_array_has_one_entry_per_spec_with_parsed_schemas() {
        let arr = tools_array();
        let entries = arr.as_array().expect("array");
        assert_eq!(entries.len(), snorlax_core::TOOL_SPECS.len());
        for (entry, spec) in entries.iter().zip(snorlax_core::TOOL_SPECS) {
            assert_eq!(entry["name"], spec.name);
            assert_eq!(entry["description"], spec.description);
            assert!(entry["input_schema"].is_object());
        }
    }

    #[tokio::test]
    async fn run_round_turns_a_tool_error_into_an_is_error_response_not_a_failure() {
        struct FailingSchema;
        #[async_trait::async_trait]
        impl snorlax_core::SchemaTools for FailingSchema {
            async fn describe_table(
                &self,
                _table: &str,
            ) -> Result<String, snorlax_core::ToolError> {
                Err(snorlax_core::ToolError::Failed {
                    tool: "describe_table".into(),
                    message: "no such table".into(),
                })
            }
            async fn sample_rows(
                &self,
                _table: &str,
                _limit: u8,
            ) -> Result<snorlax_core::ResultSet, snorlax_core::ToolError> {
                unreachable!()
            }
            async fn explain(&self, _sql: &str) -> Result<String, snorlax_core::ToolError> {
                unreachable!()
            }
        }
        struct NoHistory;
        #[async_trait::async_trait]
        impl snorlax_core::HistoryTools for NoHistory {
            async fn search_history(
                &self,
                _query: &str,
                _limit: usize,
            ) -> Result<Vec<snorlax_core::HistoryEntry>, snorlax_core::ToolError> {
                Ok(Vec::new())
            }
        }

        let ctx = ToolContext::new(
            std::sync::Arc::new(FailingSchema),
            std::sync::Arc::new(NoHistory),
        );
        let calls = vec![(
            "toolu_1".to_string(),
            ToolCall::DescribeTable {
                name: "ghosts".into(),
            },
        )];
        let responses = run_round(&ctx, &calls)
            .await
            .expect("run_round never errors itself");
        assert_eq!(responses.len(), 1);
        assert!(responses[0].is_error);
        assert!(responses[0].content.contains("no such table"));
    }

    #[test]
    fn tool_results_message_is_a_single_user_message_with_one_block_per_response() {
        let responses = vec![
            ToolResponse {
                call_id: "a".into(),
                content: "ok".into(),
                is_error: false,
            },
            ToolResponse {
                call_id: "b".into(),
                content: "boom".into(),
                is_error: true,
            },
        ];
        let msg = tool_results_message(&responses);
        assert_eq!(msg["role"], "user");
        let content = msg["content"].as_array().expect("array");
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "tool_result");
        assert_eq!(content[0]["tool_use_id"], "a");
        assert_eq!(content[1]["is_error"], true);
    }
}
