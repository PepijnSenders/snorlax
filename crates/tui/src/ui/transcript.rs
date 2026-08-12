//! The transcript pane: prompts, collapsed SQL, result lines, prose answers, tool spinners.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::app::{AppState, Turn};

/// Draw the scrollback.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState, tick: usize) {
    let _ = (frame, area, state, tick);
    todo!("render each turn, wrap to width, apply the scroll offset")
}

/// Render one turn into styled lines.
#[must_use]
pub fn render_turn(turn: &Turn, width: u16, tick: usize) -> Vec<Line<'static>> {
    let _ = (turn, width, tick);
    todo!("style per variant: ❯ prompt, dimmed sql, ✓ result, spinner for running tools")
}
