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
///
/// Events are delimited by a blank line (`"\n\n"`); each event may carry one or more `data:`
/// lines (joined with `"\n"` per the SSE spec) whose payload is JSON. Routing is keyed off the
/// JSON body's own `"type"` field rather than the `event:` line, since that is what Anthropic's
/// wire format actually varies on.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
}

impl SseDecoder {
    /// A fresh decoder.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk; returns every complete event it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, LlmError> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(pos) = find_double_newline(&self.buffer) {
            let rest = self.buffer.split_off(pos + 2);
            let block = std::mem::replace(&mut self.buffer, rest);
            let content = &block[..block.len() - 2];
            if let Some(event) = parse_block(content)? {
                events.push(event);
            }
        }
        Ok(events)
    }

    /// Assert the stream ended cleanly.
    pub fn finish(self) -> Result<(), LlmError> {
        if self.buffer.iter().all(u8::is_ascii_whitespace) {
            Ok(())
        } else {
            Err(LlmError::Stream(
                "stream ended mid-message (unterminated SSE event)".to_string(),
            ))
        }
    }
}

/// Find the byte offset of the first `"\n\n"` in `buf`, if any.
fn find_double_newline(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\n\n")
}

/// Parse one blank-line-delimited SSE block into an event, when it carries a `data:` payload.
fn parse_block(block: &[u8]) -> Result<Option<SseEvent>, LlmError> {
    let text = String::from_utf8_lossy(block);
    let mut data_lines: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
        // `event:` / `id:` / `retry:` / comment lines are ignored: routing is keyed off the
        // JSON payload's own `type` field.
    }
    if data_lines.is_empty() {
        return Ok(None);
    }
    let data = data_lines.join("\n");
    let value: serde_json::Value = serde_json::from_str(&data)
        .map_err(|e| LlmError::Stream(format!("malformed SSE data: {e}")))?;
    Ok(Some(parse_data_json(&value)))
}

fn index_of(value: &serde_json::Value) -> usize {
    value
        .get("index")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0) as usize
}

fn parse_data_json(value: &serde_json::Value) -> SseEvent {
    let kind = value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    match kind {
        "message_start" => SseEvent::MessageStart,
        "content_block_start" => {
            let index = index_of(value);
            let empty = serde_json::Value::Null;
            let block = value.get("content_block").unwrap_or(&empty);
            let block_kind = block
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("text")
                .to_string();
            let tool_use_id = block
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let tool_name = block
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            SseEvent::ContentBlockStart {
                index,
                kind: block_kind,
                tool_use_id,
                tool_name,
            }
        }
        "content_block_delta" => {
            let index = index_of(value);
            let empty = serde_json::Value::Null;
            let delta = value.get("delta").unwrap_or(&empty);
            let delta_kind = delta
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let text = match delta_kind {
                "text_delta" => delta
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(""),
                "input_json_delta" => delta
                    .get("partial_json")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(""),
                _ => "",
            }
            .to_string();
            SseEvent::ContentBlockDelta { index, text }
        }
        "content_block_stop" => SseEvent::ContentBlockStop {
            index: index_of(value),
        },
        "message_delta" => {
            let stop_reason = value
                .get("delta")
                .and_then(|d| d.get("stop_reason"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            SseEvent::MessageDelta { stop_reason }
        }
        "message_stop" => SseEvent::MessageStop,
        "error" => {
            let message = value
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown error from model endpoint")
                .to_string();
            SseEvent::Error(message)
        }
        _ => SseEvent::Ignored,
    }
}

#[derive(Debug, Clone)]
enum BlockKind {
    Text,
    ToolUse { id: String, name: String },
}

#[derive(Debug, Clone)]
struct Block {
    kind: BlockKind,
    buf: String,
}

/// Accumulates [`SseEvent`]s into the message's finished content blocks.
#[derive(Debug, Default)]
pub struct MessageAccumulator {
    blocks: Vec<Option<Block>>,
    stop_reason: Option<String>,
}

impl MessageAccumulator {
    /// A fresh accumulator.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one event. Returns the text delta, when this event carried prose worth streaming to
    /// the confirm card.
    ///
    /// `SseEvent::Error` is not handled here — callers intercept it straight out of the decoder
    /// and turn it into an `LlmError` before it ever reaches the accumulator.
    pub fn apply(&mut self, event: SseEvent) -> Option<String> {
        match event {
            SseEvent::ContentBlockStart {
                index,
                kind,
                tool_use_id,
                tool_name,
            } => {
                let block = if kind == "tool_use" {
                    Block {
                        kind: BlockKind::ToolUse {
                            id: tool_use_id.unwrap_or_default(),
                            name: tool_name.unwrap_or_default(),
                        },
                        buf: String::new(),
                    }
                } else {
                    Block {
                        kind: BlockKind::Text,
                        buf: String::new(),
                    }
                };
                if self.blocks.len() <= index {
                    self.blocks.resize_with(index + 1, || None);
                }
                self.blocks[index] = Some(block);
                None
            }
            SseEvent::ContentBlockDelta { index, text } => {
                let Some(Some(block)) = self.blocks.get_mut(index) else {
                    return None;
                };
                block.buf.push_str(&text);
                matches!(block.kind, BlockKind::Text).then_some(text)
            }
            SseEvent::MessageDelta { stop_reason } => {
                if stop_reason.is_some() {
                    self.stop_reason = stop_reason;
                }
                None
            }
            SseEvent::MessageStart
            | SseEvent::ContentBlockStop { .. }
            | SseEvent::MessageStop
            | SseEvent::Error(_)
            | SseEvent::Ignored => None,
        }
    }

    /// All text blocks concatenated — the candidate for plan parsing.
    #[must_use]
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .flatten()
            .filter(|b| matches!(b.kind, BlockKind::Text))
            .map(|b| b.buf.as_str())
            .collect::<Vec<_>>()
            .concat()
    }

    /// Completed `tool_use` blocks as `(tool_use_id, name, input_json)`.
    #[must_use]
    pub fn tool_uses(&self) -> Vec<(String, String, serde_json::Value)> {
        self.blocks
            .iter()
            .flatten()
            .filter_map(|b| match &b.kind {
                BlockKind::ToolUse { id, name } => {
                    let input = if b.buf.trim().is_empty() {
                        serde_json::json!({})
                    } else {
                        serde_json::from_str(&b.buf).unwrap_or(serde_json::Value::Null)
                    };
                    Some((id.clone(), name.clone(), input))
                }
                BlockKind::Text => None,
            })
            .collect()
    }

    /// The stop reason from `message_delta`.
    #[must_use]
    pub fn stop_reason(&self) -> Option<&str> {
        self.stop_reason.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed a fixture stream in arbitrary-sized chunks and return the decoded events.
    fn decode_all(chunks: &[&[u8]]) -> Vec<SseEvent> {
        let mut decoder = SseDecoder::new();
        let mut events = Vec::new();
        for chunk in chunks {
            events.extend(decoder.push(chunk).expect("push succeeds"));
        }
        decoder.finish().expect("stream ends cleanly");
        events
    }

    const TEXT_FIXTURE: &str = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\"}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: ping\n",
        "data: {\"type\": \"ping\"}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"SELECT \"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"1\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    #[test]
    fn decodes_a_full_text_turn_in_one_chunk() {
        let events = decode_all(&[TEXT_FIXTURE.as_bytes()]);
        let mut acc = MessageAccumulator::new();
        let mut deltas = Vec::new();
        for event in events {
            if let Some(d) = acc.apply(event) {
                deltas.push(d);
            }
        }
        assert_eq!(deltas, vec!["SELECT ".to_string(), "1".to_string()]);
        assert_eq!(acc.text(), "SELECT 1");
        assert_eq!(acc.stop_reason(), Some("end_turn"));
        assert!(acc.tool_uses().is_empty());
    }

    #[test]
    fn decodes_the_same_stream_split_across_arbitrary_byte_boundaries() {
        let bytes = TEXT_FIXTURE.as_bytes();
        // Split into 7-byte chunks: exercises events straddling multiple `push` calls.
        let chunks: Vec<&[u8]> = bytes.chunks(7).collect();
        let events = decode_all(&chunks);
        let mut acc = MessageAccumulator::new();
        for event in events {
            acc.apply(event);
        }
        assert_eq!(acc.text(), "SELECT 1");
        assert_eq!(acc.stop_reason(), Some("end_turn"));
    }

    #[test]
    fn decodes_a_tool_use_block() {
        let fixture = concat!(
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":",
            "{\"type\":\"tool_use\",\"id\":\"toolu_01\",\"name\":\"describe_table\",\"input\":{}}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":",
            "{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"name\\\":\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":",
            "{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"commits\\\"}\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        );
        let events = decode_all(&[fixture.as_bytes()]);
        let mut acc = MessageAccumulator::new();
        for event in events {
            // tool-input deltas must not be surfaced as text deltas to the confirm card.
            assert!(acc.apply(event).is_none());
        }
        let uses = acc.tool_uses();
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].0, "toolu_01");
        assert_eq!(uses[0].1, "describe_table");
        assert_eq!(uses[0].2, serde_json::json!({"name": "commits"}));
        assert!(acc.text().is_empty());
    }

    #[test]
    fn error_event_is_decoded_but_not_swallowed_by_the_accumulator() {
        let fixture = "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"overloaded\"}}\n\n";
        let events = decode_all(&[fixture.as_bytes()]);
        assert_eq!(events, vec![SseEvent::Error("overloaded".to_string())]);
    }

    #[test]
    fn unterminated_trailing_event_fails_finish() {
        let mut decoder = SseDecoder::new();
        decoder
            .push(b"data: {\"type\":\"message_start\"}\n\n")
            .unwrap();
        decoder
            .push(b"data: {\"type\":\"content_block_delta\"")
            .unwrap();
        assert!(matches!(decoder.finish(), Err(LlmError::Stream(_))));
    }

    #[test]
    fn malformed_json_in_a_data_line_is_a_stream_error() {
        let mut decoder = SseDecoder::new();
        let result = decoder.push(b"data: {not json}\n\n");
        assert!(matches!(result, Err(LlmError::Stream(_))));
    }

    #[test]
    fn empty_buffer_finishes_cleanly() {
        assert!(SseDecoder::new().finish().is_ok());
    }
}
