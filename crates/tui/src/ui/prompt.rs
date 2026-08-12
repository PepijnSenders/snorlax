//! The prompt bar: `❯` plus the textarea, accent left border when focused, `selection attached ◈`
//! when marks exist, dimmed with ghost text while a card is up.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{AppState, Focus};
use crate::theme;

/// Most lines the bar grows to before it starts scrolling internally.
const MAX_LINES: u16 = 5;

/// Draw the prompt bar.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let focused = state.focus == Focus::Prompt && !state.prompt.dimmed;
    let marked = !state.table.marks.is_empty();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if focused {
            theme::ACCENT
        } else {
            theme::BORDER
        }));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let hint: Line<'static> = if state.prompt.dimmed {
        Line::raw("")
    } else if marked {
        Line::styled("selection attached ◈ ", Style::default().fg(theme::WARNING))
    } else {
        Line::styled("↵ send ", Style::default().fg(theme::DIM))
    };
    let hint_width = hint.width() as u16;

    let [caret_area, input_area, hint_area] = Layout::horizontal([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(hint_width),
    ])
    .areas(inner);

    let caret_colour = if marked {
        theme::WARNING
    } else if state.prompt.dimmed {
        theme::DIM
    } else {
        theme::ACCENT
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "❯ ",
            Style::default()
                .fg(caret_colour)
                .add_modifier(Modifier::BOLD),
        ))),
        caret_area,
    );

    if state.prompt.dimmed {
        let ghost = state.prompt.ghost.clone().unwrap_or_default();
        frame.render_widget(
            Paragraph::new(Line::styled(ghost, Style::default().fg(theme::DIM))),
            input_area,
        );
    } else {
        frame.render_widget(&state.prompt.input, input_area);
    }

    frame.render_widget(Paragraph::new(hint).right_aligned(), hint_area);
}

/// Height the bar needs for its current contents.
#[must_use]
pub fn height(state: &AppState, width: u16) -> u16 {
    let _ = width;
    if state.prompt.dimmed {
        return 3;
    }
    let lines = state
        .prompt
        .input
        .lines()
        .len()
        .clamp(1, MAX_LINES as usize) as u16;
    lines + 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{CliOverrides, Profile, SessionPolicy};

    fn state() -> AppState {
        let policy =
            SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default());
        AppState::new(policy, "claude-sonnet-5".into())
    }

    #[test]
    fn the_bar_grows_with_the_input_but_stops_at_the_cap() {
        let mut state = state();
        assert_eq!(height(&state, 80), 3);
        state.prompt.set_text("a\nb\nc");
        assert_eq!(height(&state, 80), 5);
        state.prompt.set_text("a\nb\nc\nd\ne\nf\ng\nh");
        assert_eq!(height(&state, 80), MAX_LINES + 2);
    }

    #[test]
    fn a_dimmed_bar_is_always_one_line_of_ghost_text() {
        let mut state = state();
        state.prompt.set_text("a\nb\nc\nd");
        state.prompt.dim("awaiting confirmation…");
        assert_eq!(height(&state, 80), 3);
    }
}
