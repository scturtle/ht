use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextCommit {
    text: String,
}

impl TextCommit {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    pub(crate) fn into_string(self) -> String {
        self.text
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalKey {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
    pub kind: crossterm::event::KeyEventKind,
    pub shifted_codepoint: Option<u32>,
    pub generated_text: Option<String>,
    /// The layout character a non-Latin Ctrl chord was reported with before it
    /// was resolved to its base-layout key. Client side only: the key's
    /// identity, so a press and its release pair exactly even when a modifier
    /// let go first changes which of the two the host report resolves to.
    layout_key: Option<char>,
    vt_bytes: Option<Vec<u8>>,
}

impl TerminalKey {
    pub fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self {
            code,
            modifiers,
            kind: crossterm::event::KeyEventKind::Press,
            shifted_codepoint: None,
            generated_text: None,
            layout_key: None,
            vt_bytes: None,
        }
    }

    pub(crate) fn with_layout_key(mut self, key: Option<char>) -> Self {
        self.layout_key = key;
        self
    }

    pub fn with_kind(mut self, kind: crossterm::event::KeyEventKind) -> Self {
        if kind == crossterm::event::KeyEventKind::Release {
            self.generated_text = None;
        }
        self.kind = kind;
        self
    }

    pub(crate) fn with_modifiers(mut self, modifiers: KeyModifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    pub fn with_shifted_codepoint(mut self, shifted_codepoint: u32) -> Self {
        self.shifted_codepoint = Some(shifted_codepoint);
        self
    }

    pub(crate) fn with_generated_text(mut self, text: Option<String>) -> Self {
        self.generated_text = if self.kind == crossterm::event::KeyEventKind::Release {
            None
        } else {
            text
        };
        self
    }

    pub(crate) fn with_vt_bytes(mut self, bytes: Vec<u8>) -> Self {
        self.vt_bytes = Some(bytes);
        self
    }

    pub(crate) fn vt_bytes(&self) -> Option<&[u8]> {
        self.vt_bytes.as_deref()
    }

    pub(crate) fn identity(&self) -> KeyCode {
        self.layout_key.map_or(self.code, KeyCode::Char)
    }

    /// The character this key types, excluding command-modified shortcuts.
    pub(crate) fn text_char(&self) -> Option<char> {
        if !self.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        // Text the host says the key produced is authoritative: kitty hosts may
        // report Shift+/ as `/` with text `?` and no shifted alternate.
        if let Some(text) = self.generated_text.as_deref() {
            let mut chars = text.chars();
            if let (Some(character), None) = (chars.next(), chars.next()) {
                if !character.is_control() {
                    return Some(character);
                }
            }
        }
        if let Some(character) = self.shifted_codepoint.and_then(char::from_u32) {
            return Some(character);
        }
        let KeyCode::Char(character) = self.code else {
            return None;
        };
        Some(character)
    }

    pub fn with_text_commit(mut self) -> Self {
        let has_text_only_modifiers = match self.code {
            KeyCode::Char(ch) if ch.is_uppercase() => {
                self.modifiers == KeyModifiers::SHIFT || self.modifiers.is_empty()
            }
            KeyCode::Char(_) => self.modifiers.is_empty(),
            _ => false,
        };
        if has_text_only_modifiers && self.kind == crossterm::event::KeyEventKind::Press {
            self.generated_text = match self.code {
                KeyCode::Char(ch) => Some(ch.to_string()),
                _ => None,
            };
        }
        self
    }
}

impl From<KeyEvent> for TerminalKey {
    fn from(value: KeyEvent) -> Self {
        Self::new(value.code, value.modifiers).with_kind(value.kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_never_carries_generated_text() {
        let release = TerminalKey::new(KeyCode::Char('a'), KeyModifiers::empty())
            .with_generated_text(Some("a".into()))
            .with_kind(crossterm::event::KeyEventKind::Release);
        assert_eq!(release.generated_text, None);
        assert_eq!(
            release
                .with_generated_text(Some("ignored".into()))
                .generated_text,
            None
        );
    }

    #[test]
    fn non_ascii_uppercase_with_shift_is_committed_text() {
        let key = TerminalKey::new(KeyCode::Char('É'), KeyModifiers::SHIFT).with_text_commit();

        assert_eq!(key.generated_text.as_deref(), Some("É"));
    }

    #[test]
    fn text_char_prefers_generated_text_then_alternate_then_code() {
        let parse = |bytes: &str| {
            crate::input::parse_terminal_key_sequence(bytes)
                .unwrap_or_else(|| panic!("{bytes:?} parses"))
        };
        for (bytes, want) in [
            // Shift+/ typing `?` with no shifted alternate.
            ("\x1b[47;2;63u", Some('?')),
            ("\x1b[47u", Some('/')),
            ("/", Some('/')),
            // Portuguese Shift+7: alternate and text agree.
            ("\x1b[55:47;2;47u", Some('/')),
            ("\x1b[55:47;2u", Some('/')),
            ("\x1b[55;2u", Some('7')),
            ("\x1b[47;5u", None),
            ("\x1b[47;3u", None),
        ] {
            assert_eq!(parse(bytes).text_char(), want, "{bytes:?}");
        }
    }
}
