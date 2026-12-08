use super::*;

#[test]
fn shell_new_controls_use_the_same_client_action_routes_as_keybinds() {
    let config = Config::default();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 20).expect("composed frame");

    let new_tab = state.hits.new_tab;
    let open_new_tab =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: new_tab.x + 1,
            row: new_tab.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(state.overlay.is_none());
    assert!(matches!(open_new_tab.actions.as_slice(),
        [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.action, crate::actions::Action::TabCreate(params)
            if params.workspace_id.as_deref() == Some("ws_1") && params.label.is_none())));
}

#[test]
fn tab_bar_renders_ellipses_and_clamps_to_useful_scroll() {
    let mut projected = snapshot();
    for number in 2..=8 {
        projected.tabs.push(ClientShellTab {
            tab_id: format!("tab_{number}"),
            workspace_id: "ws_1".into(),
            label: number.to_string(),
            custom_label: false,
            focused: false,
        });
    }
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.mobile_width_threshold = 0;
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    let frame = state.compose(60, 20).expect("overflow tabs");
    assert!(frame_rows(&frame)[usize::from(state.hits.new_tab.y)].contains('…'));

    let tabs = state.hits.tabs.clone();
    let new_tab = state.hits.new_tab;
    let scroll_right = state.hits.tab_scroll_right;
    assert_eq!(new_tab.right(), frame.width);
    state.handle_input_bytes(b"\x01");
    let prefix = state.compose(60, 20).expect("prefix with overflow tabs");
    assert_eq!(prefix.cells, frame.cells);
    assert_eq!(state.hits.tabs, tabs);
    assert_eq!(state.hits.new_tab, new_tab);
    assert_eq!(state.hits.tab_scroll_right, scroll_right);
    state.handle_input_bytes(b"\x1b");

    state.tab_bar.scroll = usize::MAX;
    state.tab_bar.reveal_focused = false;
    state.compose(60, 20).expect("clamped tab scroll");
    assert!(state.tab_bar.scroll < 7);
    let manual_scroll = state.tab_bar.scroll;
    let mut replacement = (**state.endpoint.snapshot.as_ref().expect("snapshot")).clone();
    replacement.revision = 2;
    let mut replacement_surface = surface();
    replacement_surface.projection_revision = 2;
    state.set_snapshot(Box::new(replacement));
    state.set_pane_surface(replacement_surface);
    assert!(!state.tab_bar.reveal_focused);
    state.compose(60, 20).expect("same-size metadata update");
    assert_eq!(state.tab_bar.scroll, manual_scroll);
}

#[test]
fn inactive_auto_named_tab_label_does_not_stack_terminal_faint() {
    let mut projected = snapshot();
    projected.tabs.push(ClientShellTab {
        tab_id: "tab_2".into(),
        workspace_id: "ws_1".into(),
        label: "beta".into(),
        custom_label: false,
        focused: false,
    });
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    let frame = state.compose(106, 20).expect("tab bar frame");
    let rect = state
        .hits
        .tabs
        .iter()
        .find(|(_, tab_id)| tab_id == "tab_2")
        .expect("inactive tab hit")
        .0;
    let buffer = frame.to_ratatui_buffer().expect("tab bar buffer");
    let (x, y) = cell_symbol_position(&frame, rect, "beta");
    let cell = buffer.cell((x, y)).expect("inactive tab cell");
    assert!(
        !cell.modifier.contains(Modifier::DIM),
        "inactive tab label at ({x},{y}) should not stack terminal faint: {cell:?}"
    );
}

#[test]
fn configured_prefix_renders_after_new_tab_without_touching_tabs_or_panes() {
    let mut config = toml::from_str::<Config>(
        r#"
[keys]
prefix = "ctrl+b"
detach = "prefix+x"
"#,
    )
    .expect("configured keybinds");
    for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
        config.ui.tab_bar_position = position;
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
        let mut projected = snapshot();
        projected.tabs.push(ClientShellTab {
            tab_id: "tab_2".into(),
            workspace_id: "ws_1".into(),
            label: "second".into(),
            custom_label: true,
            focused: false,
        });
        state.set_snapshot(Box::new(projected));
        state.set_pane_surface(surface());
        let normal = state.compose(106, 20).expect("terminal frame");
        let tabs = state.hits.tabs.clone();
        let new_tab = state.hits.new_tab;
        assert_eq!(tabs.len(), 2);
        assert!(!new_tab.is_empty());

        let default_prefix = state.handle_input_bytes(&[0x01]);
        assert_eq!(
            default_prefix.requests.len(),
            1,
            "ctrl-a should reach the pane when the prefix is overridden"
        );

        let prefix = state.handle_input_bytes(&[0x02]);
        assert!(prefix.requests.is_empty());
        assert!(prefix.repaint);
        let frame = state.compose(106, 20).expect("prefix frame");
        let width = usize::from(frame.width);
        let row_start = usize::from(new_tab.y) * width;
        let hint_start = row_start + usize::from(new_tab.right());
        let row_end = row_start + width;
        let hints = frame.cells[hint_start..row_end]
            .iter()
            .map(|cell| cell.symbol.as_str())
            .collect::<String>();
        assert_eq!(
            hints.trim_end(),
            " PREFIX  esc cancel  ctrl+b send prefix  g workspace navigator  ? keybinds"
        );
        assert_eq!(frame.cells[..hint_start], normal.cells[..hint_start]);
        assert_eq!(frame.cells[row_end..], normal.cells[row_end..]);
        assert_eq!(state.hits.tabs, tabs);
        assert_eq!(state.hits.new_tab, new_tab);

        state.handle_input_bytes(b"\x1b");
        let cancelled = state.compose(106, 20).expect("prefix cancelled");
        assert_eq!(cancelled.cells, normal.cells);

        state.handle_input_bytes(&[0x02]);
        let detach = state.handle_input_bytes(b"x");
        assert!(detach.detach);
        assert!(detach.requests.is_empty());
    }
}

#[test]
fn mobile_prefix_keeps_its_mode_bar() {
    let mut state = state_with_snapshot(snapshot());
    state.set_pane_surface(surface());
    state.handle_input_bytes(b"\x01");
    let frame = state.compose(64, 20).expect("mobile prefix frame");
    let rows = frame_rows(&frame);
    assert!(rows[19].starts_with(" PREFIX  esc cancel  ctrl+a send prefix"));
    assert!(!rows[1].contains("esc cancel"));
}

#[test]
fn ctrl_alt_p_and_n_reach_the_pane_by_default() {
    let mut state = state_with_snapshot(snapshot());
    for key in [b"\x1b[112;7u", b"\x1b[110;7u"] {
        let outcome = state.handle_input_bytes(key);
        assert!(outcome.actions.is_empty());
        assert!(matches!(
            &outcome.requests[..],
            [CoreCommand::PaneInput { .. }]
        ));
    }
}

#[test]
fn prefix_core_action_uses_typed_request_with_stable_ids() {
    let config = Config::default();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));

    assert!(state.handle_input_bytes(&[0x01]).actions.is_empty());
    let create = state.handle_input_bytes(b"c");
    let [ClientShellAction::Endpoint {
        boot_id, request, ..
    }] = &create.actions[..]
    else {
        panic!("expected one endpoint action: {:?}", create.actions);
    };
    assert_eq!(boot_id, "boot-1");
    match &request.action {
        crate::actions::Action::TabCreate(params) => {
            assert_eq!(params.workspace_id.as_deref(), Some("ws_1"));
            assert!(params.focus);
        }
        other => panic!("expected tab.create, got {other:?}"),
    }
    assert!(state.pending_requests.contains_key(&request.id));
}

#[test]
fn an_unavailable_notice_is_deduplicated_and_can_be_dismissed() {
    let mut state = state_with_snapshot(snapshot());
    state.set_pane_surface(surface());
    assert!(state.receive_endpoint_unavailable("Core is unavailable".into()));
    assert!(!state.receive_endpoint_unavailable("Core is unavailable".into()));

    state.compose(106, 20).expect("endpoint notice frame");
    assert!(!state.hits.notification_toast.is_empty());

    state.handle_input_bytes(b"x");
    assert!(state.visible_notice.is_some());

    let hit = state.hits.notification_toast;
    let dismissed =
        state.handle_raw_events(vec![RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(dismissed.repaint);
    assert!(state.visible_notice.is_none());
}

#[test]
fn reloaded_toast_settings_apply_to_all_notices_on_desktop_and_mobile() {
    let mut state = state_with_snapshot(snapshot());
    state.set_pane_surface(surface());
    let config: Config = toml::from_str(
        r#"
[ui.toast]
position = "top-left"
duration_seconds = 7
"#,
    )
    .unwrap();
    state.config.apply_live_config(&config, &[], &[]);
    for kind in [
        NoticeKind::Clipboard,
        NoticeKind::Rejected,
        NoticeKind::Timeout,
        NoticeKind::Unavailable,
    ] {
        let before = std::time::Instant::now();
        assert!(state.push_notice(kind, "test", "Test notice", ""));
        let deadline = state.visible_notice.as_ref().unwrap().deadline;
        let duration = std::time::Duration::from_secs(7);
        assert!(deadline >= before + duration && deadline <= std::time::Instant::now() + duration);
        for cols in [40, 106] {
            let area = state.layout(cols, 24).pane_surface;
            state.compose(cols, 24).unwrap();
            let hit = state.hits.notification_toast;
            assert_eq!((hit.x, hit.y), (area.x, area.y));
        }
        assert!(state.tick_notice(deadline));
    }
}

#[test]
fn a_new_notice_replaces_the_old_one_and_expires_at_its_own_deadline() {
    let mut state = state_with_snapshot(snapshot());
    assert!(state.receive_endpoint_error("Input rejected".into()));
    assert!(state.show_copy_notice());
    let notice = state.visible_notice.as_ref().unwrap();
    assert_eq!(notice.key.kind, NoticeKind::Clipboard);
    let deadline = notice.deadline;
    let before = deadline - std::time::Duration::from_millis(1);
    assert!(!state.tick_notice(before));
    assert!(state.tick_notice(deadline));
    assert!(state.visible_notice.is_none());
    assert!(!state.tick_notice(deadline));
}

#[test]
fn generic_endpoint_failures_and_control_errors_are_visible() {
    let mut state = state_with_snapshot(snapshot());
    let mut outcome = ClientShellInput::default();
    state.push_endpoint_method(
        crate::actions::Action::WorkspaceFocus(crate::actions::WorkspaceTarget {
            workspace_id: "missing".into(),
        }),
        &mut outcome,
    );
    let request_id = match &outcome.actions[..] {
        [ClientShellAction::Endpoint { request, .. }] => request.id.clone(),
        other => panic!("expected generic endpoint request, got {other:?}"),
    };
    let rejected_at = std::time::Instant::now();
    let (repaint, actions) = state.handle_endpoint_result(
        "boot-1",
        &request_id,
        Err(CoreActionError {
            code: Some("not_found".into()),
            message: "workspace no longer exists".into(),
        }),
    );
    assert!(repaint);
    assert!(actions.is_empty());
    let notice = state
        .visible_notice
        .as_ref()
        .expect("rejected action notice");
    assert_eq!(notice.key.kind, NoticeKind::Rejected);
    assert_eq!(notice.key.code, "workspace.focus:not_found");
    assert_eq!(notice.body, "workspace no longer exists");
    let observed_at = std::time::Instant::now();
    assert!(notice.deadline >= rejected_at + std::time::Duration::from_secs(3));
    assert!(notice.deadline <= observed_at + std::time::Duration::from_secs(3));

    assert!(state.receive_endpoint_error("Paste rejected: too large".into()));
    let notice = state
        .visible_notice
        .as_ref()
        .expect("paste rejection notice");
    assert_eq!(notice.key.kind, NoticeKind::Rejected);
    assert_eq!(notice.key.code, "paste_rejected");
    assert_eq!(notice.body, "Paste rejected: too large");
    assert!(state.receive_endpoint_error("Paste rejected again".into()));
    assert_eq!(
        state
            .visible_notice
            .as_ref()
            .map(|notice| notice.body.as_str()),
        Some("Paste rejected again")
    );
}

#[test]
fn non_paste_input_errors_are_not_labeled_as_paste_rejections() {
    let mut state = state_with_snapshot(snapshot());
    assert!(state.receive_endpoint_error("Input rejected: Core pane not found".into()));
    assert_eq!(
        state.visible_notice.as_ref().unwrap().key.code,
        "input_rejected"
    );
    assert!(state.receive_endpoint_error("Paste rejected: too large".into()));
    assert_eq!(
        state.visible_notice.as_ref().unwrap().key.code,
        "paste_rejected"
    );
}

#[test]
fn endpoint_timeout_is_a_deduplicated_server_notice() {
    let mut state = state_with_snapshot(snapshot());
    let mut outcome = ClientShellInput::default();
    state.push_endpoint_method(
        crate::actions::Action::WorkspaceFocus(crate::actions::WorkspaceTarget {
            workspace_id: "work".into(),
        }),
        &mut outcome,
    );
    let request_id = match &outcome.actions[..] {
        [ClientShellAction::Endpoint { request, .. }] => request.id.clone(),
        other => panic!("expected endpoint request, got {other:?}"),
    };

    let (repaint, actions) = state.handle_endpoint_result(
        "boot-1",
        &request_id,
        Err(CoreActionError {
            code: Some("endpoint_timeout".into()),
            message: "transport timeout".into(),
        }),
    );

    assert!(repaint);
    assert!(actions.is_empty());
    let notice = state.visible_notice.as_ref().expect("timeout notice");
    assert_eq!(notice.key.kind, NoticeKind::Timeout);
    assert_eq!(notice.key.code, "workspace.focus");
    assert!(notice.body.contains("workspace.focus"));
}

#[test]
fn endpoint_notice_dedupe_resets_for_a_new_server_boot() {
    let mut state = state_with_snapshot(snapshot());
    assert!(state.receive_endpoint_unavailable("Core is unavailable".into()));

    let mut next_snapshot = snapshot();
    next_snapshot.boot_id = "boot-2".into();
    state.set_snapshot(Box::new(next_snapshot));
    assert!(state.receive_endpoint_unavailable("Core is unavailable".into()));
    assert_eq!(
        state
            .visible_notice
            .as_ref()
            .map(|notice| notice.key.boot_id.as_str()),
        Some("boot-2")
    );
}

#[test]
fn help_overlay_preserves_builtin_search_and_scroll_behavior() {
    let mut state = state_with_snapshot(snapshot());
    state.set_pane_surface(surface());
    let mut open = ClientShellInput::default();
    state.record_binding(keybindings::KeybindAction::Help, &mut open);
    let initial = state.compose(106, 30).expect("help overlay");
    let text = initial
        .cells
        .chunks(initial.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("global"));
    assert!(state.hits.help_max_scroll > 0);
    assert_ne!(state.hits.help_scrollbar, Rect::default());

    state.handle_input_bytes(b"/");
    state.handle_input_bytes(b"reload");
    let filtered = state.compose(106, 30).expect("built-in help search");
    let text = filtered
        .cells
        .chunks(filtered.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("reload config"));
    state.handle_input_bytes(b"\x1b");

    state.handle_input_bytes(b"/");
    state.handle_input_bytes(b"does-not-exist");
    let empty = state.compose(106, 30).expect("empty help search");
    let text = empty
        .cells
        .chunks(empty.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("no matching keybinds"));

    state.handle_input_bytes(b"\x1b");
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Help(ClientHelpOverlay {
            search_focused: false,
            ref query,
            scroll: 0,
        })) if query.is_empty()
    ));
    state.compose(106, 30).expect("restored help");
    state.handle_input_bytes(b"\x1b[F");
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Help(ClientHelpOverlay { scroll, .. }))
            if scroll == state.hits.help_max_scroll
    ));
    state.handle_input_bytes(b"\x1b[H");
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::Help(ClientHelpOverlay {
            scroll: 0,
            ..
        }))
    ));
    state.handle_input_bytes(b"?");
    assert!(state.overlay.is_none());
}
