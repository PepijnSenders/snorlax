//! The describe pass over `pg_catalog` / `information_schema`.
//!
//! Runs on every startup, but the expensive part is skipped when [`catalog_hash`] matches the
//! cached digest — that is the "instant when unchanged, rebuilt when migrations landed" behaviour
//! on mockup screen 0.
//!
//! Every query here runs over [`Connection::simple`] (the simple query protocol), so every value
//! comes back as text already and none of this needs per-type `FromSql` handling — see the
//! crate-level note on [`crate::conn`].

use sha2::{Digest, Sha256};
use snorlax_core::SchemaHash;

use crate::conn::Connection;
use crate::error::DbError;
use crate::exec::quote_literal;

/// Namespaces never worth showing the model.
const EXCLUDED_SCHEMAS: &str = "'pg_catalog', 'information_schema', 'pg_toast'";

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
    /// Planner statistics worth showing the model — currently how empty each column is.
    pub stats: Vec<RawColumnStat>,
}

/// One column's `pg_stats` row, for the parts of it a query author would care about.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RawColumnStat {
    /// Schema of the table.
    pub schema: String,
    /// Table name.
    pub table: String,
    /// Column name.
    pub column: String,
    /// Rows per thousand where the column is NULL.
    pub null_permille: u16,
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
/// One query, aggregated server-side: relation identity, column shape (name/type/nullability/has
/// a default), constraint definitions and index definitions, plus enum labels. Deliberately
/// excludes `reltuples` (row estimates drift constantly via autovacuum with no schema change) so
/// the cache does not thrash on nothing.
pub async fn catalog_hash(conn: &Connection) -> Result<SchemaHash, DbError> {
    let sql = format!(
        "WITH rel AS (
            SELECT c.oid, c.relname, n.nspname, c.relkind
            FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
            WHERE c.relkind IN ('r','p','v','m','f') AND n.nspname NOT IN ({EXCLUDED_SCHEMAS})
         ),
         cols AS (
            SELECT attrelid,
                   string_agg(attname || ':' || atttypid::text || ':' || attnotnull::text || ':' || atthasdef::text, ',' ORDER BY attnum) AS sig
            FROM pg_attribute
            WHERE attnum > 0 AND NOT attisdropped
            GROUP BY attrelid
         ),
         cons AS (
            SELECT conrelid,
                   string_agg(conname || ':' || contype::text || ':' || pg_get_constraintdef(oid), ',' ORDER BY conname) AS sig
            FROM pg_constraint
            GROUP BY conrelid
         ),
         idx AS (
            SELECT x.indrelid,
                   string_agg(x.indexname || ':' || x.indexdef, ',' ORDER BY x.indexname) AS sig
            FROM (
                SELECT i.indrelid, ic.relname AS indexname, pg_get_indexdef(i.indexrelid) AS indexdef
                FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid
            ) x
            GROUP BY x.indrelid
         ),
         enums AS (
            SELECT string_agg(t.typname || ':' || e.labels, '|' ORDER BY t.typname) AS sig
            FROM pg_type t
            JOIN (
                SELECT enumtypid, string_agg(enumlabel, ',' ORDER BY enumsortorder) AS labels
                FROM pg_enum GROUP BY enumtypid
            ) e ON e.enumtypid = t.oid
         )
         SELECT COALESCE(string_agg(
             rel.nspname || '.' || rel.relname || ':' || rel.relkind::text || '|' ||
             COALESCE(cols.sig, '') || '|' || COALESCE(cons.sig, '') || '|' || COALESCE(idx.sig, ''),
             '#' ORDER BY rel.oid
         ), '') || '||ENUMS:' || COALESCE((SELECT sig FROM enums), '')
         FROM rel
         LEFT JOIN cols ON cols.attrelid = rel.oid
         LEFT JOIN cons ON cons.conrelid = rel.oid
         LEFT JOIN idx ON idx.indrelid = rel.oid"
    );

    let outcome = conn.simple(&sql).await?;
    let text = outcome
        .rows
        .first()
        .and_then(|row| row.first())
        .and_then(|cell| cell.as_deref())
        .unwrap_or_default();

    let mut hasher = Sha256::new();
    // Mixed in so upgrading snorlax invalidates every cached digest. Without it a database whose
    // schema has not changed keeps serving a digest built by the old code, and new information
    // (the always-null markers, say) silently never appears. Bump on any digest format change.
    hasher.update(DIGEST_FORMAT_VERSION.to_le_bytes());
    hasher.update(text.as_bytes());
    Ok(SchemaHash(format!("{:x}", hasher.finalize())))
}

/// Version of the digest format, mixed into [`catalog_hash`]. Bump whenever the digest gains or
/// changes a field, so caches from an older snorlax are rebuilt rather than reused.
pub const DIGEST_FORMAT_VERSION: u32 = 2;

/// Run the full describe pass.
pub async fn load_catalog(conn: &Connection) -> Result<RawCatalog, DbError> {
    let database = current_database(conn).await?;
    let relations = load_relations(conn).await?;
    let columns = load_columns(conn).await?;
    let constraints = load_constraints(conn).await?;
    let indexes = load_indexes(conn).await?;
    let enums = load_enums(conn).await?;
    let comments = load_comments(conn).await?;
    let stats = load_column_stats(conn).await?;

    Ok(RawCatalog {
        database,
        relations,
        columns,
        constraints,
        indexes,
        enums,
        comments,
        stats,
    })
}

async fn current_database(conn: &Connection) -> Result<String, DbError> {
    let outcome = conn.simple("SELECT current_database()").await?;
    Ok(outcome
        .rows
        .first()
        .and_then(|row| row.first())
        .and_then(|cell| cell.clone())
        .unwrap_or_default())
}

async fn load_relations(conn: &Connection) -> Result<Vec<RawRelation>, DbError> {
    let sql = format!(
        "SELECT c.oid::text, n.nspname, c.relname, c.relkind::text, c.reltuples::text
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE c.relkind IN ('r','p','v','m','f') AND n.nspname NOT IN ({EXCLUDED_SCHEMAS})
         ORDER BY n.nspname, c.relname"
    );
    let outcome = conn.simple(&sql).await?;
    outcome
        .rows
        .into_iter()
        .map(|row| {
            Ok(RawRelation {
                oid: cell(&row, 0)?.parse().map_err(parse_err("relation oid"))?,
                schema: cell(&row, 1)?,
                name: cell(&row, 2)?,
                relkind: cell(&row, 3)?
                    .chars()
                    .next()
                    .ok_or_else(|| DbError::Introspect("empty relkind".into()))?,
                reltuples: cell(&row, 4)?.parse().map_err(parse_err("reltuples"))?,
            })
        })
        .collect()
}

async fn load_columns(conn: &Connection) -> Result<Vec<RawColumn>, DbError> {
    let sql = format!(
        "SELECT a.attrelid::text, a.attnum::text, a.attname,
                format_type(a.atttypid, a.atttypmod) AS type_name,
                (NOT a.attnotnull)::text AS nullable,
                pg_get_expr(ad.adbin, ad.adrelid) AS default_src
         FROM pg_attribute a
         JOIN pg_class c ON c.oid = a.attrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
         WHERE a.attnum > 0 AND NOT a.attisdropped
           AND c.relkind IN ('r','p','v','m','f') AND n.nspname NOT IN ({EXCLUDED_SCHEMAS})
         ORDER BY a.attrelid, a.attnum"
    );
    let outcome = conn.simple(&sql).await?;
    outcome
        .rows
        .into_iter()
        .map(|row| {
            Ok(RawColumn {
                relation_oid: cell(&row, 0)?.parse().map_err(parse_err("attrelid"))?,
                ordinal: cell(&row, 1)?.parse().map_err(parse_err("attnum"))?,
                name: cell(&row, 2)?,
                type_name: cell(&row, 3)?,
                nullable: cell(&row, 4)? == "true",
                default: row.get(5).cloned().flatten(),
            })
        })
        .collect()
}

async fn load_constraints(conn: &Connection) -> Result<Vec<RawConstraint>, DbError> {
    let sql = format!(
        "SELECT co.conrelid::text, co.conname, co.contype::text,
                array_to_string(ARRAY(
                    SELECT attname FROM pg_attribute
                    WHERE attrelid = co.conrelid AND attnum = ANY(co.conkey)
                    ORDER BY array_position(co.conkey, attnum)
                ), ',') AS columns,
                fn.nspname AS foreign_schema,
                fc.relname AS foreign_table,
                CASE WHEN co.confrelid <> 0 THEN array_to_string(ARRAY(
                    SELECT attname FROM pg_attribute
                    WHERE attrelid = co.confrelid AND attnum = ANY(co.confkey)
                    ORDER BY array_position(co.confkey, attnum)
                ), ',') END AS foreign_columns
         FROM pg_constraint co
         JOIN pg_class c ON c.oid = co.conrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         LEFT JOIN pg_class fc ON fc.oid = co.confrelid
         LEFT JOIN pg_namespace fn ON fn.oid = fc.relnamespace
         WHERE co.contype IN ('p', 'f', 'u') AND n.nspname NOT IN ({EXCLUDED_SCHEMAS})
         ORDER BY co.conrelid, co.conname"
    );
    let outcome = conn.simple(&sql).await?;
    outcome
        .rows
        .into_iter()
        .map(|row| {
            Ok(RawConstraint {
                relation_oid: cell(&row, 0)?.parse().map_err(parse_err("conrelid"))?,
                name: cell(&row, 1)?,
                contype: cell(&row, 2)?
                    .chars()
                    .next()
                    .ok_or_else(|| DbError::Introspect("empty contype".into()))?,
                columns: split_list(row.get(3).cloned().flatten()),
                foreign_schema: row.get(4).cloned().flatten(),
                foreign_table: row.get(5).cloned().flatten(),
                foreign_columns: split_list(row.get(6).cloned().flatten()),
            })
        })
        .collect()
}

async fn load_indexes(conn: &Connection) -> Result<Vec<RawIndex>, DbError> {
    let sql = format!(
        "SELECT i.indrelid::text, ic.relname AS index_name,
                array_to_string(ARRAY(
                    SELECT pg_get_indexdef(i.indexrelid, k, true)
                    FROM generate_subscripts(i.indkey, 1) AS k
                    ORDER BY k
                ), ',') AS columns,
                i.indisunique::text, i.indisprimary::text, am.amname,
                pg_get_expr(i.indpred, i.indrelid) AS predicate
         FROM pg_index i
         JOIN pg_class ic ON ic.oid = i.indexrelid
         JOIN pg_class tc ON tc.oid = i.indrelid
         JOIN pg_namespace n ON n.oid = tc.relnamespace
         JOIN pg_am am ON am.oid = ic.relam
         WHERE n.nspname NOT IN ({EXCLUDED_SCHEMAS})
         ORDER BY i.indrelid, ic.relname"
    );
    let outcome = conn.simple(&sql).await?;
    outcome
        .rows
        .into_iter()
        .map(|row| {
            Ok(RawIndex {
                relation_oid: cell(&row, 0)?.parse().map_err(parse_err("indrelid"))?,
                name: cell(&row, 1)?,
                columns: split_list(row.get(2).cloned().flatten()),
                unique: cell(&row, 3)? == "true",
                primary: cell(&row, 4)? == "true",
                method: cell(&row, 5)?,
                predicate: row.get(6).cloned().flatten(),
            })
        })
        .collect()
}

async fn load_enums(conn: &Connection) -> Result<Vec<RawEnum>, DbError> {
    let sql = "SELECT n.nspname, t.typname,
                      array_to_string(ARRAY(
                          SELECT enumlabel FROM pg_enum e
                          WHERE e.enumtypid = t.oid ORDER BY e.enumsortorder
                      ), ',') AS labels
               FROM pg_type t
               JOIN pg_namespace n ON n.oid = t.typnamespace
               WHERE t.typtype = 'e'
               ORDER BY n.nspname, t.typname";
    let outcome = conn.simple(sql).await?;
    outcome
        .rows
        .into_iter()
        .map(|row| {
            Ok(RawEnum {
                schema: cell(&row, 0)?,
                name: cell(&row, 1)?,
                values: split_list(row.get(2).cloned().flatten()),
            })
        })
        .collect()
}

/// Read `pg_stats.null_frac` for every column of interest.
///
/// Only populated for tables that have been analyzed; a table autovacuum has not reached yet
/// simply produces no rows, and the digest then says nothing about emptiness rather than guessing.
async fn load_column_stats(conn: &Connection) -> Result<Vec<RawColumnStat>, DbError> {
    let sql = format!(
        "SELECT schemaname, tablename, attname, round(null_frac * 1000)::int::text
         FROM pg_stats
         WHERE schemaname NOT IN ({EXCLUDED_SCHEMAS}) AND null_frac > 0"
    );
    let outcome = conn.simple(&sql).await?;
    outcome
        .rows
        .into_iter()
        .map(|row| {
            Ok(RawColumnStat {
                schema: cell(&row, 0)?,
                table: cell(&row, 1)?,
                column: cell(&row, 2)?,
                null_permille: cell(&row, 3)?
                    .parse()
                    .map_err(parse_err("stats null_frac"))?,
            })
        })
        .collect()
}

async fn load_comments(conn: &Connection) -> Result<Vec<RawComment>, DbError> {
    let sql = format!(
        "SELECT c.oid::text, NULL::text AS ordinal, d.description
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         JOIN pg_description d ON d.objoid = c.oid AND d.objsubid = 0
         WHERE c.relkind IN ('r','p','v','m','f') AND n.nspname NOT IN ({EXCLUDED_SCHEMAS})
         UNION ALL
         SELECT c.oid::text, d.objsubid::text AS ordinal, d.description
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         JOIN pg_description d ON d.objoid = c.oid AND d.objsubid > 0
         WHERE c.relkind IN ('r','p','v','m','f') AND n.nspname NOT IN ({EXCLUDED_SCHEMAS})"
    );
    let outcome = conn.simple(&sql).await?;
    outcome
        .rows
        .into_iter()
        .map(|row| {
            Ok(RawComment {
                relation_oid: cell(&row, 0)?.parse().map_err(parse_err("comment oid"))?,
                ordinal: match row.get(1).cloned().flatten() {
                    Some(s) => Some(s.parse().map_err(parse_err("comment ordinal"))?),
                    None => None,
                },
                text: cell(&row, 2)?,
            })
        })
        .collect()
}

/// Full detail for a single relation, rendered for the `describe_table` agent tool.
pub async fn describe_relation(conn: &Connection, table: &str) -> Result<String, DbError> {
    let (schema_filter, name) = split_table(table);
    let schema_clause = schema_filter
        .as_deref()
        .map(|s| format!(" AND n.nspname = {}", quote_literal(s)))
        .unwrap_or_default();

    let sql = format!(
        "SELECT c.oid::text, n.nspname, c.relname, c.relkind::text, c.reltuples::text, d.description
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         LEFT JOIN pg_description d ON d.objoid = c.oid AND d.objsubid = 0
         WHERE c.relname = {} {schema_clause}
           AND c.relkind IN ('r','p','v','m','f') AND n.nspname NOT IN ({EXCLUDED_SCHEMAS})
         ORDER BY n.nspname LIMIT 1",
        quote_literal(&name)
    );
    let outcome = conn.simple(&sql).await?;
    let Some(row) = outcome.rows.first() else {
        return Err(DbError::Introspect(format!("no such table: {table}")));
    };

    let oid: u32 = cell(row, 0)?.parse().map_err(parse_err("relation oid"))?;
    let schema = cell(row, 1)?;
    let relname = cell(row, 2)?;
    let relkind = cell(row, 3)?;
    let reltuples: f32 = cell(row, 4)?.parse().unwrap_or(-1.0);
    let table_comment = row.get(5).cloned().flatten();

    let cols_sql = format!(
        "SELECT a.attname, format_type(a.atttypid, a.atttypmod), (NOT a.attnotnull)::text,
                pg_get_expr(ad.adbin, ad.adrelid), col_description(a.attrelid, a.attnum)
         FROM pg_attribute a
         LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
         WHERE a.attrelid = {oid} AND a.attnum > 0 AND NOT a.attisdropped
         ORDER BY a.attnum"
    );
    let cols_outcome = conn.simple(&cols_sql).await?;

    let cons_sql = format!(
        "SELECT conname, contype::text, pg_get_constraintdef(oid)
         FROM pg_constraint WHERE conrelid = {oid} ORDER BY conname"
    );
    let cons_outcome = conn.simple(&cons_sql).await?;

    let idx_sql = format!(
        "SELECT ic.relname, pg_get_indexdef(i.indexrelid), i.indisunique::text, i.indisprimary::text
         FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid
         WHERE i.indrelid = {oid} ORDER BY ic.relname"
    );
    let idx_outcome = conn.simple(&idx_sql).await?;

    let mut out = format!("{schema}.{relname} ({relkind}, ~{reltuples} rows)\n");
    if let Some(comment) = &table_comment {
        out.push_str(&format!("-- {comment}\n"));
    }
    out.push_str("columns:\n");
    for col in &cols_outcome.rows {
        let name = cell(col, 0)?;
        let ty = cell(col, 1)?;
        let nullable = cell(col, 2)? == "true";
        let default = col.get(3).cloned().flatten();
        let comment = col.get(4).cloned().flatten();
        out.push_str(&format!(
            "  {name} {ty}{}",
            if nullable { "" } else { " NOT NULL" }
        ));
        if let Some(d) = default {
            out.push_str(&format!(" DEFAULT {d}"));
        }
        if let Some(c) = comment {
            out.push_str(&format!(" -- {c}"));
        }
        out.push('\n');
    }
    if !cons_outcome.rows.is_empty() {
        out.push_str("constraints:\n");
        for con in &cons_outcome.rows {
            out.push_str(&format!("  {} {}\n", cell(con, 0)?, cell(con, 2)?));
        }
    }
    if !idx_outcome.rows.is_empty() {
        out.push_str("indexes:\n");
        for idx in &idx_outcome.rows {
            let unique = cell(idx, 2)? == "true";
            let primary = cell(idx, 3)? == "true";
            let flag = if primary {
                " PRIMARY"
            } else if unique {
                " UNIQUE"
            } else {
                ""
            };
            out.push_str(&format!("  {}{flag}: {}\n", cell(idx, 0)?, cell(idx, 1)?));
        }
    }

    Ok(out)
}

fn split_table(table: &str) -> (Option<String>, String) {
    match table.split_once('.') {
        Some((schema, name)) => (Some(schema.to_string()), name.to_string()),
        None => (None, table.to_string()),
    }
}

fn split_list(value: Option<String>) -> Vec<String> {
    match value {
        Some(s) if !s.is_empty() => s.split(',').map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

fn cell(row: &[Option<String>], idx: usize) -> Result<String, DbError> {
    row.get(idx)
        .cloned()
        .flatten()
        .ok_or_else(|| DbError::Introspect(format!("unexpected NULL in column {idx}")))
}

fn parse_err<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> DbError {
    move |e| DbError::Introspect(format!("could not parse {what}: {e}"))
}
