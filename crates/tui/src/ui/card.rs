//! The confirm card and the write-guard card.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use snorlax_core::{Classification, UNLOCK_PHRASE};

use crate::app::{ConfirmCard, GuardCard};
use crate::theme;
use crate::ui::transcript::wrap;

/// Draw the confirm card: streamed SQL with syntax highlight, agent note, meta row
/// (classification, tables, timeout), actions `enter` / `e` / `r` / `esc`.
pub fn draw_confirm(frame: &mut Frame<'_>, area: Rect, card: &ConfirmCard, tick: usize) {
    let accent = classification_color(card.classification);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(accent))
        .title_top(Line::styled(
            if card.streaming {
                format!(
                    " {} generating query ",
                    theme::SPINNER[tick % theme::SPINNER.len()]
                )
            } else {
                " proposed query ".to_string()
            },
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let mut body = highlight_sql(&card.proposal.sql);
    if card.streaming
        && let Some(last) = body.last_mut()
    {
        last.spans
            .push(Span::styled("▌", Style::default().fg(theme::ACCENT)));
    }
    if !card.proposal.explanation.trim().is_empty() {
        body.push(Line::raw(""));
        body.extend(agent_note(&card.proposal.explanation, inner.width as usize));
    }
    if card.proposal.model_understated_risk() {
        body.push(Line::styled(
            format!(
                "▲ the model called this {}; locally classified {}",
                card.proposal.classification.label(),
                card.classification.label()
            ),
            Style::default().fg(theme::WARNING),
        ));
    }

    let meta = Line::from(vec![
        meta_key("classification"),
        Span::styled(
            card.classification.label().to_uppercase(),
            Style::default().fg(accent),
        ),
        Span::raw("   "),
        meta_key("tables"),
        Span::styled(
            if card.proposal.referenced_tables.is_empty() {
                "—".to_string()
            } else {
                card.proposal.referenced_tables.join(", ")
            },
            Style::default().fg(theme::FG),
        ),
        Span::raw("   "),
        meta_key("timeout"),
        Span::styled(card.timeout.clone(), Style::default().fg(theme::FG)),
    ]);

    let actions = if card.streaming {
        Line::from(vec![
            action("esc", "cancel", theme::ERROR),
            action("ctrl+c", "stop", theme::DIM),
        ])
    } else {
        Line::from(vec![
            action("↵", "run", theme::SUCCESS),
            action("e", "edit sql", theme::DIM),
            action("r", "refine prompt", theme::DIM),
            action("y", "copy", theme::DIM),
            action("esc", "cancel", theme::ERROR),
        ])
    };

    render_body_with_footer(frame, inner, body, vec![meta, actions]);
}

/// Draw the write guard: pink accent, SQL, pre-flight evidence (blast radius, reversibility),
/// the typed `unlock` field, `v` to view the verification select, `esc` to cancel.
pub fn draw_guard(frame: &mut Frame<'_>, area: Rect, card: &GuardCard, tick: usize) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme::ERROR))
        .title_top(Line::styled(
            " write access requested ",
            Style::default()
                .fg(theme::ERROR)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;

    let mut body = Vec::new();
    if card.showing_verification {
        body.push(Line::styled(
            "verification select",
            Style::default().fg(theme::DIM),
        ));
        match card
            .preflight
            .as_ref()
            .and_then(|p| p.verification_sql.clone())
        {
            Some(sql) => body.extend(highlight_sql(&sql)),
            None => body.push(Line::styled(
                "none — the blast radius could not be measured",
                Style::default().fg(theme::WARNING),
            )),
        }
    } else {
        body.extend(highlight_sql(&card.proposal.sql));
        if !card.proposal.explanation.trim().is_empty() {
            body.push(Line::raw(""));
            body.extend(agent_note(&card.proposal.explanation, width));
        }
        body.push(Line::raw(""));
        match card.preflight.as_deref() {
            None => body.push(Line::from(vec![
                Span::styled(
                    format!("{} ", theme::SPINNER[tick % theme::SPINNER.len()]),
                    Style::default().fg(theme::ACCENT),
                ),
                Span::styled(
                    "pre-flight running — no unlock until it lands",
                    Style::default().fg(theme::DIM),
                ),
            ])),
            Some(preflight) => {
                body.push(Line::from(vec![
                    meta_key("blast radius"),
                    Span::styled(
                        preflight.blast_radius(),
                        Style::default().fg(theme::WARNING),
                    ),
                    Span::raw("   "),
                    meta_key("reversible"),
                    Span::styled(
                        preflight.reversible.label(),
                        Style::default().fg(match preflight.reversible {
                            snorlax_core::Reversibility::Reversible => theme::SUCCESS,
                            snorlax_core::Reversibility::Irreversible => theme::ERROR,
                            _ => theme::WARNING,
                        }),
                    ),
                ]));
                if let Some(inverse) = &preflight.inverse_sql {
                    body.push(Line::from(vec![
                        meta_key("inverse"),
                        Span::styled(
                            super::transcript::truncate(inverse, width.saturating_sub(10)),
                            Style::default().fg(theme::DIM),
                        ),
                    ]));
                }
                for note in &preflight.notes {
                    for line in wrap(&format!("· {note}"), width) {
                        body.push(Line::styled(line, Style::default().fg(theme::DIM)));
                    }
                }
            }
        }
    }

    let unlocked = card.is_unlocked();
    let armable = card.can_arm();
    let unlock = Line::from(vec![
        Span::styled(
            format!("type {UNLOCK_PHRASE} to arm → "),
            Style::default().fg(theme::DIM),
        ),
        Span::styled(
            format!(" {}█ ", card.typed),
            Style::default()
                .fg(if unlocked {
                    theme::SUCCESS
                } else {
                    theme::ERROR
                })
                .bg(theme::BG_ALT),
        ),
        Span::styled(
            match (unlocked, armable) {
                (_, true) => "  ↵ arms this statement",
                // Phrase typed, evidence not in yet: `enter` is deliberately inert until the
                // pre-flight lands, so say so rather than looking armed.
                (true, false) => "  waiting for pre-flight…",
                (false, false) => "",
            },
            Style::default().fg(if armable {
                theme::SUCCESS
            } else {
                theme::WARNING
            }),
        ),
    ]);
    let actions = Line::from(vec![
        action(
            "v",
            if card.showing_verification {
                "hide verification select"
            } else {
                "view verification select"
            },
            theme::DIM,
        ),
        action("esc", "cancel", theme::ERROR),
        Span::styled(
            "BEGIN → stmt → verify rowcount → COMMIT",
            Style::default().fg(theme::DIM),
        ),
    ]);

    render_body_with_footer(frame, inner, body, vec![unlock, actions]);
}

/// Paint `body` in the space above `footer`, keeping the tail of the body visible when it
/// overflows (SQL streams in from the top, so the newest lines matter most).
fn render_body_with_footer(
    frame: &mut Frame<'_>,
    inner: Rect,
    body: Vec<Line<'static>>,
    footer: Vec<Line<'static>>,
) {
    // Wrapping happens here rather than in `Paragraph` so the line count the tail calculation
    // below works with is the same one that ends up on screen.
    let width = inner.width as usize;
    let body: Vec<Line<'static>> = body
        .into_iter()
        .flat_map(|line| wrap_styled(line, width))
        .collect();
    let footer: Vec<Line<'static>> = footer
        .into_iter()
        .flat_map(|line| wrap_styled(line, width))
        .collect();

    let footer_height = (footer.len() as u16).min(inner.height);
    let body_height = inner.height.saturating_sub(footer_height);
    if body_height > 0 {
        let start = body.len().saturating_sub(body_height as usize);
        frame.render_widget(
            Paragraph::new(body[start..].to_vec()),
            Rect::new(inner.x, inner.y, inner.width, body_height),
        );
    }
    if footer_height > 0 {
        frame.render_widget(
            Paragraph::new(footer),
            Rect::new(inner.x, inner.y + body_height, inner.width, footer_height),
        );
    }
}

/// Hard-wrap a styled line at `width`, keeping every span's colour across the break.
#[must_use]
pub fn wrap_styled(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![line];
    }
    if line.width() <= width {
        return vec![line];
    }

    let mut wrapped = Vec::new();
    let mut current: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in line.spans {
        let mut rest: Vec<char> = span.content.chars().collect();
        while !rest.is_empty() {
            let room = width - used;
            let take: String = rest.iter().take(room).collect();
            let taken = take.chars().count();
            rest.drain(..taken);
            used += taken;
            current.push(Span::styled(take, span.style));
            if used == width {
                wrapped.push(Line::from(std::mem::take(&mut current)));
                used = 0;
            }
        }
    }
    if !current.is_empty() {
        wrapped.push(Line::from(current));
    }
    wrapped
}

/// The `◍ agent …` note under the SQL.
fn agent_note(text: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (i, line) in wrap(text, width.saturating_sub(8).max(8))
        .into_iter()
        .enumerate()
    {
        let head = if i == 0 {
            Span::styled("◍ agent ", Style::default().fg(theme::ACCENT))
        } else {
            Span::raw("        ")
        };
        lines.push(Line::from(vec![
            head,
            Span::styled(line, Style::default().fg(theme::DIM)),
        ]));
    }
    lines
}

fn meta_key(key: &str) -> Span<'static> {
    Span::styled(format!("{key} "), Style::default().fg(theme::DIM))
}

fn action(key: &str, label: &str, color: Color) -> Span<'static> {
    Span::styled(format!(" {key} {label}   "), Style::default().fg(color))
}

/// The colour a card takes for a given classification.
fn classification_color(classification: Classification) -> Color {
    match classification {
        Classification::Read => theme::WARNING,
        Classification::Write | Classification::Ddl => theme::ERROR,
        Classification::Dangerous => theme::ERROR,
    }
}

/// Words that get the keyword colour. Postgres has hundreds; these are the ones that actually
/// show up in generated analytics SQL.
const KEYWORDS: &[&str] = &[
    "select",
    "from",
    "where",
    "join",
    "inner",
    "left",
    "right",
    "full",
    "outer",
    "lateral",
    "on",
    "group",
    "by",
    "order",
    "having",
    "limit",
    "offset",
    "with",
    "as",
    "and",
    "or",
    "not",
    "in",
    "is",
    "null",
    "true",
    "false",
    "case",
    "when",
    "then",
    "else",
    "end",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "returning",
    "distinct",
    "union",
    "all",
    "except",
    "intersect",
    "asc",
    "desc",
    "interval",
    "cast",
    "between",
    "exists",
    "using",
    "create",
    "table",
    "alter",
    "drop",
    "index",
    "view",
    "materialized",
    "primary",
    "key",
    "foreign",
    "references",
    "default",
    "begin",
    "commit",
    "rollback",
    "explain",
    "analyze",
    "over",
    "partition",
    "filter",
    "within",
    "nulls",
    "first",
    "last",
    "ilike",
    "like",
    "any",
    "array",
];

/// Very small SQL highlighter: keywords, strings, numbers, comments.
///
/// Deliberately not a full parser — the classifier already has the AST when it matters, and this
/// only needs to look right while tokens are still streaming in.
#[must_use]
pub fn highlight_sql(sql: &str) -> Vec<Line<'static>> {
    sql.lines().map(highlight_line).collect()
}

fn highlight_line(line: &str) -> Line<'static> {
    let chars: Vec<char> = line.chars().collect();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];

        // line comment
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            let rest: String = chars[i..].iter().collect();
            spans.push(Span::styled(rest, Style::default().fg(theme::DIM)));
            break;
        }

        // string literal (doubled quotes stay inside the same literal, which is what postgres does)
        if c == '\'' {
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            let literal: String = chars[start..i].iter().collect();
            spans.push(Span::styled(literal, Style::default().fg(theme::SUCCESS)));
            continue;
        }

        // number
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let number: String = chars[start..i].iter().collect();
            spans.push(Span::styled(number, Style::default().fg(theme::WARNING)));
            continue;
        }

        // identifier / keyword / function
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let lowered = word.to_lowercase();
            let style = if KEYWORDS.contains(&lowered.as_str()) {
                Style::default()
                    .fg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else if chars.get(i) == Some(&'(') {
                Style::default().fg(theme::SQL_FN)
            } else {
                Style::default().fg(theme::FG)
            };
            spans.push(Span::styled(word, style));
            continue;
        }

        let start = i;
        while i < chars.len()
            && !chars[i].is_alphanumeric()
            && chars[i] != '_'
            && chars[i] != '\''
            && !(chars[i] == '-' && chars.get(i + 1) == Some(&'-'))
        {
            i += 1;
        }
        let punctuation: String = chars[start..i.max(start + 1)].iter().collect();
        i = i.max(start + 1);
        spans.push(Span::styled(punctuation, Style::default().fg(theme::DIM)));
    }

    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line<'_>) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn highlighting_preserves_the_text_exactly() {
        let sql = "SELECT count(*) FROM t -- note\nWHERE a = 'x''y' AND b > 12.5;";
        let lines = highlight_sql(sql);
        let round_trip: Vec<String> = lines.iter().map(text).collect();
        assert_eq!(round_trip.join("\n"), sql);
    }

    #[test]
    fn keywords_strings_and_numbers_get_their_own_colours() {
        let line = &highlight_sql("select 1 from t where a = 'x'")[0];
        let styles: Vec<Option<Color>> = line.spans.iter().map(|s| s.style.fg).collect();
        assert!(styles.contains(&Some(theme::ACCENT)), "keyword");
        assert!(styles.contains(&Some(theme::WARNING)), "number");
        assert!(styles.contains(&Some(theme::SUCCESS)), "string");
    }

    #[test]
    fn an_unterminated_string_still_renders() {
        let line = &highlight_sql("where name = 'abc")[0];
        assert_eq!(text(line), "where name = 'abc");
    }
}
