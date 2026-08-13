//! Key handling, split by what currently has focus.
//!
//! Global keys (`shift+tab`, `ctrl+r`, `ctrl+s`, `ctrl+c`) are checked first, then the overlay if
//! one is up, then the focused pane. Prompt-bar keys that are not bindings fall through to
//! `tui-textarea` via [`to_input`].

use snorlax_core::{AppCommand, KeyCode, KeyMods, KeyPress, QueryProposal};

use crate::app::{AppState, EditorTarget, Focus, Overlay, PAGE_SIZE, Turn};

/// Rows a `ctrl+d` / `ctrl+u` jumps.
const HALF_PAGE: isize = 10;

/// Route one keypress. Returns the commands it produced, and whether the key was consumed
/// (`false` means the caller should hand it to the textarea).
pub fn handle(state: &mut AppState, key: KeyPress) -> (Vec<AppCommand>, bool) {
    if let Some(commands) = global(state, key) {
        return (commands, true);
    }

    match &state.overlay {
        Overlay::Confirm(_) => (confirm(state, key), true),
        Overlay::Guard(_) => (guard(state, key), true),
        Overlay::History(_) => (history(state, key), true),
        Overlay::ModelPicker(_) => (model_picker(state, key), true),
        Overlay::Help => {
            state.overlay = Overlay::None;
            state.prompt.undim();
            (Vec::new(), true)
        }
        Overlay::None => match state.focus {
            Focus::Table => (table(state, key), true),
            Focus::Prompt => prompt(state, key),
        },
    }
}

/// `shift+tab` cycle mode, `ctrl+r` history, `ctrl+s` schema refresh, `ctrl+c` quit.
fn global(state: &mut AppState, key: KeyPress) -> Option<Vec<AppCommand>> {
    // The write guard is modal on purpose: nothing but the unlock field and `esc` reaches it.
    let guarded = matches!(state.overlay, Overlay::Guard(_));
    // The history overlay owns `ctrl+s` (edit sql) and printable keys while filtering.
    let in_history = matches!(state.overlay, Overlay::History(_));

    match (key.code, key.mods) {
        (KeyCode::Char('c'), KeyMods { ctrl: true, .. }) => Some(quit_or_cancel(state)),
        (KeyCode::BackTab, _) if !guarded => {
            let mode = state.policy.cycle_mode();
            state
                .transcript
                .push(Turn::Info(format!("confirm mode — {}", mode.label())));
            Some(Vec::new())
        }
        (KeyCode::Char('r'), KeyMods { ctrl: true, .. }) if !guarded && !in_history => {
            Some(state.open_history())
        }
        (KeyCode::Char('f'), KeyMods { ctrl: true, .. })
            if !guarded && state.suggestion.is_some() =>
        {
            Some(state.accept_suggestion())
        }
        (KeyCode::Char('s'), KeyMods { ctrl: true, .. }) if !guarded && !in_history => {
            state.transcript.push(Turn::Tool {
                summary: "schema sync — forced rebuild".to_string(),
                done: false,
                ok: true,
            });
            Some(vec![AppCommand::RefreshSchema { force: true }])
        }
        // Batch tabs, reachable without focusing the table first: `[`/`]` and the digits are
        // printable, so from the prompt they have to type rather than switch.
        (KeyCode::Left, KeyMods { ctrl: true, .. }) if !guarded => {
            state.table.cycle(-1);
            Some(Vec::new())
        }
        (KeyCode::Right, KeyMods { ctrl: true, .. }) if !guarded => {
            state.table.cycle(1);
            Some(Vec::new())
        }
        _ => None,
    }
}

/// `ctrl+c`: cancel in-flight work first, quit on the second press.
fn quit_or_cancel(state: &mut AppState) -> Vec<AppCommand> {
    match state.inflight.take() {
        Some(id) => {
            state.arm_quit();
            state.stream.clear();
            state.overlay = Overlay::None;
            state.prompt.undim();
            state.transcript.finish_thinking();
            state
                .transcript
                .push(Turn::Info("cancelled — ctrl+c again to quit".to_string()));
            vec![AppCommand::Cancel(id)]
        }
        None => {
            state.should_quit = true;
            vec![AppCommand::Quit]
        }
    }
}

/// Prompt-bar keys. Anything not bound here falls through to the textarea.
fn prompt(state: &mut AppState, key: KeyPress) -> (Vec<AppCommand>, bool) {
    match (key.code, key.mods) {
        (
            KeyCode::Enter,
            KeyMods {
                shift: false,
                alt: false,
                ..
            },
        ) => (state.submit_prompt(), true),
        (KeyCode::Tab, KeyMods::NONE) => {
            if state.table.result().is_some() {
                state.focus = Focus::Table;
            }
            (Vec::new(), true)
        }
        // Shell-style recall. Only from the edge lines, so a multi-line prompt can still be
        // navigated with the arrows.
        (KeyCode::Up, KeyMods::NONE) if state.prompt.on_first_line() => {
            state.recall_previous();
            (Vec::new(), true)
        }
        (KeyCode::Down, KeyMods::NONE) if state.recall.is_some() && state.prompt.on_last_line() => {
            state.recall_next();
            (Vec::new(), true)
        }
        (KeyCode::Esc, KeyMods::NONE) => {
            state.end_recall();
            if !state.prompt.text().trim().is_empty() {
                state.prompt.clear();
            } else {
                state.table.marks.clear();
            }
            (Vec::new(), true)
        }
        _ => (Vec::new(), false),
    }
}

/// Table keys: `j/k/↑↓/g/G/ctrl+d/ctrl+u`, `space` mark, `a` ask-about-selection, `/` filter,
/// `s` sort, `y`/`Y` yank, `esc` clear marks, `tab` refocus the prompt.
///
/// Any other printable character falls through to the prompt, carrying the keystroke with it.
fn table(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    if state.table.filtering {
        match (key.code, key.mods) {
            (
                KeyCode::Char(c),
                KeyMods {
                    ctrl: false,
                    alt: false,
                    ..
                },
            ) => {
                state.table.filter.get_or_insert_with(String::new).push(c);
                state.table.cursor = 0;
            }
            (KeyCode::Backspace, _) => {
                if let Some(filter) = &mut state.table.filter {
                    filter.pop();
                }
            }
            (KeyCode::Enter, _) => state.table.filtering = false,
            (KeyCode::Esc, _) => {
                state.table.filtering = false;
                state.table.filter = None;
            }
            _ => {}
        }
        state.table.cursor = state
            .table
            .cursor
            .min(state.table.visible_len().saturating_sub(1));
        return Vec::new();
    }

    let columns = state
        .table
        .result()
        .map_or(0, |r| r.columns.len().saturating_sub(1));

    match (key.code, key.mods) {
        (KeyCode::Char('j'), KeyMods::NONE) | (KeyCode::Down, _) => state.table.move_cursor(1),
        (KeyCode::Char('k'), KeyMods::NONE) | (KeyCode::Up, _) => state.table.move_cursor(-1),
        (KeyCode::Char('g'), KeyMods::NONE) | (KeyCode::Home, _) => state.table.cursor = 0,
        (KeyCode::Char('G'), _) | (KeyCode::End, _) => {
            state.table.cursor = state.table.visible_len().saturating_sub(1);
        }
        (KeyCode::Char('d'), KeyMods { ctrl: true, .. }) | (KeyCode::PageDown, _) => {
            state.table.move_cursor(HALF_PAGE);
        }
        (KeyCode::Char('u'), KeyMods { ctrl: true, .. }) | (KeyCode::PageUp, _) => {
            state.table.move_cursor(-HALF_PAGE);
        }
        (KeyCode::Char('h'), KeyMods::NONE) | (KeyCode::Left, _) => {
            state.table.col = state.table.col.saturating_sub(1);
        }
        (KeyCode::Char('l'), KeyMods::NONE) | (KeyCode::Right, _) => {
            state.table.col = (state.table.col + 1).min(columns);
        }
        (KeyCode::Char(' '), _) => {
            state.table.toggle_mark();
            state.table.move_cursor(1);
        }
        (KeyCode::Char('a'), KeyMods::NONE) => {
            if state.table.marks.is_empty() {
                state.table.toggle_mark();
            }
            state.focus = Focus::Prompt;
        }
        (KeyCode::Char('/'), KeyMods::NONE) => {
            state.table.filtering = true;
            state.table.filter = Some(String::new());
        }
        // Batch results: `[` / `]` walk the tabs, digits jump straight to one.
        (KeyCode::Char('['), KeyMods::NONE) => state.table.cycle(-1),
        (KeyCode::Char(']'), KeyMods::NONE) => state.table.cycle(1),
        (KeyCode::Char(digit @ '1'..='9'), KeyMods::NONE) => {
            state.table.select(digit as usize - '1' as usize);
        }
        (KeyCode::Char('s'), KeyMods::NONE) => state.table.cycle_sort(),
        (KeyCode::Char('y'), KeyMods::NONE) => {
            if let Some(text) = current_cell(state) {
                state.transcript.push(Turn::Info(copied(&text)));
                return vec![AppCommand::CopyToClipboard(text)];
            }
        }
        (KeyCode::Char('Y'), _) => {
            if let Some(text) = current_row_text(state) {
                state.transcript.push(Turn::Info(copied(&text)));
                return vec![AppCommand::CopyToClipboard(text)];
            }
        }
        (KeyCode::Esc, _) => {
            state.table.marks.clear();
            state.table.filter = None;
        }
        (KeyCode::Tab, _) => state.focus = Focus::Prompt,
        // Typing something that is not a table command means the user wants the prompt, not the
        // table: hand focus over and keep the character rather than swallowing it.
        (
            KeyCode::Char(_),
            KeyMods {
                ctrl: false,
                alt: false,
                ..
            },
        ) => {
            state.focus = Focus::Prompt;
            state.prompt.feed(key);
        }
        _ => {}
    }

    if state.table.wants_page() {
        state.table.paging = true;
        let offset = state.table.result().map_or(0, |r| r.rows.len());
        return vec![AppCommand::FetchMoreRows {
            request_id: state.table.request_id,
            index: state.table.active,
            offset,
            limit: PAGE_SIZE,
        }];
    }
    Vec::new()
}

/// Confirmation line for a yank.
///
/// The clipboard write is unverifiable from in here (see `bridge::copy_to_clipboard`), so the
/// message names the file too — that copy is the one that definitely happened.
fn copied(text: &str) -> String {
    let bytes = text.len();
    match snorlax_store::paths::data_dir() {
        Ok(dir) => format!(
            "copied {bytes} bytes — also at {}",
            dir.join("yank.txt").display()
        ),
        Err(_) => format!("copied {bytes} bytes"),
    }
}

fn current_cell(state: &AppState) -> Option<String> {
    let results = state.table.result()?;
    let row = state.table.current_row()?;
    Some(
        results
            .rows
            .get(row)?
            .get(state.table.col)
            .unwrap_or("")
            .to_string(),
    )
}

fn current_row_text(state: &AppState) -> Option<String> {
    let results = state.table.result()?;
    let row = state.table.current_row()?;
    Some(
        results
            .rows
            .get(row)?
            .cells
            .iter()
            .map(|c| c.as_deref().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\t"),
    )
}

/// Confirm-card keys: `enter` run, `e` edit in `$EDITOR`, `r` refine, `esc` cancel.
fn confirm(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    let streaming = matches!(&state.overlay, Overlay::Confirm(card) if card.streaming);
    match (key.code, key.mods) {
        // Never run a half-streamed statement.
        (KeyCode::Enter, _) if !streaming => state.run_confirmed(),
        (KeyCode::Char('e'), KeyMods::NONE) if !streaming => {
            let Overlay::Confirm(card) = std::mem::take(&mut state.overlay) else {
                return Vec::new();
            };
            let sql = card.proposal.sql.clone();
            state.editor = Some(EditorTarget::Proposal(Box::new(card.proposal)));
            vec![AppCommand::OpenEditor(sql)]
        }
        (KeyCode::Char('r'), KeyMods::NONE) if !streaming => {
            let Overlay::Confirm(card) = std::mem::take(&mut state.overlay) else {
                return Vec::new();
            };
            state.refine_sql = Some(card.proposal.sql);
            state.prompt.undim();
            state.focus = Focus::Prompt;
            if let Some(prompt) = state.pending.as_ref().and_then(|p| p.prompt.clone()) {
                state.prompt.set_text(&prompt);
            }
            state.transcript.push(Turn::Info(
                "refining — the statement rides along".to_string(),
            ));
            state.inflight = None;
            Vec::new()
        }
        // The card owns the screen, so the statement cannot be selected with the mouse.
        (KeyCode::Char('y'), KeyMods::NONE) if !streaming => {
            let Overlay::Confirm(card) = &state.overlay else {
                return Vec::new();
            };
            let sql = card.proposal.sql.clone();
            state.transcript.push(Turn::Info(copied(&sql)));
            vec![AppCommand::CopyToClipboard(sql)]
        }
        (KeyCode::Esc, _) => state.cancel_card(),
        _ => Vec::new(),
    }
}

/// Write-guard keys: characters go into the unlock field, `enter` arms when it matches exactly
/// *and* the pre-flight evidence has landed (`arm_write` is a no-op until then, so the field stays
/// editable and the card keeps showing its spinner), `v` toggles the verification select, `esc`
/// cancels.
fn guard(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    match (key.code, key.mods) {
        (KeyCode::Esc, _) => return state.cancel_card(),
        (KeyCode::Enter, _) => return state.arm_write(),
        _ => {}
    }

    let Overlay::Guard(card) = &mut state.overlay else {
        return Vec::new();
    };
    match (key.code, key.mods) {
        // The unlock phrase has no `v` in it, so this cannot collide with typing it.
        (KeyCode::Char('v'), KeyMods::NONE) => {
            card.showing_verification = !card.showing_verification;
        }
        (
            KeyCode::Char(c),
            KeyMods {
                ctrl: false,
                alt: false,
                ..
            },
        ) => card.typed.push(c),
        (KeyCode::Backspace, _) => {
            card.typed.pop();
        }
        _ => {}
    }
    Vec::new()
}

/// History-overlay keys.
///
/// The overlay opens in filter-typing mode (printable keys go to the fuzzy needle, as on mockup
/// screen 4). `esc` leaves typing mode for row mode, where the documented single-letter row
/// actions — `p` edit as prompt, `s` edit sql, `d` delete — are unambiguous; `esc` again closes.
/// `enter`, `tab` and the arrows work in both modes.
fn history(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    match (key.code, key.mods) {
        (KeyCode::Up, _) | (KeyCode::Char('p'), KeyMods { ctrl: true, .. }) => {
            move_history(state, -1);
            return Vec::new();
        }
        (KeyCode::Down, _) | (KeyCode::Char('n'), KeyMods { ctrl: true, .. }) => {
            move_history(state, 1);
            return Vec::new();
        }
        (KeyCode::Tab, _) => {
            if let Overlay::History(overlay) = &mut state.overlay {
                overlay.expanded = !overlay.expanded;
            }
            return Vec::new();
        }
        (KeyCode::Enter, _) => return rerun_history(state),
        (KeyCode::Esc, _) => {
            let typing = matches!(&state.overlay, Overlay::History(o) if o.typing);
            if typing {
                if let Overlay::History(overlay) = &mut state.overlay {
                    overlay.typing = false;
                }
            } else {
                state.overlay = Overlay::None;
                state.prompt.undim();
            }
            return Vec::new();
        }
        _ => {}
    }

    let typing = matches!(&state.overlay, Overlay::History(o) if o.typing);
    if typing {
        match (key.code, key.mods) {
            (
                KeyCode::Char(c),
                KeyMods {
                    ctrl: false,
                    alt: false,
                    ..
                },
            ) => {
                if let Overlay::History(overlay) = &mut state.overlay {
                    overlay.filter.push(c);
                    overlay.cursor = 0;
                }
                return state.refresh_history();
            }
            (KeyCode::Backspace, _) => {
                if let Overlay::History(overlay) = &mut state.overlay {
                    overlay.filter.pop();
                    overlay.cursor = 0;
                }
                return state.refresh_history();
            }
            _ => return Vec::new(),
        }
    }

    match (key.code, key.mods) {
        (KeyCode::Char('/'), KeyMods::NONE) => {
            if let Overlay::History(overlay) = &mut state.overlay {
                overlay.typing = true;
            }
            Vec::new()
        }
        (KeyCode::Char('j'), KeyMods::NONE) => {
            move_history(state, 1);
            Vec::new()
        }
        (KeyCode::Char('k'), KeyMods::NONE) => {
            move_history(state, -1);
            Vec::new()
        }
        (KeyCode::Char('p'), KeyMods::NONE) => {
            let text = selected_entry(state).and_then(|e| e.prompt.clone().or(e.sql.clone()));
            if let Some(text) = text {
                state.overlay = Overlay::None;
                state.prompt.undim();
                state.prompt.set_text(&text);
                state.focus = Focus::Prompt;
            }
            Vec::new()
        }
        (KeyCode::Char('s'), KeyMods::NONE) => {
            let sql = selected_entry(state).and_then(|e| e.sql.clone());
            match sql {
                Some(sql) => {
                    state.overlay = Overlay::None;
                    state.editor = Some(EditorTarget::History);
                    vec![AppCommand::OpenEditor(sql)]
                }
                None => Vec::new(),
            }
        }
        (KeyCode::Char('d'), KeyMods::NONE) => {
            let id = selected_entry(state).map(|e| e.id);
            match id {
                Some(id) => {
                    let mut commands = vec![AppCommand::DeleteHistory(id)];
                    commands.extend(state.refresh_history());
                    commands
                }
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

fn move_history(state: &mut AppState, delta: isize) {
    if let Overlay::History(overlay) = &mut state.overlay {
        let len = overlay.matches.len();
        if len == 0 {
            overlay.cursor = 0;
            return;
        }
        let next = overlay.cursor as isize + delta;
        overlay.cursor = next.clamp(0, len as isize - 1) as usize;
    }
}

fn selected_entry(state: &AppState) -> Option<&snorlax_core::HistoryEntry> {
    match &state.overlay {
        Overlay::History(overlay) => overlay.selected().map(|m| &m.entry),
        _ => None,
    }
}

fn rerun_history(state: &mut AppState) -> Vec<AppCommand> {
    let entry = match selected_entry(state) {
        Some(entry) => entry.clone(),
        None => return Vec::new(),
    };
    state.overlay = Overlay::None;
    state.prompt.undim();
    match entry.sql {
        // Reruns go through the policy kernel exactly like fresh model output does.
        Some(sql) => state.gate_proposal(QueryProposal::from_sql(sql)),
        None => {
            if let Some(prompt) = entry.prompt {
                state.prompt.set_text(&prompt);
            }
            state.focus = Focus::Prompt;
            Vec::new()
        }
    }
}

/// `/model` popup keys.
fn model_picker(state: &mut AppState, key: KeyPress) -> Vec<AppCommand> {
    let len = state.models.len();
    match (key.code, key.mods) {
        (KeyCode::Char('j'), KeyMods::NONE) | (KeyCode::Down, _) => {
            if len > 0 {
                state.model_cursor = (state.model_cursor + 1).min(len - 1);
            }
        }
        (KeyCode::Char('k'), KeyMods::NONE) | (KeyCode::Up, _) => {
            state.model_cursor = state.model_cursor.saturating_sub(1);
        }
        (KeyCode::Enter, _) => {
            if let Some(model) = state.models.get(state.model_cursor).cloned() {
                state.model = model.id.clone();
                state.overlay = Overlay::None;
                state.prompt.undim();
                state
                    .transcript
                    .push(Turn::Info(format!("model — {}", model.id)));
                return vec![AppCommand::SetModel(model.id)];
            }
        }
        (KeyCode::Esc, _) => {
            state.overlay = Overlay::None;
            state.prompt.undim();
        }
        _ => {}
    }
    Vec::new()
}

/// Key hints for the keybar, given the current focus and overlay.
#[must_use]
pub fn keybar(state: &AppState) -> Vec<(&'static str, &'static str)> {
    match &state.overlay {
        Overlay::Confirm(card) if card.streaming => {
            vec![("esc", "cancel"), ("ctrl+c", "stop")]
        }
        Overlay::Confirm(_) => vec![
            ("↵", "run"),
            ("e", "edit sql in $EDITOR"),
            ("r", "refine prompt"),
            ("y", "copy statement"),
            ("esc", "cancel"),
        ],
        Overlay::Guard(_) => vec![
            ("type unlock", "arm this statement"),
            ("v", "view verification select"),
            ("esc", "cancel"),
        ],
        Overlay::History(overlay) if overlay.typing => vec![
            ("type", "filter"),
            ("↑↓", "move"),
            ("↵", "rerun"),
            ("tab", "expand sql"),
            ("esc", "row keys"),
        ],
        Overlay::History(_) => vec![
            ("↵", "rerun"),
            ("p", "edit as prompt"),
            ("s", "edit sql"),
            ("d", "delete"),
            ("/", "filter"),
            ("esc", "close"),
        ],
        Overlay::ModelPicker(_) => vec![("↑↓", "move"), ("↵", "select"), ("esc", "close")],
        Overlay::Help => vec![("any key", "close")],
        Overlay::None => match state.focus {
            // With a batch on screen, switching result tabs is the thing most worth advertising:
            // `[`/`]` type into the prompt from here, so the arrows are the way across.
            Focus::Prompt if state.table.sets.len() > 1 => vec![
                ("ctrl+←/→", "switch result"),
                ("tab", "focus table"),
                ("ctrl+r", "history"),
                ("shift+tab", "mode"),
                ("ctrl+c", "quit"),
            ],
            Focus::Prompt => vec![
                ("tab", "focus table"),
                ("ctrl+r", "history"),
                ("ctrl+s", "schema"),
                ("shift+tab", "mode"),
                ("ctrl+c", "quit"),
            ],
            Focus::Table if state.table.filtering => {
                vec![("type", "filter"), ("↵", "apply"), ("esc", "clear")]
            }
            Focus::Table => vec![
                ("tab", "back to prompt"),
                ("space", "mark row"),
                ("a", "ask about selection"),
                ("s", "sort"),
                ("/", "filter"),
                ("y/Y", "yank"),
                ("esc", "clear marks"),
            ],
        },
    }
}

/// Translate a key press into a `tui-textarea` input.
///
/// `core` deliberately knows nothing about crossterm or the textarea; this is the one adapter.
#[must_use]
pub fn to_input(key: KeyPress) -> Option<tui_textarea::Input> {
    use tui_textarea::Key;

    let textarea_key = match key.code {
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Tab => Key::Tab,
        KeyCode::F(n) => Key::F(n),
        KeyCode::Esc | KeyCode::BackTab | KeyCode::Insert | KeyCode::Unknown => return None,
    };

    Some(tui_textarea::Input {
        key: textarea_key,
        ctrl: key.mods.ctrl,
        alt: key.mods.alt,
        shift: key.mods.shift,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use snorlax_core::{
        CliOverrides, ColumnMeta, ConfirmMode, Profile, RequestId, ResultSet, Row, SessionPolicy,
    };

    fn state() -> AppState {
        let policy =
            SessionPolicy::from_profile("dev", &Profile::default(), &CliOverrides::default());
        AppState::new(policy, "claude-sonnet-5".into())
    }

    fn with_rows(state: &mut AppState) {
        state.table.load(
            ResultSet {
                columns: vec![ColumnMeta::new("id", "int4"), ColumnMeta::new("n", "text")],
                rows: (0..5)
                    .map(|i| Row::new(vec![Some(i.to_string()), Some(format!("row{i}"))]))
                    .collect(),
                ..ResultSet::default()
            },
            RequestId(7),
        );
        state.focus = Focus::Table;
    }

    #[test]
    fn tab_toggles_focus_between_prompt_and_table() {
        let mut state = state();
        with_rows(&mut state);
        handle(&mut state, KeyPress::plain(KeyCode::Tab));
        assert_eq!(state.focus, Focus::Prompt);
        handle(&mut state, KeyPress::plain(KeyCode::Tab));
        assert_eq!(state.focus, Focus::Table);
    }

    #[test]
    fn y_copies_the_proposed_statement() {
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql("select id from organizations"));
        let commands = handle(&mut state, KeyPress::plain(KeyCode::Char('y'))).0;
        assert!(
            matches!(
                commands.as_slice(),
                [AppCommand::CopyToClipboard(sql)] if sql == "select id from organizations"
            ),
            "expected the statement on the clipboard, got {commands:?}"
        );
        assert!(
            matches!(state.overlay, Overlay::Confirm(_)),
            "copying must not dismiss the card"
        );
    }

    #[test]
    fn typing_in_table_mode_falls_through_to_the_prompt() {
        let mut state = state();
        with_rows(&mut state);
        // `c` is not a table binding, so it belongs to the prompt — along with the keystroke.
        handle(&mut state, KeyPress::plain(KeyCode::Char('c')));
        assert_eq!(state.focus, Focus::Prompt);
        assert_eq!(state.prompt.text(), "c");
    }

    #[test]
    fn table_bindings_still_win_over_the_fall_through() {
        let mut state = state();
        with_rows(&mut state);
        handle(&mut state, KeyPress::plain(KeyCode::Char('j')));
        assert_eq!(state.focus, Focus::Table, "`j` scrolls, it does not type");
        assert_eq!(state.table.cursor, 1);
        assert!(state.prompt.text().is_empty());
    }

    #[test]
    fn shift_tab_cycles_the_mode_but_not_past_the_ceiling() {
        let mut state = state();
        handle(&mut state, KeyPress::plain(KeyCode::BackTab));
        assert_eq!(state.policy.confirm_mode, ConfirmMode::AutoReads);

        let mut pinned = state;
        pinned.policy.mode_ceiling = ConfirmMode::Confirm;
        pinned.policy.confirm_mode = ConfirmMode::Confirm;
        handle(&mut pinned, KeyPress::plain(KeyCode::BackTab));
        assert_eq!(pinned.policy.confirm_mode, ConfirmMode::Confirm);
    }

    #[test]
    fn space_marks_and_a_attaches_the_selection() {
        let mut state = state();
        with_rows(&mut state);
        handle(&mut state, KeyPress::plain(KeyCode::Char(' ')));
        handle(&mut state, KeyPress::plain(KeyCode::Char('a')));
        assert_eq!(state.focus, Focus::Prompt);
        assert_eq!(state.table.selection().map(|s| s.len()), Some(1));
    }

    #[test]
    fn slash_starts_filter_typing_and_esc_clears_it() {
        let mut state = state();
        with_rows(&mut state);
        handle(&mut state, KeyPress::plain(KeyCode::Char('/')));
        handle(&mut state, KeyPress::plain(KeyCode::Char('r')));
        handle(&mut state, KeyPress::plain(KeyCode::Char('o')));
        assert_eq!(state.table.filter.as_deref(), Some("ro"));
        handle(&mut state, KeyPress::plain(KeyCode::Esc));
        assert_eq!(state.table.filter, None);
    }

    #[test]
    fn first_ctrl_c_cancels_and_the_second_quits() {
        let mut state = state();
        state.inflight = Some(RequestId(1));
        let (commands, _) = handle(&mut state, KeyPress::ctrl(KeyCode::Char('c')));
        assert!(matches!(commands.as_slice(), [AppCommand::Cancel(_)]));
        assert!(!state.should_quit);

        let (commands, _) = handle(&mut state, KeyPress::ctrl(KeyCode::Char('c')));
        assert!(matches!(commands.as_slice(), [AppCommand::Quit]));
        assert!(state.should_quit);
    }

    #[test]
    fn enter_on_a_streaming_card_does_nothing() {
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql("select 1"));
        if let Overlay::Confirm(card) = &mut state.overlay {
            card.streaming = true;
        }
        let (commands, _) = handle(&mut state, KeyPress::plain(KeyCode::Enter));
        assert!(commands.is_empty());
        assert!(matches!(state.overlay, Overlay::Confirm(_)));
    }

    #[test]
    fn guard_typing_accumulates_and_v_toggles_the_verification_view() {
        let mut state = state();
        state.gate_proposal(QueryProposal::from_sql("update t set a = 1 where id = 2"));
        for c in "unlock".chars() {
            handle(&mut state, KeyPress::plain(KeyCode::Char(c)));
        }
        let Overlay::Guard(card) = &state.overlay else {
            panic!("guard card");
        };
        assert!(card.is_unlocked());

        handle(&mut state, KeyPress::plain(KeyCode::Char('v')));
        let Overlay::Guard(card) = &state.overlay else {
            panic!("guard card");
        };
        assert!(card.showing_verification);
        assert!(card.is_unlocked(), "`v` must not land in the unlock field");
    }

    #[test]
    fn unbound_prompt_keys_fall_through_to_the_textarea() {
        let mut state = state();
        let (_, consumed) = handle(&mut state, KeyPress::plain(KeyCode::Char('x')));
        assert!(!consumed);
    }

    #[test]
    fn scrolling_near_the_end_asks_for_another_page() {
        let mut state = state();
        with_rows(&mut state);
        if let Some(results) = state.table.result_mut() {
            results.has_more = true;
        }
        let commands = table(&mut state, KeyPress::plain(KeyCode::Char('G')));
        assert!(matches!(
            commands.as_slice(),
            [AppCommand::FetchMoreRows { .. }]
        ));
    }
}
