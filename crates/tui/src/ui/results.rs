//! The virtualized results table: header, sort indicator, selected row, marked rows, footer.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders};

use crate::app::{AppState, Focus, SortDirection};
use crate::theme;

/// Widest a single column may get before it is truncated.
const MAX_COL_WIDTH: u16 = 40;
/// Narrowest a column may be squeezed to when the row does not fit.
const MIN_COL_WIDTH: u16 = 4;
/// Columns reserved on the left for the cursor / mark edge.
const GUTTER: u16 = 2;
/// What a SQL NULL looks like in a cell.
const NULL: &str = "∅";

/// Draw the results pane.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let focused = state.focus == Focus::Table;
    let border = if focused {
        theme::ACCENT
    } else {
        theme::BORDER
    };
    let title_style = Style::default().fg(if focused { theme::ACCENT } else { theme::DIM });

    let rows_total = state.table.visible_len();
    let title = match state.table.result() {
        Some(results) => format!(
            " results — {}{} rows ",
            rows_total,
            if results.has_more { "+" } else { "" }
        ),
        None => " results ".to_string(),
    };

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .title_top(Line::styled(title, title_style));

    // A batch gets a tab strip on the top edge: `1 commits · 2 sessions`, active one lit.
    if state.table.sets.len() > 1 {
        let mut spans = vec![Span::raw(" ")];
        for (index, set) in state.table.sets.iter().enumerate() {
            let selected = index == state.table.active;
            let style = if selected {
                Style::default()
                    .fg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme::DIM)
            };
            if index > 0 {
                spans.push(Span::styled(" · ", Style::default().fg(theme::DIM)));
            }
            spans.push(Span::styled(
                format!("{} {}", index + 1, tab_label(set)),
                style,
            ));
        }
        spans.push(Span::raw(" "));
        block = block.title_top(Line::from(spans).right_aligned());
    }

    let block = block
        .title_bottom(Line::styled(
            format!(" {} ", footer(state)),
            Style::default().fg(theme::DIM),
        ))
        .title_bottom(
            Line::styled(
                format!(" {} ", hints(state)),
                Style::default().fg(theme::DIM),
            )
            .right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(results) = state.table.result() else {
        return;
    };
    if inner.width <= GUTTER || inner.height < 2 {
        return;
    }

    let widths = column_widths(state, inner);
    let visible = state.table.visible_rows();
    let body_height = inner.height.saturating_sub(1) as usize;
    let start = window_start(state.table.cursor, visible.len(), body_height);

    // ── header ───────────────────────────────────────────────────────────────────────────────
    let mut x = inner.x + GUTTER;
    for (col, meta) in results.columns.iter().enumerate() {
        let Some(&width) = widths.get(col) else { break };
        if x >= inner.right() {
            break;
        }
        let indicator = match state.table.sort {
            Some((sorted, SortDirection::Ascending)) if sorted == col => " ▲",
            Some((sorted, SortDirection::Descending)) if sorted == col => " ▼",
            _ => "",
        };
        let mut style = Style::default().fg(theme::ACCENT);
        if focused && col == state.table.col {
            style = style.add_modifier(Modifier::BOLD).fg(theme::WARNING);
        }
        let text = super::transcript::truncate(
            &format!("{}{indicator}", meta.name),
            width.saturating_sub(1) as usize,
        );
        frame
            .buffer_mut()
            .set_stringn(x, inner.y, text, width as usize, style);
        x = x.saturating_add(width);
    }

    // ── rows (only the visible window is ever measured or painted) ───────────────────────────
    for (offset, &row_index) in visible.iter().skip(start).take(body_height).enumerate() {
        let y = inner.y + 1 + offset as u16;
        let Some(row) = results.rows.get(row_index) else {
            continue;
        };
        let is_cursor = start + offset == state.table.cursor;
        let is_marked = state.table.marks.contains(&row_index);

        if is_cursor || is_marked {
            let edge = if is_cursor {
                theme::ACCENT
            } else {
                theme::WARNING
            };
            frame
                .buffer_mut()
                .set_stringn(inner.x, y, "▎", 1, Style::default().fg(edge));
        }

        let mut x = inner.x + GUTTER;
        for col in 0..results.columns.len() {
            let Some(&width) = widths.get(col) else { break };
            if x >= inner.right() {
                break;
            }
            let raw = row.display(col, NULL);
            let text = super::transcript::truncate(raw, width.saturating_sub(1) as usize);
            frame
                .buffer_mut()
                .set_stringn(x, y, text, width as usize, cell_style(row.get(col)));
            x = x.saturating_add(width);
        }

        if is_cursor {
            // Applied last so it patches the background without losing the per-cell colours.
            frame.buffer_mut().set_style(
                Rect::new(inner.x, y, inner.width, 1),
                Style::default().bg(theme::SELECTION),
            );
        }
    }
}

/// Column widths for the current viewport.
///
/// Sized from the visible rows only, so a 500-row page does not have to be measured to paint.
#[must_use]
pub fn column_widths(state: &AppState, area: Rect) -> Vec<u16> {
    let Some(results) = state.table.result() else {
        return Vec::new();
    };
    let mut widths: Vec<u16> = results
        .columns
        .iter()
        .map(|c| (c.name.chars().count() as u16 + 3).min(MAX_COL_WIDTH))
        .collect();

    let visible = state.table.visible_rows();
    let body_height = area.height.saturating_sub(1) as usize;
    let start = window_start(state.table.cursor, visible.len(), body_height);
    for &row_index in visible.iter().skip(start).take(body_height) {
        let Some(row) = results.rows.get(row_index) else {
            continue;
        };
        for (col, width) in widths.iter_mut().enumerate() {
            let len = row.display(col, NULL).chars().count() as u16;
            *width = (*width).max(len.saturating_add(2)).min(MAX_COL_WIDTH);
        }
    }

    // Squeeze proportionally when the row is wider than the pane, then drop the overflow.
    let available = area.width.saturating_sub(GUTTER);
    let total: u16 = widths.iter().copied().sum();
    if total > available && total > 0 {
        for width in &mut widths {
            let scaled = u32::from(*width) * u32::from(available) / u32::from(total);
            *width = (scaled as u16).max(MIN_COL_WIDTH);
        }
    }
    widths
}

/// Footer text: position, mark count, key hints.
#[must_use]
/// Short name for a tab: the statement's main table, falling back to its first column.
fn tab_label(set: &snorlax_core::ResultSet) -> String {
    let name = set.label.clone().unwrap_or_else(|| {
        set.columns
            .first()
            .map_or_else(|| "result".to_string(), |c| c.name.clone())
    });
    format!("{name} ({})", set.rows.len())
}

pub fn footer(state: &AppState) -> String {
    let total = state.table.visible_len();
    let position = if total == 0 {
        "no rows".to_string()
    } else {
        format!("row {}/{}", state.table.cursor + 1, total)
    };
    let columns = state.table.result().map_or(0, |r| r.columns.len());
    let mut parts = vec![position, format!("col {}/{}", state.table.col + 1, columns)];
    if !state.table.marks.is_empty() {
        parts.push(format!("{} marked", state.table.marks.len()));
    }
    if let Some(filter) = &state.table.filter {
        parts.push(if state.table.filtering {
            format!("/{filter}█")
        } else {
            format!("/{filter}")
        });
    }
    if state.table.paging {
        parts.push("paging…".to_string());
    }
    parts.join(" · ")
}

/// Right-hand key hints in the pane footer.
fn hints(state: &AppState) -> &'static str {
    match (state.focus, state.table.sets.len() > 1) {
        (Focus::Table, true) => "[/]/1-9 switch result · jk scroll · space mark · a ask · / filter",
        (Focus::Table, false) => "↑↓/jk scroll · space mark · a ask · s sort · / filter · y yank",
        (Focus::Prompt, true) => "ctrl+←/→ switch result · tab to focus",
        (Focus::Prompt, false) => "tab to focus",
    }
}

/// First row of the visible window, derived from the cursor so drawing stays a pure function.
#[must_use]
pub fn window_start(cursor: usize, len: usize, height: usize) -> usize {
    if height == 0 || len <= height {
        return 0;
    }
    cursor.saturating_sub(height / 2).min(len - height)
}

/// Colour a cell by what it looks like: NULL dim, numbers warm, booleans mint.
fn cell_style(cell: Option<&str>) -> Style {
    match cell {
        None => Style::default().fg(theme::DIM),
        Some(value) if value.parse::<f64>().is_ok() => Style::default().fg(theme::WARNING),
        Some("t" | "true") => Style::default().fg(theme::SUCCESS),
        Some("f" | "false") => Style::default().fg(theme::DIM),
        Some(_) => Style::default().fg(theme::FG),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{
        CliOverrides, ColumnMeta, Profile, RequestId, ResultSet, Row, SessionPolicy,
    };

    fn state() -> AppState {
        let policy =
            SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default());
        let mut state = AppState::new(policy, "claude-sonnet-5".into());
        state.table.load(
            ResultSet {
                columns: vec![
                    ColumnMeta::new("id", "int4"),
                    ColumnMeta::new("name", "text"),
                ],
                rows: (0..100)
                    .map(|i| Row::new(vec![Some(i.to_string()), Some(format!("row{i}"))]))
                    .collect(),
                ..ResultSet::default()
            },
            RequestId(1),
        );
        state
    }

    #[test]
    fn the_window_keeps_the_cursor_visible_without_running_off_the_end() {
        assert_eq!(window_start(0, 100, 10), 0);
        assert_eq!(window_start(4, 100, 10), 0);
        assert_eq!(window_start(50, 100, 10), 45);
        assert_eq!(window_start(99, 100, 10), 90);
        assert_eq!(window_start(3, 5, 10), 0);
    }

    #[test]
    fn columns_never_exceed_the_pane() {
        let state = state();
        let area = Rect::new(0, 0, 20, 8);
        let widths = column_widths(&state, area);
        assert_eq!(widths.len(), 2);
        assert!(widths.iter().copied().sum::<u16>() <= area.width);
    }

    #[test]
    fn the_footer_reports_position_and_marks() {
        let mut state = state();
        state.table.toggle_mark();
        assert!(state.table.marks.len() == 1);
        let footer = footer(&state);
        assert!(footer.starts_with("row 1/100"), "{footer}");
        assert!(footer.contains("1 marked"), "{footer}");
    }
}
