//! Host colors are engine defaults; OSC overrides and resets belong to the VT.
use super::PaneTerminal;

#[derive(Default)]
pub(super) struct ThemeState {
    pub(super) initial_foreground: Option<crate::vt::RgbColor>,
    pub(super) initial_background: Option<crate::vt::RgbColor>,
    pub(super) host: crate::terminal::TerminalTheme,
}

impl PaneTerminal {
    pub fn apply_host_terminal_theme(&self, theme: crate::terminal::TerminalTheme) {
        if let Ok(mut core) = self.core.lock() {
            let rgb = |c: crate::terminal::RgbColor| crate::vt::RgbColor::new(c.r, c.g, c.b);
            let mut palette = crate::vt::default_palette();
            for (entry, color) in palette.iter_mut().zip(theme.palette) {
                if let Some(color) = color {
                    *entry = rgb(color);
                }
            }
            core.terminal.set_default_colors(
                theme.foreground.map(rgb),
                theme.background.map(rgb),
                &palette,
            );
            core.theme.host = theme;
        }
    }
}
