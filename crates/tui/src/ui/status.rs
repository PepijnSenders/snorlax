//! The status bar: app name, `user@host:port/db`, mode badge, schema info, `model ▸ endpoint`.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::AppState;

/// Draw the status bar.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let _ = (frame, area, state);
    todo!("lay out the segments, mint badge when read-only, pink when a write is armed")
}

/// The mode badge text and colour.
#[must_use]
pub fn mode_badge(state: &AppState) -> (String, ratatui::style::Color) {
    let _ = state;
    todo!("READ-ONLY in mint, WRITE-REQUESTED in pink while a guard card is up")
}
