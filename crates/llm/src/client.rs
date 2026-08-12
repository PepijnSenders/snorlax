//! The cliproxyapi client and the agent tool loop.
//!
//! Contract (see SPEC): `POST {endpoint}` with `x-api-key` and `anthropic-version: 2023-06-01`,
//! `"stream": true`, standard Anthropic `tools` array and `tool_result` continuation messages.

use snorlax_core::{LlmConfig, QueryPlan, ToolCall, ToolContext};
use tokio::sync::mpsc;

use crate::error::LlmError;
use crate::prompt::PromptContext;

/// A configured client. Cheap to clone; holds one pooled `reqwest::Client`.
#[derive(Clone)]
pub struct LlmClient {
    _private: (),
}

impl LlmClient {
    /// Build a client for `config`.
    ///
    /// Installs the ring rustls crypto provider on first call (the process-wide default is only
    /// set once; a second call is a no-op, not an error).
    pub fn new(config: LlmConfig) -> Result<Self, LlmError> {
        let _ = config;
        todo!("install the crypto provider, build the reqwest client with the default headers")
    }

    /// Swap the model for subsequent turns (`/model`).
    pub fn set_model(&mut self, model: impl Into<String>) {
        let _ = model.into();
        todo!("update the stored model id")
    }

    /// Model id currently in use.
    #[must_use]
    pub fn model(&self) -> &str {
        todo!("return the stored model id")
    }

    /// Start a turn.
    ///
    /// Returns immediately with a [`TurnHandle`]; deltas, tool calls and the final plan arrive on
    /// its receiver so the TUI can stream SQL into the confirm card as it is produced. Tool calls
    /// are dispatched through `tools` inside the loop, up to `config.max_tool_rounds` rounds.
    pub async fn start_turn(
        &self,
        context: PromptContext,
        tools: ToolContext,
    ) -> Result<TurnHandle, LlmError> {
        let _ = (context, tools);
        todo!("spawn the streaming request + tool loop task and hand back its receiver")
    }

    /// One round-trip of the loop: send the accumulated messages, stream the response, and either
    /// return a plan or the tool calls the model wants serviced.
    #[allow(
        dead_code,
        reason = "called from start_turn's loop, which is still todo!()"
    )]
    async fn round(&self, body: serde_json::Value) -> Result<RoundOutcome, LlmError> {
        let _ = body;
        todo!("POST with stream:true, feed the SSE parser, assemble content blocks")
    }
}

/// What one round of the loop produced.
#[derive(Debug)]
pub enum RoundOutcome {
    /// The model finished its turn with text; parse it into a plan.
    Text(String),
    /// The model wants tools run before it will finalize.
    ToolCalls(Vec<(String, ToolCall)>),
}

/// Live handle on an in-flight turn.
pub struct TurnHandle {
    /// Updates as they arrive.
    pub updates: mpsc::UnboundedReceiver<TurnUpdate>,
}

impl TurnHandle {
    /// Abandon the turn. The task stops on the next await point and drops the sender.
    pub fn cancel(self) {
        todo!("signal the cancellation token and drop the receiver")
    }
}

/// One event out of a turn. The TUI maps these onto `snorlax_core::AppEvent`s.
#[derive(Debug, Clone)]
pub enum TurnUpdate {
    /// A chunk of text (prose, or the SQL streaming into the confirm card).
    Delta(String),
    /// The model asked for a tool; render a spinner line.
    ToolCall(ToolCall),
    /// A tool round-trip finished.
    ToolResult {
        /// Which tool.
        tool: &'static str,
        /// False when the tool returned an error to the model.
        ok: bool,
    },
    /// The turn finished and the output validated.
    Plan(Box<QueryPlan>),
    /// The turn failed.
    Failed(String),
}
