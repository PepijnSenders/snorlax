//! The cliproxyapi client and the agent tool loop.
//!
//! Contract (see SPEC): `POST {endpoint}` with `x-api-key` and `anthropic-version: 2023-06-01`,
//! `"stream": true`, standard Anthropic `tools` array and `tool_result` continuation messages.

use futures::StreamExt;
use serde_json::json;
use snorlax_core::{ANTHROPIC_VERSION, LlmConfig, QueryPlan, ToolCall, ToolContext, log};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::error::LlmError;
use crate::prompt::PromptContext;
use crate::stream::{MessageAccumulator, SseDecoder, SseEvent};

/// A configured client. Cheap to clone; holds one pooled `reqwest::Client`.
#[derive(Clone)]
pub struct LlmClient {
    http: reqwest::Client,
    endpoint: String,
    api_key: String,
    model: String,
    max_tokens: u32,
    max_tool_rounds: u8,
}

impl LlmClient {
    /// Build a client for `config`.
    ///
    /// Installs the ring rustls crypto provider on first call (the process-wide default is only
    /// set once; a second call is a no-op, not an error).
    pub fn new(config: LlmConfig) -> Result<Self, LlmError> {
        // `install_default` only errors when a provider is already installed (by us, on a prior
        // client, or by something else in the process); either way there is nothing to do.
        let _ = rustls::crypto::ring::default_provider().install_default();

        let api_key = config.api_key_header().to_string();
        let http = reqwest::Client::builder()
            .build()
            .map_err(|e| LlmError::Tls(e.to_string()))?;

        Ok(Self {
            http,
            endpoint: config.endpoint,
            api_key,
            model: config.model,
            max_tokens: config.max_tokens,
            max_tool_rounds: config.max_tool_rounds,
        })
    }

    /// Swap the model for subsequent turns (`/model`).
    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
    }

    /// Model id currently in use.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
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
        let (tx, rx) = mpsc::unbounded_channel();
        let client = self.clone();
        let task = tokio::spawn(async move {
            client.run_turn(context, tools, tx).await;
        });
        Ok(TurnHandle { updates: rx, task })
    }

    /// Drive the whole tool loop for one turn, sending [`TurnUpdate`]s as they happen.
    ///
    /// Never returns an error: every failure is reported as `TurnUpdate::Failed` on `tx` so the
    /// caller only has to read the channel. `tx.send` errors (receiver dropped, i.e. the turn was
    /// cancelled) are ignored — there is nothing left to report to.
    async fn run_turn(
        &self,
        context: PromptContext,
        tools: ToolContext,
        tx: mpsc::UnboundedSender<TurnUpdate>,
    ) {
        let system = context.system_prompt();
        let mut messages = vec![json!({
            "role": "user",
            "content": context.user_message(),
        })];

        let mut retried = false;
        let mut round_no: u8 = 0;

        loop {
            round_no += 1;
            if round_no > self.max_tool_rounds.max(1) {
                let _ = tx.send(TurnUpdate::Failed(
                    LlmError::ToolLoopExhausted(self.max_tool_rounds).to_string(),
                ));
                return;
            }

            let body = json!({
                "model": self.model,
                "max_tokens": self.max_tokens,
                "system": system,
                "messages": messages,
                "tools": crate::tools::tools_array(),
                "stream": true,
            });

            let outcome = match self.round(body, &tx).await {
                Ok(outcome) => outcome,
                Err(err) => {
                    let _ = tx.send(TurnUpdate::Failed(err.to_string()));
                    return;
                }
            };

            match outcome {
                RoundOutcome::ToolCalls(calls) => {
                    let assistant_content: Vec<serde_json::Value> = calls
                        .iter()
                        .map(|(id, call)| {
                            json!({
                                "type": "tool_use",
                                "id": id,
                                "name": call.name(),
                                "input": tool_call_input(call),
                            })
                        })
                        .collect();
                    messages.push(json!({ "role": "assistant", "content": assistant_content }));

                    for (_, call) in &calls {
                        let _ = tx.send(TurnUpdate::ToolCall(call.clone()));
                    }

                    let responses = match crate::tools::run_round(&tools, &calls).await {
                        Ok(responses) => responses,
                        Err(err) => {
                            let _ = tx.send(TurnUpdate::Failed(err.to_string()));
                            return;
                        }
                    };
                    for response in &responses {
                        let tool = calls
                            .iter()
                            .find(|(id, _)| id == &response.call_id)
                            .map_or("unknown", |(_, call)| call.name());
                        if response.is_error {
                            log::warn(
                                "llm",
                                format!("tool {tool} failed: {}", response.content.trim()),
                            );
                        }
                        let _ = tx.send(TurnUpdate::ToolResult {
                            tool,
                            ok: !response.is_error,
                            detail: response
                                .is_error
                                .then(|| response.content.trim().to_string()),
                        });
                    }
                    messages.push(crate::tools::tool_results_message(&responses));
                }
                RoundOutcome::Text(text) => match crate::parse::parse_plan(&text) {
                    Ok(plan) => {
                        if log::enabled(log::Level::Trace) {
                            log::trace("llm", format!("final text: {text}"));
                        }
                        let _ = tx.send(TurnUpdate::Plan(Box::new(plan)));
                        return;
                    }
                    Err(err) if !retried => {
                        // The most common real failure: the model wrapped the plan in prose, or
                        // emitted a schema that does not validate. Keep the text that caused it.
                        log::warn("llm", format!("plan did not parse ({err}), retrying once"));
                        log::debug(
                            "llm",
                            format!("unparsed text: {}", truncate_chars(&text, 2_000)),
                        );
                        retried = true;
                        messages.push(json!({ "role": "assistant", "content": text }));
                        messages.push(
                            json!({ "role": "user", "content": crate::parse::retry_message(&err) }),
                        );
                    }
                    Err(err) => {
                        log::error("llm", format!("plan did not parse after retry: {err}"));
                        log::debug(
                            "llm",
                            format!("unparsed text: {}", truncate_chars(&text, 2_000)),
                        );
                        let _ = tx.send(TurnUpdate::Failed(LlmError::Plan(err).to_string()));
                        return;
                    }
                },
            }
        }
    }

    /// One round-trip of the loop: send the accumulated messages, stream the response, and either
    /// return a plan or the tool calls the model wants serviced.
    async fn round(
        &self,
        body: serde_json::Value,
        tx: &mpsc::UnboundedSender<TurnUpdate>,
    ) -> Result<RoundOutcome, LlmError> {
        log::debug(
            "llm",
            format!("POST {} model {}", self.endpoint, self.model),
        );
        if log::enabled(log::Level::Trace) {
            log::trace("llm", format!("request body: {body}"));
        }

        let response = self
            .http
            .post(&self.endpoint)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|source| {
                log::error("llm", format!("transport: {} — {source}", self.endpoint));
                LlmError::Transport {
                    endpoint: self.endpoint.clone(),
                    source,
                }
            })?;

        let status = response.status();
        if !status.is_success() {
            let body_text = response.text().await.unwrap_or_default();
            log::error("llm", format!("http {status}: {body_text}"));
            return Err(LlmError::Status {
                status: status.as_u16(),
                body: truncate_chars(&body_text, 2_000),
            });
        }

        let mut decoder = SseDecoder::new();
        let mut accumulator = MessageAccumulator::new();
        let mut byte_stream = response.bytes_stream();

        while let Some(chunk) = byte_stream.next().await {
            let chunk = chunk.map_err(|source| LlmError::Transport {
                endpoint: self.endpoint.clone(),
                source,
            })?;
            for event in decoder.push(&chunk)? {
                if let SseEvent::Error(message) = event {
                    return Err(LlmError::Stream(message));
                }
                if let Some(delta) = accumulator.apply(event) {
                    let _ = tx.send(TurnUpdate::Delta(delta));
                }
            }
        }
        decoder.finish()?;

        let tool_uses = accumulator.tool_uses();
        if !tool_uses.is_empty() {
            let calls = tool_uses
                .into_iter()
                .map(|(id, name, input)| {
                    crate::tools::parse_tool_use(&name, &input).map(|call| (id, call))
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(RoundOutcome::ToolCalls(calls));
        }

        Ok(RoundOutcome::Text(accumulator.text()))
    }
}

/// Reconstruct the `input` object for a tool-use block from the clamped/normalised [`ToolCall`],
/// so the assistant message we echo back matches the tool result we actually produced.
fn tool_call_input(call: &ToolCall) -> serde_json::Value {
    match call {
        ToolCall::DescribeTable { name } => json!({ "name": name }),
        ToolCall::SampleRows { table, limit } => json!({ "table": table, "limit": limit }),
        ToolCall::Explain { sql } => json!({ "sql": sql }),
        ToolCall::SearchHistory { query, limit } => json!({ "query": query, "limit": limit }),
    }
}

/// Truncate `s` to at most `max_chars` `char`s, never splitting a multi-byte codepoint.
fn truncate_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}…", &s[..idx]),
        None => s.to_string(),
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
    /// The background task driving the loop; aborted by [`TurnHandle::cancel`].
    task: JoinHandle<()>,
}

impl TurnHandle {
    /// Abandon the turn. The task stops on the next await point and drops the sender.
    pub fn cancel(self) {
        self.task.abort();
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
        /// The error the tool handed back, when it failed.
        detail: Option<String>,
    },
    /// The turn finished and the output validated.
    Plan(Box<QueryPlan>),
    /// The turn failed.
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_call_input_round_trips_through_from_parts() {
        let call = ToolCall::SampleRows {
            table: "commits".into(),
            limit: 3,
        };
        let input = tool_call_input(&call);
        let parsed = ToolCall::from_parts("sample_rows", &input).expect("round-trips");
        assert_eq!(parsed, call);
    }

    #[test]
    fn truncate_chars_never_splits_a_utf8_boundary() {
        let s = "sévère error message that keeps going well past the cap";
        let truncated = truncate_chars(s, 5);
        assert!(truncated.starts_with("sévèr"));
    }

    #[test]
    fn client_new_installs_the_crypto_provider_idempotently() {
        let config = LlmConfig::default();
        assert!(LlmClient::new(config.clone()).is_ok());
        // Building a second client must not error even though the provider is already set.
        assert!(LlmClient::new(config).is_ok());
    }

    #[test]
    fn set_model_and_model_round_trip() {
        let mut client = LlmClient::new(LlmConfig::default()).expect("builds");
        assert_eq!(client.model(), snorlax_core::DEFAULT_MODEL);
        client.set_model("claude-opus-5");
        assert_eq!(client.model(), "claude-opus-5");
    }
}
