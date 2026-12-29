use super::{Key, Terminal};
use qwertty_term_input::{
    key::{Action, KeyEvent},
    key_encode,
    key_mods::{Mods, OptionAsAlt},
    mouse::{self, Button},
    mouse_encode::{self, Event, Pos, Size},
};

impl Terminal {
    pub fn encode_key(&self, key: Key, mods: u16, text: &str, unshifted: u32) -> Vec<u8> {
        let event = KeyEvent {
            key,
            action: Action::Press,
            mods: Mods::from_int(mods),
            utf8: text.into(),
            unshifted_codepoint: unshifted,
            ..Default::default()
        };
        let mut options = self.engine().key_encode_options();
        options.macos_option_as_alt = OptionAsAlt::True;
        key_encode::encode(&event, &options)
    }

    pub fn wheel(&self, up: bool) -> Vec<u8> {
        let (cols, rows) = self.size();
        let (cw, ch) = self.host().cell;
        let size = Size {
            screen_width: f64::from(cols) * f64::from(cw),
            screen_height: f64::from(rows) * f64::from(ch),
            cell_width: cw.into(),
            cell_height: ch.into(),
            padding: Default::default(),
        };
        let event = Event {
            action: mouse::Action::Press,
            button: Some(if up { Button::Four } else { Button::Five }),
            mods: Mods::default(),
            pos: Pos { x: (cols / 2) as f32 * cw as f32 + 1.0, y: (rows / 2) as f32 * ch as f32 + 1.0 },
        };
        mouse_encode::encode(event, &self.engine().mouse_encode_options(size, false), &mut None)
    }
}
