//! Key handling, split by what currently has focus.
//!
//! Global keys (`shift+tab`, `ctrl+r`, `ctrl+s`, `ctrl+c`) are checked first, then the overlay if
//! one is up, then the focused pane. Prompt-bar keys that are not bindings fall through to
//! `tui-textarea` via the raw crossterm event the caller kept.

use snorlax_core::{AppCommand, KeyPress};

use crate::app::AppState;

/// Route one keypress. Returns the commands it produced, and whether the key was consumed
/// (`false` means the caller should hand the raw crossterm event to the textarea).
pub fn handle(state: &mut AppState, key: KeyPress) -> (Vec<AppCommand>, bool) {
    let _ = (state, key);
    todo!("global keys, then overlay, then focused pane")
}

/// `shift+tab` cycle mode, `ctrl+r` history, `ctrl+s` schema refresh, `ctrl+c` quit.
fn global(state: &mut AppState, key: KeyPress) -> Option<Vec<AppCommand>> {
    let _ = (state, key);
    todo!("handle the four global bindings, returning None when the key is not one of them")
}

/// Table keys: `j/k/↑↓/g/G/ctrl+d/ctrl+u`, `space` mark, `a` ask-about-selection, `/` filter,
/// `s` sort, `y`/`Y` yank, `esc` clear marks, `tab` refocus the prompt.
fn table(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    let _ = (state, key);
    todo!("move the cursor, toggle marks, and emit paging commands near the end of the buffer")
}

/// Confirm-card keys: `enter` run, `e` edit in `$EDITOR`, `r` refine, `esc` cancel.
fn confirm(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    let _ = (state, key);
    todo!("run through the policy kernel again on enter; never bypass it")
}

/// Write-guard keys: characters go into the unlock field, `enter` arms when it matches exactly,
/// `v` toggles the verification select, `esc` cancels.
fn guard(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    let _ = (state, key);
    todo!("accumulate typed text, arm only on an exact UNLOCK_PHRASE match")
}

/// History-overlay keys: typing filters, `tab` expands, `enter` reruns, `p` edit as prompt,
/// `s` edit sql, `d` delete, `esc` close.
fn history(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    let _ = (state, key);
    todo!("update the filter, move the cursor, dispatch the row actions")
}

/// Key hints for the keybar, given the current focus and overlay.
#[must_use]
pub fn keybar(state: &AppState) -> Vec<(&'static str, &'static str)> {
    let _ = state;
    todo!("return (key, label) pairs matching the current context")
}
