//! The theme as the frontend sends it. Everything the reader does with it lives
//! in [`tyller_pty_core::terminal_colors`].

pub use tyller_pty_core::terminal_colors::Rgb;

// The core's struct, declared again because the core has no `specta` for the
// generated bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TerminalColors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub palette: [Rgb; 16],
}

impl From<TerminalColors> for tyller_pty_core::terminal_colors::TerminalColors {
    fn from(colors: TerminalColors) -> Self {
        Self {
            foreground: colors.foreground,
            background: colors.background,
            cursor: colors.cursor,
            palette: colors.palette,
        }
    }
}
