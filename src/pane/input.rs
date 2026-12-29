/// Translate the decoded Kitty key into qwertty's input for the pane's
/// live keyboard mode, including the layout text and consumed Shift.
///
/// Hyper and Meta have no qwertty equivalent, so those chords are not
/// forwarded rather than typed as their bare key.
pub(super) fn vt_key_event_from_terminal_key(
    key: &crate::input::TerminalKey,
) -> Option<crate::vt::KeyEvent> {
    use crossterm::event::{KeyCode, KeyModifiers};

    if key
        .modifiers
        .intersects(KeyModifiers::HYPER | KeyModifiers::META)
    {
        return None;
    }
    let mut event = crate::vt::KeyEvent {
        action: match key.kind {
            crossterm::event::KeyEventKind::Press => crate::vt::KeyAction::Press,
            crossterm::event::KeyEventKind::Release => crate::vt::KeyAction::Release,
            crossterm::event::KeyEventKind::Repeat => crate::vt::KeyAction::Repeat,
        },
        mods: vt_mods_from_key_modifiers(key.modifiers),
        ..Default::default()
    };
    match key.code {
        KeyCode::Char(c) => {
            // An uppercase letter's key is its lowercase letter on every layout.
            // Nothing else is inferred: Kitty reports already name the unshifted
            // key (`+` on a German layout stays `+`), and legacy input does not
            // say which key produced punctuation.
            let base = unshifted_letter(c);
            if base != c {
                event.mods.shift = true;
            }
            event.key = vt_key_from_char(base).unwrap_or(crate::vt::Key::Unidentified);
            event.unshifted_codepoint = base as u32;
            let shifted = event.mods.shift;
            let mut utf8 = [0; 4];
            if let Some(text) = key_text(key, base, shifted, &mut utf8) {
                // Text the host reported with Shift held already includes Shift
                // (e.g. Shift+7 = "/" on a German layout, where `base` cannot
                // be recovered from the character alone).
                let reported_shifted_text = key.generated_text.is_some() && text != " ";
                // A non-letter given with Shift and no reported shifted character
                // is the produced character itself ("shift+?" is "?"). Kitty
                // hosts report shifted alternates, so a changed character shows
                // up there.
                let given_shifted_char =
                    key.shifted_codepoint.is_none() && !base.is_alphabetic() && text != " ";
                if shifted
                    && (!text.starts_with(base) || reported_shifted_text || given_shifted_char)
                {
                    event.consumed_mods.shift = true;
                }
                text.clone_into(&mut event.utf8);
            }
        }
        KeyCode::BackTab => {
            // qwertty represents backtab as Tab with Shift rather than a distinct key.
            event.mods.shift = true;
            event.key = crate::vt::Key::Tab;
        }
        code => event.key = vt_key_from_key_code(code)?,
    }
    Some(event)
}

/// Exception table for panes that negotiated no keyboard protocol. qwertty sends
/// these chords as escape sequences that plain shells do not understand; keep
/// the classic key instead. qwertty still encodes the result (so Alt keeps
/// its ESC prefix).
pub(super) fn legacy_shell_key(
    key: &crate::input::TerminalKey,
) -> Option<crate::input::TerminalKey> {
    use crossterm::event::{KeyCode, KeyModifiers};

    let alt = key.modifiers & KeyModifiers::ALT;
    let chord = key.modifiers - KeyModifiers::ALT;
    let classic = match (key.code, chord) {
        (KeyCode::Enter, chord) if !chord.is_empty() => KeyCode::Enter,
        (KeyCode::Char('m'), KeyModifiers::CONTROL) => KeyCode::Enter,
        (KeyCode::Char('i'), KeyModifiers::CONTROL) | (KeyCode::Tab, KeyModifiers::CONTROL) => {
            KeyCode::Tab
        }
        (KeyCode::Char('['), KeyModifiers::CONTROL) => KeyCode::Esc,
        // Plain shells need the control byte for Ctrl+Shift+letter, whether
        // Shift was explicit or already reflected in the uppercase letter.
        (KeyCode::Char(c), chord)
            if chord - KeyModifiers::SHIFT == KeyModifiers::CONTROL
                && c.is_ascii_alphabetic()
                && (chord.contains(KeyModifiers::SHIFT) || c.is_ascii_uppercase()) =>
        {
            match c.to_ascii_lowercase() {
                'i' => KeyCode::Tab,
                'm' => KeyCode::Enter,
                letter => {
                    return Some(
                        crate::input::TerminalKey::new(
                            KeyCode::Char(letter),
                            KeyModifiers::CONTROL | alt,
                        )
                        .with_kind(key.kind),
                    )
                }
            }
        }
        _ => return None,
    };
    Some(crate::input::TerminalKey::new(classic, alt).with_kind(key.kind))
}

/// Text the key produced on the user's layout, before Ctrl/Alt transformations.
fn key_text<'a>(
    key: &'a crate::input::TerminalKey,
    base: char,
    shifted: bool,
    utf8: &'a mut [u8; 4],
) -> Option<&'a str> {
    if let Some(text) = key
        .generated_text
        .as_ref()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
    {
        return Some(text);
    }
    // Without a reported shifted character, only a letter's Shift is known.
    let produced = match key.shifted_codepoint.and_then(char::from_u32) {
        Some(shifted_char) if shifted => shifted_char,
        _ if shifted => shifted_letter(base),
        _ => base,
    };
    (!produced.is_control()).then(|| &*produced.encode_utf8(utf8))
}

fn shifted_letter(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(upper), None) if c.is_lowercase() => upper,
        _ => c,
    }
}

fn unshifted_letter(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(lower), None) if c.is_uppercase() => lower,
        _ => c,
    }
}

fn vt_mods_from_key_modifiers(modifiers: crossterm::event::KeyModifiers) -> crate::vt::Mods {
    use crossterm::event::KeyModifiers;
    crate::vt::Mods {
        shift: modifiers.contains(KeyModifiers::SHIFT),
        ctrl: modifiers.contains(KeyModifiers::CONTROL),
        alt: modifiers.contains(KeyModifiers::ALT),
        super_: modifiers.contains(KeyModifiers::SUPER),
        ..Default::default()
    }
}

pub(super) fn vt_mouse_options_for_terminal(
    terminal: &crate::vt::Terminal,
    position: crate::input::mouse::Position,
) -> Option<(crate::vt::mouse_encode::Options, crate::vt::MousePosition)> {
    let cols = terminal.cols();
    let rows = terminal.rows();
    if cols == 0 || rows == 0 {
        return None;
    }
    if !terminal.mode_get(crate::vt::Mode::MouseFormatSgrPixels) {
        return Some((
            terminal.mouse_options(crate::vt::cell_mouse_size(cols, rows)),
            crate::vt::MousePosition {
                x: position.column.into(),
                y: position.row.into(),
            },
        ));
    }

    // An in-flight gesture may outlive a resize or mode switch. Check the
    // geometry under the same lock used to configure the encoder.
    let width = terminal.width_px();
    let height = terminal.height_px();
    let (x, y) = match position.pixels {
        Some(p) if p.matches(cols, rows, width, height) => (p.x, p.y),
        _ => (
            cell_center_px(u32::from(position.column), u32::from(cols), width)?,
            cell_center_px(u32::from(position.row), u32::from(rows), height)?,
        ),
    };
    let mut options = terminal.mouse_options(crate::vt::MouseSize {
        screen_width: width.into(),
        screen_height: height.into(),
        cell_width: (width / u32::from(cols)).into(),
        cell_height: (height / u32::from(rows)).into(),
        padding: Default::default(),
    });
    options.format = crate::vt::mouse_encode::MouseFormat::SgrPixels;
    Some((
        options,
        crate::vt::MousePosition {
            x: x as f32,
            y: y as f32,
        },
    ))
}

fn cell_center_px(index: u32, count: u32, extent: u32) -> Option<u32> {
    if count == 0 || extent == 0 || index >= count {
        return None;
    }
    let start = u64::from(index) * u64::from(extent) / u64::from(count);
    let end = u64::from(index + 1) * u64::from(extent) / u64::from(count);
    u32::try_from(start + end.saturating_sub(start) / 2).ok()
}

pub(super) fn vt_mouse_event(
    kind: crossterm::event::MouseEventKind,
    modifiers: crossterm::event::KeyModifiers,
    pos: crate::vt::MousePosition,
) -> crate::vt::MouseEvent {
    use crate::vt;
    use crossterm::event::{MouseButton, MouseEventKind::*};

    let button = |button| match button {
        MouseButton::Left => vt::MouseButton::Left,
        MouseButton::Middle => vt::MouseButton::Middle,
        MouseButton::Right => vt::MouseButton::Right,
    };
    let (action, button) = match kind {
        Down(b) => (vt::MouseAction::Press, Some(button(b))),
        Up(b) => (vt::MouseAction::Release, Some(button(b))),
        Drag(b) => (vt::MouseAction::Motion, Some(button(b))),
        Moved => (vt::MouseAction::Motion, None),
        ScrollUp => (vt::MouseAction::Press, Some(vt::MouseButton::Four)),
        ScrollDown => (vt::MouseAction::Press, Some(vt::MouseButton::Five)),
        ScrollLeft => (vt::MouseAction::Press, Some(vt::MouseButton::Six)),
        ScrollRight => (vt::MouseAction::Press, Some(vt::MouseButton::Seven)),
    };
    vt::MouseEvent {
        action,
        button,
        mods: vt_mods_from_key_modifiers(modifiers),
        pos,
    }
}

/// Physical key for a non-character key code. Keys qwertty has no name for
/// (some media keys, Hyper/Meta, ISO level shifts) return None; the Ghostty app
/// cannot send them either.
fn vt_key_from_key_code(code: crossterm::event::KeyCode) -> Option<crate::vt::Key> {
    use crate::vt::Key;
    use crossterm::event::{KeyCode, MediaKeyCode, ModifierKeyCode};

    match code {
        KeyCode::Backspace => Some(Key::Backspace),
        KeyCode::Enter => Some(Key::Enter),
        KeyCode::Left => Some(Key::ArrowLeft),
        KeyCode::Right => Some(Key::ArrowRight),
        KeyCode::Up => Some(Key::ArrowUp),
        KeyCode::Down => Some(Key::ArrowDown),
        KeyCode::Home => Some(Key::Home),
        KeyCode::End => Some(Key::End),
        KeyCode::PageUp => Some(Key::PageUp),
        KeyCode::PageDown => Some(Key::PageDown),
        KeyCode::Tab | KeyCode::BackTab => Some(Key::Tab),
        KeyCode::Delete => Some(Key::Delete),
        KeyCode::Insert => Some(Key::Insert),
        KeyCode::Esc => Some(Key::Escape),
        KeyCode::F(n @ 1..=25) => Some(
            [
                Key::F1,
                Key::F2,
                Key::F3,
                Key::F4,
                Key::F5,
                Key::F6,
                Key::F7,
                Key::F8,
                Key::F9,
                Key::F10,
                Key::F11,
                Key::F12,
                Key::F13,
                Key::F14,
                Key::F15,
                Key::F16,
                Key::F17,
                Key::F18,
                Key::F19,
                Key::F20,
                Key::F21,
                Key::F22,
                Key::F23,
                Key::F24,
                Key::F25,
            ][usize::from(n - 1)],
        ),
        KeyCode::CapsLock => Some(Key::CapsLock),
        KeyCode::ScrollLock => Some(Key::ScrollLock),
        KeyCode::NumLock => Some(Key::NumLock),
        KeyCode::PrintScreen => Some(Key::PrintScreen),
        KeyCode::Pause => Some(Key::Pause),
        KeyCode::Menu => Some(Key::ContextMenu),
        KeyCode::KeypadBegin => Some(Key::NumpadBegin),
        KeyCode::Media(MediaKeyCode::PlayPause) => Some(Key::MediaPlayPause),
        KeyCode::Media(MediaKeyCode::Stop) => Some(Key::MediaStop),
        KeyCode::Media(MediaKeyCode::TrackNext) => Some(Key::MediaTrackNext),
        KeyCode::Media(MediaKeyCode::TrackPrevious) => Some(Key::MediaTrackPrevious),
        KeyCode::Media(MediaKeyCode::LowerVolume) => Some(Key::AudioVolumeDown),
        KeyCode::Media(MediaKeyCode::RaiseVolume) => Some(Key::AudioVolumeUp),
        KeyCode::Media(MediaKeyCode::MuteVolume) => Some(Key::AudioVolumeMute),
        KeyCode::Modifier(ModifierKeyCode::LeftShift) => Some(Key::ShiftLeft),
        KeyCode::Modifier(ModifierKeyCode::RightShift) => Some(Key::ShiftRight),
        KeyCode::Modifier(ModifierKeyCode::LeftControl) => Some(Key::ControlLeft),
        KeyCode::Modifier(ModifierKeyCode::RightControl) => Some(Key::ControlRight),
        KeyCode::Modifier(ModifierKeyCode::LeftAlt) => Some(Key::AltLeft),
        KeyCode::Modifier(ModifierKeyCode::RightAlt) => Some(Key::AltRight),
        KeyCode::Modifier(ModifierKeyCode::LeftSuper) => Some(Key::MetaLeft),
        KeyCode::Modifier(ModifierKeyCode::RightSuper) => Some(Key::MetaRight),
        _ => None,
    }
}

fn vt_key_from_char(base: char) -> Option<crate::vt::Key> {
    if !base.is_ascii() {
        return None;
    }
    crate::vt::Key::from_ascii(base as u8)
}
