//! Modal popups: history (`ctrl+r`), the `/model` picker, and `/help`. All share one chrome.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::app::{AppState, HistoryOverlay, Overlay};
use crate::theme;
use crate::ui::transcript::truncate;

/// Width of the time column in the history overlay.
const TIME_WIDTH: usize = 9;

/// Draw whichever overlay is up.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    match &state.overlay {
        Overlay::History(overlay) => {
            let popup = popup_area(area, 84, 76);
            frame.render_widget(Clear, popup);
            draw_history(frame, popup, overlay);
        }
        Overlay::ModelPicker(models) => {
            let popup = popup_area(area, 52, 60);
            frame.render_widget(Clear, popup);
            draw_model_picker(frame, popup, models, state.model_cursor);
        }
        Overlay::Help => {
            let popup = popup_area(area, 64, 70);
            frame.render_widget(Clear, popup);
            draw_help(frame, popup);
        }
        Overlay::None | Overlay::Confirm(_) | Overlay::Guard(_) => {}
    }
}

/// The shared popup frame: centred, dimmed backdrop, accent border, title.
#[must_use]
pub fn popup_area(area: Rect, width_pct: u16, height_pct: u16) -> Rect {
    let width = (area.width * width_pct / 100).min(area.width).max(1);
    let height = (area.height * height_pct / 100).min(area.height).max(1);
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

/// The chrome every popup shares.
fn popup_block(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::ACCENT))
        .style(Style::default().bg(theme::BG))
        .title_top(Line::styled(
            format!(" {title} "),
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ))
}

/// Draw the history overlay: rows of time / R-W badge / prompt / stats, with `tab` expanding an
/// SQL preview.
pub fn draw_history(frame: &mut Frame<'_>, area: Rect, overlay: &HistoryOverlay) {
    let block = popup_block(&format!("history — {} entries", overlay.matches.len()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let now = crate::app::now_ms();

    let mut lines = vec![
        Line::from(vec![
            Span::styled("❯ ", Style::default().fg(theme::ACCENT)),
            Span::styled(overlay.filter.clone(), Style::default().fg(theme::FG)),
            Span::styled(
                if overlay.typing { "█" } else { "" },
                Style::default().fg(theme::ACCENT),
            ),
            Span::styled(
                if overlay.matches.is_empty() {
                    "  nothing matches"
                } else {
                    ""
                },
                Style::default().fg(theme::DIM),
            ),
        ]),
        Line::raw(""),
    ];

    for (index, hit) in overlay.matches.iter().enumerate() {
        let selected = index == overlay.cursor;
        let stats = hit.entry.outcome.stats();
        let prompt_width = width
            .saturating_sub(TIME_WIDTH + 4 + stats.chars().count() + 2)
            .max(8);
        let text = hit
            .entry
            .prompt
            .clone()
            .or_else(|| hit.entry.sql.clone())
            .unwrap_or_default()
            .replace('\n', " ");

        let mut spans = vec![
            Span::styled(
                if selected { "▎" } else { " " },
                Style::default().fg(theme::ACCENT),
            ),
            Span::styled(
                format!(
                    "{:<width$}",
                    format_time(hit.entry.created_at, now),
                    width = TIME_WIDTH
                ),
                Style::default().fg(theme::DIM),
            ),
            Span::styled(
                format!("{} ", hit.entry.badge()),
                Style::default().fg(if hit.entry.badge() == "R" {
                    theme::SUCCESS
                } else {
                    theme::ERROR
                }),
            ),
        ];
        let body_style = Style::default().fg(if selected { theme::FG } else { theme::DIM });
        spans.extend(highlight_match(
            &truncate(&text, prompt_width),
            &hit.indices,
            body_style,
        ));
        let padding = prompt_width.saturating_sub(text.chars().count().min(prompt_width));
        spans.push(Span::raw(" ".repeat(padding + 1)));
        spans.push(Span::styled(stats, Style::default().fg(theme::DIM)));
        lines.push(Line::from(spans));

        if selected
            && overlay.expanded
            && let Some(sql) = &hit.entry.sql
        {
            for line in sql.lines() {
                lines.push(Line::from(vec![
                    Span::raw(" ".repeat(TIME_WIDTH + 3)),
                    Span::styled(
                        truncate(line.trim(), width.saturating_sub(TIME_WIDTH + 4)),
                        Style::default().fg(theme::SQL_FN),
                    ),
                ]));
            }
        }
    }

    // Keep the cursor row on screen without holding scroll state in the overlay.
    let height = inner.height as usize;
    let start = if lines.len() > height {
        (overlay.cursor + 2)
            .saturating_sub(height / 2)
            .min(lines.len() - height)
    } else {
        0
    };
    frame.render_widget(Paragraph::new(lines[start..].to_vec()), inner);
}

/// Draw the `/model` picker.
pub fn draw_model_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    models: &[snorlax_core::ModelInfo],
    cursor: usize,
) {
    let block = popup_block("model");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if models.is_empty() {
        lines.push(Line::styled(
            "asking cliproxyapi for its model list…",
            Style::default().fg(theme::DIM),
        ));
    }
    for (index, model) in models.iter().enumerate() {
        let selected = index == cursor;
        let mut spans = vec![
            Span::styled(
                if selected { "▎● " } else { "   " },
                Style::default().fg(theme::ACCENT),
            ),
            Span::styled(
                model.label().to_string(),
                Style::default().fg(if selected { theme::FG } else { theme::DIM }),
            ),
        ];
        if model.display_name.is_some() {
            spans.push(Span::styled(
                format!("  {}", model.id),
                Style::default().fg(theme::DIM),
            ));
        }
        lines.push(Line::from(spans));
    }

    let height = inner.height as usize;
    let start = if lines.len() > height {
        cursor.saturating_sub(height / 2).min(lines.len() - height)
    } else {
        0
    };
    frame.render_widget(Paragraph::new(lines[start..].to_vec()), inner);
}

/// Draw `/help`.
pub fn draw_help(frame: &mut Frame<'_>, area: Rect) {
    let block = popup_block("help");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines = vec![Line::styled(
        "slash commands",
        Style::default()
            .fg(theme::ACCENT)
            .add_modifier(Modifier::BOLD),
    )];
    for (name, description) in crate::slash::COMMANDS {
        lines.push(Line::from(vec![
            Span::styled(format!("  {name:<10}"), Style::default().fg(theme::FG)),
            Span::styled((*description).to_string(), Style::default().fg(theme::DIM)),
        ]));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "keys",
        Style::default()
            .fg(theme::ACCENT)
            .add_modifier(Modifier::BOLD),
    ));
    for (key, description) in GLOBAL_KEYS {
        lines.push(Line::from(vec![
            Span::styled(format!("  {key:<10}"), Style::default().fg(theme::FG)),
            Span::styled((*description).to_string(), Style::default().fg(theme::DIM)),
        ]));
    }
    if let Some(path) = snorlax_core::log::path() {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "log",
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::from(vec![
            Span::styled("  file      ", Style::default().fg(theme::FG)),
            Span::styled(path.display().to_string(), Style::default().fg(theme::DIM)),
        ]));
        lines.push(Line::from(vec![
            Span::styled("  detail    ", Style::default().fg(theme::FG)),
            Span::styled(
                "SNORLAX_LOG=debug (commands) or trace (full LLM bodies)",
                Style::default().fg(theme::DIM),
            ),
        ]));
    }

    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "any key closes this",
        Style::default().fg(theme::DIM),
    ));

    frame.render_widget(Paragraph::new(lines), inner);
}

/// The global bindings `/help` documents.
const GLOBAL_KEYS: &[(&str, &str)] = &[
    (
        "tab",
        "toggle focus between the prompt and the results table",
    ),
    (
        "↑ / ↓",
        "recall earlier prompts, including from previous sessions",
    ),
    ("shift+tab", "cycle the confirm mode (confirm ▸ auto-reads)"),
    (
        "ctrl+←/→",
        "switch result tab when a prompt produced several ([/] or 1-9 in the table)",
    ),
    (
        "ctrl+r",
        "history overlay: fuzzy search, rerun, edit, delete",
    ),
    ("ctrl+s", "force a schema digest refresh"),
    ("ctrl+c", "cancel in-flight work; again to quit"),
    ("enter", "run the statement on the confirm card"),
    ("e / r", "edit the SQL in $EDITOR / refine the prompt"),
    ("space / a", "mark a row / ask about the marked rows"),
    ("y / Y", "yank the cell / the row"),
];

/// Style the fuzzy-matched byte offsets inside `text`.
fn highlight_match(text: &str, indices: &[usize], base: Style) -> Vec<Span<'static>> {
    if indices.is_empty() {
        return vec![Span::styled(text.to_string(), base)];
    }
    let highlight = Style::default()
        .fg(theme::WARNING)
        .add_modifier(Modifier::BOLD);

    let mut spans = Vec::new();
    let mut current = String::new();
    let mut current_hit = false;
    for (offset, c) in text.char_indices() {
        let hit = indices.contains(&offset);
        if hit != current_hit && !current.is_empty() {
            spans.push(Span::styled(
                std::mem::take(&mut current),
                if current_hit { highlight } else { base },
            ));
        }
        current_hit = hit;
        current.push(c);
    }
    if !current.is_empty() {
        spans.push(Span::styled(
            current,
            if current_hit { highlight } else { base },
        ));
    }
    spans
}

/// `HH:MM` today, `yesterday`, else `mm-dd`. UTC, because the app carries no timezone database.
#[must_use]
pub fn format_time(created_at_ms: i64, now_ms: i64) -> String {
    const DAY: i64 = 86_400_000;
    let day = created_at_ms.div_euclid(DAY);
    let today = now_ms.div_euclid(DAY);
    if day == today {
        let seconds = created_at_ms.rem_euclid(DAY) / 1000;
        format!("{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
    } else if day == today - 1 {
        "yesterday".to_string()
    } else {
        let (_, month, dom) = civil_from_days(day);
        format!("{month:02}-{dom:02}")
    }
}

/// Days since the unix epoch → `(year, month, day)`. Hinnant's civil-from-days.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popups_are_centred() {
        let area = Rect::new(0, 0, 100, 50);
        let popup = popup_area(area, 50, 50);
        assert_eq!(popup, Rect::new(25, 12, 50, 25));
    }

    #[test]
    fn civil_dates_match_known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
    }

    #[test]
    fn timestamps_render_relative_to_today() {
        const DAY: i64 = 86_400_000;
        let now = 20_000 * DAY + 15 * 3_600_000 + 4 * 60_000;
        assert_eq!(format_time(now, now), "15:04");
        assert_eq!(format_time(now - DAY, now), "yesterday");
        assert_eq!(format_time(now - 5 * DAY, now).len(), 5);
    }

    #[test]
    fn matched_offsets_are_split_into_their_own_spans() {
        let spans = highlight_match("orgs", &[0, 1, 2], Style::default());
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "org");
        assert_eq!(spans[1].content.as_ref(), "s");
    }
}
