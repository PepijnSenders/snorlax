//! The virtualized results table: header, sort indicator, selected row, marked rows, footer.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::AppState;

/// Draw the results pane.
pub fn draw(frame: &mut Frame<'_>, area: Rect, state: &AppState) {
    let _ = (frame, area, state);
    todo!("only render the visible window of rows; accent left edge on the cursor, yellow on marks")
}

/// Column widths for the current viewport.
///
/// Sized from the visible rows only, so a 500-row page does not have to be measured to paint.
#[must_use]
pub fn column_widths(state: &AppState, area: Rect) -> Vec<u16> {
    let _ = (state, area);
    todo!("measure the visible window, cap each column, distribute the remainder")
}

/// Footer text: position, mark count, key hints.
#[must_use]
pub fn footer(state: &AppState) -> String {
    let _ = state;
    todo!("`row 12/500 · 3 marked · space mark · a ask`")
}
