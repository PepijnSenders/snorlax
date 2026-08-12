//! Compaction of a [`RawCatalog`] into a [`SchemaDigest`], and rendering that digest into the
//! token-dense text injected into the system prompt (~90 bytes/table; see mockup screen 0).
//!
//! Both functions are pure so they can be golden-tested against a fixture catalog snapshot with no
//! database in the loop.

use snorlax_core::{SchemaDigest, SchemaHash, TableDigest};

use crate::introspect::RawCatalog;

/// Compact a raw catalog into the digest.
///
/// Drops what the model cannot use (oids, storage parameters, check-constraint bodies) and
/// shortens what it can (`timestamp with time zone` → `tstz`, `now()` defaults kept verbatim).
#[must_use]
pub fn build_digest(profile: &str, hash: SchemaHash, catalog: &RawCatalog) -> SchemaDigest {
    let _ = (profile, hash, catalog);
    todo!("join relations/columns/constraints/indexes into TableDigests and compact type names")
}

/// Render the digest to the exact form the system prompt carries.
///
/// ```text
/// -- dev/appdb · 42 tables · hash 9f3a41c2
/// organizations ≈1.2k rows
///   id uuid PK · name text · slug text UQ · created_at tstz=now()
/// ```
#[must_use]
pub fn render_digest(digest: &SchemaDigest) -> String {
    let _ = digest;
    todo!("render the digest header, then each table, then the enum footer")
}

/// Render one table's line pair. Split out so `describe_table` and the digest agree on format.
#[must_use]
pub fn render_table(table: &TableDigest) -> String {
    let _ = table;
    todo!("render `name ≈rows` then the indented column line")
}

/// Compact a `format_type()` name for the digest (`timestamp with time zone` → `tstz`).
#[must_use]
pub fn compact_type(pg_type: &str) -> String {
    let _ = pg_type;
    todo!("map the common postgres type names to their short forms")
}

/// Human row estimate: `1234` → `≈1.2k`, `1_200_000` → `≈1.2M`, negative → `≈?`.
#[must_use]
pub fn compact_rowcount(reltuples: i64) -> String {
    let _ = reltuples;
    todo!("format the reltuples estimate")
}
