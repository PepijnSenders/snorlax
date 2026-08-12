//! The prompt bar: `❯` plus the textarea, accent left border when focused, `selection attached ◈`
//! when marks exist, dimmed with ghost text while a card is up.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::AppState;

/// Draw the prompt bar.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let _ = (frame, area, state);
    todo!("render the textarea with the right border style, plus the selection badge")
}

/// Height the bar needs for its current contents.
#[must_use]
pub fn height(state: &AppState, width: u16) -> u16 {
    let _ = (state, width);
    todo!("one line, growing with wrapped input up to a cap")
}
