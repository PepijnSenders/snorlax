//! `snorlax-llm` — the cliproxyapi client and the agent tool loop.
//!
//! Talks to an Anthropic-compatible `/v1/messages` endpoint over streaming SSE, assembles the
//! system prompt from the schema digest + recent history + the current result set, runs the tool
//! loop, and parses the model's final structured output into a `snorlax_core::QueryPlan`.
//!
//! It reaches the database and the history store only through the `SchemaTools` / `HistoryTools`
//! traits defined in `snorlax-core`, so it depends on neither `snorlax-db` nor `snorlax-store`.

pub mod client;
pub mod error;
pub mod models;
pub mod parse;
pub mod prompt;
pub mod stream;
pub mod tools;

pub use client::{LlmClient, TurnHandle, TurnUpdate};
pub use error::LlmError;
