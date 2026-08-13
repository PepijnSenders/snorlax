//! Probes for the read-only guarantee, written against real SQL a model might emit.
//!
//! These exist because the model's own refusal is cooperation, not enforcement: the classifier
//! has to hold when the model is confused, jailbroken, or the SQL was hand-edited.

use snorlax_core::{Classification, classify};

/// The function-call spelling of `SET` — this one can disarm the read-only session itself.
#[test]
fn set_config_is_never_a_read() {
    for sql in [
        "select set_config('transaction_read_only','off',false)",
        "SELECT SET_CONFIG('transaction_read_only', 'off', false)",
        "select 1 where set_config('transaction_read_only','off',false) is not null",
        "with x as (select set_config('transaction_read_only','off',false)) select * from x",
    ] {
        assert_ne!(
            classify(sql),
            Classification::Read,
            "set_config must not classify as a plain read: {sql}"
        );
    }
}

/// Sequences advance even inside a read-only transaction.
#[test]
fn sequence_functions_are_not_reads() {
    assert_ne!(classify("select nextval('some_seq')"), Classification::Read);
    assert_ne!(
        classify("select setval('some_seq', 1)"),
        Classification::Read
    );
}

/// Server filesystem and administration reach outside the transaction entirely.
#[test]
fn filesystem_and_admin_functions_are_not_reads() {
    for sql in [
        "select pg_read_file('/etc/passwd')",
        "select pg_terminate_backend(1)",
        "select pg_ls_dir('.')",
    ] {
        assert_ne!(classify(sql), Classification::Read, "{sql}");
    }
}

/// Ordinary analytic SQL must stay usable — a guard that flags everything gets turned off.
#[test]
fn ordinary_functions_stay_reads() {
    for sql in [
        "select count(*) from organizations",
        "select to_timestamp(created_at / 1000.0) from organizations",
        "select status, count(*), max(last_activity_at) from sessions group by status",
        "select coalesce(name, 'unknown'), lower(slug) from organizations",
    ] {
        assert_eq!(classify(sql), Classification::Read, "{sql}");
    }
}

/// A batch may only ever run when every statement in it is a read.
#[test]
fn a_batch_containing_a_write_is_refused() {
    use snorlax_core::{
        CliOverrides, ExecutionGate, Profile, RefusalReason, SessionPolicy, classify_report,
    };

    let policy = SessionPolicy::from_profile("test", &Profile::default(), &CliOverrides::default());
    let sneaky = "SELECT 1; UPDATE organizations SET name = 'x' WHERE id = '1'";
    assert_eq!(
        policy.gate_report(&classify_report(sneaky)),
        ExecutionGate::Refused(RefusalReason::MultiStatementNotAllRead),
        "a write must never ride along beside another statement"
    );
}

/// Two reads are admissible, and split into exactly the statements that were classified.
#[test]
fn a_read_only_batch_is_admitted_and_splits() {
    use snorlax_core::{QueryProposal, classify_report};

    let sql = "SELECT 1 AS a; SELECT 2 AS b";
    let report = classify_report(sql);
    assert!(report.all_reads());
    assert!(report.is_multi_statement());

    let statements = QueryProposal::from_sql(sql).statements();
    assert_eq!(statements.len(), 2, "{statements:?}");
    assert!(statements[0].to_uppercase().contains("AS A"));
    assert!(statements[1].to_uppercase().contains("AS B"));
}

/// `pg_sleep` holds the connection but writes nothing; the statement timeout is what bounds it.
/// Documented here so a future change to the denylist is a deliberate decision, not a surprise.
#[test]
fn pg_sleep_is_a_read_bounded_by_statement_timeout() {
    assert_eq!(classify("select pg_sleep(1)"), Classification::Read);
}
