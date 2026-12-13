use super::*;

#[test]
fn tab_overflow_controls_scroll_the_client_owned_tab_bar() {
    let mut snapshot = snapshot();
    snapshot.tabs.extend((2..=8).map(|number| SnapshotTab {
        tab_id: format!("tab_{number}"),
        workspace_id: "ws_1".into(),
        label: number.to_string(),
        custom_label: false,
        focused: false,
    }));
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot));
    state.set_surface(surface());
    state.compose(67, 20).expect("overflow tab bar");

    assert!(state.hits.tab_scroll_right.width > 0);
    let scroll_right = state.hits.tab_scroll_right;
    let outcome = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: scroll_right.x + 1,
        row: scroll_right.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(outcome.repaint);
    assert_eq!(state.tab_bar.scroll, 1);

    let mut update = state
        .endpoint
        .snapshot
        .as_deref()
        .expect("snapshot")
        .clone();
    update.focused_tab_id = Some("tab_8".into());
    for tab in &mut update.tabs {
        tab.focused = tab.tab_id == "tab_8";
    }
    state.set_snapshot(Box::new(update));
    state.compose(67, 20).expect("focused overflow tab");
    assert!(state.hits.tabs.iter().any(|(_, tab_id)| tab_id == "tab_8"));

    state.compose(300, 20).expect("tabs without overflow");
    assert_eq!(state.tab_bar.scroll, 0);
    assert_eq!(state.hits.tabs.len(), 8);
    state.compose(67, 20).expect("focused tab after narrowing");
    assert!(state.hits.tabs.iter().any(|(_, tab_id)| tab_id == "tab_8"));
}

#[test]
fn focused_last_overflow_tab_shows_its_full_label() {
    let mut projected = snapshot();
    let labels = [
        "1",
        "Laiza Portfolio Site",
        "linkedin posts",
        "update cv",
        "nvim",
        "brother",
        "day organiser",
        "nvim test",
    ];
    projected.tabs = labels
        .iter()
        .enumerate()
        .map(|(index, label)| SnapshotTab {
            tab_id: format!("tab_{}", index + 1),
            workspace_id: "ws_1".into(),
            label: (*label).into(),
            custom_label: index > 0,
            focused: index == 7,
        })
        .collect();
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    for number in [8, 7, 8] {
        let tab_id = format!("tab_{number}");
        projected.focused_tab_id = Some(tab_id.clone());
        projected.panes[0].tab_id = tab_id.clone();
        for tab in &mut projected.tabs {
            tab.focused = tab.tab_id == tab_id;
        }
        state.set_snapshot(Box::new(projected.clone()));
        state.set_surface(surface());
        let frame = state
            .compose(120, 20)
            .expect("reporter's overflowing strip");
        assert_eq!(
            state.hits.new_tab.right() - state.hits.tab_scroll_left.x,
            120 // Same tab-region width, without reserved workspace/menu slots.
        );
        let rect = state
            .hits
            .tabs
            .iter()
            .find(|(_, id)| id == &tab_id)
            .expect("focused tab")
            .0;
        let text = (rect.x..rect.right())
            .map(|x| {
                frame.cells[(rect.y * frame.width + x) as usize]
                    .symbol
                    .as_str()
            })
            .collect::<String>();
        assert!(
            text.contains(labels[number - 1]),
            "focused tab rendered as {text:?}, rect={rect:?}"
        );
    }

    // Manual scrolling must be able to reveal the rest of a partially drawn last tab.
    let end_scroll = state.tab_bar.scroll;
    let left = state.hits.tab_scroll_left;
    state.handle_input(vec![InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: left.x + 1,
        row: left.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let frame = state.compose(120, 20).expect("manual scroll left");
    assert_eq!(state.tab_bar.scroll, end_scroll - 1);
    let right = state.hits.tab_scroll_right;
    assert_eq!(
        frame.cells[(right.y * frame.width + right.x + 1) as usize].fg,
        crate::protocol::color_to_u32(state.config.palette.overlay1),
        "right arrow stays enabled while the final tab is clipped"
    );
    state.handle_input(vec![InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: right.x + 1,
        row: right.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let frame = state.compose(120, 20).expect("manual scroll right");
    assert_eq!(state.tab_bar.scroll, end_scroll);
    assert!(frame_rows(&frame)[usize::from(state.hits.new_tab.y)].contains("nvim test"));
    assert_eq!(
        frame.cells[(right.y * frame.width + right.x + 1) as usize].fg,
        crate::protocol::color_to_u32(state.config.palette.overlay0),
        "right arrow dims at the useful scroll limit"
    );
}

#[test]
fn context_menus_capture_stable_targets_and_route_actions() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.compose(106, 20).expect("composed frame");

    state.handle_input_bytes(b"\x01g");
    state.compose(106, 20).expect("workspace navigator");
    let workspace = state
        .hits
        .navigator_rows
        .iter()
        .find_map(|(rect, target)| {
            matches!(target, NavigatorTarget::Workspace { workspace_id } if workspace_id == "ws_1")
                .then_some(*rect)
        })
        .expect("workspace row");
    let open_workspace_menu =
        state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: workspace.x + 2,
            row: workspace.y,
            modifiers: KeyModifiers::empty(),
        })]);
    assert!(open_workspace_menu.actions.is_empty());
    assert!(matches!(
        state.overlay,
        Some(Overlay::ContextMenu(ContextMenuOverlay {
            target: ContextMenuTarget::Workspace { ref workspace_id, .. },
            ..
        })) if workspace_id == "ws_1"
    ));
    let workspace_items = match state.overlay.as_ref() {
        Some(Overlay::ContextMenu(menu)) => menu.items(),
        _ => panic!("workspace context menu"),
    };
    assert_eq!(
        workspace_items
            .iter()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        vec![ContextMenuAction::Rename, ContextMenuAction::Close]
    );
    state.compose(106, 20).expect("workspace context menu");
    let rename = state.hits.context_menu_rows[0].0;
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rename.x + 1,
        row: rename.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        state.overlay,
        Some(Overlay::Rename(RenameOverlay {
            target: RenameTarget::Workspace { ref workspace_id },
            ..
        })) if workspace_id == "ws_1"
    ));

    state.overlay = None;
    state.mode = ShellMode::Terminal;
    state.compose(106, 20).expect("composed frame");
    let tab = state.hits.tabs[0].0;
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: tab.x + 1,
        row: tab.y,
        modifiers: KeyModifiers::empty(),
    })]);
    state
        .compose(106, 20)
        .expect("single-pane tab context menu");
    let close_index = match state.overlay.as_ref() {
        Some(Overlay::ContextMenu(menu)) => menu
            .items()
            .iter()
            .position(|item| item.action == ContextMenuAction::ClosePane)
            .expect("close pane item"),
        _ => panic!("pane context menu"),
    };
    let close = state.hits.context_menu_rows[close_index].0;
    let outcome = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: close.x + 1,
        row: close.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let [ShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
        panic!("pane close context action should use endpoint API");
    };
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneClose(params) if params.pane_id == "pane_1"
    ));
}

#[test]
fn client_action_shortcuts_work_without_chooser_menu_or_tab_buttons() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.compose(106, 30).expect("shell frame");
    assert!(state.hits.global_launcher.is_empty());
    assert!(state.hits.mobile_switch.is_empty());
    let help = state.handle_input_bytes(b"\x01?");
    assert!(help.actions.is_empty() && help.requests.is_empty());
    assert!(matches!(state.overlay, Some(Overlay::Help(_))));
    state.handle_input_bytes(b"\x1b");
    let retired = state.handle_input_bytes(b"\x01s");
    assert!(retired.actions.is_empty() && retired.requests.is_empty());
    assert!(state.overlay.is_none());
    let detach = state.handle_input_bytes(b"\x01d");
    assert!(detach.detach);
    assert!(state.overlay.is_none());
}
