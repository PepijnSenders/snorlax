//! Integration smoke test against a real database.
//!
//! Ignored by default. Run it with a throwaway database:
//!
//! ```sh
//! SNORLAX_TEST_DSN=postgres://postgres@localhost:5432/postgres \
//!   cargo test -p snorlax-db -- --ignored
//! ```

use snorlax_db::Connection;

fn test_dsn() -> Option<String> {
    std::env::var("SNORLAX_TEST_DSN").ok()
}

#[tokio::test]
#[ignore = "requires SNORLAX_TEST_DSN"]
async fn connects_read_only_and_stays_that_way() {
    let Some(dsn) = test_dsn() else {
        return;
    };
    let conn = Connection::connect(&dsn).await.expect("connect");

    // Layer 1: the session must come up read-only without anyone asking.
    assert!(
        conn.is_read_only().await.expect("read the guc"),
        "session was not pinned read-only"
    );

    // And a write must be refused by postgres itself, not by us.
    let err = snorlax_db::exec::run_statement(
        &conn,
        "CREATE TABLE snorlax_smoke_should_not_exist (id int)",
        snorlax_core::Classification::Ddl,
        std::time::Duration::from_secs(5),
        1,
    )
    .await;
    assert!(
        err.is_err(),
        "a DDL statement succeeded on a read-only session"
    );

    conn.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires SNORLAX_TEST_DSN"]
async fn introspection_produces_a_stable_hash() {
    let Some(dsn) = test_dsn() else {
        return;
    };
    let conn = Connection::connect(&dsn).await.expect("connect");

    let first = snorlax_db::introspect::catalog_hash(&conn)
        .await
        .expect("hash");
    let second = snorlax_db::introspect::catalog_hash(&conn)
        .await
        .expect("hash again");
    assert_eq!(first, second, "catalog hash is not stable across calls");

    conn.close().await.expect("close");
}
