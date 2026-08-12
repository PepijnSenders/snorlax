//! `snorlax-db` — everything that touches Postgres.
//!
//! Layers 1 and 3 of the write guard live here: connections open with
//! `default_transaction_read_only = on` ([`conn`]), and an armed write runs inside
//! `BEGIN → statement → verify rowcount → COMMIT` with an automatic `ROLLBACK` on mismatch
//! ([`write`]). Layer 2 (classification) is in `snorlax-core` and is applied by the caller before
//! anything here is reached.
//!
//! This crate never depends on `snorlax-llm` or `snorlax-store`.

pub mod cache;
pub mod conn;
pub mod digest;
pub mod error;
pub mod exec;
pub mod explain;
pub mod introspect;
pub mod tools;
pub mod write;

pub use conn::Connection;
pub use error::DbError;
pub use introspect::RawCatalog;
pub use tools::DbSchemaTools;
