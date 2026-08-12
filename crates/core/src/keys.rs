//! A backend-neutral key model.
//!
//! `core` must not depend on crossterm, so the TUI translates `crossterm::event::KeyEvent` into
//! [`KeyPress`] before feeding it to the Elm loop. (The TUI keeps the original event around too,
//! because `tui-textarea` consumes crossterm events directly when the prompt bar has focus.)

/// A key with its modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyPress {
    /// Which key.
    pub code: KeyCode,
    /// Which modifiers were held.
    pub mods: KeyMods,
}

impl KeyPress {
    /// A key with no modifiers.
    #[must_use]
    pub const fn plain(code: KeyCode) -> Self {
        Self {
            code,
            mods: KeyMods::NONE,
        }
    }

    /// A key with ctrl held.
    #[must_use]
    pub const fn ctrl(code: KeyCode) -> Self {
        Self {
            code,
            mods: KeyMods {
                ctrl: true,
                alt: false,
                shift: false,
            },
        }
    }

    /// A key with shift held.
    #[must_use]
    pub const fn shift(code: KeyCode) -> Self {
        Self {
            code,
            mods: KeyMods {
                ctrl: false,
                alt: false,
                shift: true,
            },
        }
    }

    /// True for an unmodified `c`.
    #[must_use]
    pub fn is_char(&self, c: char) -> bool {
        self.mods == KeyMods::NONE && self.code == KeyCode::Char(c)
    }
}

/// Modifier state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KeyMods {
    /// Control.
    pub ctrl: bool,
    /// Alt / Meta.
    pub alt: bool,
    /// Shift.
    pub shift: bool,
}

impl KeyMods {
    /// No modifiers held.
    pub const NONE: KeyMods = KeyMods {
        ctrl: false,
        alt: false,
        shift: false,
    };
}

/// The key itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum KeyCode {
    Char(char),
    Enter,
    Esc,
    Tab,
    /// Shift+Tab. Kept distinct because it is the confirm-mode cycle key.
    BackTab,
    Backspace,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    /// Anything the TUI could not map; ignored by the keymap.
    Unknown,
}
