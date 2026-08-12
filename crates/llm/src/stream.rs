//! Anthropic SSE decoding.
//!
//! Turns a byte stream into `message_start` / `content_block_delta` / `content_block_stop` /
//! `message_delta` / `message_stop` events, and accumulates them into content blocks. Streaming
//! is not an optimisation here — it is what makes SQL appear token by token in the confirm card.

use crate::error::LlmError;

/// One decoded SSE event from `/v1/messages`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseEvent {
    /// `message_start`.
    MessageStart,
    /// A new content block opened.
    ContentBlockStart {
        /// Block index within the message.
        index: usize,
        /// `"text"` or `"tool_use"`.
        kind: String,
        /// Anthropic's `id` for a `tool_use` block.
        tool_use_id: Option<String>,
        /// Tool name for a `tool_use` block.
        tool_name: Option<String>,
    },
    /// A delta on an open block: prose text or a fragment of the tool-input JSON.
    ContentBlockDelta {
        /// Block index.
        index: usize,
        /// The fragment.
        text: String,
    },
    /// A content block closed.
    ContentBlockStop {
        /// Block index.
        index: usize,
    },
    /// `message_delta`, carrying the stop reason.
    MessageDelta {
        /// `"end_turn"`, `"tool_use"`, `"max_tokens"`, ...
        stop_reason: Option<String>,
    },
    /// `message_stop`.
    MessageStop,
    /// An `error` event from the endpoint.
    Error(String),
    /// A `ping` or any event kind we do not model.
    Ignored,
}

/// Incremental SSE parser. Fed arbitrary byte chunks, yields whole events.
#[derive(Debug, Default)]
pub struct SseDecoder {
    _private: (),
}

impl SseDecoder {
    /// A fresh decoder.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk; returns every complete event it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, LlmError> {
        let _ = chunk;
        todo!("buffer, split on blank lines, parse `event:`/`data:` pairs as JSON")
    }

    /// Assert the stream ended cleanly.
    pub fn finish(self) -> Result<(), LlmError> {
        todo!("error if the buffer still holds a partial event")
    }
}

/// Accumulates [`SseEvent`]s into the message's finished content blocks.
#[derive(Debug, Default)]
pub struct MessageAccumulator {
    _private: (),
}

impl MessageAccumulator {
    /// A fresh accumulator.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one event. Returns the text delta, when this event carried prose worth streaming to
    /// the confirm card.
    pub fn apply(&mut self, event: SseEvent) -> Option<String> {
        let _ = event;
        todo!("route deltas into the right open block")
    }

    /// All text blocks concatenated — the candidate for plan parsing.
    #[must_use]
    pub fn text(&self) -> String {
        todo!("concatenate the accumulated text blocks")
    }

    /// Completed `tool_use` blocks as `(tool_use_id, name, input_json)`.
    #[must_use]
    pub fn tool_uses(&self) -> Vec<(String, String, serde_json::Value)> {
        todo!("parse each tool block's accumulated JSON input")
    }

    /// The stop reason from `message_delta`.
    #[must_use]
    pub fn stop_reason(&self) -> Option<&str> {
        todo!("return the recorded stop reason")
    }
}
