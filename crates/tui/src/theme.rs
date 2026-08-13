//! The Poimandres palette, ported from its CSS variables — hence the `--terminal-*`
//! names on the constants below.

use ratatui::style::Color;

/// `--terminal-bg`.
pub const BG: Color = Color::Rgb(0x1b, 0x1e, 0x28);
/// A shade up from the background, for panes and cards.
pub const BG_ALT: Color = Color::Rgb(0x25, 0x28, 0x33);
/// `--terminal-fg`.
pub const FG: Color = Color::Rgb(0xa6, 0xac, 0xcd);
/// `--terminal-fg-dim`, for collapsed SQL and hints.
pub const DIM: Color = Color::Rgb(0x76, 0x7c, 0x9d);
/// `--terminal-accent`, for focused borders and the selected row's left edge.
pub const ACCENT: Color = Color::Rgb(0xad, 0xd7, 0xff);
/// `--terminal-success`, for the READ-ONLY badge and result lines.
pub const SUCCESS: Color = Color::Rgb(0x5d, 0xe4, 0xc7);
/// `--terminal-warning`, for marked rows.
pub const WARNING: Color = Color::Rgb(0xff, 0xfa, 0xc2);
/// `--terminal-error`, and the WRITE-REQUESTED badge / guard card accent.
pub const ERROR: Color = Color::Rgb(0xd0, 0x67, 0x9d);
/// Pane borders when unfocused.
pub const BORDER: Color = Color::Rgb(0x30, 0x34, 0x40);
/// `--terminal-selection`, flattened: the background of the cursor row.
pub const SELECTION: Color = Color::Rgb(0x2b, 0x2f, 0x3f);
/// Function names in highlighted SQL.
pub const SQL_FN: Color = Color::Rgb(0x91, 0xb4, 0xd5);

/// Spinner frames for tool-call and streaming lines.
pub const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
