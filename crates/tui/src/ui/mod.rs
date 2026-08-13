//! Drawing. Pure functions of `&AppState` — nothing here mutates.
//!
//! Layout top to bottom: status bar · transcript · results · prompt bar · keybar, with overlays
//! painted last.

pub mod card;
pub mod overlay;
pub mod prompt;
pub mod results;
pub mod status;
pub mod transcript;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{AppState, Overlay};
use crate::keymap;
use crate::theme;

/// Rows kept for turns still in motion — a spinner, a streaming answer. Everything settled has
/// already been printed into the terminal's scrollback, above the viewport.
const MIN_TRANSCRIPT: u16 = 2;

/// Rows the turns still in motion need — a spinner, a streaming answer.
fn live_height(state: &AppState, width: u16) -> u16 {
    let lines: usize = state
        .transcript
        .live()
        .iter()
        .map(|turn| transcript::render_turn(turn, width, 0).len())
        .sum();
    u16::try_from(lines).unwrap_or(u16::MAX).min(8)
}

/// Paint one frame.
pub fn draw(frame: &mut Frame<'_>, state: &AppState) {
    let area = frame.area();
    frame
        .buffer_mut()
        .set_style(area, Style::default().bg(theme::BG).fg(theme::FG));

    // Chrome first (status + keybar), then hand what is left to the panes, cheapest to squeeze
    // last: the transcript keeps `MIN_TRANSCRIPT` rows and everything else shrinks around it.
    let budget = area.height.saturating_sub(2 + MIN_TRANSCRIPT);
    let prompt_height = prompt::height(state, area.width).min(budget);
    let card_height = card_height(state, area).min(budget.saturating_sub(prompt_height));
    let results_height =
        results_height(state, area).min(budget.saturating_sub(prompt_height + card_height));

    // Everything is packed against the top and any slack falls to a filler underneath, so the
    // prompt sits directly below the conversation the way a shell does. Stretching a pane instead
    // would open a blank hole in the middle of the session whenever the content is short.
    let [
        status_area,
        transcript_area,
        results_area,
        card_area,
        prompt_area,
        keybar_area,
        _filler,
    ] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(live_height(state, area.width).min(area.height)),
        Constraint::Length(results_height),
        Constraint::Length(card_height),
        Constraint::Length(prompt_height),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);

    status::draw(frame, status_area, state);
    transcript::draw_live(frame, transcript_area, state, state.tick);
    if results_height > 0 {
        results::draw(frame, results_area, state);
    }
    if card_height > 0 {
        match &state.overlay {
            Overlay::Confirm(card) => card::draw_confirm(frame, card_area, card, state.tick),
            Overlay::Guard(card) => card::draw_guard(frame, card_area, card, state.tick),
            _ => {}
        }
    }
    prompt::draw(frame, prompt_area, state);
    draw_keybar(frame, keybar_area, state);

    if state.overlay.is_popup() {
        overlay::draw(frame, area, state);
    }
}

/// The keybar strip along the bottom.
pub fn draw_keybar(frame: &mut Frame<'_>, area: ratatui::layout::Rect, state: &AppState) {
    let mut spans = Vec::new();
    for (key, label) in keymap::keybar(state) {
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default().fg(theme::FG).bg(theme::BG_ALT),
        ));
        spans.push(Span::styled(
            format!(" {label}   "),
            Style::default().fg(theme::DIM),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Rows the active card wants: its SQL, the agent note, then the meta and action rows.
fn card_height(state: &AppState, area: Rect) -> u16 {
    let cap = (area.height * 3 / 5).max(6);
    let width = area.width.saturating_sub(2).max(8) as usize;
    let height = match &state.overlay {
        Overlay::Confirm(card) => {
            let note = note_height(&card.proposal.explanation, width);
            sql_height(&card.proposal.sql, width) + note + 4
        }
        Overlay::Guard(card) => {
            let note = note_height(&card.proposal.explanation, width);
            let evidence = card.preflight.as_ref().map_or(1, |p| {
                2 + p.notes.len() as u16 + u16::from(p.inverse_sql.is_some())
            });
            sql_height(&card.proposal.sql, width) + note + evidence + 5
        }
        _ => return 0,
    };
    height.clamp(5, cap)
}

/// Rows the SQL needs once it is hard-wrapped to the card's width.
fn sql_height(sql: &str, width: usize) -> u16 {
    let width = width.max(1);
    let rows: usize = sql
        .lines()
        .map(|line| line.chars().count().div_ceil(width).max(1))
        .sum();
    rows.clamp(1, 40) as u16
}

fn note_height(explanation: &str, width: usize) -> u16 {
    if explanation.trim().is_empty() {
        0
    } else {
        transcript::wrap(explanation, width.saturating_sub(8).max(8)).len() as u16 + 1
    }
}

/// Rows the results pane wants; zero when a card owns the lower half of the screen.
fn results_height(state: &AppState, area: Rect) -> u16 {
    if state.overlay.is_card() || state.table.result().is_none() {
        return 0;
    }
    let cap = (area.height * 55 / 100).max(5);
    // borders + header row.
    let wanted = state.table.visible_len().min(500) as u16 + 3;
    wanted.clamp(4, cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use snorlax_core::{
        CliOverrides, ColumnMeta, ConfirmMode, Profile, QueryProposal, RequestId, ResultSet, Row,
        SessionPolicy,
    };

    fn state() -> AppState {
        let policy =
            SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default());
        let mut state = AppState::new(policy, "claude-sonnet-5".into());
        state.endpoint = "http://127.0.0.1:8317/v1/messages".into();
        state
    }

    fn render(state: &AppState) -> String {
        let mut terminal =
            Terminal::new(TestBackend::new(100, 30)).expect("test backend always builds");
        terminal
            .draw(|frame| draw(frame, state))
            .expect("drawing never fails on the test backend");
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn an_empty_app_paints_the_whole_chrome() {
        let text = render(&state());
        assert!(text.contains("snorlax"), "{text}");
        assert!(text.contains("READ-ONLY"), "{text}");
        assert!(text.contains("claude-sonnet-5"), "{text}");
        // The prompt and keybar are the rest of the viewport; the transcript is not drawn here at
        // all any more — settled turns are printed into the terminal's scrollback instead.
        assert!(text.contains("ask about your database"), "{text}");
        assert!(text.contains("ctrl+c"), "{text}");
    }

    #[test]
    fn only_unsettled_turns_are_drawn_in_the_viewport() {
        use crate::app::Turn;

        let mut state = state();
        state.transcript.push(Turn::Info("already printed".into()));
        state.transcript.push(Turn::Tool {
            summary: "still running".into(),
            done: false,
            ok: true,
        });
        // What `flush_transcript` would have handed to the scrollback by now.
        state.transcript.flushed = 1;

        let text = render(&state);
        assert!(text.contains("still running"), "{text}");
        assert!(
            !text.contains("already printed"),
            "a flushed turn must not be drawn twice: {text}"
        );
    }

    #[test]
    fn results_render_their_header_and_footer() {
        let mut state = state();
        state.table.load(
            ResultSet {
                columns: vec![
                    ColumnMeta::new("id", "int4"),
                    ColumnMeta::new("name", "text"),
                ],
                rows: (0..30)
                    .map(|i| Row::new(vec![Some(i.to_string()), Some(format!("row{i}"))]))
                    .collect(),
                ..ResultSet::default()
            },
            RequestId(1),
        );
        let text = render(&state);
        assert!(text.contains("results — 30 rows"), "{text}");
        assert!(text.contains("row 1/30"), "{text}");
        assert!(text.contains("row0"), "{text}");
        // Virtualized: the 30th row cannot fit in a 30-row terminal.
        assert!(!text.contains("row29"), "{text}");
    }

    #[test]
    fn the_confirm_card_shows_the_sql_and_its_actions() {
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql("select id from organizations"));
        let text = render(&state);
        assert!(text.contains("proposed query"), "{text}");
        assert!(text.contains("organizations"), "{text}");
        assert!(text.contains("run"), "{text}");
        assert!(text.contains("awaiting confirmation"), "{text}");
    }

    #[test]
    fn the_guard_card_replaces_the_badge_and_asks_for_the_phrase() {
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql(
            "update account_settings set tracking_enabled = true where organization_id = 'x'",
        ));
        let text = render(&state);
        assert!(text.contains("WRITE REQUESTED"), "{text}");
        assert!(text.contains("write access requested"), "{text}");
        assert!(text.contains("type unlock to arm"), "{text}");
    }

    #[test]
    fn overlays_paint_over_everything_else() {
        let mut picker = state();
        picker.models = vec![snorlax_core::ModelInfo::new("claude-opus-5")];
        picker.overlay = Overlay::ModelPicker(picker.models.clone());
        assert!(render(&picker).contains("claude-opus-5"));

        let mut help = state();
        help.overlay = Overlay::Help;
        let text = render(&help);
        assert!(text.contains("slash commands"), "{text}");
        assert!(text.contains("/schema"), "{text}");
    }

    #[test]
    fn a_tiny_terminal_still_draws() {
        let mut terminal =
            Terminal::new(TestBackend::new(20, 6)).expect("test backend always builds");
        let mut state = state();
        state.policy.confirm_mode = ConfirmMode::AutoReads;
        terminal
            .draw(|frame| draw(frame, &state))
            .expect("drawing must survive a cramped terminal");
    }
}
