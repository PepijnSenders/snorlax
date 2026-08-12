//! Modal popups: history (`ctrl+r`), the `/model` picker, and `/help`. All share one chrome.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::{AppState, HistoryOverlay};

/// Draw whichever overlay is up.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let _ = (frame, area, state);
    todo!("dispatch on state.overlay")
}

/// The shared popup frame: centred, dimmed backdrop, accent border, title.
#[must_use]
pub fn popup_area(area: Rect, width_pct: u16, height_pct: u16) -> Rect {
    let _ = (area, width_pct, height_pct);
    todo!("centre a rect of the given proportions inside area")
}

/// Draw the history overlay: rows of time / R-W badge / prompt / stats, with `tab` expanding an
/// SQL preview.
pub fn draw_history(frame: &mut Frame<'_>, area: Rect, overlay: &HistoryOverlay) {
    let _ = (frame, area, overlay);
    todo!("render the filter line, then the ranked rows with match highlighting")
}

/// Draw the `/model` picker.
pub fn draw_model_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    models: &[snorlax_core::ModelInfo],
    cursor: usize,
) {
    let _ = (frame, area, models, cursor);
    todo!("list the models, marking the active one")
}

/// Draw `/help`.
pub fn draw_help(frame: &mut Frame<'_>, area: Rect) {
    let _ = (frame, area);
    todo!("render slash::COMMANDS plus the global keybindings")
}
