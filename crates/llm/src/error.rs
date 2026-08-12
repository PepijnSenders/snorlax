//! Errors surfaced into the transcript as error lines.

use thiserror::Error;

/// Anything that can go wrong in a turn.
#[derive(Debug, Error)]
pub enum LlmError {
    /// Could not reach the endpoint. Usually means cliproxyapi is not running.
    #[error("could not reach {endpoint}: {source}")]
    Transport {
        /// The URL we tried.
        endpoint: String,
        /// The underlying reqwest error.
        #[source]
        source: reqwest::Error,
    },
    /// The endpoint answered with a non-2xx status.
    #[error("{status} from the model endpoint: {body}")]
    Status {
        /// HTTP status.
        status: u16,
        /// Response body, truncated.
        body: String,
    },
    /// The SSE stream was malformed or ended mid-message.
    #[error("malformed stream: {0}")]
    Stream(String),
    /// The model's final output could not be turned into a plan, even after the one retry.
    #[error("model did not produce a valid plan: {0}")]
    Plan(#[from] snorlax_core::PlanError),
    /// The model kept calling tools past `max_tool_rounds`.
    #[error("model exceeded {0} tool rounds without finalizing")]
    ToolLoopExhausted(u8),
    /// A tool call failed in a way the loop could not report back to the model.
    #[error(transparent)]
    Tool(#[from] snorlax_core::ToolError),
    /// The turn was cancelled by the user.
    #[error("cancelled")]
    Cancelled,
    /// The rustls crypto provider could not be installed.
    #[error("TLS setup failed: {0}")]
    Tls(String),
}
