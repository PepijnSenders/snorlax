//! Compaction of a [`RawCatalog`] into a [`SchemaDigest`], and rendering that digest into the
//! token-dense text injected into the system prompt (~90 bytes/table; see mockup screen 0).
//!
//! Both functions are pure so they can be golden-tested against a fixture catalog snapshot with no
//! database in the loop.

use std::collections::HashMap;

use snorlax_core::{
    ColumnDigest, ColumnRef, EnumDigest, IndexDigest, RelationKind, SchemaDigest, SchemaHash,
    TableDigest,
};

use crate::introspect::RawCatalog;

/// Compact a raw catalog into the digest.
///
/// Drops what the model cannot use (oids, storage parameters, check-constraint bodies) and
/// shortens what it can (`timestamp with time zone` → `tstz`, `now()` defaults kept verbatim).
#[must_use]
pub fn build_digest(profile: &str, hash: SchemaHash, catalog: &RawCatalog) -> SchemaDigest {
    // Index the per-relation pieces once so joining is O(n) instead of O(tables × columns).
    let mut columns_by_relation: HashMap<u32, Vec<&crate::introspect::RawColumn>> = HashMap::new();
    for column in &catalog.columns {
        columns_by_relation
            .entry(column.relation_oid)
            .or_default()
            .push(column);
    }

    let mut constraints_by_relation: HashMap<u32, Vec<&crate::introspect::RawConstraint>> =
        HashMap::new();
    for constraint in &catalog.constraints {
        constraints_by_relation
            .entry(constraint.relation_oid)
            .or_default()
            .push(constraint);
    }

    let mut indexes_by_relation: HashMap<u32, Vec<&crate::introspect::RawIndex>> = HashMap::new();
    for index in &catalog.indexes {
        indexes_by_relation
            .entry(index.relation_oid)
            .or_default()
            .push(index);
    }

    let mut table_comments: HashMap<u32, &str> = HashMap::new();
    let mut column_comments: HashMap<(u32, i16), &str> = HashMap::new();
    for comment in &catalog.comments {
        match comment.ordinal {
            None => {
                table_comments.insert(comment.relation_oid, comment.text.as_str());
            }
            Some(ordinal) => {
                column_comments.insert((comment.relation_oid, ordinal), comment.text.as_str());
            }
        }
    }

    // `pg_stats` is keyed by name rather than oid, which is why this map is not keyed like the
    // others.
    let null_fracs: HashMap<(&str, &str, &str), u16> = catalog
        .stats
        .iter()
        .map(|s| {
            (
                (s.schema.as_str(), s.table.as_str(), s.column.as_str()),
                s.null_permille,
            )
        })
        .collect();

    let tables = catalog
        .relations
        .iter()
        .map(|relation| {
            let empty_cols: Vec<&crate::introspect::RawColumn> = Vec::new();
            let raw_columns = columns_by_relation
                .get(&relation.oid)
                .unwrap_or(&empty_cols);
            let empty_cons: Vec<&crate::introspect::RawConstraint> = Vec::new();
            let raw_constraints = constraints_by_relation
                .get(&relation.oid)
                .unwrap_or(&empty_cons);

            let primary_key_columns: Vec<&str> = raw_constraints
                .iter()
                .filter(|c| c.contype == 'p')
                .flat_map(|c| c.columns.iter().map(String::as_str))
                .collect();
            let unique_columns: Vec<&str> = raw_constraints
                .iter()
                .filter(|c| c.contype == 'u' && c.columns.len() == 1)
                .flat_map(|c| c.columns.iter().map(String::as_str))
                .collect();
            let single_column_fks: HashMap<&str, ColumnRef> = raw_constraints
                .iter()
                .filter(|c| {
                    c.contype == 'f' && c.columns.len() == 1 && c.foreign_columns.len() == 1
                })
                .filter_map(|c| {
                    let foreign_table = c.foreign_table.clone()?;
                    let foreign_column = c.foreign_columns.first().cloned()?;
                    Some((
                        c.columns[0].as_str(),
                        ColumnRef {
                            schema: c.foreign_schema.clone().filter(|s| s != "public"),
                            table: foreign_table,
                            column: foreign_column,
                        },
                    ))
                })
                .collect();

            let mut columns: Vec<&crate::introspect::RawColumn> = raw_columns.clone();
            columns.sort_by_key(|c| c.ordinal);

            let columns = columns
                .into_iter()
                .map(|column| ColumnDigest {
                    name: column.name.clone(),
                    ty: compact_type(&column.type_name),
                    nullable: column.nullable,
                    default: column.default.as_deref().map(compact_default),
                    is_primary_key: primary_key_columns.contains(&column.name.as_str()),
                    is_unique: unique_columns.contains(&column.name.as_str()),
                    references: single_column_fks.get(column.name.as_str()).cloned(),
                    comment: column_comments
                        .get(&(relation.oid, column.ordinal))
                        .map(|s| (*s).to_string()),
                    null_permille: null_fracs
                        .get(&(
                            relation.schema.as_str(),
                            relation.name.as_str(),
                            column.name.as_str(),
                        ))
                        .copied(),
                })
                .collect();

            let indexes = indexes_by_relation
                .get(&relation.oid)
                .into_iter()
                .flatten()
                // The primary key's backing index is redundant: the column line already carries
                // "PK". Keep everything else, including single-column unique indexes.
                .filter(|idx| !idx.primary)
                .map(|idx| IndexDigest {
                    name: idx.name.clone(),
                    columns: idx.columns.clone(),
                    unique: idx.unique,
                    primary: idx.primary,
                    method: (idx.method != "btree").then(|| idx.method.clone()),
                    predicate: idx.predicate.clone(),
                })
                .collect();

            TableDigest {
                schema: relation.schema.clone(),
                name: relation.name.clone(),
                kind: relation_kind(relation.relkind),
                estimated_rows: relation.reltuples.round() as i64,
                comment: table_comments.get(&relation.oid).map(|s| (*s).to_string()),
                columns,
                indexes,
            }
        })
        .collect();

    let enums = catalog
        .enums
        .iter()
        .map(|e| EnumDigest {
            schema: e.schema.clone(),
            name: e.name.clone(),
            values: e.values.clone(),
        })
        .collect();

    SchemaDigest {
        profile: profile.to_string(),
        database: catalog.database.clone(),
        hash,
        generated_at: unix_now(),
        tables,
        enums,
    }
}

fn relation_kind(relkind: char) -> RelationKind {
    match relkind {
        'p' => RelationKind::PartitionedTable,
        'v' => RelationKind::View,
        'm' => RelationKind::MaterializedView,
        'f' => RelationKind::ForeignTable,
        _ => RelationKind::Table,
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or_default()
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
    let mut out = format!(
        "-- {}/{} · {} tables · hash {}\n",
        digest.profile,
        digest.database,
        digest.tables.len(),
        digest.hash.short()
    );
    for table in &digest.tables {
        out.push_str(&render_table(table));
        out.push('\n');
    }
    for e in &digest.enums {
        out.push_str(&format!("enum {}({})\n", e.name, e.values.join("|")));
    }
    out
}

/// Render one table's line pair. Split out so `describe_table` and the digest agree on format.
#[must_use]
pub fn render_table(table: &TableDigest) -> String {
    let mut out = format!(
        "{} {} rows\n  {}",
        table.qualified_name(),
        compact_rowcount(table.estimated_rows),
        table
            .columns
            .iter()
            .map(render_column)
            .collect::<Vec<_>>()
            .join(" · ")
    );
    for index in &table.indexes {
        out.push_str(&format!("\n  idx:({})", index.columns.join(", ")));
        if index.unique {
            out.push_str(" UNIQUE");
        }
    }
    out
}

fn render_column(column: &ColumnDigest) -> String {
    let mut s = format!("{} {}", column.name, column.ty);
    if column.is_primary_key {
        s.push_str(" PK");
        if let Some(r) = &column.references {
            s.push('→');
            s.push_str(&r.to_string());
        }
    } else if let Some(r) = &column.references {
        s.push_str(" FK→");
        s.push_str(&r.to_string());
    } else if column.is_unique {
        s.push_str(" UQ");
    }
    if let Some(default) = &column.default {
        s.push('=');
        s.push_str(default);
    }
    // Worth the handful of bytes: grouping or filtering on an empty column produces a
    // syntactically perfect query and a meaningless answer.
    if column.is_always_null() {
        s.push_str(" ⌀always-null");
    } else if column.is_mostly_null() {
        s.push_str(" ⌀mostly-null");
    }
    s
}

/// Compact a `format_type()` name for the digest (`timestamp with time zone` → `tstz`).
#[must_use]
pub fn compact_type(pg_type: &str) -> String {
    let (base, suffix) = match pg_type.find('(') {
        Some(idx) => (&pg_type[..idx], &pg_type[idx..]),
        None => (pg_type, ""),
    };
    let short = match base {
        "timestamp with time zone" => "tstz",
        "timestamp without time zone" => "ts",
        "time with time zone" => "timetz",
        "time without time zone" => "time",
        "character varying" => "varchar",
        "character" => "char",
        "double precision" => "float8",
        "real" => "float4",
        "boolean" => "bool",
        "integer" => "int4",
        "smallint" => "int2",
        "bigint" => "int8",
        other => other,
    };
    format!("{short}{suffix}")
}

fn compact_default(default: &str) -> String {
    let trimmed = default.trim();
    match trimmed {
        "true" => "t".to_string(),
        "false" => "f".to_string(),
        _ => match trimmed.rfind("::") {
            // Drop a trailing type cast for readability (`'active'::text` → `'active'`), but only
            // when what is left still looks like a literal/expression, not the whole string.
            Some(idx) if idx > 0 => trimmed[..idx].to_string(),
            _ => trimmed.to_string(),
        },
    }
}

/// Human row estimate: `1234` → `≈1.2k`, `1_200_000` → `≈1.2M`, negative → `≈?`.
#[must_use]
pub fn compact_rowcount(reltuples: i64) -> String {
    if reltuples < 0 {
        return "≈?".to_string();
    }
    if reltuples == 0 {
        return "≈0".to_string();
    }
    if reltuples < 1_000 {
        return format!("≈{reltuples}");
    }
    if reltuples < 1_000_000 {
        return format!("≈{:.1}k", reltuples as f64 / 1_000.0);
    }
    if reltuples < 1_000_000_000 {
        return format!("≈{:.1}M", reltuples as f64 / 1_000_000.0);
    }
    format!("≈{:.1}B", reltuples as f64 / 1_000_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::introspect::{RawColumn, RawConstraint, RawIndex, RawRelation};

    #[test]
    fn compact_type_shortens_known_names_and_keeps_parameters() {
        assert_eq!(compact_type("timestamp with time zone"), "tstz");
        assert_eq!(compact_type("character varying"), "varchar");
        assert_eq!(compact_type("character varying(255)"), "varchar(255)");
        assert_eq!(compact_type("uuid"), "uuid");
        assert_eq!(compact_type("text"), "text");
    }

    #[test]
    fn compact_rowcount_formats_magnitudes() {
        assert_eq!(compact_rowcount(-1), "≈?");
        assert_eq!(compact_rowcount(0), "≈0");
        assert_eq!(compact_rowcount(42), "≈42");
        assert_eq!(compact_rowcount(1_200), "≈1.2k");
        assert_eq!(compact_rowcount(1_200_000), "≈1.2M");
    }

    /// Golden test: a hardcoded fixture catalog snapshot, compacted and rendered, must produce
    /// exactly this text. A change to this output means the digest format changed — update the
    /// fixture deliberately, not by accident.
    #[test]
    fn digest_golden_fixture() {
        let catalog = fixture_catalog();
        let digest = build_digest("dev", SchemaHash("9f3a41c2deadbeef".into()), &catalog);
        let rendered = render_digest(&digest);

        let expected = "\
-- dev/appdb · 2 tables · hash 9f3a41c2
organizations ≈1.2k rows
  id uuid PK · name text · slug text UQ ⌀always-null · created_at tstz=now()
account_settings ≈1.2k rows
  organization_id uuid PK→organizations.id · tracking_enabled bool=f
enum session_status(active|idle|archived)
";
        assert_eq!(rendered, expected);
    }

    fn fixture_catalog() -> RawCatalog {
        RawCatalog {
            database: "appdb".to_string(),
            relations: vec![
                RawRelation {
                    oid: 1,
                    schema: "public".into(),
                    name: "organizations".into(),
                    relkind: 'r',
                    reltuples: 1_200.0,
                },
                RawRelation {
                    oid: 2,
                    schema: "public".into(),
                    name: "account_settings".into(),
                    relkind: 'r',
                    reltuples: 1_200.0,
                },
            ],
            columns: vec![
                RawColumn {
                    relation_oid: 1,
                    ordinal: 1,
                    name: "id".into(),
                    type_name: "uuid".into(),
                    nullable: false,
                    default: None,
                },
                RawColumn {
                    relation_oid: 1,
                    ordinal: 2,
                    name: "name".into(),
                    type_name: "text".into(),
                    nullable: false,
                    default: None,
                },
                RawColumn {
                    relation_oid: 1,
                    ordinal: 3,
                    name: "slug".into(),
                    type_name: "text".into(),
                    nullable: false,
                    default: None,
                },
                RawColumn {
                    relation_oid: 1,
                    ordinal: 4,
                    name: "created_at".into(),
                    type_name: "timestamp with time zone".into(),
                    nullable: false,
                    default: Some("now()".into()),
                },
                RawColumn {
                    relation_oid: 2,
                    ordinal: 1,
                    name: "organization_id".into(),
                    type_name: "uuid".into(),
                    nullable: false,
                    default: None,
                },
                RawColumn {
                    relation_oid: 2,
                    ordinal: 2,
                    name: "tracking_enabled".into(),
                    type_name: "boolean".into(),
                    nullable: false,
                    default: Some("false".into()),
                },
            ],
            constraints: vec![
                RawConstraint {
                    relation_oid: 1,
                    name: "organizations_pkey".into(),
                    contype: 'p',
                    columns: vec!["id".into()],
                    foreign_schema: None,
                    foreign_table: None,
                    foreign_columns: vec![],
                },
                RawConstraint {
                    relation_oid: 1,
                    name: "organizations_slug_key".into(),
                    contype: 'u',
                    columns: vec!["slug".into()],
                    foreign_schema: None,
                    foreign_table: None,
                    foreign_columns: vec![],
                },
                RawConstraint {
                    relation_oid: 2,
                    name: "account_settings_pkey".into(),
                    contype: 'p',
                    columns: vec!["organization_id".into()],
                    foreign_schema: None,
                    foreign_table: None,
                    foreign_columns: vec![],
                },
                RawConstraint {
                    relation_oid: 2,
                    name: "account_settings_organization_id_fkey".into(),
                    contype: 'f',
                    columns: vec!["organization_id".into()],
                    foreign_schema: Some("public".into()),
                    foreign_table: Some("organizations".into()),
                    foreign_columns: vec!["id".into()],
                },
            ],
            indexes: vec![
                RawIndex {
                    relation_oid: 1,
                    name: "organizations_pkey".into(),
                    columns: vec!["id".into()],
                    unique: true,
                    primary: true,
                    method: "btree".into(),
                    predicate: None,
                },
                RawIndex {
                    relation_oid: 2,
                    name: "account_settings_pkey".into(),
                    columns: vec!["organization_id".into()],
                    unique: true,
                    primary: true,
                    method: "btree".into(),
                    predicate: None,
                },
            ],
            enums: vec![snorlax_core_test_enum()],
            comments: vec![],
            // `slug` is empty in every row: the digest must say so, because the schema alone
            // makes it look like a perfectly good column to group by.
            stats: vec![crate::introspect::RawColumnStat {
                schema: "public".into(),
                table: "organizations".into(),
                column: "slug".into(),
                null_permille: 1000,
            }],
        }
    }

    fn snorlax_core_test_enum() -> crate::introspect::RawEnum {
        crate::introspect::RawEnum {
            schema: "public".into(),
            name: "session_status".into(),
            values: vec!["active".into(), "idle".into(), "archived".into()],
        }
    }
}
