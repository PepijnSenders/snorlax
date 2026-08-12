//! Bridging `snorlax_core::TOOL_SPECS` to the Anthropic wire format, and running one round of
//! tool calls.

use snorlax_core::{ToolCall, ToolContext, ToolResponse};

use crate::error::LlmError;

/// Render [`snorlax_core::TOOL_SPECS`] as the request body's `tools` array.
#[must_use]
pub fn tools_array() -> serde_json::Value {
    todo!("map each ToolSpec to an object of name, description and parsed input_schema")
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
    let _ = (tools, calls);
    todo!("dispatch each call, wrapping errors into is_error results")
}

/// Render `tool_result` blocks as the `content` of the next user message.
#[must_use]
pub fn tool_results_message(responses: &[ToolResponse]) -> serde_json::Value {
    let _ = responses;
    todo!("build a user message whose content is one tool_result block per response")
}
