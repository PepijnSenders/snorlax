//! The transcript pane: prompts, collapsed SQL, result lines, prose answers, tool spinners.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{AppState, Turn};
use crate::theme;

/// Left margin every continuation line and every agent line share.
const INDENT: &str = "  ";

/// Draw the scrollback.
pub fn draw_live(frame: &mut Frame<'_>, area: Rect, state: &AppState, tick: usize) {
    if area.height == 0 {
        return;
    }
    let mut lines: Vec<Line<'static>> = Vec::new();
    for turn in state.transcript.live() {
        lines.extend(render_turn(turn, area.width, tick));
    }
    // Only the tail fits; the rest has either already scrolled past or is about to be printed.
    let height = area.height as usize;
    let start = lines.len().saturating_sub(height);
    frame.render_widget(
        ratatui::widgets::Paragraph::new(lines[start..].to_vec()),
        area,
    );
}

#[allow(dead_code, reason = "kept for the full-screen fallback and its tests")]
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState, tick: usize) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::BORDER))
        .title_top(Line::styled(" session ", Style::default().fg(theme::DIM)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    for turn in &state.transcript.turns {
        lines.extend(render_turn(turn, inner.width, tick));
    }

    // The view sticks to the bottom like a shell; `scroll` lifts it off the floor.
    let height = inner.height as usize;
    let end = lines.len().saturating_sub(state.transcript.scroll);
    let start = end.saturating_sub(height);
    let window: Vec<Line<'static>> = lines[start..end].to_vec();

    frame.render_widget(Paragraph::new(window), inner);
}

/// Render one turn into styled lines.
#[must_use]
pub fn render_turn(turn: &Turn, width: u16, tick: usize) -> Vec<Line<'static>> {
    let width = width.max(8) as usize;
    let body = width.saturating_sub(INDENT.len()).max(4);

    match turn {
        Turn::Prompt(text) => prefixed(
            text,
            "❯ ",
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
            Style::default().fg(theme::FG),
            width,
        ),
        Turn::Sql {
            sql,
            classification,
            expanded,
        } => {
            let mut lines = Vec::new();
            let badge = match classification {
                snorlax_core::Classification::Read => None,
                other => Some(Span::styled(
                    format!("[{}] ", other.label()),
                    Style::default().fg(theme::ERROR),
                )),
            };
            let sql_lines: Vec<&str> = sql.lines().collect();
            let shown: Vec<&str> = if *expanded {
                sql_lines.clone()
            } else {
                sql_lines.iter().take(1).copied().collect()
            };
            for (i, raw) in shown.iter().enumerate() {
                let mut spans = vec![Span::raw(INDENT)];
                if i == 0
                    && let Some(badge) = badge.clone()
                {
                    spans.push(badge);
                }
                let text = truncate(raw.trim(), body);
                spans.push(Span::styled(text, Style::default().fg(theme::DIM)));
                if i == 0 && !*expanded && sql_lines.len() > 1 {
                    spans.push(Span::styled(" …", Style::default().fg(theme::DIM)));
                }
                lines.push(Line::from(spans));
            }
            lines
        }
        Turn::Result(text) => {
            // `app` already prefixed the tick; colour it and dim the rest.
            let rest = text.strip_prefix("✓").unwrap_or(text).trim_start();
            vec![Line::from(vec![
                Span::raw(INDENT),
                Span::styled("✓ ", Style::default().fg(theme::SUCCESS)),
                Span::styled(rest.to_string(), Style::default().fg(theme::DIM)),
            ])]
        }
        Turn::Answer(text) => prefixed(
            text,
            "◍ ",
            Style::default().fg(theme::ACCENT),
            Style::default().fg(theme::FG),
            width,
        ),
        Turn::Tool { summary, done, ok } => {
            let (marker, style) = match (done, ok) {
                (false, _) => (
                    format!("{} ", theme::SPINNER[tick % theme::SPINNER.len()]),
                    Style::default().fg(theme::ACCENT),
                ),
                (true, true) => ("✓ ".to_string(), Style::default().fg(theme::SUCCESS)),
                (true, false) => ("✗ ".to_string(), Style::default().fg(theme::ERROR)),
            };
            vec![Line::from(vec![
                Span::raw(INDENT),
                Span::styled(marker, style),
                Span::styled(
                    truncate(summary, body),
                    Style::default().fg(theme::DIM).add_modifier(Modifier::DIM),
                ),
            ])]
        }
        Turn::Thinking(text) => vec![Line::from(vec![
            Span::raw(INDENT),
            Span::styled(
                format!("{} ", theme::SPINNER[tick % theme::SPINNER.len()]),
                Style::default().fg(theme::ACCENT),
            ),
            Span::styled(
                truncate(text, body),
                Style::default()
                    .fg(theme::DIM)
                    .add_modifier(Modifier::ITALIC),
            ),
        ])],
        Turn::Info(text) => prefixed(
            text,
            "✓ ",
            Style::default().fg(theme::SUCCESS),
            Style::default().fg(theme::DIM),
            width,
        ),
        Turn::Error(text) => prefixed(
            text,
            "✗ ",
            Style::default().fg(theme::ERROR),
            Style::default().fg(theme::ERROR),
            width,
        ),
        Turn::Refused(text) => prefixed(
            text,
            "▲ ",
            Style::default().fg(theme::WARNING),
            Style::default().fg(theme::WARNING),
            width,
        ),
    }
}

/// One marker plus wrapped body text, continuation lines hanging under the body.
fn prefixed(
    text: &str,
    marker: &str,
    marker_style: Style,
    body_style: Style,
    width: usize,
) -> Vec<Line<'static>> {
    let body_width = width.saturating_sub(marker.chars().count()).max(4);
    let wrapped = wrap(text, body_width);
    wrapped
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            let head = if i == 0 {
                Span::styled(marker.to_string(), marker_style)
            } else {
                Span::raw(" ".repeat(marker.chars().count()))
            };
            Line::from(vec![head, Span::styled(line, body_style)])
        })
        .collect()
}

/// Word-wrap `text` to `width` columns, keeping explicit newlines.
#[must_use]
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            let word_len = word.chars().count();
            if current.is_empty() {
                current.push_str(&truncate(word, width));
            } else if current.chars().count() + 1 + word_len <= width {
                current.push(' ');
                current.push_str(word);
            } else {
                out.push(std::mem::take(&mut current));
                current.push_str(&truncate(word, width));
            }
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Cut `text` to `width` columns, marking the cut with `…`.
#[must_use]
pub fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let keep = width.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::Classification;

    #[test]
    fn wrapping_breaks_on_words_and_keeps_newlines() {
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
        assert_eq!(wrap("a\nb", 10), vec!["a", "b"]);
    }

    #[test]
    fn truncation_marks_the_cut() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
    }

    #[test]
    fn collapsed_sql_is_one_line_and_expanded_is_all_of_them() {
        let turn = Turn::Sql {
            sql: "select 1\nfrom t\nwhere x".into(),
            classification: Classification::Read,
            expanded: false,
        };
        assert_eq!(render_turn(&turn, 80, 0).len(), 1);

        let turn = Turn::Sql {
            sql: "select 1\nfrom t\nwhere x".into(),
            classification: Classification::Read,
            expanded: true,
        };
        assert_eq!(render_turn(&turn, 80, 0).len(), 3);
    }

    #[test]
    fn a_running_tool_line_animates() {
        let turn = Turn::Tool {
            summary: "describe_table(commits)".into(),
            done: false,
            ok: true,
        };
        let first = render_turn(&turn, 80, 0);
        let second = render_turn(&turn, 80, 1);
        assert_ne!(format!("{first:?}"), format!("{second:?}"));
    }
}
