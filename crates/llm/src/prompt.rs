//! System-prompt assembly.
//!
//! The prompt carries, in this order: the app's rules and the output contract, the compacted
//! schema digest, recent history for this profile, and — when the user is asking *about* what is
//! on screen — a capped rendering of the current result set and any marked rows.

use snorlax_core::{HistoryEntry, ResultSet, SchemaDigest, SelectionContext, SessionPolicy};

/// Everything one turn needs in order to build its request body.
#[derive(Debug, Clone)]
pub struct PromptContext {
    /// What the user typed.
    pub prompt: String,
    /// Pre-rendered digest text (`snorlax_db::digest::render_digest`), when the sync succeeded.
    pub schema_digest: Option<String>,
    /// Recent history for this profile, newest first.
    pub recent_history: Vec<HistoryEntry>,
    /// The result set currently in the pane, for "which of these looks wrong?".
    pub current_results: Option<ResultSet>,
    /// Rows the user marked and attached.
    pub selection: Option<SelectionContext>,
    /// Session policy, so the prompt can tell the model what it may propose.
    pub policy: SessionPolicy,
}

impl PromptContext {
    /// Assemble the full system prompt.
    #[must_use]
    pub fn system_prompt(&self) -> String {
        todo!("concatenate the rules, output contract, digest, history and result context")
    }

    /// The user message for this turn, including the attached selection when there is one.
    #[must_use]
    pub fn user_message(&self) -> String {
        todo!("render the prompt plus any attached rows")
    }
}

/// The invariant part of the system prompt: role, safety rules, and the exact output contract the
/// parser expects.
pub const SYSTEM_RULES: &str = "\
You are the SQL agent inside snorlax, a Postgres TUI. You translate the user's request into one \
PostgreSQL statement, or answer in prose when they are asking about results already on screen.

Rules:
- Propose exactly one statement. Never chain statements with semicolons.
- Never propose SET, BEGIN/COMMIT/ROLLBACK, GRANT/REVOKE or COPY: the app refuses them.
- Prefer a WHERE clause on every UPDATE and DELETE. An unbounded one is refused by the app.
- Use the tools when the compact schema digest is not enough. They are read-only.
- For writes, fill in expected_rowcount and inverse_sql whenever you can; the app rolls the \
transaction back when the real rowcount disagrees.

End your turn with exactly one fenced JSON block and nothing after it:

```json
{\"type\":\"query\",\"sql\":\"…\",\"classification\":\"read|write|ddl|dangerous\",\
\"explanation\":\"…\",\"referenced_tables\":[\"…\"],\"expected_rowcount\":null,\"inverse_sql\":null}
```

or

```json
{\"type\":\"answer\",\"text\":\"…\"}
```
";

/// Rendering budget for the digest section, in characters.
pub const DIGEST_BUDGET: usize = 60_000;
/// How many history entries ride along at startup.
pub const HISTORY_WINDOW: usize = 20;
/// Rows of the current result set included as context.
pub const RESULT_CONTEXT_ROWS: usize = 50;
/// Character cap on the result-set context block.
pub const RESULT_CONTEXT_CHARS: usize = 12_000;

/// Render the recent-history section.
#[must_use]
pub fn render_history(entries: &[HistoryEntry]) -> String {
    let _ = entries;
    todo!("render each entry as prompt + sql + outcome, newest first, capped at HISTORY_WINDOW")
}

/// Render the current-results section.
#[must_use]
pub fn render_results(results: &ResultSet) -> String {
    let _ = results;
    todo!("delegate to ResultSet::to_context_block with the budgets above")
}

/// Render the schema section, truncating tables that do not fit the budget.
#[must_use]
pub fn render_schema(digest: &SchemaDigest, rendered: &str) -> String {
    let _ = (digest, rendered);
    todo!("wrap the rendered digest in a header, truncating to DIGEST_BUDGET")
}
