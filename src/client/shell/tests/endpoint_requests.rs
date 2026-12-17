use super::*;

#[test]
fn a_new_projection_epoch_accepts_restarted_revisions_but_its_stale_updates_do_not() {
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    let mut old = snapshot();
    old.revision = 80;
    assert!(state.set_snapshot(Box::new(old)));
    let mut paint = surface();
    paint.projection_revision = 80;
    state.set_surface(paint);
    assert!(state.compose(100, 28).is_some());
    let mut fresh = snapshot();
    fresh.boot_id = "replacement-projection".into();
    assert!(state.set_snapshot(Box::new(fresh.clone())));
    assert_eq!(state.endpoint.snapshot.as_ref().unwrap().revision, 1);
    let mut paint = surface();
    paint.boot_id = fresh.boot_id.clone();
    state.set_surface(paint);
    assert!(state.compose(100, 28).is_some());
    fresh.revision = 0;
    assert!(!state.set_snapshot(Box::new(fresh)));
    assert_eq!(state.endpoint.snapshot.as_ref().unwrap().revision, 1);
}

#[test]
fn scroll_reply_and_surface_can_arrive_in_either_order_without_losing_the_queued_offset() {
    let paint_at = |serial, offset, max| {
        let mut paint = surface();
        paint.panes[0].scroll_serial = serial;
        paint.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
            offset_from_bottom: offset,
            max_offset_from_bottom: max,
            viewport_rows: 2,
        });
        paint
    };
    for surface_first in [true, false] {
        let mut state = state_with_snapshot(snapshot());
        let mut first = InputOutcome::default();
        state.push_pane_scroll_offset("pane_1".into(), 10, &mut first);
        let mut queued = InputOutcome::default();
        for offset in [20, 40] {
            state.push_pane_scroll_offset("pane_1".into(), offset, &mut queued);
        }
        assert!(queued.actions.is_empty());
        if surface_first {
            // Offset equality (including clamping) cannot confirm queued work.
            state.set_surface(paint_at(1, 10, 10));
            assert!(state.pane_scroll.has_target("pane_1"));
        }
        let (_, next) = state.handle_endpoint_result(
            endpoint_request(first.actions).context,
            Ok(pane_scroll_result()),
        );
        assert!(matches!(next.as_slice(), [ShellAction::Endpoint(request)]
            if matches!(&request.action, crate::actions::Action::PaneScroll(p) if p.target == crate::actions::ScrollTarget::FromBottom(40))));
        state.set_surface(paint_at(1, 40, 50));
        assert!(state.pane_scroll.has_target("pane_1"));
        if surface_first {
            state.set_surface(paint_at(2, 47, 57));
        }
        let (_, more) =
            state.handle_endpoint_result(endpoint_request(next).context, Ok(pane_scroll_result()));
        assert!(more.is_empty());
        assert_eq!(state.pane_scroll.has_target("pane_1"), !surface_first);
        if !surface_first {
            state.set_surface(paint_at(2, 47, 57));
            assert!(!state.pane_scroll.has_target("pane_1"));
        }
    }
}

#[test]
fn queued_selection_retains_its_context_across_snapshot_revisions() {
    use crate::client::connection::EndpointConnection;
    use crate::client::endpoint_commands::EndpointCommands;
    use crate::client::events::CoreActionResponse;

    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.selection.range = Some(crate::selection::Selection::absolute_range(
        "pane_1".into(),
        (0, 0),
        (0, 2),
    ));
    let mut copy = InputOutcome::default();
    state.request_selection_copy(&mut copy, false);
    let mut commands = EndpointCommands::default();
    commands.enqueue(endpoint_request(workspace_focus_actions(
        &mut state, "ws_1",
    )));
    commands.enqueue(endpoint_request(copy.actions));
    let (handle, probe) = crate::client::core::test_support::endpoint();
    let mut connection = EndpointConnection::new(handle);
    for result in [
        crate::actions::ActionResult::Ok {},
        crate::actions::ActionResult::PaneSelection {
            pane_id: "pane_1".into(),
            text: "abc".into(),
        },
    ] {
        assert!(commands.send_next(&mut connection).is_empty());
        let sent = probe.drain();
        let [CoreCommand::Action { boot_id, request }] = sent.as_slice() else {
            panic!("only one request should be sent at a time");
        };
        let mut next = snapshot();
        next.revision += 1;
        commands.observe_snapshot(&next.boot_id);
        state.set_snapshot(Box::new(next));
        let response = CoreActionResponse {
            boot_id: boot_id.clone(),
            request_id: request.id.clone(),
            result: Ok(result),
        };
        let context = commands.complete(&response).expect("same boot");
        let (_, actions) = state.handle_endpoint_result(context, response.result);
        match request.action {
            crate::actions::Action::WorkspaceFocus(_) => assert!(actions.is_empty()),
            crate::actions::Action::PaneSelectionRead(_) => assert!(matches!(
                actions.as_slice(), [ShellAction::ClipboardWrite(bytes)] if bytes == b"abc"
            )),
            _ => panic!("unexpected request"),
        }
    }
    assert!(commands.is_idle());
    drop(probe);
}

#[test]
fn pane_context_menu_always_offers_rename_and_can_clear_an_existing_label() {
    for name in [None, Some("build".to_owned())] {
        let labeled = name.is_some();
        let mut projected = snapshot();
        projected.panes[0].label = name;
        let mut state = state_with_snapshot(projected);
        state.open_tab_pane_context_menu("pane_1".into(), 0, 0);
        let Some(Overlay::ContextMenu(menu)) = state.overlay.as_ref() else {
            panic!("expected a pane context menu");
        };
        let items = menu.items();
        assert_eq!(items[0].action, ContextMenuAction::RenamePane);
        let clear = items
            .iter()
            .position(|item| item.action == ContextMenuAction::ClearPaneName);
        assert_eq!(clear.is_some(), labeled);
        if let Some(clear) = clear {
            let mut outcome = InputOutcome::default();
            state.activate_context_menu_item(clear, &mut outcome);
            let [ShellAction::Endpoint(request)] = &outcome.actions[..] else {
                panic!("clear must enqueue a pane rename");
            };
            assert!(
                matches!(&request.action, crate::actions::Action::PaneRename(params)
                if params.pane_id == "pane_1" && params.label.is_none())
            );
        }
    }
}

#[test]
fn pane_focus_is_dispatched_before_batched_mouse_input() {
    let mut state = state_with_snapshot(snapshot());
    let mut paint = surface();
    paint.panes[0].mouse_reporting = true;
    state.set_surface(paint);
    state.compose(106, 20).expect("pane frame");
    let inner = state.hits.panes[0].inner_rect;
    let mouse = |kind| {
        InputEvent::Mouse(MouseEvent {
            kind,
            column: inner.x,
            row: inner.y,
            modifiers: KeyModifiers::NONE,
        })
    };
    let outcome = state.handle_input([
        mouse(MouseEventKind::Down(MouseButton::Left)),
        mouse(MouseEventKind::Up(MouseButton::Left)),
        InputEvent::OuterFocusLost,
    ]);

    let (handle, probe) = crate::client::core::test_support::endpoint();
    let mut connection = crate::client::connection::EndpointConnection::new(handle);
    crate::client::shell_runtime::dispatch_actions(
        outcome.actions,
        &mut crate::client::endpoint_commands::EndpointCommands::default(),
        &mut connection,
        &mut state,
        &mut Vec::new(),
    );
    let sent = probe.drain();
    drop(probe);
    assert!(matches!(
        sent.as_slice(),
        [
            CoreCommand::Action { request, .. },
            CoreCommand::PaneInput { events, .. },
            CoreCommand::Focus { focused: false },
        ]
            if matches!(request.action, crate::actions::Action::PaneFocus(_))
                && matches!(events.as_slice(), [
                    PaneInput::Mouse { kind: MouseEventKind::Down(MouseButton::Left), .. },
                    PaneInput::Mouse { kind: MouseEventKind::Up(MouseButton::Left), .. },
                ])
    ));
}

#[test]
fn dispatcher_cancels_requests_when_the_endpoint_queue_closes() {
    use crate::client::connection::EndpointConnection;
    use crate::client::endpoint_commands::EndpointCommands;

    {
        let mut state = state_with_snapshot(snapshot());
        state.set_surface(surface());
        let actions = workspace_focus_actions(&mut state, "ws_1");
        let (handle, probe) = crate::client::core::test_support::endpoint();
        drop(probe);
        let mut endpoints = EndpointConnection::new(handle);
        let mut commands = EndpointCommands::default();
        let repaint = crate::client::shell_runtime::dispatch_actions(
            actions,
            &mut commands,
            &mut endpoints,
            &mut state,
            &mut Vec::new(),
        );
        assert!(repaint);
        assert!(state
            .visible_notice
            .as_ref()
            .is_some_and(|notice| { notice.title == "Action interrupted" }));
        assert!(commands.is_idle());
    }
}

#[test]
fn old_boot_queued_request_is_cancelled_without_blocking_the_current_boot() {
    use crate::client::connection::EndpointConnection;
    use crate::client::endpoint_commands::EndpointCommands;

    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    let mut commands = EndpointCommands::default();
    commands.enqueue(endpoint_request(workspace_focus_actions(
        &mut state, "ws_stale",
    )));
    let mut replacement = snapshot();
    replacement.boot_id = "replacement".into();
    state.set_snapshot(Box::new(replacement));
    commands.enqueue(endpoint_request(workspace_focus_actions(
        &mut state, "ws_1",
    )));

    let (handle, probe) = crate::client::core::test_support::endpoint();
    let mut endpoints = EndpointConnection::new(handle);
    commands.observe_snapshot("replacement");
    assert!(commands.send_next(&mut endpoints).is_empty());
    assert!(matches!(
        probe.drain().as_slice(),
        [CoreCommand::Action { boot_id, request }]
            if boot_id == "replacement" && matches!(&request.action,
                crate::actions::Action::WorkspaceFocus(p) if p.workspace_id == "ws_1")
    ));
    drop(probe);
}

#[test]
fn unexpected_selection_reply_shows_a_notice_until_its_deadline() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.config.toast.clipboard_enabled = false;
    state.selection.range = Some(crate::selection::Selection::absolute_range(
        "pane_1".into(),
        (0, 0),
        (0, 2),
    ));
    let mut outcome = InputOutcome::default();
    state.request_selection_copy(&mut outcome, false);
    let (repaint, actions) = state.handle_endpoint_result(
        endpoint_request(outcome.actions).context,
        Ok(crate::actions::ActionResult::Ok {}),
    );
    assert!(repaint && actions.is_empty());
    let notice = state.visible_notice.as_ref().expect("copy failure notice");
    assert_eq!(notice.title, "Copy failed");
    let deadline = notice.deadline;
    state.handle_input_bytes(b"x");
    assert!(state.visible_notice.is_some());
    assert!(state.tick_notice(deadline));
    assert!(state.visible_notice.is_none());
}

#[test]
fn failed_selection_copy_does_not_send_terminal_input() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.selection.range = Some(crate::selection::Selection::absolute_range(
        "pane_1".into(),
        (0, 0),
        (0, 2),
    ));
    for result in [
        Ok(crate::actions::ActionResult::PaneSelection {
            pane_id: "pane_1".into(),
            text: String::new(),
        }),
        Err(CoreActionError {
            code: Some("endpoint_cancelled".into()),
            message: "cancelled".into(),
        }),
        Err(CoreActionError {
            code: Some("selection_unavailable".into()),
            message: "selection text is unavailable".into(),
        }),
    ] {
        let mut outcome = InputOutcome::default();
        state.request_selection_copy(&mut outcome, false);
        let (_, actions) =
            state.handle_endpoint_result(endpoint_request(outcome.actions).context, result);
        assert!(actions.is_empty());
    }
}

fn workspace_focus_actions(state: &mut ShellState, workspace_id: &str) -> Vec<ShellAction> {
    let mut outcome = InputOutcome::default();
    state.push_endpoint_method(
        crate::actions::Action::WorkspaceFocus(crate::actions::WorkspaceTarget {
            workspace_id: workspace_id.into(),
        }),
        &mut outcome,
    );
    outcome.actions
}
