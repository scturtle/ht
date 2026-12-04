use super::*;

fn agents() -> ClientShellSnapshot {
    let mut projected = snapshot();
    for (id, status, sequence) in [
        ("pane_1", AgentStatus::Working, 30),
        ("pane_2", AgentStatus::Working, 20),
        ("pane_3", AgentStatus::Blocked, 10),
    ] {
        if id != "pane_1" {
            let mut pane = projected.panes[0].clone();
            pane.pane_id = id.into();
            projected.panes.push(pane);
        }
        projected.agents.push(ClientShellAgent {
            pane_id: id.into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            name: None,
            display_agent: None,
            agent: Some("pi".into()),
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: status,
            state_change_seq: sequence,
            state_labels: Vec::new(),
            tokens: Vec::new(),
            focused: false,
        });
    }
    projected
}

#[test]
fn only_mobile_prefix_w_opens_the_workspace_switcher() {
    for width in [106, 44] {
        let mut projected = agents();
        projected.agent_view_label = Some("review".into());
        projected.agent_order = vec!["pane_1".into()];
        let mut state = state_with_snapshot(projected);
        state.set_pane_surface(surface());
        state.compose(width, 40).expect("terminal");
        let open = state.handle_input_bytes(b"\x01w");
        assert!(open.actions.is_empty() && open.requests.is_empty());
        if width == 106 {
            assert_eq!(state.mode, ClientShellMode::Terminal);
            assert!(state.overlay.is_none());
            state.handle_input_bytes(b"\x01g");
            let frame = state.compose(width, 40).expect("workspace navigator");
            assert!(frame_rows(&frame)
                .iter()
                .any(|row| row.contains("Workspace navigator")));
            assert!(state.hits.mobile_close.is_empty());
            continue;
        }
        assert_eq!(state.mode, ClientShellMode::Navigate);
        let frame = state.compose(width, 40).expect("workspace chooser");
        let rows = frame_rows(&frame);
        assert!(rows[0].contains("switch") && rows[0].contains("close"));
        assert_eq!(rows[2].trim(), "spaces");
        let text = rows.join("\n");
        for retired in ["agents", "Local ·", "working · pi", "main · tab"] {
            assert!(!text.contains(retired), "{retired}: {text}");
        }
        for retired in [
            "menu",
            "settings",
            "keybinds",
            "reload config",
            "dump pane diagnostics",
            "detach",
        ] {
            assert!(
                !rows.iter().any(|row| row.trim() == retired),
                "retired {retired}"
            );
        }
        assert!(state.hits.mobile_targets.iter().all(|(_, target)| matches!(
            target,
            ClientMobileTarget::Workspace { .. }
                | ClientMobileTarget::Tab { .. }
                | ClientMobileTarget::NewWorkspace
                | ClientMobileTarget::NewTab
        )));
        state.compose(106, 40).expect("resize to desktop");
        assert_eq!(state.mode, ClientShellMode::Terminal);
        assert!(state.hits.mobile_targets.is_empty());
    }
}

#[test]
fn navigator_selection_takes_precedence_over_the_active_tab_background() {
    let mut projected = snapshot();
    let mut next_tab = projected.tabs[0].clone();
    next_tab.tab_id = "tab_2".into();
    next_tab.label = "logs".into();
    next_tab.custom_label = true;
    next_tab.focused = false;
    let mut next_pane = projected.panes[0].clone();
    next_pane.pane_id = "pane_2".into();
    next_pane.tab_id = next_tab.tab_id.clone();
    next_pane.focused = false;
    projected.tabs.push(next_tab);
    projected.panes.push(next_pane);
    let mut state = state_with_snapshot(projected);
    state.set_pane_surface(surface());
    state.open_navigator_overlay();
    for (delta, on_active_tab) in [(0, true), (1, false), (-1, true)] {
        state.move_navigator_selection(delta);
        let frame = state.compose(44, 20).expect("navigator");
        let buffer = frame.to_ratatui_buffer().expect("buffer");
        let palette = &state.config.palette;
        let (_, panes) = state.hits.navigator_rows.split_at(1);
        for ((rect, _), expected) in panes.iter().zip([
            if on_active_tab {
                palette.accent
            } else {
                palette.active_row_bg
            },
            if on_active_tab {
                palette.panel_bg
            } else {
                palette.accent
            },
        ]) {
            assert!((rect.x..rect.right()).all(|x| buffer[(x, rect.y)].bg == expected));
        }
    }
}

#[test]
fn navigator_ignores_retired_search_filter_and_text_input_without_pty_delivery() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(agents()));
    state.set_pane_surface(surface());
    state.open_navigator_overlay();
    state.compose(106, 30).expect("navigator");
    let targets = state.hits.navigator_rows.clone();
    assert_eq!(targets.len(), 4);
    for event in [
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('/'),
            KeyModifiers::empty(),
        )),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('b'),
            KeyModifiers::empty(),
        )),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('w'),
            KeyModifiers::empty(),
        )),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('i'),
            KeyModifiers::empty(),
        )),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('d'),
            KeyModifiers::empty(),
        )),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('a'),
            KeyModifiers::empty(),
        )),
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Backspace,
            KeyModifiers::empty(),
        )),
        RawInputEvent::Text(crate::input::TextCommit::new("needle界")),
        RawInputEvent::Paste("needle界".into()),
    ] {
        let result = state.handle_raw_events(vec![event]);
        assert!(result.actions.is_empty() && result.requests.is_empty());
        let frame = state.compose(106, 30).expect("navigator remains open");
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::Navigator(_))
        ));
        assert!(
            frame.cursor.is_none(),
            "retired search must not acquire a cursor"
        );
        assert_eq!(state.hits.navigator_rows, targets);
        let text = frame_rows(&frame).join("\n");
        assert!(!text.contains("search") && !text.contains("filter"));
    }
    let close = state.handle_input_bytes(b"\x1b");
    assert!(state.overlay.is_none());
    assert!(close.actions.is_empty() && close.requests.is_empty());
}

#[test]
fn disconnected_navigator_keeps_cached_rows_without_focus_requests() {
    for workspace in [false, true] {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(agents()));
        state.mark_endpoint_disconnected();
        state.open_navigator_overlay();
        let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() else {
            panic!("navigator");
        };
        let rows = super::super::navigator::navigator_rows(&state.endpoint);
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|row| row.stale));
        navigator.selected = Some(if workspace {
            ClientNavigatorTarget::Workspace {
                workspace_id: "ws_1".into(),
            }
        } else {
            ClientNavigatorTarget::Pane {
                pane_id: "pane_2".into(),
            }
        });
        let mut outcome = ClientShellInput::default();
        state.accept_navigator_selection(&mut outcome);
        assert!(outcome.actions.is_empty() && outcome.requests.is_empty());
        assert!(outcome.repaint);
        assert!(matches!(
            state.overlay,
            Some(ClientShellOverlay::Navigator(_))
        ));
        assert!(state.visible_endpoint_notice.is_some());
        assert_eq!(state.focused_pane_id().as_deref(), Some("pane_1"));
    }
}

#[test]
fn online_navigator_enqueues_focus_and_closes() {
    for workspace in [false, true] {
        let mut state = state_with_snapshot(snapshot());
        state.open_navigator_overlay();
        let Some(ClientShellOverlay::Navigator(navigator)) = state.overlay.as_mut() else {
            panic!("navigator");
        };
        navigator.selected = Some(if workspace {
            ClientNavigatorTarget::Workspace {
                workspace_id: "ws_1".into(),
            }
        } else {
            ClientNavigatorTarget::Pane {
                pane_id: "pane_1".into(),
            }
        });
        let mut outcome = ClientShellInput::default();
        state.accept_navigator_selection(&mut outcome);
        let [ClientShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
            panic!("navigator focus request");
        };
        assert_eq!(
            request.action.name(),
            if workspace {
                "workspace.focus"
            } else {
                "pane.focus"
            }
        );
        assert!(state.pending_requests.contains_key(&request.id));
        assert!(state.overlay.is_none());
        assert!(state.visible_endpoint_notice.is_none());
    }
}

#[test]
fn mobile_focus_uses_common_admission_for_workspace_and_tab() {
    for disconnected in [false, true] {
        for workspace in [true, false] {
            let mut state =
                ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
            state.set_snapshot(Box::new(agents()));
            state.set_pane_surface(surface());
            if disconnected {
                state.mark_endpoint_disconnected();
            }
            state.mode = ClientShellMode::Navigate;
            state.navigate_workspace_id = state.focused_navigation_target();
            let frame = state.compose(44, 20).unwrap();
            if disconnected {
                assert!(frame_rows(&frame)[1].contains("reconnecting"));
            }
            let rect = state
                .hits
                .mobile_targets
                .iter()
                .find_map(|(rect, target)| {
                    matches!(
                        (workspace, target),
                        (true, ClientMobileTarget::Workspace { .. })
                            | (false, ClientMobileTarget::Tab { .. })
                    )
                    .then_some(*rect)
                })
                .unwrap();
            let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rect.x,
                row: rect.y,
                modifiers: KeyModifiers::empty(),
            })]);
            assert!(outcome.requests.is_empty());
            if disconnected {
                assert!(outcome.actions.is_empty());
                assert!(state.pending_requests.is_empty());
            } else {
                let [ClientShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
                    panic!("mobile focus request");
                };
                assert_eq!(
                    request.action.name(),
                    if workspace {
                        "workspace.focus"
                    } else {
                        "tab.focus"
                    }
                );
                assert!(state.pending_requests.contains_key(&request.id));
            }
            assert_eq!(
                state.mode,
                if disconnected {
                    ClientShellMode::Navigate
                } else {
                    ClientShellMode::Terminal
                }
            );
            assert_eq!(state.navigate_workspace_id.is_some(), disconnected);
            assert_eq!(state.visible_endpoint_notice.is_some(), disconnected);
        }
    }
}
