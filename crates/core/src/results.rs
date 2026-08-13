//! Result sets, as the table widget and the LLM's "answer" context both see them.
//!
//! Values arrive already rendered to text by `snorlax-db` — the TUI never needs the postgres type
//! system, and the model gets the same strings the user is looking at.

use serde::{Deserialize, Serialize};

use crate::classify::Classification;

/// One column of a result set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnMeta {
    /// Column name as postgres reported it.
    pub name: String,
    /// Postgres type name (`text`, `uuid`, `timestamptz`, ...).
    pub pg_type: String,
}

impl ColumnMeta {
    /// Build column metadata.
    #[must_use]
    pub fn new(name: impl Into<String>, pg_type: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            pg_type: pg_type.into(),
        }
    }
}

/// One row, pre-rendered. `None` is SQL NULL, which the table draws dimmed as `∅`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Row {
    /// One entry per column, in column order.
    pub cells: Vec<Option<String>>,
}

impl Row {
    /// Build a row.
    #[must_use]
    pub fn new(cells: Vec<Option<String>>) -> Self {
        Self { cells }
    }

    /// Cell at `idx`, or `None` when out of range or SQL NULL.
    #[must_use]
    pub fn get(&self, idx: usize) -> Option<&str> {
        self.cells.get(idx).and_then(|c| c.as_deref())
    }

    /// Cell at `idx` rendered for display, with `null_text` substituted for NULL.
    #[must_use]
    pub fn display<'a>(&'a self, idx: usize, null_text: &'a str) -> &'a str {
        self.get(idx).unwrap_or(null_text)
    }
}

impl From<Vec<Option<String>>> for Row {
    fn from(cells: Vec<Option<String>>) -> Self {
        Self { cells }
    }
}

/// The outcome of one executed statement.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResultSet {
    /// Column metadata; empty for statements that return no rows.
    pub columns: Vec<ColumnMeta>,
    /// Rows fetched so far (at most `max_rows` until the user scrolls).
    pub rows: Vec<Row>,
    /// True when postgres has more rows than were fetched.
    pub has_more: bool,
    /// Rows affected, for `INSERT`/`UPDATE`/`DELETE`. `None` for selects.
    pub rows_affected: Option<u64>,
    /// Postgres command tag (`SELECT 12`, `UPDATE 3`).
    pub command_tag: Option<String>,
    /// Wall-clock execution time.
    pub elapsed_ms: u64,
    /// Classification of the statement that produced this.
    pub classification: Classification,
    /// Short name for this set, used to label its tab when a batch produced several. Normally the
    /// statement's main table.
    #[serde(default)]
    pub label: Option<String>,
}

impl ResultSet {
    /// Rows currently held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// True when nothing was returned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Index of a column by name.
    #[must_use]
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }

    /// The transcript's one-line summary: `✓ 12 rows · 34ms · read`.
    #[must_use]
    pub fn summary_line(&self) -> String {
        let count = match self.rows_affected {
            Some(n) => format!("{n} rows affected"),
            None => {
                let more = if self.has_more { "+" } else { "" };
                format!("{}{} rows", self.rows.len(), more)
            }
        };
        format!(
            "{count} · {}ms · {}",
            self.elapsed_ms,
            self.classification.label()
        )
    }

    /// Render a capped slice of this result set as pipe-delimited text for the model's context
    /// when the user asks *about* the current results.
    ///
    /// Caps both rows and total characters so a wide result set cannot blow the context budget.
    #[must_use]
    pub fn to_context_block(&self, max_rows: usize, max_chars: usize) -> String {
        let mut out = String::new();
        out.push_str(
            &self
                .columns
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(" | "),
        );
        out.push('\n');
        for row in self.rows.iter().take(max_rows) {
            if out.len() >= max_chars {
                out.push_str("… (truncated)\n");
                break;
            }
            let line: Vec<&str> = (0..self.columns.len().max(row.cells.len()))
                .map(|i| row.display(i, "NULL"))
                .collect();
            out.push_str(&line.join(" | "));
            out.push('\n');
        }
        if self.rows.len() > max_rows {
            out.push_str(&format!("… {} more rows\n", self.rows.len() - max_rows));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ResultSet {
        ResultSet {
            columns: vec![
                ColumnMeta::new("id", "uuid"),
                ColumnMeta::new("name", "text"),
            ],
            rows: vec![
                Row::new(vec![Some("1".into()), Some("acme".into())]),
                Row::new(vec![Some("2".into()), None]),
            ],
            elapsed_ms: 34,
            ..ResultSet::default()
        }
    }

    #[test]
    fn context_block_renders_nulls_and_caps_rows() {
        let block = sample().to_context_block(1, 10_000);
        assert!(block.starts_with("id | name\n1 | acme\n"));
        assert!(block.contains("1 more rows"));
    }

    #[test]
    fn summary_line_reads_like_the_mockup() {
        assert_eq!(sample().summary_line(), "2 rows · 34ms · read");
    }
}
