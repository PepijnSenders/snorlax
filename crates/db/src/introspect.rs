//! The describe pass over `pg_catalog` / `information_schema`.
//!
//! Runs on every startup, but the expensive part is skipped when [`catalog_hash`] matches the
//! cached digest — that is the "instant when unchanged, rebuilt when migrations landed" behaviour
//! on mockup screen 0.

use snorlax_core::SchemaHash;

use crate::conn::Connection;
use crate::error::DbError;

/// The raw introspection result, before compaction into a digest.
///
/// Kept as a separate type so the digest builder is a pure function that can be golden-tested
/// against a fixture catalog snapshot without a database.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RawCatalog {
    /// Database name.
    pub database: String,
    /// One row per relation.
    pub relations: Vec<RawRelation>,
    /// One row per column, joined to relations by `relation_oid`.
    pub columns: Vec<RawColumn>,
    /// Primary/foreign/unique constraints.
    pub constraints: Vec<RawConstraint>,
    /// Indexes worth showing the model.
    pub indexes: Vec<RawIndex>,
    /// User-defined enum types and their labels.
    pub enums: Vec<RawEnum>,
    /// `COMMENT ON` texts, keyed by object.
    pub comments: Vec<RawComment>,
}

/// A relation as `pg_class` sees it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RawRelation {
    /// `pg_class.oid`.
    pub oid: u32,
    /// Namespace name.
    pub schema: String,
    /// Relation name.
    pub name: String,
    /// `pg_class.relkind`.
    pub relkind: char,
    /// `pg_class.reltuples`.
    pub reltuples: f32,
}

/// A column as `pg_attribute` + `information_schema.columns` see it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RawColumn {
    /// Owning relation oid.
    pub relation_oid: u32,
    /// `attnum`.
    pub ordinal: i16,
    /// Column name.
    pub name: String,
    /// `format_type()` output.
    pub type_name: String,
    /// `NOT NULL` inverted.
    pub nullable: bool,
    /// Default expression source, when any.
    pub default: Option<String>,
}

/// A constraint as `pg_constraint` sees it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RawConstraint {
    /// Owning relation oid.
    pub relation_oid: u32,
    /// Constraint name.
    pub name: String,
    /// `pg_constraint.contype`: `p`, `f`, `u`, `c`.
    pub contype: char,
    /// Constrained columns, in key order.
    pub columns: Vec<String>,
    /// Referenced relation, for foreign keys.
    pub foreign_schema: Option<String>,
    /// Referenced relation name, for foreign keys.
    pub foreign_table: Option<String>,
    /// Referenced columns, for foreign keys.
    pub foreign_columns: Vec<String>,
}

/// An index as `pg_index` sees it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RawIndex {
    /// Owning relation oid.
    pub relation_oid: u32,
    /// Index name.
    pub name: String,
    /// Indexed columns/expressions in order.
    pub columns: Vec<String>,
    /// Unique index.
    pub unique: bool,
    /// Backs the primary key.
    pub primary: bool,
    /// Access method name.
    pub method: String,
    /// Partial-index predicate source.
    pub predicate: Option<String>,
}

/// A user-defined enum type.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RawEnum {
    /// Namespace name.
    pub schema: String,
    /// Type name.
    pub name: String,
    /// Labels in `enumsortorder`.
    pub values: Vec<String>,
}

/// A `COMMENT ON` text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RawComment {
    /// Relation the comment hangs off.
    pub relation_oid: u32,
    /// `None` for a table comment, `Some(attnum)` for a column comment.
    pub ordinal: Option<i16>,
    /// The text.
    pub text: String,
}

/// Cheap hash over catalog state, used as the digest cache key.
///
/// Must be cheap enough to run on every startup: a single query over
/// `pg_class`/`pg_attribute`/`pg_constraint`/`pg_index` modification markers, not a full dump.
pub async fn catalog_hash(conn: &Connection) -> Result<SchemaHash, DbError> {
    let _ = conn;
    todo!("hash the catalog's shape (oids, attnums, types, constraint defs) with sha2")
}

/// Run the full describe pass.
pub async fn load_catalog(conn: &Connection) -> Result<RawCatalog, DbError> {
    let _ = conn;
    todo!("query pg_catalog/information_schema for relations, columns, constraints, indexes, enums")
}

/// Full detail for a single relation, rendered for the `describe_table` agent tool.
pub async fn describe_relation(conn: &Connection, table: &str) -> Result<String, DbError> {
    let _ = (conn, table);
    todo!("introspect one relation and render it in full")
}
