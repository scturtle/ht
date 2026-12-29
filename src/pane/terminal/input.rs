//! Narrow input-mode reads, routing policy and live-state key/mouse encoding.

use tracing::debug;

use super::PaneTerminal;
use crate::pane::input::{
    legacy_shell_key, vt_key_event_from_terminal_key, vt_mouse_event, vt_mouse_options_for_terminal,
};

impl PaneTerminal {
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.mode_enabled(crate::vt::Mode::BracketedPaste)
    }

    pub fn mouse_reporting_enabled(&self) -> bool {
        self.core
            .lock()
            .is_ok_and(|core| core.terminal.mouse_tracking_enabled())
    }

    pub fn sgr_pixel_mouse_enabled(&self) -> bool {
        self.mode_enabled(crate::vt::Mode::MouseFormatSgrPixels)
    }

    fn mode_enabled(&self, mode: crate::vt::Mode) -> bool {
        self.core
            .lock()
            .is_ok_and(|core| core.terminal.mode_get(mode))
    }

    pub fn plain_page_keys_use_host_scrollback(&self) -> Option<bool> {
        let core = self.core.lock().ok()?;
        let alternate_screen = core.terminal.active_screen() == crate::vt::ActiveScreen::Alternate;
        let mouse_reporting = core.terminal.mouse_tracking_enabled();
        let application_cursor = core.terminal.mode_get(crate::vt::Mode::CursorKeys);
        let bracketed_paste = core.terminal.mode_get(crate::vt::Mode::BracketedPaste);
        Some(!alternate_screen && !mouse_reporting && (!application_cursor || bracketed_paste))
    }

    pub fn wheel_routing(&self) -> Option<crate::pane::WheelRouting> {
        let Ok(core) = self.core.lock() else {
            return None;
        };
        let alternate_screen = core.terminal.active_screen() == crate::vt::ActiveScreen::Alternate;
        let mouse_alternate_scroll = core
            .terminal
            .mode_get(crate::vt::Mode::MouseAlternateScroll);
        let mouse_reporting = core.terminal.mouse_tracking_enabled();
        Some(if mouse_reporting {
            crate::pane::WheelRouting::MouseReport
        } else if alternate_screen && mouse_alternate_scroll {
            crate::pane::WheelRouting::AlternateScroll
        } else {
            crate::pane::WheelRouting::HostScroll
        })
    }

    /// Read modes and configure the encoder under one lock, once per key
    /// rather than on every chunk of pane output.
    pub fn encode_terminal_key(&self, key: &crate::input::TerminalKey) -> Vec<u8> {
        let Ok(core) = self.core.lock() else {
            return Vec::new();
        };
        let terminal = &core.terminal;
        let replacement = if keyboard_negotiated_nothing(terminal) {
            // Check before converting modified Enter to a plain shell key.
            if key
                .modifiers
                .contains(crossterm::event::KeyModifiers::SUPER)
            {
                debug!(code = ?key.code, "super chord in a pane without keyboard protocol; not forwarded");
                return Vec::new();
            }
            legacy_shell_key(key)
        } else {
            None
        };
        let key = replacement.as_ref().unwrap_or(key);
        let Some(event) = vt_key_event_from_terminal_key(key) else {
            debug!(code = ?key.code, "key has no qwertty equivalent; not forwarded");
            return Vec::new();
        };
        let options = terminal.key_options();
        drop(core);
        crate::vt::key_encode::encode(&event, &options)
    }

    pub(crate) fn encode_mouse(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        let core = self.core.lock().ok()?;
        if kind == crossterm::event::MouseEventKind::Moved
            && !core.terminal.mode_get(crate::vt::Mode::MouseEventAny)
        {
            return None;
        }
        let (options, pos) = vt_mouse_options_for_terminal(&core.terminal, position)?;
        drop(core);
        let event = vt_mouse_event(kind, modifiers, pos);
        let bytes = crate::vt::mouse_encode::encode(event, &options, &mut None);
        (!bytes.is_empty()).then_some(bytes)
    }
}

/// True when the pane's app asked for no enhanced keyboard protocol (no Kitty
/// flags, no modifyOtherKeys 2), read from the terminal's live state.
fn keyboard_negotiated_nothing(terminal: &crate::vt::Terminal) -> bool {
    terminal.kitty_keyboard_flags() == 0 && !terminal.modify_other_keys_enabled()
}
