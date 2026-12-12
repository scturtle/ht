use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers, MediaKeyCode, ModifierKeyCode};

use super::TerminalKey;

pub fn parse_terminal_key_sequence(data: &str) -> Option<TerminalKey> {
    parse_kitty_key_sequence(data)
        .or_else(|| parse_modify_other_keys_sequence(data))
        .or_else(|| parse_legacy_key_sequence(data))
}

fn parse_kitty_key_sequence(data: &str) -> Option<TerminalKey> {
    let body = data.strip_prefix("\x1b[")?.strip_suffix('u')?;

    let mut fields = body.split(';');
    let key_part = fields.next()?;
    let modifier_part = fields
        .next()
        .filter(|field| !field.is_empty())
        .unwrap_or("1");
    let associated_text = fields.next();
    if fields.next().is_some() {
        return None;
    }

    let (mut modifiers, kind) = parse_modifiers(modifier_part)?;

    let mut key_fields = key_part.split(':');
    let codepoint = key_fields.next()?.parse::<u32>().ok()?;
    let mut shifted_codepoint = key_fields
        .next()
        .filter(|field| !field.is_empty())
        .and_then(|field| field.parse::<u32>().ok());
    let base_layout_codepoint = key_fields
        .next()
        .filter(|field| !field.is_empty())
        .and_then(|field| field.parse::<u32>().ok());

    let mut code = kitty_codepoint_to_keycode(codepoint)?;
    let associated_text = match associated_text {
        Some(value) => Some(parse_kitty_associated_text(value)?),
        None => None,
    };

    // Kitty names the physical shortcut key in the base-layout field. For
    // example, Ctrl+с on a Russian layout must still interrupt a shell. Keep
    // the original character for typing, AltGr and Latin-layout shortcuts.
    let mut layout_key = None;
    if let (KeyCode::Char(ch), Some(base)) = (code, base_layout_codepoint.and_then(char::from_u32))
    {
        // A shifted alternate means Shift was held, even if the modifier
        // field leaves it out (normalized below).
        let shifted = shifted_codepoint.is_some_and(|shifted| shifted != codepoint);
        if modifiers == KeyModifiers::CONTROL
            && !shifted
            && is_non_latin_script(ch)
            && has_legacy_ctrl_byte(base)
            && associated_text.is_none()
        {
            layout_key = Some(ch);
            code = KeyCode::Char(base);
            // The shifted alternate belongs to the layout character.
            shifted_codepoint = None;
        }
    }
    // Kitty permits the shifted alternate only while Shift is active. Normalize
    // contradictory reports here so they cannot dispatch an unshifted command.
    if matches!(code, KeyCode::Char(_))
        && shifted_codepoint
            .is_some_and(|shifted| shifted != codepoint && char::from_u32(shifted).is_some())
    {
        modifiers |= KeyModifiers::SHIFT;
    }

    let mut key = TerminalKey::new(code, modifiers)
        .with_kind(kind)
        .with_layout_key(layout_key);
    if let Some(shifted_codepoint) = shifted_codepoint {
        key = key.with_shifted_codepoint(shifted_codepoint);
    }
    Some(key.with_generated_text(associated_text))
}

/// Only map shortcuts with a legacy Ctrl byte; exclude Ctrl+I, Ctrl+M
/// and Ctrl+[ so layout letters do not turn into Tab, Enter or Esc.
fn has_legacy_ctrl_byte(base: char) -> bool {
    matches!(base, 'a'..='z' | '0'..='9' | '/' | '\\' | ']') && !matches!(base, 'i' | 'm')
}

/// Scripts whose layouts put their own letters on the US letter keys, so a
/// Ctrl chord names the physical key. Latin scripts are excluded: their keys
/// are shortcuts of their own (Ctrl+\u{f6} is not Ctrl+;).
fn is_non_latin_script(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x0370..=0x03FF // Greek
            | 0x0400..=0x052F // Cyrillic and supplement
            | 0x0530..=0x058F // Armenian
            | 0x0590..=0x05FF // Hebrew
            | 0x0600..=0x06FF // Arabic
            | 0x0700..=0x07FF // Syriac, Arabic supplement, Thaana, NKo
            | 0x08A0..=0x08FF // Arabic extended-A
            | 0x0900..=0x0DFF // Indic scripts through Sinhala
            | 0x0E00..=0x0EFF // Thai, Lao
            | 0x0F00..=0x0FFF // Tibetan
            | 0x1000..=0x109F // Myanmar
            | 0x10A0..=0x10FF // Georgian
            | 0x1100..=0x11FF // Hangul Jamo
            | 0x1200..=0x18FF // Ethiopic, Cherokee, Canadian Syllabics, Khmer, Mongolian
            | 0x1C80..=0x1C8F // Cyrillic extended-C
            | 0x1C90..=0x1CBF // Georgian extended
            | 0x1F00..=0x1FFF // Greek extended
            | 0x2DE0..=0x2DFF // Cyrillic extended-A
            | 0x3040..=0x30FF // Hiragana, Katakana
            | 0x3100..=0x318F // Bopomofo, Hangul compatibility Jamo
            | 0x3400..=0x4DBF // CJK extension A
            | 0x4E00..=0x9FFF // CJK unified ideographs
            | 0xA640..=0xA69F // Cyrillic extended-B
            | 0xAB70..=0xABBF // Cherokee supplement (lowercase)
            | 0xAC00..=0xD7AF // Hangul syllables
    )
}

fn parse_kitty_associated_text(value: &str) -> Option<String> {
    let mut text = String::new();
    for codepoint in value.split(':') {
        let ch = char::from_u32(codepoint.parse::<u32>().ok()?)?;
        if ch.is_control() {
            return None;
        }
        text.push(ch);
    }
    (!text.is_empty()).then_some(text)
}

fn parse_modify_other_keys_sequence(data: &str) -> Option<TerminalKey> {
    let body = data.strip_prefix("\x1b[27;")?.strip_suffix('~')?;
    let (modifier_part, codepoint_part) = body.split_once(';')?;
    let modifiers = parse_modifier_mask(modifier_part)?;
    let codepoint = codepoint_part.parse::<u32>().ok()?;

    Some(TerminalKey::new(
        kitty_codepoint_to_keycode(codepoint)?,
        modifiers,
    ))
}

fn parse_legacy_key_sequence(data: &str) -> Option<TerminalKey> {
    // A single character (possibly Alt-prefixed) also covers kitty send_text
    // bindings. CR is Enter; LF stays Ctrl+J so plain shells receive LF.
    let (text, mut modifiers) = match data.strip_prefix('\x1b') {
        Some(rest) if !rest.is_empty() => (rest, KeyModifiers::ALT),
        _ => (data, KeyModifiers::empty()),
    };
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return parse_special_key(data);
    }
    let code = match ch {
        '\r' => KeyCode::Enter,
        '\t' => KeyCode::Tab,
        '\x1b' => KeyCode::Esc,
        '\x7f' => KeyCode::Backspace,
        '\0'..='\x1f' => {
            modifiers |= KeyModifiers::CONTROL;
            KeyCode::Char(match ch {
                '\0' => ' ',
                '\x01'..='\x1a' => (ch as u8 + b'a' - 1) as char,
                _ => (ch as u8 + b'@') as char,
            })
        }
        _ => {
            modifiers.set(KeyModifiers::SHIFT, ch.is_ascii_uppercase());
            KeyCode::Char(ch)
        }
    };
    Some(TerminalKey::new(code, modifiers))
}

fn parse_special_key(data: &str) -> Option<TerminalKey> {
    let mut modifiers = KeyModifiers::empty();
    let mut kind = KeyEventKind::Press;
    let code = match data.as_bytes() {
        // Application keypad (SS3).
        b"\x1bOn" => KeyCode::Char('.'),
        b"\x1bOl" => KeyCode::Char(','),
        b"\x1bOm" => KeyCode::Char('-'),
        b"\x1bOk" => KeyCode::Char('+'),
        b"\x1bOj" => KeyCode::Char('*'),
        b"\x1bOo" => KeyCode::Char('/'),
        b"\x1bOM" => KeyCode::Enter,
        [0x1b, b'O', digit @ b'p'..=b'y'] => KeyCode::Char((b'0' + (digit - b'p')) as char),
        // Bare CSI R is a cursor report, not F3. Kitty sends CSI 13~.
        b"\x1b[R" => return None,
        b"\x1b[Z" => {
            modifiers = KeyModifiers::SHIFT;
            KeyCode::BackTab
        }
        [0x1b, b'O' | b'[', letter] => letter_key(*letter)?,
        b"\x1b[1~" | b"\x1b[7~" => KeyCode::Home,
        b"\x1b[4~" | b"\x1b[8~" => KeyCode::End,
        [0x1b, b'[', params @ .., b'~'] => {
            let params = std::str::from_utf8(params).ok()?;
            let number = if let Some((number, field)) = params.split_once(';') {
                (modifiers, kind) = parse_modifiers(field)?;
                number
            } else {
                params
            };
            match number {
                "2" => KeyCode::Insert,
                "3" => KeyCode::Delete,
                "5" => KeyCode::PageUp,
                "6" => KeyCode::PageDown,
                "11" => KeyCode::F(1),
                "12" => KeyCode::F(2),
                "13" => KeyCode::F(3),
                "14" => KeyCode::F(4),
                "15" => KeyCode::F(5),
                "17" => KeyCode::F(6),
                "18" => KeyCode::F(7),
                "19" => KeyCode::F(8),
                "20" => KeyCode::F(9),
                "21" => KeyCode::F(10),
                "23" => KeyCode::F(11),
                "24" => KeyCode::F(12),
                _ => return None,
            }
        }
        [0x1b, b'[', b'1', b';', field @ .., letter] => {
            (modifiers, kind) = parse_modifiers(std::str::from_utf8(field).ok()?)?;
            letter_key(*letter)?
        }
        _ => return None,
    };
    Some(TerminalKey::new(code, modifiers).with_kind(kind))
}

fn letter_key(letter: u8) -> Option<KeyCode> {
    Some(match letter {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        b'P' => KeyCode::F(1),
        b'Q' => KeyCode::F(2),
        b'R' => KeyCode::F(3),
        b'S' => KeyCode::F(4),
        _ => return None,
    })
}

fn parse_modifiers(input: &str) -> Option<(KeyModifiers, KeyEventKind)> {
    let (modifier, event) = input.split_once(':').unwrap_or((input, "1"));
    let kind = match event {
        "1" => KeyEventKind::Press,
        "2" => KeyEventKind::Repeat,
        "3" => KeyEventKind::Release,
        _ => return None,
    };
    Some((parse_modifier_mask(modifier)?, kind))
}

fn kitty_codepoint_to_keycode(codepoint: u32) -> Option<KeyCode> {
    match codepoint {
        8 | 127 => Some(KeyCode::Backspace),
        9 => Some(KeyCode::Tab),
        13 | 57414 => Some(KeyCode::Enter),
        27 => Some(KeyCode::Esc),
        57358 => Some(KeyCode::CapsLock),
        57359 => Some(KeyCode::ScrollLock),
        57360 => Some(KeyCode::NumLock),
        57361 => Some(KeyCode::PrintScreen),
        57362 => Some(KeyCode::Pause),
        57363 => Some(KeyCode::Menu),
        57364..=57398 => Some(KeyCode::F((codepoint - 57364 + 1) as u8)),
        57399..=57408 => char::from_digit(codepoint - 57399, 10).map(KeyCode::Char),
        57409 => Some(KeyCode::Char('.')),
        57410 => Some(KeyCode::Char('/')),
        57411 => Some(KeyCode::Char('*')),
        57412 => Some(KeyCode::Char('-')),
        57413 => Some(KeyCode::Char('+')),
        57415 => Some(KeyCode::Char('=')),
        57416 => Some(KeyCode::Char(',')),
        57417 => Some(KeyCode::Left),
        57418 => Some(KeyCode::Right),
        57419 => Some(KeyCode::Up),
        57420 => Some(KeyCode::Down),
        57421 => Some(KeyCode::PageUp),
        57422 => Some(KeyCode::PageDown),
        57423 => Some(KeyCode::Home),
        57424 => Some(KeyCode::End),
        57425 => Some(KeyCode::Insert),
        57426 => Some(KeyCode::Delete),
        57427 => Some(KeyCode::KeypadBegin),
        57428 => Some(KeyCode::Media(MediaKeyCode::Play)),
        57429 => Some(KeyCode::Media(MediaKeyCode::Pause)),
        57430 => Some(KeyCode::Media(MediaKeyCode::PlayPause)),
        57431 => Some(KeyCode::Media(MediaKeyCode::Reverse)),
        57432 => Some(KeyCode::Media(MediaKeyCode::Stop)),
        57433 => Some(KeyCode::Media(MediaKeyCode::FastForward)),
        57434 => Some(KeyCode::Media(MediaKeyCode::Rewind)),
        57435 => Some(KeyCode::Media(MediaKeyCode::TrackNext)),
        57436 => Some(KeyCode::Media(MediaKeyCode::TrackPrevious)),
        57437 => Some(KeyCode::Media(MediaKeyCode::Record)),
        57438 => Some(KeyCode::Media(MediaKeyCode::LowerVolume)),
        57439 => Some(KeyCode::Media(MediaKeyCode::RaiseVolume)),
        57440 => Some(KeyCode::Media(MediaKeyCode::MuteVolume)),
        57441 => Some(KeyCode::Modifier(ModifierKeyCode::LeftShift)),
        57442 => Some(KeyCode::Modifier(ModifierKeyCode::LeftControl)),
        57443 => Some(KeyCode::Modifier(ModifierKeyCode::LeftAlt)),
        57444 => Some(KeyCode::Modifier(ModifierKeyCode::LeftSuper)),
        57445 => Some(KeyCode::Modifier(ModifierKeyCode::LeftHyper)),
        57446 => Some(KeyCode::Modifier(ModifierKeyCode::LeftMeta)),
        57447 => Some(KeyCode::Modifier(ModifierKeyCode::RightShift)),
        57448 => Some(KeyCode::Modifier(ModifierKeyCode::RightControl)),
        57449 => Some(KeyCode::Modifier(ModifierKeyCode::RightAlt)),
        57450 => Some(KeyCode::Modifier(ModifierKeyCode::RightSuper)),
        57451 => Some(KeyCode::Modifier(ModifierKeyCode::RightHyper)),
        57452 => Some(KeyCode::Modifier(ModifierKeyCode::RightMeta)),
        57453 => Some(KeyCode::Modifier(ModifierKeyCode::IsoLevel3Shift)),
        57454 => Some(KeyCode::Modifier(ModifierKeyCode::IsoLevel5Shift)),
        value => char::from_u32(value).map(KeyCode::Char),
    }
}

fn parse_modifier_mask(field: &str) -> Option<KeyModifiers> {
    // Kitty numbers the mask from 1, swaps Alt and Ctrl relative to
    // crossterm and includes two lock bits we don't forward.
    let bits = field.parse::<u8>().ok()?.checked_sub(1)?;
    let mut modifiers = KeyModifiers::empty();
    modifiers.set(KeyModifiers::SHIFT, bits & 1 != 0);
    modifiers.set(KeyModifiers::ALT, bits & 2 != 0);
    modifiers.set(KeyModifiers::CONTROL, bits & 4 != 0);
    modifiers.set(KeyModifiers::SUPER, bits & 8 != 0);
    modifiers.set(KeyModifiers::HYPER, bits & 16 != 0);
    modifiers.set(KeyModifiers::META, bits & 32 != 0);
    Some(modifiers)
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;

    fn assert_terminal_key_eq(
        actual: TerminalKey,
        code: KeyCode,
        modifiers: KeyModifiers,
        kind: crossterm::event::KeyEventKind,
        shifted_codepoint: Option<u32>,
    ) {
        assert_eq!(actual.code, code);
        assert_eq!(actual.modifiers, modifiers);
        assert_eq!(actual.kind, kind);
        assert_eq!(actual.shifted_codepoint, shifted_codepoint);
    }

    #[test]
    fn parse_legacy_f_keys() {
        let cases = [
            ("\x1bOP", KeyCode::F(1)),
            ("\x1b[11~", KeyCode::F(1)),
            ("\x1bOQ", KeyCode::F(2)),
            ("\x1b[12~", KeyCode::F(2)),
            ("\x1bOR", KeyCode::F(3)),
            ("\x1b[13~", KeyCode::F(3)),
            ("\x1bOS", KeyCode::F(4)),
            ("\x1b[14~", KeyCode::F(4)),
        ];

        for (sequence, code) in cases {
            assert_terminal_key_eq(
                parse_terminal_key_sequence(sequence).expect("f key should parse"),
                code,
                KeyModifiers::empty(),
                crossterm::event::KeyEventKind::Press,
                None,
            );
        }

        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[15~").expect("f5 should parse"),
            KeyCode::F(5),
            KeyModifiers::empty(),
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_eq!(parse_terminal_key_sequence("\x1b[10~"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[16~"), None);
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[1~").expect("home should parse"),
            KeyCode::Home,
            KeyModifiers::empty(),
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[4~").expect("end should parse"),
            KeyCode::End,
            KeyModifiers::empty(),
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[5~").expect("pageup should parse"),
            KeyCode::PageUp,
            KeyModifiers::empty(),
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[6~").expect("pagedown should parse"),
            KeyCode::PageDown,
            KeyModifiers::empty(),
            crossterm::event::KeyEventKind::Press,
            None,
        );
    }

    #[test]
    fn parse_legacy_application_keypad_sequences() {
        let cases = [
            ("\x1bOp", KeyCode::Char('0')),
            ("\x1bOq", KeyCode::Char('1')),
            ("\x1bOr", KeyCode::Char('2')),
            ("\x1bOs", KeyCode::Char('3')),
            ("\x1bOt", KeyCode::Char('4')),
            ("\x1bOu", KeyCode::Char('5')),
            ("\x1bOv", KeyCode::Char('6')),
            ("\x1bOw", KeyCode::Char('7')),
            ("\x1bOx", KeyCode::Char('8')),
            ("\x1bOy", KeyCode::Char('9')),
            ("\x1bOn", KeyCode::Char('.')),
            ("\x1bOl", KeyCode::Char(',')),
            ("\x1bOm", KeyCode::Char('-')),
            ("\x1bOk", KeyCode::Char('+')),
            ("\x1bOj", KeyCode::Char('*')),
            ("\x1bOo", KeyCode::Char('/')),
            ("\x1bOM", KeyCode::Enter),
        ];

        for (sequence, code) in cases {
            assert_terminal_key_eq(
                parse_terminal_key_sequence(sequence).expect("keypad sequence should parse"),
                code,
                KeyModifiers::empty(),
                crossterm::event::KeyEventKind::Press,
                None,
            );
        }
    }

    #[test]
    fn parse_legacy_alt_shift_letter_preserves_shift() {
        let key = parse_terminal_key_sequence("\x1bA").expect("alt-shift letter should parse");
        assert_terminal_key_eq(
            key.clone(),
            KeyCode::Char('A'),
            KeyModifiers::ALT | KeyModifiers::SHIFT,
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_eq!(crate::pane::test_encode_key_for_app(b"", key), b"\x1bA");
    }

    #[test]
    fn parse_legacy_alt_control_letter_composes_modifiers() {
        let key = parse_terminal_key_sequence("\x1b\x06")
            .expect("ctrl-alt-f legacy sequence should parse");
        assert_terminal_key_eq(
            key.clone(),
            KeyCode::Char('f'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_eq!(crate::pane::test_encode_key_for_app(b"", key), b"\x1b\x06");
    }

    #[test]
    fn parse_modified_f_keys() {
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[1;2P").expect("shift+f1 should parse"),
            KeyCode::F(1),
            KeyModifiers::SHIFT,
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[1;3S").expect("alt+f4 should parse"),
            KeyCode::F(4),
            KeyModifiers::ALT,
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[1;4S").expect("shift+alt+f4 should parse"),
            KeyCode::F(4),
            KeyModifiers::SHIFT | KeyModifiers::ALT,
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_terminal_key_eq(
            parse_terminal_key_sequence("\x1b[15;2~").expect("shift+f5 should parse"),
            KeyCode::F(5),
            KeyModifiers::SHIFT,
            crossterm::event::KeyEventKind::Press,
            None,
        );
    }

    #[test]
    fn parse_parameterized_csi_tilde_f1_through_f4() {
        // foot and some rxvt-style hosts emit F1-F4 as `CSI <code>;<mods>~`
        // (for example F3 as `\x1b[13;1:1~`), reusing the same code table as the
        // unmodified `\x1b[11~`..`\x1b[14~` forms.
        let cases = [
            ("\x1b[11;2~", KeyCode::F(1), KeyModifiers::SHIFT),
            ("\x1b[12;1~", KeyCode::F(2), KeyModifiers::empty()),
            ("\x1b[13;1:1~", KeyCode::F(3), KeyModifiers::empty()),
            ("\x1b[13;2~", KeyCode::F(3), KeyModifiers::SHIFT),
            ("\x1b[14;3~", KeyCode::F(4), KeyModifiers::ALT),
        ];

        for (sequence, code, modifiers) in cases {
            let parsed = parse_terminal_key_sequence(sequence).unwrap();
            assert_terminal_key_eq(
                parsed,
                code,
                modifiers,
                crossterm::event::KeyEventKind::Press,
                None,
            );
        }
    }

    #[test]
    fn parse_kitty_sequence_preserves_shifted_symbol_pair() {
        let key = parse_terminal_key_sequence("\x1b[49:33;2:1u").unwrap();
        assert_eq!(key.code, KeyCode::Char('1'));
        assert_eq!(key.modifiers, KeyModifiers::SHIFT);
        assert_eq!(key.kind, crossterm::event::KeyEventKind::Press);
        assert_eq!(key.shifted_codepoint, Some('!' as u32));
    }

    #[test]
    fn parse_kitty_sequence_preserves_shifted_letter_pair_and_release() {
        let key = parse_terminal_key_sequence("\x1b[108:76;2:3u").unwrap();
        assert_eq!(key.code, KeyCode::Char('l'));
        assert_eq!(key.modifiers, KeyModifiers::SHIFT);
        assert_eq!(key.kind, crossterm::event::KeyEventKind::Release);
        assert_eq!(key.shifted_codepoint, Some('L' as u32));
    }

    #[test]
    fn parse_kitty_sequence_recovers_omitted_shift_modifier() {
        for (sequence, kind) in [
            ("\x1b[114:82;1u", crossterm::event::KeyEventKind::Press),
            ("\x1b[114:82;1:2u", crossterm::event::KeyEventKind::Repeat),
            ("\x1b[114:82;1:3u", crossterm::event::KeyEventKind::Release),
        ] {
            let key = parse_terminal_key_sequence(sequence).unwrap();
            assert_eq!(key.code, KeyCode::Char('r'));
            assert_eq!(key.modifiers, KeyModifiers::SHIFT);
            assert_eq!(key.kind, kind);
            assert_eq!(key.shifted_codepoint, Some('R' as u32));
        }
    }

    #[test]
    fn parse_kitty_sequence_does_not_infer_shift_without_distinct_shifted_alternate() {
        for sequence in ["\x1b[114;1u", "\x1b[114:114;1u", "\x1b[114::113;1u"] {
            let key = parse_terminal_key_sequence(sequence).unwrap();
            assert_eq!(key.code, KeyCode::Char('r'));
            assert_eq!(key.modifiers, KeyModifiers::empty());
        }
    }

    #[test]
    fn parse_kitty_sequence_preserves_non_us_shift_pairs() {
        for (sequence, base, shifted) in [
            ("\x1b[50:34;2:1u", '2', '"'),
            ("\x1b[38:49;2:1u", '&', '1'),
            ("\x1b[305:73;2:1u", 'ı', 'I'),
            ("\x1b[287:286;2:1u", 'ğ', 'Ğ'),
        ] {
            let key = parse_terminal_key_sequence(sequence).unwrap();
            assert_eq!(key.code, KeyCode::Char(base));
            assert_eq!(key.modifiers, KeyModifiers::SHIFT);
            assert_eq!(key.kind, crossterm::event::KeyEventKind::Press);
            assert_eq!(key.shifted_codepoint, Some(shifted as u32));
        }
    }

    #[test]
    fn parse_kitty_sequence_with_associated_emoji_text() {
        let key = parse_terminal_key_sequence("\x1b[128512;1;128512u").unwrap();
        assert_terminal_key_eq(
            key.clone(),
            KeyCode::Char('😀'),
            KeyModifiers::empty(),
            crossterm::event::KeyEventKind::Press,
            None,
        );
        assert_eq!(key.generated_text.as_deref(), Some("😀"));
    }

    #[test]
    fn parse_kitty_sequence_with_multicodepoint_ime_text() {
        let key = parse_terminal_key_sequence("\x1b[32;;20320:22909u").unwrap();

        assert_eq!(key.code, KeyCode::Char(' '));
        assert_eq!(key.modifiers, KeyModifiers::empty());
        assert_eq!(key.kind, crossterm::event::KeyEventKind::Press);
        assert_eq!(key.generated_text.as_deref(), Some("你好"));
    }

    #[test]
    fn parse_ctrl_chords_on_non_latin_layouts_as_their_base_layout_key() {
        // Lab capture, kitty on a Russian layout: Ctrl+\u{441} is the C key.
        for (sequence, code, modifiers) in [
            (
                "\x1b[1089::99;5u",
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
            ),
            // Ctrl+Shift keeps the layout character, as Ghostty sends it.
            (
                "\x1b[1089:1057:99;6u",
                KeyCode::Char('\u{441}'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            // Shift implied only by the shifted alternate.
            (
                "\x1b[1089:1057:99;5u",
                KeyCode::Char('\u{441}'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            (
                "\x1b[1089::99;5:3u",
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
            ),
            // Without Ctrl it is text on that layout; without a base key
            // nothing is known about the physical key.
            (
                "\x1b[1089::99u",
                KeyCode::Char('\u{441}'),
                KeyModifiers::empty(),
            ),
            (
                "\x1b[1089;5u",
                KeyCode::Char('\u{441}'),
                KeyModifiers::CONTROL,
            ),
        ] {
            let key = parse_terminal_key_sequence(sequence).expect(sequence);
            assert_eq!((key.code, key.modifiers), (code, modifiers), "{sequence:?}");
        }
    }

    #[test]
    fn parse_ctrl_chords_on_every_non_latin_script_as_their_base_layout_key() {
        // Greek, Cyrillic, Hebrew, Arabic, Thai, Georgian, Hangul, Cherokee
        // (and its lowercase supplement), Canadian Syllabics, Mongolian.
        for codepoint in [
            945, 1092, 1513, 1588, 3615, 4304, 12609, 5024, 0xAB70, 5121, 6176,
        ] {
            for (event, kind) in [
                ("", crossterm::event::KeyEventKind::Press),
                (":2", crossterm::event::KeyEventKind::Repeat),
                (":3", crossterm::event::KeyEventKind::Release),
            ] {
                let sequence = format!("\x1b[{codepoint}::97;5{event}u");
                let key = parse_terminal_key_sequence(&sequence).unwrap();
                assert_terminal_key_eq(key, KeyCode::Char('a'), KeyModifiers::CONTROL, kind, None);
            }
        }
    }

    /// Without a base-layout field nothing can be rewritten, so stripping it
    /// gives the report as the layout key.
    fn without_base_layout_field(sequence: &str) -> String {
        let (key_part, rest) = sequence.split_once(';').unwrap_or((sequence, ""));
        let mut fields = key_part.splitn(3, ':');
        let codepoint = fields.next().unwrap_or_default();
        let stripped = match fields.next() {
            Some(shifted) if !shifted.is_empty() => format!("{codepoint}:{shifted}"),
            _ => codepoint.to_string(),
        };
        if rest.is_empty() {
            stripped
        } else {
            format!("{stripped};{rest}")
        }
    }

    const LAYOUT_KEY_CHORDS: &[&str] = &[
        // German \u{f6} on `;`, French \u{e9} on `2`, Turkish \u{131} on `i`,
        // Nordic \u{e5} on `[`: Ctrl, Alt, Super, Ctrl+Shift, press and release.
        "\x1b[246::59;5u",
        "\x1b[246::59;5:3u",
        "\x1b[246:214:59;6u",
        "\x1b[233::50;5u",
        "\x1b[233::50;3u",
        "\x1b[305::105;5u",
        "\x1b[305:73:105;6u",
        "\x1b[229::91;5u",
        "\x1b[229::91;9u",
        "\x1b[229:197:91;6:3u",
        // Textless AltGr (Ctrl+Alt), Latin and non-Latin.
        "\x1b[281::101;7u",
        "\x1b[281::101;7:3u",
        "\x1b[1094::119;7u",
        // Non-Latin chords other than Ctrl alone: plain, Shift, Ctrl+Shift,
        // Alt, Super, Ctrl+Super. Ghostty sends the layout character for them.
        "\x1b[1094::119;1u",
        "\x1b[1094:1062:119;2u",
        "\x1b[1093:1061:91;6u",
        "\x1b[1094:1062:119;6:3u",
        "\x1b[1094::119;3u",
        "\x1b[1094::119;9u",
        "\x1b[1094::119;13u",
        // A chord that generated text is typing.
        "\x1b[1094::119;5;1094u",
        // Keys Ghostty sends no control byte for: Russian \u{448} on `i`,
        // \u{44c} on `m`, \u{445} on `[`, \u{436} on `;`.
        "\x1b[1096::105;5u",
        "\x1b[1100::109;5u",
        "\x1b[1093::91;5u",
        "\x1b[1078::59;5u",
        // Non-ASCII layout characters reported with Alt.
        "\x1b[248::111;3u",
        "\x1b[8721::119;3u",
        "\x1b[8721::119;3:3u",
    ];

    #[test]
    fn parse_chords_other_than_non_latin_ctrl_keep_layout_key() {
        for sequence in LAYOUT_KEY_CHORDS {
            let stripped = without_base_layout_field(sequence);
            assert_ne!(*sequence, stripped);
            let key = parse_terminal_key_sequence(sequence).unwrap();
            let layout_key = parse_terminal_key_sequence(&stripped).unwrap();
            assert_eq!(key, layout_key, "{sequence:?}");
            for pane_mode in [&b""[..], b"\x1b[>1u", b"\x1b[>5u", b"\x1b[>31u"] {
                assert_eq!(
                    crate::pane::test_encode_key_for_app(pane_mode, key.clone()),
                    crate::pane::test_encode_key_for_app(pane_mode, layout_key.clone()),
                    "{sequence:?} {pane_mode:?}"
                );
            }
        }
    }

    #[test]
    fn kitty_control_keys_have_no_associated_text() {
        for (key, control, code) in [
            ("13", "13", KeyCode::Enter),
            ("127::8", "8", KeyCode::Backspace),
            ("27", "27", KeyCode::Esc),
            ("9", "9", KeyCode::Tab),
        ] {
            let release = parse_terminal_key_sequence(&format!("\x1b[{key};1:3u")).unwrap();
            assert_eq!(release.code, code);
            assert_eq!(release.kind, KeyEventKind::Release);
            assert_eq!(
                parse_terminal_key_sequence(&format!("\x1b[{key};1;{control}u")),
                None
            );
        }
    }

    #[test]
    fn reject_malformed_kitty_associated_text() {
        assert_eq!(parse_terminal_key_sequence("\x1b[32;;1114112u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[32;;20320:bad:u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[32;;27u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[32;;133u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[13;1;8u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[127::8;1;13u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[13;1;13:10u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[9;1;27u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[27;1;9u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[9;1;9:97u"), None);
        assert_eq!(parse_terminal_key_sequence("\x1b[27;1;27:27u"), None);
    }

    #[test]
    fn special_key_reports_reject_extra_fields() {
        for sequence in [
            "\x1b[1;1;63233B",
            "\x1b[5;1;63276~",
            "\x1b[1;1;63233;63234B",
        ] {
            assert_eq!(parse_terminal_key_sequence(sequence), None);
        }
    }

    #[test]
    fn legacy_lf_roundtrips_as_lf() {
        let key = parse_terminal_key_sequence("\n").unwrap();
        assert_eq!(crate::pane::test_encode_key_for_app(b"", key), b"\n");
    }

    #[test]
    fn legacy_ctrl_byte_matrix_is_covered() {
        for (byte, expected) in [
            (b'\x01', 'a'),
            (b'\x02', 'b'),
            (b'\x03', 'c'),
            (b'\x1a', 'z'),
        ] {
            let key = parse_terminal_key_sequence(std::str::from_utf8(&[byte]).unwrap()).unwrap();
            assert_terminal_key_eq(
                key,
                KeyCode::Char(expected),
                KeyModifiers::CONTROL,
                crossterm::event::KeyEventKind::Press,
                None,
            );
        }

        for (byte, expected) in [
            (b'\x1c', '\\'),
            (b'\x1d', ']'),
            (b'\x1e', '^'),
            (b'\x1f', '_'),
        ] {
            let key = parse_terminal_key_sequence(std::str::from_utf8(&[byte]).unwrap()).unwrap();
            assert_terminal_key_eq(
                key,
                KeyCode::Char(expected),
                KeyModifiers::CONTROL,
                crossterm::event::KeyEventKind::Press,
                None,
            );
        }
    }

    #[test]
    fn kitty_functional_key_matrix_is_covered() {
        let cases = [
            ("\x1b[57399;1u", KeyCode::Char('0')),
            ("\x1b[57400;1u", KeyCode::Char('1')),
            ("\x1b[57401;1u", KeyCode::Char('2')),
            ("\x1b[57402;1u", KeyCode::Char('3')),
            ("\x1b[57403;1u", KeyCode::Char('4')),
            ("\x1b[57404;1u", KeyCode::Char('5')),
            ("\x1b[57405;1u", KeyCode::Char('6')),
            ("\x1b[57406;1u", KeyCode::Char('7')),
            ("\x1b[57407;1u", KeyCode::Char('8')),
            ("\x1b[57408;1u", KeyCode::Char('9')),
            ("\x1b[57409;1u", KeyCode::Char('.')),
            ("\x1b[57410;1u", KeyCode::Char('/')),
            ("\x1b[57411;1u", KeyCode::Char('*')),
            ("\x1b[57412;1u", KeyCode::Char('-')),
            ("\x1b[57413;1u", KeyCode::Char('+')),
            ("\x1b[57414;1u", KeyCode::Enter),
            ("\x1b[57415;1u", KeyCode::Char('=')),
            ("\x1b[57416;1u", KeyCode::Char(',')),
            ("\x1b[57417;1u", KeyCode::Left),
            ("\x1b[57418;1u", KeyCode::Right),
            ("\x1b[57419;1u", KeyCode::Up),
            ("\x1b[57420;1u", KeyCode::Down),
            ("\x1b[57421;1u", KeyCode::PageUp),
            ("\x1b[57422;1u", KeyCode::PageDown),
            ("\x1b[57423;1u", KeyCode::Home),
            ("\x1b[57424;1u", KeyCode::End),
            ("\x1b[57425;1u", KeyCode::Insert),
            ("\x1b[57426;1u", KeyCode::Delete),
        ];

        for (sequence, code) in cases {
            let parsed = parse_terminal_key_sequence(sequence).unwrap();
            assert_terminal_key_eq(
                parsed,
                code,
                KeyModifiers::empty(),
                crossterm::event::KeyEventKind::Press,
                None,
            );
        }
    }

    #[test]
    fn kitty_f1_through_f12_codepoints_are_recognized() {
        let cases = [
            ("\x1b[57364;1u", KeyCode::F(1)),
            ("\x1b[57365;1u", KeyCode::F(2)),
            ("\x1b[57366;1u", KeyCode::F(3)),
            ("\x1b[57367;1u", KeyCode::F(4)),
            ("\x1b[57368;1u", KeyCode::F(5)),
            ("\x1b[57375;1u", KeyCode::F(12)),
            ("\x1b[57376;1u", KeyCode::F(13)),
        ];

        for (sequence, code) in cases {
            let parsed = parse_terminal_key_sequence(sequence).unwrap();
            assert_terminal_key_eq(
                parsed,
                code,
                KeyModifiers::empty(),
                crossterm::event::KeyEventKind::Press,
                None,
            );
        }
    }
}
