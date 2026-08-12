//! The status bar: app name, `user@host:port/db`, mode badge, schema info, `model ▸ endpoint`.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{AppState, Overlay};
use crate::theme;

/// Draw the status bar.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let (badge, badge_color) = mode_badge(state);

    let mut left = vec![
        Span::styled(
            "◍ snorlax",
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    match &state.connection {
        Some(info) => {
            left.push(Span::styled(
                format!("{}@{}:{}/", info.user, info.host, info.port),
                Style::default().fg(theme::DIM),
            ));
            left.push(Span::styled(
                info.database.clone(),
                Style::default().fg(theme::FG),
            ));
        }
        None => left.push(Span::styled("connecting…", Style::default().fg(theme::DIM))),
    }
    left.push(Span::raw("  "));
    left.push(Span::styled(
        format!(" {badge} "),
        Style::default().fg(badge_color).bg(theme::BG_ALT),
    ));
    left.push(Span::styled(
        format!("  {}", state.policy.confirm_mode.label()),
        Style::default().fg(theme::DIM),
    ));

    let model_badge = Span::styled(
        format!(" {} ▸ {} ", state.model, short_endpoint(&state.endpoint)),
        Style::default().fg(theme::ACCENT).bg(theme::BG_ALT),
    );
    let schema_note = state.schema.map(|schema| {
        Span::styled(
            format!(
                "{} tables · schema {}  ",
                schema.stats.tables,
                if schema.cache_hit {
                    "cached"
                } else {
                    "rebuilt"
                }
            ),
            Style::default().fg(theme::DIM),
        )
    });

    // The mode badge must never be the thing that gets clipped, so the schema note is the first
    // segment to go when the bar is narrow.
    let left_width = Line::from(left.clone()).width();
    let mut right = match schema_note {
        Some(note)
            if left_width + note.content.chars().count() + model_badge.content.chars().count()
                <= area.width as usize =>
        {
            vec![note, model_badge]
        }
        _ => vec![model_badge],
    };
    if left_width
        + right
            .iter()
            .map(|s| s.content.chars().count())
            .sum::<usize>()
        > area.width as usize
    {
        // Even the model badge does not fit: keep the endpoint, drop the model name.
        right = vec![Span::styled(
            format!(" {} ", short_endpoint(&state.endpoint)),
            Style::default().fg(theme::ACCENT).bg(theme::BG_ALT),
        )];
    }

    let right_width = Line::from(right.clone()).width() as u16;
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)]).areas(area);

    frame.render_widget(Paragraph::new(Line::from(left)), left_area);
    frame.render_widget(Paragraph::new(Line::from(right)), right_area);
}

/// The mode badge text and colour.
#[must_use]
pub fn mode_badge(state: &AppState) -> (String, ratatui::style::Color) {
    match &state.overlay {
        Overlay::Guard(_) => ("▲ WRITE REQUESTED".to_string(), theme::ERROR),
        _ => ("● READ-ONLY".to_string(), theme::SUCCESS),
    }
}

/// `http://127.0.0.1:8317/v1/messages` → `127.0.0.1:8317`.
#[must_use]
pub fn short_endpoint(endpoint: &str) -> String {
    let without_scheme = endpoint
        .split_once("://")
        .map_or(endpoint, |(_, rest)| rest);
    without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{CliOverrides, Profile, QueryProposal, SessionPolicy};

    fn state() -> AppState {
        let policy =
            SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default());
        AppState::new(policy, "claude-sonnet-5".into())
    }

    #[test]
    fn the_endpoint_badge_drops_scheme_and_path() {
        assert_eq!(
            short_endpoint("http://127.0.0.1:8317/v1/messages"),
            "127.0.0.1:8317"
        );
        assert_eq!(short_endpoint("localhost:1"), "localhost:1");
    }

    #[test]
    fn the_badge_turns_pink_while_a_write_is_pending() {
        let mut state = state();
        assert_eq!(mode_badge(&state).1, theme::SUCCESS);
        state.gate_proposal(QueryProposal::from_sql("update t set a = 1 where id = 2"));
        assert_eq!(mode_badge(&state).1, theme::ERROR);
    }
}
