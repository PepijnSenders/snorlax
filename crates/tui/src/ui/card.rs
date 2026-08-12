//! The confirm card and the write-guard card.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::app::{ConfirmCard, GuardCard};

/// Draw the confirm card: streamed SQL with syntax highlight, agent note, meta row
/// (classification, tables, timeout), actions `enter` / `e` / `r` / `esc`.
pub fn draw_confirm(frame: &mut Frame<'_>, area: Rect, card: &ConfirmCard, tick: usize) {
    let _ = (frame, area, card, tick);
    todo!("accent border, streaming caret while card.streaming, meta row along the bottom")
}

/// Draw the write guard: pink accent, SQL, pre-flight evidence (blast radius, reversibility),
/// the typed `unlock` field, `v` to view the verification select, `esc` to cancel.
pub fn draw_guard(frame: &mut Frame<'_>, area: Rect, card: &GuardCard, tick: usize) {
    let _ = (frame, area, card, tick);
    todo!("pink border, evidence block, unlock input showing progress toward the phrase")
}

/// Very small SQL highlighter: keywords, strings, numbers, comments.
///
/// Deliberately not a full parser — the classifier already has the AST when it matters, and this
/// only needs to look right while tokens are still streaming in.
#[must_use]
pub fn highlight_sql(sql: &str) -> Vec<Line<'static>> {
    let _ = sql;
    todo!("tokenize loosely and style keywords/strings/numbers/comments per the theme")
}
