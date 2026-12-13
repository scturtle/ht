use super::*;

#[test]
fn tab_wheel_wraps_in_workspace_order_and_ignores_missing_focus() {
    use crate::actions::Action;
    use UiAction::{NextTab, PreviousTab};
    let mut state = close_state(3);
    for (current, action, expected) in [
        ("tab_1", PreviousTab, Some("tab_3")),
        ("tab_3", NextTab, Some("tab_1")),
        ("tab_2", PreviousTab, Some("tab_1")),
        ("tab_2", NextTab, Some("tab_3")),
        ("missing", NextTab, None),
    ] {
        state.endpoint.snapshot.as_mut().unwrap().focused_tab_id = Some(current.into());
        let result = state.endpoint_method_for_action(action);
        match result {
            Some(Action::TabFocus(target)) => assert_eq!(Some(target.tab_id.as_str()), expected),
            None => assert!(expected.is_none()),
            other => panic!("unexpected wheel action {other:?}"),
        }
    }
}

#[test]
fn workspace_actions_preserve_selected_target_without_confirmation() {
    let mut snapshot = snapshot();
    let mut second = snapshot.workspaces[0].clone();
    second.workspace_id = "ws_2".into();
    second.label = "second".into();
    second.focused = false;
    snapshot.workspaces.push(second);
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot));
    state.mode = ShellMode::Navigate;
    state.navigate_workspace_id = state.navigation_target("ws_2");

    let rename = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('w'),
        KeyModifiers::SHIFT,
    ))]);
    assert!(rename.actions.is_empty());
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::Rename(RenameOverlay {
            target: RenameTarget::Workspace { workspace_id },
            ..
        })) if workspace_id == "ws_2"
    ));
    assert!(state.handle_input_bytes(&[0x15]).actions.is_empty());
    assert!(state.handle_input_bytes(b"renamed").actions.is_empty());
    let save = state.handle_input_bytes(b"\r");
    let [ShellAction::Endpoint { request, .. }] = &save.actions[..] else {
        panic!("workspace rename should use endpoint API");
    };
    assert!(matches!(
        &request.action,
        crate::actions::Action::WorkspaceRename(params)
            if params.workspace_id == "ws_2" && params.label == "renamed"
    ));

    state.navigate_workspace_id = state.navigation_target("ws_2");
    let mut close = InputOutcome::default();
    state.handle_action(UiAction::CloseWorkspace, &mut close);
    assert!(state.overlay.is_none());
    let [ShellAction::Endpoint { request, .. }] = &close.actions[..] else {
        panic!("workspace close should use endpoint API");
    };
    assert!(matches!(
        &request.action,
        crate::actions::Action::WorkspaceClose(params)
            if params.workspace_id == "ws_2"
    ));
}

#[test]
fn navigate_mode_selects_workspace_locally_then_focuses_by_stable_id() {
    let mut snapshot = snapshot();
    let mut second = snapshot.workspaces[0].clone();
    second.workspace_id = "ws_2".into();
    second.label = "second".into();
    second.focused = false;
    snapshot.workspaces.push(second);
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot));
    state.set_surface(surface());

    state.compose(44, 20).expect("mobile layout");
    assert!(state.handle_input_bytes(&[0x01]).actions.is_empty());
    let enter_navigate = state.handle_input_bytes(b"w");
    assert!(enter_navigate.repaint);
    assert_eq!(state.mode, ShellMode::Navigate);
    assert_eq!(state.navigate_workspace_id, state.navigation_target("ws_1"));

    let invalid = state.handle_input_bytes(b"9");
    assert!(invalid.actions.is_empty());
    assert_eq!(state.mode, ShellMode::Navigate);
    assert_eq!(state.navigate_workspace_id, state.navigation_target("ws_1"));

    let move_selection = state.handle_input_bytes(b"\x1b[B");
    assert!(move_selection.actions.is_empty());
    assert_eq!(state.navigate_workspace_id, state.navigation_target("ws_2"));
    let frame = state.compose(44, 20).expect("navigate frame");
    let text = frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("second"));
    assert!(text.contains("switch"));

    let focus = state.handle_input_bytes(b"\r");
    let [ShellAction::Endpoint { request, .. }] = &focus.actions[..] else {
        panic!("selected workspace should use endpoint API");
    };
    assert!(matches!(
        &request.action,
        crate::actions::Action::WorkspaceFocus(target)
            if target.workspace_id == "ws_2"
    ));
    assert_eq!(state.mode, ShellMode::Terminal);
}
