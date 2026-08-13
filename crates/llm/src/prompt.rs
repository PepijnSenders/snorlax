//! System-prompt assembly.
//!
//! The prompt carries, in this order: the app's rules and the output contract, the compacted
//! schema digest, recent history for this profile, and — when the user is asking *about* what is
//! on screen — a capped rendering of the current result set and any marked rows.

use snorlax_core::{
    HistoryEntry, ResultSet, SchemaDigest, SelectionContext, SessionPolicy, WritePolicy,
};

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
        let mut out = String::new();
        out.push_str(SYSTEM_RULES);
        out.push('\n');
        out.push_str(&render_policy(&self.policy));
        out.push('\n');

        if let Some(digest) = &self.schema_digest {
            out.push_str(digest);
            if !digest.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }

        let history = render_history(&self.recent_history);
        if !history.is_empty() {
            out.push_str(&history);
            out.push('\n');
        }

        if let Some(results) = &self.current_results {
            out.push_str(&render_results(results));
            out.push('\n');
        }

        out
    }

    /// The user message for this turn, including the attached selection when there is one.
    #[must_use]
    pub fn user_message(&self) -> String {
        let mut out = self.prompt.clone();
        if let Some(selection) = &self.selection {
            if !selection.is_empty() {
                out.push_str("\n\n");
                out.push_str(&render_selection(selection));
            }
        }
        out
    }
}

/// The user message for a post-result check.
///
/// Framed as a question about a result already on screen, so it lands in the same contract the
/// parser already understands: an `answer` when the result stands, a `query` when a different
/// statement would genuinely answer the question better. The rows themselves reach the model
/// through `PromptContext::current_results`, like any other on-screen result.
#[must_use]
pub fn reflection_message(prompt: &str, sql: &str) -> String {
    format!(
        "This is a review step, not a new request from the user.\n\n\
         They asked: {prompt}\n\n\
         I ran:\n{sql}\n\n\
         The result is on screen (see the context above).\n\n\
         Does that result actually answer what they asked?\n\n\
         Never assert that a column is empty unless you have checked. A result with no rows says \
         nothing about which columns hold data — the filter simply matched nothing, which is very \
         often the honest answer (there really are no commits from that year). The digest marks \
         genuinely empty columns ⌀always-null; anything not marked has data. If you need to know \
         more, call sample_rows or run a count through explain before claiming anything.\n\n\
         If the result answers the question — including when the honest answer is that nothing \
         matched — reply with an `answer` plan whose text is exactly OK, nothing else. Only when \
         a different statement would genuinely answer it better, reply with a `query` plan for \
         that statement and put the reason in its explanation, phrased for the user in one \
         sentence (for example: \"author_name is null for every commit; owner_user_id \
         identifies the committer\"). Do not suggest cosmetic rewrites, and do not invent a \
         problem to justify a suggestion."
    )
}

/// The invariant part of the system prompt: role, safety rules, and the exact output contract the
/// parser expects.
pub const SYSTEM_RULES: &str = "\
You are the SQL agent inside snorlax, a Postgres TUI. You translate the user's request into one \
PostgreSQL statement, or answer in prose when they are asking about results already on screen.

Rules:
- One statement answers most requests. When the user genuinely asks for two unrelated result \
sets (\"the newest commits and the newest sessions\"), send several SELECTs separated by \
semicolons instead of forcing them into a UNION with invented shared columns — each one becomes \
its own tab, keeping its own columns and types. Do not split a request that one statement \
already answers.
- A multi-statement proposal must be reads only. Anything that writes has to be proposed on its \
own; the app refuses a batch that is not entirely read-only.
- Never propose SET, BEGIN/COMMIT/ROLLBACK, GRANT/REVOKE or COPY: the app refuses them.
- Prefer a WHERE clause on every UPDATE and DELETE. An unbounded one is refused by the app.
- Use the tools when the compact schema digest is not enough. They are read-only.
- A column marked ⌀always-null holds no data in any row, and ⌀mostly-null in almost none. Never \
group, filter or order by one — the query will look right and answer nothing. Find the column \
that actually carries the information (an id, an email, an owner) and use that instead, saying \
which you chose.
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

/// Render the session-policy line: what the model is and is not allowed to propose right now.
fn render_policy(policy: &SessionPolicy) -> String {
    let writes = match policy.writes {
        WritePolicy::UnlockPerStatement => {
            "writes may be proposed; the app requires the user to type \"unlock\" before any \
             WRITE, DDL or DANGEROUS statement runs"
        }
        WritePolicy::Never => {
            "this profile is read-only — never propose a write, it will be refused"
        }
    };
    let danger = if policy.allow_danger {
        "DANGEROUS statements may be proposed but still require unlock"
    } else {
        "DANGEROUS statements (DROP, TRUNCATE, unqualified UPDATE/DELETE) are refused outright \
         on this profile — do not propose them"
    };
    format!(
        "Session: profile `{}`, confirm mode `{}`. {writes}. {danger}.\n",
        policy.profile_name,
        policy.confirm_mode.label(),
    )
}

/// Render the recent-history section.
#[must_use]
pub fn render_history(entries: &[HistoryEntry]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::from("## Recent history (this profile, newest first)\n\n");
    for entry in entries.iter().take(HISTORY_WINDOW) {
        let prompt = entry.prompt.as_deref().unwrap_or("(no prompt)");
        out.push_str(&format!(
            "- [{}] {} — {}",
            entry.badge(),
            prompt,
            entry.outcome.stats()
        ));
        if let Some(sql) = &entry.sql {
            out.push_str(&format!("\n  `{sql}`"));
        }
        out.push('\n');
    }
    out
}

/// Render the current-results section.
#[must_use]
pub fn render_results(results: &ResultSet) -> String {
    let mut out = String::from("## Current result set on screen\n\n");
    out.push_str(&results.to_context_block(RESULT_CONTEXT_ROWS, RESULT_CONTEXT_CHARS));
    out
}

/// Render the attached-selection section of the user message.
fn render_selection(selection: &SelectionContext) -> String {
    let mut out = format!(
        "Attached rows (marked by the user, {} total):\n",
        selection.len()
    );
    out.push_str(&selection.columns.join(" | "));
    out.push('\n');
    for row in &selection.rows {
        let width = selection.columns.len().max(row.cells.len());
        let line: Vec<&str> = (0..width).map(|i| row.display(i, "NULL")).collect();
        out.push_str(&line.join(" | "));
        out.push('\n');
    }
    out
}

/// Render the schema section, truncating tables that do not fit the budget.
#[must_use]
pub fn render_schema(digest: &SchemaDigest, rendered: &str) -> String {
    let stats = digest.stats();
    let mut out = format!(
        "## Schema digest — {} · {} tables · {} enums · hash {}\n\n",
        digest.database,
        stats.tables,
        stats.enums,
        digest.hash.short()
    );
    let truncated = truncate_chars(rendered, DIGEST_BUDGET);
    out.push_str(truncated);
    if truncated.len() < rendered.len() {
        out.push_str("\n… (schema truncated to fit context budget)\n");
    }
    out
}

/// Truncate `s` to at most `max_chars` `char`s, never splitting a multi-byte codepoint.
fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{ColumnMeta, Config, HistoryOutcome, Profile, Row, SchemaHash, TableDigest};

    fn policy() -> SessionPolicy {
        SessionPolicy::from_profile("dev", &Profile::default(), &Default::default())
    }

    fn context() -> PromptContext {
        PromptContext {
            prompt: "show me the orgs created in the last 7 days".to_string(),
            schema_digest: Some("## Schema digest\n\norganizations ≈1.2k rows\n".to_string()),
            recent_history: vec![HistoryEntry {
                id: 1,
                profile: "dev".into(),
                session_id: "s1".into(),
                created_at: 0,
                prompt: Some("dead orgs but active daemon".into()),
                sql: Some("select 1".into()),
                classification: snorlax_core::Classification::Read,
                outcome: HistoryOutcome::Ok {
                    rows: 7,
                    duration_ms: 1200,
                },
            }],
            current_results: None,
            selection: None,
            policy: policy(),
        }
    }

    #[test]
    fn system_prompt_carries_rules_digest_and_history_in_order() {
        let prompt = context().system_prompt();
        let rules_at = prompt.find("You are the SQL agent").expect("rules present");
        let digest_at = prompt.find("Schema digest").expect("digest present");
        let history_at = prompt.find("Recent history").expect("history present");
        assert!(rules_at < digest_at, "rules must precede the schema digest");
        assert!(digest_at < history_at, "schema must precede history");
        assert!(prompt.contains("dead orgs but active daemon"));
        assert!(prompt.contains("profile `dev`"));
    }

    #[test]
    fn writes_never_policy_is_stated_plainly() {
        let mut ctx = context();
        ctx.policy = SessionPolicy::from_profile(
            "prod",
            &Profile {
                writes: WritePolicy::Never,
                ..Profile::default()
            },
            &Default::default(),
        );
        let prompt = ctx.system_prompt();
        assert!(prompt.contains("this profile is read-only"));
    }

    #[test]
    fn user_message_appends_the_attached_selection() {
        let mut ctx = context();
        ctx.prompt = "compare these".to_string();
        ctx.selection = Some(SelectionContext {
            columns: vec!["name".into(), "commits".into()],
            rows: vec![Row::new(vec![
                Some("example-ui".into()),
                Some("903".into()),
            ])],
        });
        let msg = ctx.user_message();
        assert!(msg.starts_with("compare these"));
        assert!(msg.contains("Attached rows"));
        assert!(msg.contains("example-ui | 903"));
    }

    #[test]
    fn user_message_with_no_selection_is_just_the_prompt() {
        let ctx = context();
        assert_eq!(ctx.user_message(), ctx.prompt);
    }

    #[test]
    fn render_results_delegates_to_result_set_context_block() {
        let rs = ResultSet {
            columns: vec![ColumnMeta::new("id", "uuid")],
            rows: vec![Row::new(vec![Some("1".into())])],
            elapsed_ms: 5,
            ..ResultSet::default()
        };
        let block = render_results(&rs);
        assert!(block.contains("Current result set on screen"));
        assert!(block.contains("id\n1\n"));
    }

    #[test]
    fn render_history_caps_at_the_history_window() {
        let entries: Vec<HistoryEntry> = (0..HISTORY_WINDOW + 5)
            .map(|i| HistoryEntry {
                id: i as i64,
                profile: "dev".into(),
                session_id: "s1".into(),
                created_at: i as i64,
                prompt: Some(format!("query {i}")),
                sql: None,
                classification: snorlax_core::Classification::Read,
                outcome: HistoryOutcome::Answered,
            })
            .collect();
        let rendered = render_history(&entries);
        assert_eq!(rendered.matches("- [").count(), HISTORY_WINDOW);
    }

    #[test]
    fn render_history_of_empty_slice_is_empty_string() {
        assert_eq!(render_history(&[]), "");
    }

    #[test]
    fn render_schema_truncates_to_the_digest_budget() {
        let digest = SchemaDigest {
            profile: "dev".into(),
            database: "appdb".into(),
            hash: SchemaHash("9f3a41c2".into()),
            generated_at: 0,
            tables: vec![],
            enums: vec![],
        };
        let long = "x".repeat(DIGEST_BUDGET + 500);
        let rendered = render_schema(&digest, &long);
        assert!(rendered.contains("truncated to fit context budget"));
        assert!(rendered.len() < long.len() + 200);
    }

    #[test]
    fn render_schema_leaves_short_digests_untouched() {
        let digest = SchemaDigest {
            profile: "dev".into(),
            database: "appdb".into(),
            hash: SchemaHash("9f3a41c2".into()),
            generated_at: 0,
            tables: vec![TableDigest {
                schema: "public".into(),
                name: "organizations".into(),
                kind: snorlax_core::RelationKind::Table,
                estimated_rows: 1200,
                comment: None,
                columns: vec![],
                indexes: vec![],
            }],
            enums: vec![],
        };
        let rendered = render_schema(&digest, "organizations ≈1.2k rows\n");
        assert!(!rendered.contains("truncated"));
        assert!(rendered.contains("1 tables"));
        assert!(rendered.contains("hash 9f3a41c2"));
    }

    #[test]
    fn config_default_llm_endpoint_matches_the_constant() {
        // Sanity check that PromptContext-adjacent config plumbing hasn't drifted.
        assert_eq!(
            Config::default().llm.endpoint,
            snorlax_core::DEFAULT_ENDPOINT
        );
    }
}
