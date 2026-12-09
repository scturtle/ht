//! Same semantic input and Ghostty encoders as pane input, without a PTY writer.
use super::{view::View, CoreEvent};
use crate::protocol::{ClientMousePosition, ClientPaneInputEvent};
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};

/// A held gesture belongs to its original target, even after that target closes.
/// Its continuation/cleanup must neither error nor be rerouted to a survivor.
pub(super) fn continuation_only(events: &[ClientPaneInputEvent]) -> bool {
    events.iter().all(|event| {
        matches!(
            event,
            ClientPaneInputEvent::Key {
                kind: crate::protocol::ClientKeyKind::Release
                    | crate::protocol::ClientKeyKind::Repeat,
                ..
            } | ClientPaneInputEvent::Mouse {
                kind: crate::protocol::ClientMouseKind::Up(_)
                    | crate::protocol::ClientMouseKind::Drag(_)
                    | crate::protocol::ClientMouseKind::Moved,
                ..
            }
        )
    })
}

pub(super) fn rejection(events: &[ClientPaneInputEvent], reason: &str) -> CoreEvent {
    let action = if events
        .iter()
        .any(|event| matches!(event, ClientPaneInputEvent::Paste(_)))
    {
        "Paste"
    } else {
        "Input"
    };
    CoreEvent::Error {
        message: format!("{action} rejected: {reason}"),
    }
}

pub(super) fn for_target(
    model: &super::model::Model,
    views: &std::collections::HashMap<crate::layout::PaneId, View>,
    address: &str,
    events: &[ClientPaneInputEvent],
) -> std::io::Result<Option<(u32, Vec<u8>)>> {
    let id = model.id(address);
    let view = id.and_then(|id| views.get(&id)).filter(|view| !view.closed);
    let Some(view) = view else {
        if continuation_only(events) {
            return Ok(None);
        }
        return Err(super::model::invalid(if id.is_none() {
            "Core pane not found"
        } else {
            "Core program has finished"
        }));
    };
    let data = encode(view, events);
    Ok((!data.is_empty()).then_some((view.channel, data)))
}

pub(in crate::client) fn encode(view: &View, events: &[ClientPaneInputEvent]) -> Vec<u8> {
    let terminal = &view.terminal;
    let mut output = Vec::new();
    for event in events {
        match event {
            ClientPaneInputEvent::Mouse {
                kind,
                position,
                geometry,
                modifiers,
                lines,
            } => {
                let kind = kind.to_crossterm();
                let modifiers = KeyModifiers::from_bits_truncate(*modifiers);
                let position = match *position {
                    ClientMousePosition::Cell { column, row } => {
                        crate::input::mouse::Position::Cell { column, row }
                    }
                    ClientMousePosition::Pixels { x, y, column, row } => {
                        let exact = terminal.sgr_pixel_mouse_enabled()
                            && geometry.is_some_and(|g| {
                                (g.cols, g.rows) == (view.size.0, view.size.1)
                                    && (g.width_px, g.height_px)
                                        == (
                                            u32::from(view.size.0) * view.size.2,
                                            u32::from(view.size.1) * view.size.3,
                                        )
                                    && x > 0
                                    && y > 0
                                    && x <= g.width_px
                                    && y <= g.height_px
                            });
                        if exact {
                            crate::input::mouse::Position::Pixels { x, y }
                        } else {
                            crate::input::mouse::Position::Cell { column, row }
                        }
                    }
                };
                if matches!(kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown) {
                    match terminal.wheel_routing() {
                        Some(crate::pane::WheelRouting::MouseReport) => {
                            terminal.scroll_reset();
                            if let Some(bytes) =
                                terminal.encode_mouse_wheel(kind, position, modifiers)
                            {
                                output.extend(bytes);
                            }
                        }
                        Some(crate::pane::WheelRouting::AlternateScroll) => {
                            terminal.scroll_reset();
                            let key = if kind == MouseEventKind::ScrollUp {
                                KeyCode::Up
                            } else {
                                KeyCode::Down
                            };
                            output.extend(terminal.encode_terminal_key(
                                crate::input::TerminalKey::new(key, KeyModifiers::empty()),
                            ));
                        }
                        _ => {
                            if kind == MouseEventKind::ScrollUp {
                                terminal.scroll_up(usize::from((*lines).max(1)))
                            } else {
                                terminal.scroll_down(usize::from((*lines).max(1)))
                            }
                        }
                    }
                    continue;
                }
                let bytes = match kind {
                    MouseEventKind::Down(_) | MouseEventKind::Up(_) | MouseEventKind::Drag(_) => {
                        terminal.encode_mouse_button(kind, position, modifiers)
                    }
                    MouseEventKind::Moved => {
                        terminal.encode_mouse_motion(kind, position, modifiers)
                    }
                    _ => terminal.encode_mouse_wheel(kind, position, modifiers),
                };
                if let Some(bytes) = bytes {
                    if kind != MouseEventKind::Moved {
                        terminal.scroll_reset();
                    }
                    output.extend(bytes);
                }
            }
            ClientPaneInputEvent::Key {
                code,
                modifiers,
                kind,
                shifted_codepoint,
                generated_text,
            } => {
                let mut key = crate::input::TerminalKey::new(
                    code.to_crossterm(),
                    KeyModifiers::from_bits_truncate(*modifiers),
                )
                .with_kind(kind.to_crossterm())
                .with_generated_text(generated_text.clone());
                if let Some(shifted) = shifted_codepoint {
                    key = key.with_shifted_codepoint(*shifted);
                }
                if matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
                    && key.modifiers.is_empty()
                    && terminal.plain_page_keys_use_host_scrollback() == Some(true)
                {
                    if key.kind != KeyEventKind::Release {
                        if key.code == KeyCode::PageUp {
                            terminal.scroll_up(usize::from(view.size.1))
                        } else {
                            terminal.scroll_down(usize::from(view.size.1))
                        }
                    }
                } else {
                    // Releases (including focus-loss cleanup) finish earlier
                    // input; they must not pull a copy/scrollback viewport live.
                    // Still encode them for programs that request key releases.
                    if key.kind != KeyEventKind::Release {
                        terminal.scroll_reset();
                    }
                    output.extend(terminal.encode_terminal_key(key));
                }
            }
            ClientPaneInputEvent::TextCommit(text) => {
                terminal.scroll_reset();
                output.extend_from_slice(text.as_bytes());
            }
            ClientPaneInputEvent::Paste(text) => {
                terminal.scroll_reset();
                let bracketed = terminal.bracketed_paste_enabled();
                if bracketed {
                    output.extend_from_slice(b"\x1b[200~");
                }
                output.extend_from_slice(text.as_bytes());
                if bracketed {
                    output.extend_from_slice(b"\x1b[201~");
                }
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::PaneId;
    #[test]
    fn semantic_keys_and_paste_follow_the_programs_negotiated_modes() {
        let view = View::new(80, 24, 1).unwrap();
        let key = |code| {
            ClientPaneInputEvent::from_terminal_key(crate::input::TerminalKey::new(
                code,
                KeyModifiers::empty(),
            ))
            .unwrap()
        };
        assert_eq!(encode(&view, &[key(KeyCode::Up)]), b"\x1b[A");
        view.terminal
            .process_pty_bytes(PaneId::alloc(), b"\x1b[?1h\x1b[?2004h");
        assert_eq!(encode(&view, &[key(KeyCode::Up)]), b"\x1bOA");
        assert_eq!(
            encode(&view, &[ClientPaneInputEvent::Paste("hello".into())]),
            b"\x1b[200~hello\x1b[201~"
        );
    }
    #[test]
    fn semantic_key_preserves_shifted_codepoint_and_associated_text() {
        let view = View::new(80, 24, 1).unwrap();
        view.terminal
            .process_pty_bytes(PaneId::alloc(), b"\x1b[>31u");
        let key = crate::input::parse_terminal_key_sequence("\x1b[55:47;2;47u").unwrap();
        let event = ClientPaneInputEvent::from_terminal_key(key).unwrap();
        assert_eq!(encode(&view, &[event]), b"\x1b[55:47;2;47u");
    }

    #[test]
    fn key_releases_preserve_scrollback_with_and_without_encoded_output() {
        for kitty in [false, true] {
            let mut view = View::new(20, 4, 1).unwrap();
            let id = PaneId::alloc();
            view.process_output(id, "history\r\n".repeat(40).as_bytes());
            if kitty {
                view.process_output(id, b"\x1b[>31u");
            }
            view.terminal.scroll_up(15);
            let before = view.terminal.scroll_metrics().unwrap();
            assert_eq!(before.offset_from_bottom, 15);
            for (code, expected) in [
                (KeyCode::Enter, b"\x1b[13;1:3u".as_slice()),
                (KeyCode::Char('a'), b"\x1b[97;1:3u".as_slice()),
            ] {
                let release = ClientPaneInputEvent::from_terminal_key(
                    crate::input::TerminalKey::new(code, KeyModifiers::empty())
                        .with_kind(KeyEventKind::Release),
                )
                .unwrap();
                let encoded = encode(&view, &[release]);
                assert_eq!(encoded, if kitty { expected } else { b"" });
                assert_eq!(
                    view.terminal.scroll_metrics().unwrap(),
                    before,
                    "{code:?} release changed viewport (kitty={kitty})"
                );
            }
        }
    }

    #[test]
    fn key_presses_and_repeats_still_return_to_live_output() {
        let mut view = View::new(20, 4, 1).unwrap();
        view.process_output(PaneId::alloc(), "history\r\n".repeat(40).as_bytes());
        for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
            view.terminal.scroll_up(15);
            assert_eq!(
                view.terminal.scroll_metrics().unwrap().offset_from_bottom,
                15
            );
            let key = ClientPaneInputEvent::from_terminal_key(
                crate::input::TerminalKey::new(KeyCode::Enter, KeyModifiers::empty())
                    .with_kind(kind),
            )
            .unwrap();
            assert_eq!(encode(&view, &[key]), b"\r");
            assert_eq!(
                view.terminal.scroll_metrics().unwrap().offset_from_bottom,
                0
            );
        }
    }

    #[test]
    fn closed_target_continuations_are_noops_but_new_input_is_not_redirected() {
        use crate::protocol::{ClientKeyKind, ClientMouseButton, ClientMouseKind};
        let mut model = super::super::model::Model::new("cleanup".into());
        let ids = model.add_test_tab(
            "space",
            "tab",
            [
                serde_json::json!({"address":"old"}),
                serde_json::json!({"address":"survivor"}),
            ],
        );
        let (old, survivor) = (ids[0], ids[1]);
        let mut views = std::collections::HashMap::new();
        let live = View::new(80, 24, 22).unwrap();
        live.terminal
            .process_pty_bytes(survivor, b"\x1b[>31u\x1b[?1000h\x1b[?1006h");
        views.insert(survivor, live);
        model.remove(old);
        let key = ClientPaneInputEvent::from_terminal_key(
            crate::input::TerminalKey::new(KeyCode::Enter, KeyModifiers::empty())
                .with_kind(KeyEventKind::Release),
        )
        .unwrap();
        let mouse = ClientPaneInputEvent::Mouse {
            kind: ClientMouseKind::Up(ClientMouseButton::Left),
            position: ClientMousePosition::Cell { column: 1, row: 1 },
            geometry: None,
            modifiers: 0,
            lines: 1,
        };
        assert!(for_target(&model, &views, "old", &[key.clone(), mouse])
            .unwrap()
            .is_none());
        assert_eq!(
            for_target(&model, &views, "survivor", std::slice::from_ref(&key))
                .unwrap()
                .unwrap()
                .0,
            22
        );
        let mut repeat = key.clone();
        if let ClientPaneInputEvent::Key { kind, .. } = &mut repeat {
            *kind = ClientKeyKind::Repeat;
        }
        assert!(for_target(&model, &views, "old", &[repeat])
            .unwrap()
            .is_none());
        let paste = ClientPaneInputEvent::Paste("do-not-replay".into());
        assert!(for_target(&model, &views, "old", std::slice::from_ref(&paste)).is_err());
        assert!(for_target(&model, &views, "old", &[key, paste]).is_err());
        views.get_mut(&survivor).unwrap().closed = true;
        assert!(for_target(
            &model,
            &views,
            "survivor",
            &[ClientPaneInputEvent::TextCommit("new input".into())]
        )
        .is_err());
        assert_eq!(model.focused(), Some(survivor));
    }

    #[test]
    fn terminal_query_responses_are_separate_from_human_input() {
        let view = View::new(80, 24, 1).unwrap();
        let result = view.terminal.process_pty_bytes(PaneId::alloc(), b"\x1b[6n");
        assert!(!result.terminal_responses.is_empty());
        assert!(encode(&view, &[]).is_empty());
    }
}
