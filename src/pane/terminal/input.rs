//! Narrow input-mode reads, routing policy and live-state key/mouse encoding.

use tracing::{debug, warn};

use super::{GhosttyPaneCore, GhosttyPaneTerminal};
use crate::pane::input::{
    ghostty_key_event_from_terminal_key, ghostty_mouse_encoder_for_terminal, ghostty_mouse_event,
    legacy_shell_key,
};

pub(super) const MODE_MOUSE_ANY_MOTION: u16 = 1003;

impl GhosttyPaneTerminal {
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.mode_enabled(crate::ghostty::MODE_BRACKETED_PASTE)
    }

    pub fn mouse_reporting_enabled(&self) -> bool {
        self.core
            .lock()
            .is_ok_and(|core| core.terminal.mouse_tracking_enabled().unwrap_or(false))
    }

    pub fn sgr_pixel_mouse_enabled(&self) -> bool {
        self.mode_enabled(crate::ghostty::MODE_MOUSE_SGR_PIXELS)
    }

    fn mode_enabled(&self, mode: u16) -> bool {
        self.core
            .lock()
            .is_ok_and(|core| core.terminal.mode_get(mode).unwrap_or(false))
    }

    pub fn plain_page_keys_use_host_scrollback(&self) -> Option<bool> {
        let core = self.core.lock().ok()?;
        let alternate_screen =
            core.terminal.active_screen().ok()? == crate::ghostty::ActiveScreen::Alternate;
        let mouse_reporting = core.terminal.mouse_tracking_enabled().ok()?;
        let application_cursor = core
            .terminal
            .mode_get(crate::ghostty::MODE_APPLICATION_CURSOR_KEYS)
            .ok()?;
        let bracketed_paste = core
            .terminal
            .mode_get(crate::ghostty::MODE_BRACKETED_PASTE)
            .ok()?;
        Some(!alternate_screen && !mouse_reporting && (!application_cursor || bracketed_paste))
    }

    pub fn wheel_routing(&self) -> Option<crate::pane::WheelRouting> {
        let Ok(core) = self.core.lock() else {
            return None;
        };
        let alternate_screen =
            core.terminal.active_screen().ok()? == crate::ghostty::ActiveScreen::Alternate;
        let mouse_alternate_scroll = core
            .terminal
            .mode_get(crate::ghostty::MODE_MOUSE_ALTERNATE_SCROLL)
            .ok()?;
        let mouse_reporting = core.terminal.mouse_tracking_enabled().ok()?;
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
        let Ok(mut core) = self.core.lock() else {
            return Vec::new();
        };
        let GhosttyPaneCore {
            terminal,
            key_encoder,
            ..
        } = &mut *core;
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
        let Some(event) = ghostty_key_event_from_terminal_key(key) else {
            debug!(code = ?key.code, "key has no libghostty equivalent; not forwarded");
            return Vec::new();
        };
        key_encoder.set_from_terminal(terminal);
        key_encoder.encode(&event).unwrap_or_else(|err| {
            warn!(?err, code = ?key.code, "libghostty key encoding failed");
            Vec::new()
        })
    }

    pub(crate) fn encode_mouse(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        let mut event = ghostty_mouse_event(kind, modifiers)?;
        let core = self.core.lock().ok()?;
        if kind == crossterm::event::MouseEventKind::Moved
            && !core.terminal.mode_get(MODE_MOUSE_ANY_MOTION).ok()?
        {
            return None;
        }
        let (mut encoder, (x, y)) = ghostty_mouse_encoder_for_terminal(&core.terminal, position)?;
        event.set_position(x, y);
        encoder
            .encode(&event)
            .ok()
            .filter(|bytes| !bytes.is_empty())
    }
}

/// True when the pane's app asked for no enhanced keyboard protocol (no Kitty
/// flags, no modifyOtherKeys 2), read from libghostty's live state.
fn keyboard_negotiated_nothing(terminal: &crate::ghostty::Terminal) -> bool {
    terminal
        .kitty_keyboard_flags()
        .is_ok_and(|flags| flags == 0)
        && terminal
            .modify_other_keys_enabled()
            .is_ok_and(|enabled| !enabled)
}
