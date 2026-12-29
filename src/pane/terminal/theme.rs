//! Host theme baselines and child default-color ownership share one state,
//! protected by the existing terminal-core lock.

use super::PaneTerminal;
use crate::pane::osc::DefaultColorQuery;

#[derive(Default)]
pub(super) struct ThemeState {
    pub(super) initial_foreground: Option<crate::vt::RgbColor>,
    pub(super) initial_background: Option<crate::vt::RgbColor>,
    pub(super) host: crate::terminal::TerminalTheme,
    pub(super) child_foreground_changed: bool,
    pub(super) child_background_changed: bool,
}

impl ThemeState {
    pub(super) fn mark_child_default_color_changed(
        &mut self,
        query: DefaultColorQuery,
        changed: bool,
    ) {
        match query {
            DefaultColorQuery::Foreground => self.child_foreground_changed = changed,
            DefaultColorQuery::Background => self.child_background_changed = changed,
            DefaultColorQuery::Cursor => {}
        }
    }

    pub(super) fn apply_cached_host_default_color(
        &self,
        terminal: &mut crate::vt::Terminal,
        query: DefaultColorQuery,
    ) {
        write_host_terminal_theme_selective(
            terminal,
            self.host,
            matches!(query, DefaultColorQuery::Foreground),
            matches!(query, DefaultColorQuery::Background),
        );
    }
}

impl PaneTerminal {
    pub fn apply_host_terminal_theme(&self, theme: crate::terminal::TerminalTheme) {
        if let Ok(mut core) = self.core.lock() {
            let foreground_unowned = !core.theme.child_foreground_changed;
            let background_unowned = !core.theme.child_background_changed;
            core.theme.host = theme;

            let mut palette = crate::vt::default_palette();
            for (index, color) in theme.palette.iter().enumerate() {
                if let Some(color) = color {
                    palette[index] = crate::vt::RgbColor {
                        r: color.r,
                        g: color.g,
                        b: color.b,
                    };
                }
            }
            core.terminal.set_default_palette(&palette);

            write_host_terminal_theme_selective(
                &mut core.terminal,
                theme,
                foreground_unowned,
                background_unowned,
            );
        }
    }
}

fn write_host_terminal_theme_selective(
    terminal: &mut crate::vt::Terminal,
    theme: crate::terminal::TerminalTheme,
    foreground: bool,
    background: bool,
) {
    if foreground {
        write_host_default_color(
            terminal,
            crate::terminal::DefaultColorKind::Foreground,
            theme.foreground,
        );
    }
    if background {
        write_host_default_color(
            terminal,
            crate::terminal::DefaultColorKind::Background,
            theme.background,
        );
    }
}

fn write_host_default_color(
    terminal: &mut crate::vt::Terminal,
    kind: crate::terminal::DefaultColorKind,
    color: Option<crate::terminal::RgbColor>,
) {
    let sequence = if let Some(color) = color {
        crate::terminal::osc_set_default_color_sequence(kind, color)
    } else {
        crate::terminal::osc_reset_default_color_sequence(kind).to_string()
    };
    terminal.write(sequence.as_bytes());
}
