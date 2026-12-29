//! Pane input uses the live protocol negotiated by the foreground application.
use super::{CoreTerminal, TerminalState};
use qwertty_term_input::key_mods::OptionAsAlt;
pub use qwertty_term_input::{
    key::{Action as KeyAction, Key, KeyEvent},
    key_encode,
    key_mods::Mods,
    mouse::{Action as MouseAction, Button as MouseButton},
    mouse_encode::{self, Event as MouseEvent, Pos as MousePosition, Size as MouseSize},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusEvent {
    Gained,
    Lost,
}

pub fn encode_focus(event: FocusEvent) -> &'static [u8] {
    match event {
        FocusEvent::Gained => b"\x1b[I",
        FocusEvent::Lost => b"\x1b[O",
    }
}

impl<R> TerminalState<R> {
    pub fn key_options(&self) -> key_encode::Options {
        self.engine().key_encode_options()
    }
    pub fn mouse_options(&self, size: MouseSize) -> mouse_encode::Options {
        self.engine().mouse_encode_options(size, false)
    }
}

pub fn cell_mouse_size(cols: u16, rows: u16) -> MouseSize {
    MouseSize {
        screen_width: cols.into(),
        screen_height: rows.into(),
        cell_width: 1.,
        cell_height: 1.,
        padding: Default::default(),
    }
}

impl CoreTerminal {
    pub fn encode_key(&self, key: Key, mods: u16, text: &str, unshifted: u32) -> Vec<u8> {
        let event = KeyEvent {
            key,
            action: KeyAction::Press,
            mods: Mods::from_int(mods),
            utf8: text.into(),
            unshifted_codepoint: unshifted,
            ..Default::default()
        };
        let mut options = self.key_options();
        options.macos_option_as_alt = OptionAsAlt::True;
        key_encode::encode(&event, &options)
    }

    pub fn wheel(&self, up: bool) -> Vec<u8> {
        let (cols, rows) = self.size();
        let (cw, ch) = self.host().cell;
        let size = MouseSize {
            screen_width: f64::from(cols) * f64::from(cw),
            screen_height: f64::from(rows) * f64::from(ch),
            cell_width: cw.into(),
            cell_height: ch.into(),
            padding: Default::default(),
        };
        let event = MouseEvent {
            action: MouseAction::Press,
            button: Some(if up {
                MouseButton::Four
            } else {
                MouseButton::Five
            }),
            mods: Mods::default(),
            pos: MousePosition {
                x: (cols / 2) as f32 * cw as f32 + 1.0,
                y: (rows / 2) as f32 * ch as f32 + 1.0,
            },
        };
        mouse_encode::encode(event, &self.mouse_options(size), &mut None)
    }
}
