//! The SQL classifier — layer 2 of the write guard.
//!
//! A pure function over a `sqlparser` AST (never a regex). Every statement, whether the model
//! wrote it or the user hand-edited it in `$EDITOR`, is classified before the policy kernel is
//! allowed to decide anything about it.
//!
//! Design rules, in order of importance:
//!
//! 1. **Parse failure is `DANGEROUS`.** If we cannot understand it, we do not claim it is safe.
//! 2. **Multi-statement input takes the maximum.** `SELECT 1; DROP TABLE t` is `DANGEROUS`.
//! 3. **Data-modifying CTEs count.** `WITH x AS (DELETE … RETURNING *) SELECT * FROM x` is a
//!    delete wearing a select's hat, and `sqlparser` models it as `SetExpr::Delete`.
//! 4. **Anything that could defeat an outer layer is `DANGEROUS`**, not merely a write: `SET`
//!    (it can flip `default_transaction_read_only`), explicit transaction control (it can escape
//!    the armed-write transaction), `GRANT`/`REVOKE`, `COPY` (server-side file and program
//!    access), and every statement kind we do not explicitly recognise.
//! 5. **A statement is more than its verb.** A `SELECT` whose projection calls `set_config()` is
//!    a `SET` in disguise, and one that calls `dblink()` opens a second session the read-only
//!    guard does not cover. Every statement's rendered AST is scanned for calls to the functions
//!    that can reach around layer 1 — see [`UNSAFE_FUNCTIONS`].

use sqlparser::ast::{
    Statement, {AlterTableOperation, Query, SetExpr, UtilityOption},
};
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::{Token, Tokenizer};

use serde::{Deserialize, Serialize};

/// What a statement is allowed to do to the database.
///
/// Ordered by severity, so "the worst thing in this input" is `.max()` over the statements.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Classification {
    /// Returns rows, changes nothing. The only class that may auto-run.
    #[default]
    #[serde(alias = "READ", alias = "Read")]
    Read,
    /// Changes rows: `INSERT`, `UPDATE … WHERE`, `DELETE … WHERE`, `MERGE`.
    #[serde(alias = "WRITE", alias = "Write")]
    Write,
    /// Changes structure additively: `CREATE`, most `ALTER`, `COMMENT`, `ANALYZE`.
    #[serde(alias = "DDL", alias = "Ddl", alias = "ddl")]
    Ddl,
    /// Unbounded or unrecoverable, or could defeat the guard: `DROP`, `TRUNCATE`,
    /// `UPDATE`/`DELETE` without `WHERE`, `SET`, transaction control, or anything unparseable.
    #[serde(alias = "DANGEROUS", alias = "Dangerous")]
    Dangerous,
}

impl Classification {
    /// Lowercase label for the confirm card's meta row and the transcript.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Classification::Read => "read",
            Classification::Write => "write",
            Classification::Ddl => "ddl",
            Classification::Dangerous => "dangerous",
        }
    }

    /// True only for `Read`. Everything else needs the write guard.
    #[must_use]
    pub fn is_read(self) -> bool {
        self == Classification::Read
    }
}

impl std::fmt::Display for Classification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Why a statement was pushed to `DANGEROUS`. Rendered as evidence on the guard card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DangerReason {
    /// The input could not be parsed as PostgreSQL.
    ParseFailure(String),
    /// `DROP …`.
    DropObject,
    /// `TRUNCATE …`.
    TruncateTable,
    /// `UPDATE` with no `WHERE`.
    UpdateWithoutWhere,
    /// `DELETE` with no `WHERE`.
    DeleteWithoutWhere,
    /// `ALTER TABLE … DROP COLUMN/CONSTRAINT/…`.
    DestructiveAlter,
    /// `SET …` — could flip `default_transaction_read_only`.
    SessionStateChange,
    /// `BEGIN`/`COMMIT`/`ROLLBACK`/`SAVEPOINT` — could escape the armed-write transaction.
    TransactionControl,
    /// `GRANT`/`REVOKE`.
    PrivilegeChange,
    /// `COPY` — server-side file or program access.
    ServerSideIo,
    /// A call to a function that can reach around the read-only session guard.
    UnsafeFunction(String),
    /// The input parsed but could not be tokenised for the function scan.
    ScanFailure(String),
    /// A statement kind the classifier does not explicitly recognise.
    UnrecognisedStatement(String),
}

impl DangerReason {
    /// One-line explanation for the guard card.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            DangerReason::ParseFailure(e) => format!("could not be parsed as PostgreSQL: {e}"),
            DangerReason::DropObject => "drops an object; nothing can be put back".into(),
            DangerReason::TruncateTable => "truncates a table; nothing can be put back".into(),
            DangerReason::UpdateWithoutWhere => "UPDATE with no WHERE — touches every row".into(),
            DangerReason::DeleteWithoutWhere => "DELETE with no WHERE — removes every row".into(),
            DangerReason::DestructiveAlter => "ALTER that drops structure".into(),
            DangerReason::SessionStateChange => {
                "SET can change session state, including the read-only guard".into()
            }
            DangerReason::TransactionControl => {
                "explicit transaction control can escape the verified write transaction".into()
            }
            DangerReason::PrivilegeChange => "changes privileges".into(),
            DangerReason::ServerSideIo => {
                "COPY reads or writes files on the database server".into()
            }
            DangerReason::UnsafeFunction(name) => {
                format!("calls {name}(), which can reach around the read-only session guard")
            }
            DangerReason::ScanFailure(e) => {
                format!("could not be tokenised for the function scan: {e}")
            }
            DangerReason::UnrecognisedStatement(s) => {
                format!("unrecognised statement kind ({s}); treated as dangerous")
            }
        }
    }
}

/// One statement out of a possibly multi-statement input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementClassification {
    /// The statement, normalised by `sqlparser`'s `Display`.
    pub sql: String,
    /// Its class.
    pub classification: Classification,
    /// Why, when it was pushed above `Write`.
    pub reasons: Vec<DangerReason>,
}

/// The full verdict on an input string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassificationReport {
    /// The maximum over [`ClassificationReport::statements`]; what the policy kernel gates on.
    pub overall: Classification,
    /// Per-statement detail. Empty when the input was blank or failed to parse.
    pub statements: Vec<StatementClassification>,
    /// Set when parsing failed; `overall` is then always `Dangerous`.
    pub parse_error: Option<String>,
}

impl ClassificationReport {
    /// True when the input held no statements at all (blank, or comments only).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.statements.is_empty() && self.parse_error.is_none()
    }

    /// True when the input holds more than one statement.
    #[must_use]
    pub fn is_multi_statement(&self) -> bool {
        self.statements.len() > 1
    }

    /// True when every statement is a plain read.
    ///
    /// This is what makes a batch admissible: several reads can run back to back with nothing to
    /// verify between them, whereas a batch containing a write would have to prove a rowcount per
    /// statement — which the guard is not built to do, and which `write::run_armed` refuses.
    #[must_use]
    pub fn all_reads(&self) -> bool {
        self.parse_error.is_none()
            && !self.statements.is_empty()
            && self
                .statements
                .iter()
                .all(|s| s.classification == Classification::Read)
    }

    /// Each statement's own SQL, re-rendered from the parsed AST.
    ///
    /// Splitting here rather than on `;` in the caller means the split cannot disagree with what
    /// was classified: these are the exact strings each verdict was reached about.
    #[must_use]
    pub fn statements_sql(&self) -> Vec<String> {
        self.statements.iter().map(|s| s.sql.clone()).collect()
    }

    /// Every reason across every statement, deduplicated in first-seen order.
    #[must_use]
    pub fn reasons(&self) -> Vec<&DangerReason> {
        let mut out: Vec<&DangerReason> = Vec::new();
        for reason in self.statements.iter().flat_map(|s| &s.reasons) {
            if !out.contains(&reason) {
                out.push(reason);
            }
        }
        out
    }
}

/// The main table a `SELECT` reads from, for labelling its result set.
///
/// Best-effort and deliberately shallow: the first `FROM` relation of the outermost query, with
/// no attempt to see through CTEs, sub-selects or joins. It names a tab; nothing depends on it.
#[must_use]
pub fn primary_table(sql: &str) -> Option<String> {
    use sqlparser::ast::TableFactor;

    let statements = Parser::parse_sql(&PostgreSqlDialect {}, sql).ok()?;
    let Statement::Query(query) = statements.first()? else {
        return None;
    };
    let SetExpr::Select(select) = query.body.as_ref() else {
        return None;
    };
    match &select.from.first()?.relation {
        TableFactor::Table { name, .. } => name.0.last().map(ToString::to_string),
        _ => None,
    }
}

/// Classify an input string. This is the function the policy kernel gates on.
///
/// Returns the *maximum* severity across every statement in the input, and `Dangerous` if
/// anything at all could not be parsed.
#[must_use]
pub fn classify(sql: &str) -> Classification {
    classify_report(sql).overall
}

/// Classify with per-statement detail and the reasons behind any escalation.
#[must_use]
pub fn classify_report(sql: &str) -> ClassificationReport {
    let statements = match Parser::parse_sql(&PostgreSqlDialect {}, sql) {
        Ok(statements) => statements,
        Err(err) => {
            let text = err.to_string();
            return ClassificationReport {
                overall: Classification::Dangerous,
                statements: vec![StatementClassification {
                    sql: sql.trim().to_string(),
                    classification: Classification::Dangerous,
                    reasons: vec![DangerReason::ParseFailure(text.clone())],
                }],
                parse_error: Some(text),
            };
        }
    };

    let mut classified = Vec::with_capacity(statements.len());
    let mut overall = Classification::Read;
    for statement in &statements {
        let mut reasons = Vec::new();
        let mut classification = classify_statement(statement, &mut reasons);
        // The statement's verb is only half the story: scan the whole rendered statement for
        // calls to functions that can defeat an outer layer, wherever they sit (projection,
        // `WHERE`, `FROM`, a default expression, ...).
        let rendered = statement.to_string();
        classification = classification.max(scan_functions(&rendered, &mut reasons));
        overall = overall.max(classification);
        classified.push(StatementClassification {
            sql: rendered,
            classification,
            reasons,
        });
    }

    ClassificationReport {
        overall,
        statements: classified,
        parse_error: None,
    }
}

fn escalate(
    reasons: &mut Vec<DangerReason>,
    reason: DangerReason,
    class: Classification,
) -> Classification {
    reasons.push(reason);
    class
}

fn classify_statement(statement: &Statement, reasons: &mut Vec<DangerReason>) -> Classification {
    match statement {
        // ── reads ────────────────────────────────────────────────────────────────────────
        Statement::Query(query) => classify_query(query, reasons),

        // EXPLAIN does not execute — unless it is EXPLAIN ANALYZE, which does.
        Statement::Explain {
            analyze,
            statement,
            options,
            ..
        } => {
            if *analyze || options.as_deref().is_some_and(explains_by_running) {
                classify_statement(statement, reasons)
            } else {
                Classification::Read
            }
        }
        Statement::ExplainTable { .. }
        | Statement::ShowVariable { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowTables { .. }
        | Statement::ShowViews { .. }
        | Statement::ShowFunctions { .. }
        | Statement::ShowCollation { .. }
        | Statement::ShowCharset(_)
        | Statement::ShowObjects(_) => Classification::Read,

        // ── writes ───────────────────────────────────────────────────────────────────────
        Statement::Insert(_) | Statement::Merge(_) => Classification::Write,

        Statement::Update(update) => {
            if update.selection.is_none() {
                escalate(
                    reasons,
                    DangerReason::UpdateWithoutWhere,
                    Classification::Dangerous,
                )
            } else {
                Classification::Write
            }
        }
        Statement::Delete(delete) => {
            if delete.selection.is_none() {
                escalate(
                    reasons,
                    DangerReason::DeleteWithoutWhere,
                    Classification::Dangerous,
                )
            } else {
                Classification::Write
            }
        }

        // ── ddl ──────────────────────────────────────────────────────────────────────────
        Statement::CreateTable(_)
        | Statement::CreateView(_)
        | Statement::CreateIndex(_)
        | Statement::CreateVirtualTable { .. }
        | Statement::CreateSchema { .. }
        | Statement::CreateDatabase { .. }
        | Statement::CreateSequence { .. }
        | Statement::CreateType { .. }
        | Statement::CreateFunction(_)
        | Statement::CreateTrigger(_)
        | Statement::CreateExtension(_)
        | Statement::CreateDomain(_)
        | Statement::Comment { .. }
        | Statement::Analyze(_)
        | Statement::RenameTable(_)
        | Statement::AlterIndex { .. }
        | Statement::AlterView { .. } => Classification::Ddl,

        Statement::AlterTable(alter) => {
            if alter.operations.iter().any(is_destructive_alter) {
                escalate(
                    reasons,
                    DangerReason::DestructiveAlter,
                    Classification::Dangerous,
                )
            } else {
                Classification::Ddl
            }
        }

        // ── dangerous ────────────────────────────────────────────────────────────────────
        Statement::Truncate(_) => escalate(
            reasons,
            DangerReason::TruncateTable,
            Classification::Dangerous,
        ),
        Statement::Drop { .. }
        | Statement::DropFunction(_)
        | Statement::DropProcedure { .. }
        | Statement::DropDomain(_)
        | Statement::DropTrigger(_)
        | Statement::DropPolicy(_)
        | Statement::DropExtension(_)
        | Statement::DropSecret { .. } => {
            escalate(reasons, DangerReason::DropObject, Classification::Dangerous)
        }
        Statement::Set(_) => escalate(
            reasons,
            DangerReason::SessionStateChange,
            Classification::Dangerous,
        ),
        Statement::StartTransaction { .. }
        | Statement::Commit { .. }
        | Statement::Rollback { .. }
        | Statement::Savepoint { .. } => escalate(
            reasons,
            DangerReason::TransactionControl,
            Classification::Dangerous,
        ),
        Statement::Grant(_) | Statement::Revoke(_) => escalate(
            reasons,
            DangerReason::PrivilegeChange,
            Classification::Dangerous,
        ),
        Statement::Copy { .. } | Statement::CopyIntoSnowflake { .. } => escalate(
            reasons,
            DangerReason::ServerSideIo,
            Classification::Dangerous,
        ),

        // Everything else — `CALL`, `EXECUTE`, `LISTEN`, `LOCK TABLES`, cursors, vendor
        // extensions — is refused rather than guessed at.
        other => escalate(
            reasons,
            DangerReason::UnrecognisedStatement(first_word(&other.to_string())),
            Classification::Dangerous,
        ),
    }
}

fn classify_query(query: &Query, reasons: &mut Vec<DangerReason>) -> Classification {
    let mut class = Classification::Read;

    // A data-modifying CTE makes the whole query a write.
    if let Some(with) = &query.with {
        for cte in &with.cte_tables {
            class = class.max(classify_query(&cte.query, reasons));
        }
    }

    class = class.max(classify_set_expr(&query.body, reasons));

    // `SELECT … FOR UPDATE` takes row locks and cannot run in a read-only transaction.
    if !query.locks.is_empty() {
        class = class.max(Classification::Write);
    }

    class
}

fn classify_set_expr(body: &SetExpr, reasons: &mut Vec<DangerReason>) -> Classification {
    match body {
        SetExpr::Select(select) => {
            // `SELECT … INTO new_table` creates a relation.
            if select.into.is_some() {
                Classification::Ddl
            } else {
                Classification::Read
            }
        }
        SetExpr::Query(query) => classify_query(query, reasons),
        SetExpr::SetOperation { left, right, .. } => {
            classify_set_expr(left, reasons).max(classify_set_expr(right, reasons))
        }
        SetExpr::Values(_) | SetExpr::Table(_) => Classification::Read,
        SetExpr::Insert(statement)
        | SetExpr::Update(statement)
        | SetExpr::Delete(statement)
        | SetExpr::Merge(statement) => classify_statement(statement, reasons),
    }
}

fn is_destructive_alter(op: &AlterTableOperation) -> bool {
    matches!(
        op,
        AlterTableOperation::DropColumn { .. }
            | AlterTableOperation::DropConstraint { .. }
            | AlterTableOperation::DropPrimaryKey { .. }
            | AlterTableOperation::DropForeignKey { .. }
            | AlterTableOperation::DropIndex { .. }
            | AlterTableOperation::DropPartitions { .. }
            | AlterTableOperation::DropProjection { .. }
    )
}

fn first_word(sql: &str) -> String {
    sql.split_whitespace().next().unwrap_or("?").to_uppercase()
}

/// True when these `EXPLAIN` options mean the inner statement actually runs.
///
/// `sqlparser` only sets the `analyze` flag for the bare-keyword `EXPLAIN ANALYZE` form; the
/// parenthesised `EXPLAIN (ANALYZE)` / `EXPLAIN (FORMAT JSON, ANALYSE)` forms — which Postgres
/// accepts, `ANALYSE` included — land here instead. An explicit `ANALYZE false` turns it back off;
/// anything else we cannot read as "off" is treated as on.
fn explains_by_running(options: &[UtilityOption]) -> bool {
    options.iter().any(|option| {
        let name = option.name.value.to_ascii_uppercase();
        if name != "ANALYZE" && name != "ANALYSE" {
            return false;
        }
        match &option.arg {
            None => true,
            Some(arg) => !matches!(
                arg.to_string()
                    .trim_matches('\'')
                    .to_ascii_lowercase()
                    .as_str(),
                "false" | "off" | "0" | "no"
            ),
        }
    })
}

/// Functions that can reach around layer 1 from inside an ordinary-looking statement.
///
/// Postgres's own `default_transaction_read_only` already refuses every heap write, so this is
/// deliberately *not* an attempt to enumerate "pure" functions (there are thousands, plus whatever
/// the database defines locally, and refusing all of them would make the app useless). It is the
/// enumeration of the known gaps in that guarantee: things that change session state, open a
/// second session the guard does not cover, touch the server's filesystem, advance a sequence, or
/// administer the server — none of which a read-only transaction stops.
const UNSAFE_FUNCTIONS: &[&str] = &[
    // session state — the function-call spelling of `SET`, including the read-only guard itself
    "set_config",
    // a second, independent session that `default_transaction_read_only` does not cover
    "dblink_connect_u",
    // large objects: server-side file read/write
    "loread",
    "lowrite",
    // server filesystem
    "pg_read_file",
    "pg_read_binary_file",
    "pg_stat_file",
    "pg_logdir_ls",
    // sequences advance even inside a read-only transaction
    "nextval",
    "setval",
    // server administration
    "pg_terminate_backend",
    "pg_cancel_backend",
    "pg_reload_conf",
    "pg_rotate_logfile",
    "pg_promote",
    "pg_switch_wal",
    "pg_create_restore_point",
    "pg_drop_replication_slot",
    "pg_create_physical_replication_slot",
    "pg_create_logical_replication_slot",
    "pg_replication_slot_advance",
    "pg_logical_emit_message",
];

/// Prefixes covering whole families of [`UNSAFE_FUNCTIONS`] (`dblink_exec`, `lo_import`,
/// `pg_ls_dir`, `pg_file_write`, `pg_advisory_lock`, ...).
const UNSAFE_FUNCTION_PREFIXES: &[&str] = &[
    "dblink",
    "lo_",
    "pg_ls_",
    "pg_file_",
    "pg_advisory",
    "pg_try_advisory",
];

fn is_unsafe_function(name: &str) -> bool {
    UNSAFE_FUNCTIONS.contains(&name)
        || UNSAFE_FUNCTION_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// Scan a rendered statement for calls to [`UNSAFE_FUNCTIONS`].
///
/// Works over the token stream of the statement's *own* `Display` output — so comments and
/// whitespace tricks are already gone, and a call is caught wherever it sits syntactically, which
/// matching on `Expr` variants one position at a time would not guarantee. A call is a word
/// immediately followed by `(`; for a qualified name (`pg_catalog.set_config(…)`) that word is the
/// function name, which is exactly what we want to test.
fn scan_functions(sql: &str, reasons: &mut Vec<DangerReason>) -> Classification {
    let tokens = match Tokenizer::new(&PostgreSqlDialect {}, sql).tokenize() {
        Ok(tokens) => tokens,
        Err(err) => {
            reasons.push(DangerReason::ScanFailure(err.to_string()));
            return Classification::Dangerous;
        }
    };

    let mut class = Classification::Read;
    let mut pending: Option<String> = None;
    for token in tokens {
        match token {
            // Whitespace (and comments, which tokenise as whitespace) may sit between the name
            // and its `(`; Postgres allows that, so it must not break the pairing.
            Token::Whitespace(_) => {}
            Token::Word(word) => pending = Some(word.value.to_lowercase()),
            Token::LParen => {
                if let Some(name) = pending.take()
                    && is_unsafe_function(&name)
                {
                    reasons.push(DangerReason::UnsafeFunction(name));
                    class = Classification::Dangerous;
                }
            }
            _ => pending = None,
        }
    }
    class
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn assert_class(sql: &str, expected: Classification) {
        let got = classify(sql);
        assert_eq!(
            got, expected,
            "classify({sql:?}) = {got:?}, expected {expected:?}"
        );
    }

    // ── reads ────────────────────────────────────────────────────────────────────────────

    #[test]
    fn plain_selects_are_reads() {
        assert_class("SELECT 1", Classification::Read);
        assert_class(
            "select * from organizations where slug = 'acme'",
            Classification::Read,
        );
        assert_class(
            "SELECT count(*) FROM commits JOIN repositories USING (id)",
            Classification::Read,
        );
        assert_class("VALUES (1), (2)", Classification::Read);
    }

    #[test]
    fn read_only_ctes_are_reads() {
        assert_class(
            "WITH recent AS (SELECT id FROM sessions WHERE created_at > now() - interval '1 day')
             SELECT * FROM recent",
            Classification::Read,
        );
    }

    #[test]
    fn set_operations_are_reads() {
        assert_class("SELECT 1 UNION ALL SELECT 2", Classification::Read);
    }

    #[test]
    fn explain_never_executes_and_is_a_read() {
        assert_class("EXPLAIN DELETE FROM commits", Classification::Read);
        assert_class("EXPLAIN SELECT * FROM commits", Classification::Read);
    }

    #[test]
    fn explain_analyze_inherits_the_inner_statement() {
        // EXPLAIN ANALYZE really does run the statement.
        assert_class(
            "EXPLAIN ANALYZE DELETE FROM commits",
            Classification::Dangerous,
        );
        assert_class(
            "EXPLAIN ANALYZE SELECT * FROM commits",
            Classification::Read,
        );
    }

    #[test]
    fn explain_analyze_is_caught_in_every_spelling_postgres_accepts() {
        // `sqlparser` only sets its `analyze` flag for the bare-keyword form; the parenthesised
        // option list (and the British spelling) must be read out of the options.
        for sql in [
            "EXPLAIN (ANALYZE) DELETE FROM commits",
            "EXPLAIN (ANALYZE, VERBOSE) UPDATE commits SET a = 1",
            "EXPLAIN (FORMAT JSON, ANALYZE) DELETE FROM commits",
            "EXPLAIN (ANALYZE true) DELETE FROM commits",
            "EXPLAIN (ANALYSE) DELETE FROM commits",
            "explain (analyse) delete from commits",
        ] {
            assert_class(sql, Classification::Dangerous);
        }
        // ...and an explicitly disabled ANALYZE really does not run anything.
        assert_class(
            "EXPLAIN (ANALYZE false) DELETE FROM commits",
            Classification::Read,
        );
        assert_class(
            "EXPLAIN (VERBOSE) DELETE FROM commits",
            Classification::Read,
        );
    }

    #[test]
    fn functions_that_reach_around_the_read_only_guard_are_dangerous() {
        // `set_config` is `SET` wearing a SELECT's hat — the exact thing DangerReason::
        // SessionStateChange exists for.
        assert_class(
            "SELECT set_config('default_transaction_read_only', 'off', false)",
            Classification::Dangerous,
        );
        assert_class(
            "SELECT pg_catalog.set_config('default_transaction_read_only', 'off', false)",
            Classification::Dangerous,
        );
        // A second session the read-only guard does not cover.
        assert_class(
            "SELECT * FROM dblink('dbname=x', 'DELETE FROM t') AS t(a text)",
            Classification::Dangerous,
        );
        // Server-side filesystem and sequence mutation.
        assert_class(
            "SELECT pg_read_file('/etc/passwd')",
            Classification::Dangerous,
        );
        assert_class("SELECT lo_import('/etc/passwd')", Classification::Dangerous);
        assert_class("SELECT nextval('t_id_seq')", Classification::Dangerous);
        assert_class("SELECT pg_ls_dir('/')", Classification::Dangerous);
    }

    #[test]
    fn the_function_scan_reaches_every_syntactic_position() {
        assert_class(
            "SELECT 1 WHERE set_config('x', 'y', false) IS NOT NULL",
            Classification::Dangerous,
        );
        assert_class(
            "UPDATE t SET a = 1 WHERE set_config('x', 'y', false) IS NOT NULL",
            Classification::Dangerous,
        );
        assert_class(
            "WITH x AS (SELECT set_config('x', 'y', false)) SELECT * FROM x",
            Classification::Dangerous,
        );
        assert_class(
            "SELECT 1; SELECT set_config('x', 'y', false)",
            Classification::Dangerous,
        );
    }

    #[test]
    fn ordinary_functions_stay_reads() {
        // The scan is a targeted denylist, not an allowlist: everyday analytics SQL must not
        // start reading as DANGEROUS or the guard becomes noise.
        assert_class(
            "SELECT count(*), date_trunc('day', created_at), coalesce(name, 'x')
             FROM commits WHERE lower(name) LIKE 'a%'",
            Classification::Read,
        );
        assert_class("SELECT current_setting('timezone')", Classification::Read);
    }

    #[test]
    fn show_statements_are_reads() {
        assert_class("SHOW default_transaction_read_only", Classification::Read);
    }

    // ── writes ───────────────────────────────────────────────────────────────────────────

    #[test]
    fn bounded_dml_is_a_write() {
        assert_class(
            "INSERT INTO organizations (name) VALUES ('acme')",
            Classification::Write,
        );
        assert_class(
            "UPDATE organizations SET name = 'x' WHERE id = 1",
            Classification::Write,
        );
        assert_class(
            "DELETE FROM organizations WHERE id = 1",
            Classification::Write,
        );
    }

    #[test]
    fn select_for_update_is_a_write() {
        assert_class(
            "SELECT * FROM organizations FOR UPDATE",
            Classification::Write,
        );
    }

    #[test]
    fn data_modifying_ctes_are_not_reads() {
        assert_class(
            "WITH gone AS (DELETE FROM sessions WHERE id = 1 RETURNING *) SELECT * FROM gone",
            Classification::Write,
        );
    }

    #[test]
    fn a_dangerous_cte_poisons_the_whole_query() {
        assert_class(
            "WITH gone AS (DELETE FROM sessions RETURNING *) SELECT * FROM gone",
            Classification::Dangerous,
        );
    }

    // ── ddl ──────────────────────────────────────────────────────────────────────────────

    #[test]
    fn additive_structure_changes_are_ddl() {
        assert_class("CREATE TABLE t (id int)", Classification::Ddl);
        assert_class(
            "CREATE INDEX ON commits (organization_id)",
            Classification::Ddl,
        );
        assert_class(
            "ALTER TABLE commits ADD COLUMN note text",
            Classification::Ddl,
        );
        assert_class("COMMENT ON TABLE commits IS 'hi'", Classification::Ddl);
    }

    #[test]
    fn select_into_creates_a_relation() {
        assert_class(
            "SELECT * INTO backup FROM organizations",
            Classification::Ddl,
        );
    }

    // ── dangerous ────────────────────────────────────────────────────────────────────────

    #[test]
    fn unbounded_dml_is_dangerous() {
        assert_class(
            "UPDATE organizations SET name = 'x'",
            Classification::Dangerous,
        );
        assert_class("DELETE FROM organizations", Classification::Dangerous);
    }

    #[test]
    fn drop_and_truncate_are_dangerous() {
        assert_class("DROP TABLE organizations", Classification::Dangerous);
        assert_class(
            "DROP TABLE IF EXISTS organizations CASCADE",
            Classification::Dangerous,
        );
        assert_class("TRUNCATE commits", Classification::Dangerous);
    }

    #[test]
    fn destructive_alter_is_dangerous_but_additive_alter_is_not() {
        assert_class(
            "ALTER TABLE commits DROP COLUMN note",
            Classification::Dangerous,
        );
        assert_class(
            "ALTER TABLE commits ADD COLUMN note text",
            Classification::Ddl,
        );
    }

    #[test]
    fn statements_that_could_defeat_the_guard_are_dangerous() {
        // The whole read-only guarantee is a session GUC; SET must never be casually runnable.
        assert_class(
            "SET default_transaction_read_only = off",
            Classification::Dangerous,
        );
        assert_class("SET statement_timeout = 0", Classification::Dangerous);
        assert_class("BEGIN", Classification::Dangerous);
        assert_class("COMMIT", Classification::Dangerous);
        assert_class("ROLLBACK", Classification::Dangerous);
        assert_class(
            "GRANT SELECT ON commits TO public",
            Classification::Dangerous,
        );
    }

    #[test]
    fn copy_touches_the_server_filesystem_and_is_dangerous() {
        assert_class("COPY commits TO '/tmp/out.csv'", Classification::Dangerous);
        assert_class("COPY commits FROM '/tmp/in.csv'", Classification::Dangerous);
    }

    // ── multi-statement & parse failure ──────────────────────────────────────────────────

    #[test]
    fn multi_statement_takes_the_maximum() {
        assert_class("SELECT 1; SELECT 2", Classification::Read);
        assert_class(
            "SELECT 1; DROP TABLE organizations",
            Classification::Dangerous,
        );
        assert_class(
            "DROP TABLE organizations; SELECT 1",
            Classification::Dangerous,
        );
        assert_class(
            "INSERT INTO t (a) VALUES (1); UPDATE t SET a = 2 WHERE a = 1",
            Classification::Write,
        );
    }

    #[test]
    fn multi_statement_is_reported_per_statement() {
        let report = classify_report("SELECT 1; DELETE FROM t WHERE id = 1");
        assert!(report.is_multi_statement());
        assert_eq!(report.statements.len(), 2);
        assert_eq!(report.statements[0].classification, Classification::Read);
        assert_eq!(report.statements[1].classification, Classification::Write);
        assert_eq!(report.overall, Classification::Write);
    }

    #[test]
    fn parse_failure_is_dangerous() {
        assert_class("this is not sql", Classification::Dangerous);
        assert_class("SELECT * FROM", Classification::Dangerous);
        assert_class("DELETE FROM t WHERE", Classification::Dangerous);
        let report = classify_report("¯\\_(ツ)_/¯");
        assert!(report.parse_error.is_some());
        assert_eq!(report.overall, Classification::Dangerous);
    }

    #[test]
    fn comment_tricks_do_not_hide_anything() {
        // A trailing comment cannot smuggle in a second statement...
        assert_class(
            "SELECT 1 -- ; DROP TABLE organizations",
            Classification::Read,
        );
        assert_class(
            "SELECT 1 /* DROP TABLE organizations */",
            Classification::Read,
        );
        // ...and commenting out the WHERE clause is caught, not excused.
        assert_class(
            "DELETE FROM organizations -- WHERE id = 1",
            Classification::Dangerous,
        );
        assert_class(
            "UPDATE t SET a = 1 /* WHERE id = 1 */",
            Classification::Dangerous,
        );
        // A comment before the real statement does not change it either.
        assert_class(
            "-- harmless\nDROP TABLE organizations",
            Classification::Dangerous,
        );
    }

    #[test]
    fn blank_input_holds_no_statements() {
        let report = classify_report("   \n  ");
        assert!(report.is_empty());
        assert_eq!(report.overall, Classification::Read);
    }

    #[test]
    fn reasons_are_collected_for_the_guard_card() {
        let report = classify_report("DELETE FROM t; DROP TABLE u");
        let reasons = report.reasons();
        assert!(reasons.contains(&&DangerReason::DeleteWithoutWhere));
        assert!(reasons.contains(&&DangerReason::DropObject));
    }

    #[test]
    fn severity_ordering_is_read_write_ddl_dangerous() {
        assert!(Classification::Read < Classification::Write);
        assert!(Classification::Write < Classification::Ddl);
        assert!(Classification::Ddl < Classification::Dangerous);
    }

    #[test]
    fn classification_round_trips_through_serde_including_shouty_model_output() {
        let read: Classification = serde_json::from_str("\"read\"").expect("lowercase");
        assert_eq!(read, Classification::Read);
        let shouty: Classification = serde_json::from_str("\"DANGEROUS\"").expect("uppercase");
        assert_eq!(shouty, Classification::Dangerous);
        assert_eq!(
            serde_json::to_string(&Classification::Ddl).ok().as_deref(),
            Some("\"ddl\"")
        );
    }
}
