//! Pane input uses the live protocol negotiated by the foreground application.
use super::Terminal;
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

impl Terminal {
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
