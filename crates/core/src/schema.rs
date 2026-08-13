//! The compacted schema digest injected into every system prompt.
//!
//! `snorlax-db` introspects `pg_catalog` / `information_schema` into these types, hashes the
//! catalog state, caches the result at
//! `~/.local/share/snorlax/schema/<profile>.digest`, and renders it to the token-dense form shown
//! on mockup screen 0. The *rendering* lives in `snorlax-db::digest` (it has the golden test);
//! `core` owns the shapes and the cheap statistics.

use serde::{Deserialize, Serialize};

/// Hash over the catalog state the digest was built from. A cache hit means "no migrations
/// landed since last launch" and startup skips introspection.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SchemaHash(pub String);

impl SchemaHash {
    /// Short form for the status bar / digest header (`hash 9f3a41c2`).
    #[must_use]
    pub fn short(&self) -> &str {
        let end = self
            .0
            .char_indices()
            .nth(8)
            .map_or(self.0.len(), |(i, _)| i);
        &self.0[..end]
    }
}

impl std::fmt::Display for SchemaHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The whole digest for one database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaDigest {
    /// Profile this was built for (also the cache filename).
    pub profile: String,
    /// Database name.
    pub database: String,
    /// Catalog hash; the cache key.
    pub hash: SchemaHash,
    /// Unix seconds when the digest was built.
    pub generated_at: i64,
    /// Tables/views, in the order they should be rendered.
    pub tables: Vec<TableDigest>,
    /// User-defined enum types.
    pub enums: Vec<EnumDigest>,
}

impl SchemaDigest {
    /// Look up a relation by bare name or `schema.name`.
    #[must_use]
    pub fn table(&self, name: &str) -> Option<&TableDigest> {
        self.tables
            .iter()
            .find(|t| t.qualified_name() == name)
            .or_else(|| self.tables.iter().find(|t| t.name == name))
    }

    /// Counts for the startup screen and the status bar.
    #[must_use]
    pub fn stats(&self) -> SchemaStats {
        SchemaStats {
            tables: self.tables.len(),
            enums: self.enums.len(),
            columns: self.tables.iter().map(|t| t.columns.len()).sum(),
            indexes: self.tables.iter().map(|t| t.indexes.len()).sum(),
        }
    }
}

/// Cheap counts derived from a [`SchemaDigest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SchemaStats {
    /// Relation count.
    pub tables: usize,
    /// Enum type count.
    pub enums: usize,
    /// Total column count.
    pub columns: usize,
    /// Total index count.
    pub indexes: usize,
}

/// What kind of relation a [`TableDigest`] describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum RelationKind {
    #[default]
    Table,
    PartitionedTable,
    View,
    MaterializedView,
    ForeignTable,
}

/// One relation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDigest {
    /// Namespace (`public`, ...).
    pub schema: String,
    /// Relation name.
    pub name: String,
    /// Table / view / matview / ...
    pub kind: RelationKind,
    /// `reltuples` row estimate; negative means "never analyzed".
    pub estimated_rows: i64,
    /// `COMMENT ON TABLE`, when present.
    pub comment: Option<String>,
    /// Columns in ordinal order.
    pub columns: Vec<ColumnDigest>,
    /// Indexes worth telling the model about.
    pub indexes: Vec<IndexDigest>,
}

impl TableDigest {
    /// `schema.name`, or just `name` when the schema is `public`.
    #[must_use]
    pub fn qualified_name(&self) -> String {
        if self.schema == "public" {
            self.name.clone()
        } else {
            format!("{}.{}", self.schema, self.name)
        }
    }

    /// Column by name.
    #[must_use]
    pub fn column(&self, name: &str) -> Option<&ColumnDigest> {
        self.columns.iter().find(|c| c.name == name)
    }

    /// Primary-key columns, in key order.
    #[must_use]
    pub fn primary_key(&self) -> Vec<&ColumnDigest> {
        self.columns.iter().filter(|c| c.is_primary_key).collect()
    }
}

/// One column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDigest {
    /// Column name.
    pub name: String,
    /// Compacted type name (`tstz` for `timestamp with time zone`, ...).
    pub ty: String,
    /// True when the column is nullable.
    pub nullable: bool,
    /// Default expression, compacted (`now()`, `f`, ...).
    pub default: Option<String>,
    /// Part of the primary key.
    pub is_primary_key: bool,
    /// Covered by a single-column unique constraint/index.
    pub is_unique: bool,
    /// Foreign key target, when this column has exactly one.
    pub references: Option<ColumnRef>,
    /// `COMMENT ON COLUMN`, when present.
    pub comment: Option<String>,
    /// How many rows per thousand have this column NULL, from `pg_stats`. `None` when the table
    /// has never been analyzed.
    ///
    /// Permille rather than a float so the digest stays comparable and hashable; the distinction
    /// that matters is only ever "empty / nearly empty / has data".
    ///
    /// A column that is null in every row is indistinguishable from a useful one in the schema
    /// alone — which is how a perfectly reasonable `GROUP BY author_name` collapses into a single
    /// empty group. Surfacing it steers the model to a column that actually holds data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub null_permille: Option<u16>,
}

impl ColumnDigest {
    /// True when `pg_stats` saw no non-null value at all.
    #[must_use]
    pub fn is_always_null(&self) -> bool {
        self.null_permille.is_some_and(|p| p >= 999)
    }

    /// True when the column is mostly, but not entirely, empty.
    #[must_use]
    pub fn is_mostly_null(&self) -> bool {
        self.null_permille.is_some_and(|p| (950..999).contains(&p))
    }
}

/// A `schema.table.column` reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnRef {
    /// Namespace, omitted when `public`.
    pub schema: Option<String>,
    /// Target relation.
    pub table: String,
    /// Target column.
    pub column: String,
}

impl std::fmt::Display for ColumnRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.schema {
            Some(s) => write!(f, "{}.{}.{}", s, self.table, self.column),
            None => write!(f, "{}.{}", self.table, self.column),
        }
    }
}

/// One index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDigest {
    /// Index name.
    pub name: String,
    /// Indexed columns/expressions in order.
    pub columns: Vec<String>,
    /// Unique index.
    pub unique: bool,
    /// Backs the primary key.
    pub primary: bool,
    /// Access method (`btree`, `gin`, ...); `None` when it is the default btree.
    pub method: Option<String>,
    /// Partial-index predicate.
    pub predicate: Option<String>,
}

/// One user-defined enum type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumDigest {
    /// Namespace.
    pub schema: String,
    /// Type name.
    pub name: String,
    /// Labels in sort order.
    pub values: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_hash_is_eight_chars() {
        assert_eq!(SchemaHash("9f3a41c2deadbeef".into()).short(), "9f3a41c2");
        assert_eq!(SchemaHash("abc".into()).short(), "abc");
    }
}
