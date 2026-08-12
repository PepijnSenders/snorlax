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

use crate::app::AppState;

/// Paint one frame.
pub fn draw(frame: &mut Frame<'_>, state: &AppState) {
    let _ = (frame, state);
    todo!("split the area, draw each pane, then the overlay on top")
}

/// The keybar strip along the bottom.
pub fn draw_keybar(frame: &mut Frame<'_>, area: ratatui::layout::Rect, state: &AppState) {
    let _ = (frame, area, state);
    todo!("render keymap::keybar as dimmed key/label pairs")
}
