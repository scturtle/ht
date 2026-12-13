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

fn request_id(actions: &[ShellAction]) -> &str {
    let [ShellAction::Endpoint { request, .. }] = actions else {
        panic!("expected one endpoint request");
    };
    &request.id
}

#[test]
fn scroll_reply_and_surface_can_arrive_in_either_order_without_losing_the_queued_offset() {
    let paint_at = |offset, max| {
        let mut paint = surface();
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
            // Even the latest target is satisfied at the current history limit.
            state.set_surface(paint_at(10, 10));
            assert!(!state.pane_scroll.has_target("pane_1"));
        }
        let (_, next) = state.handle_endpoint_result(
            "boot-1",
            request_id(&first.actions),
            Ok(pane_scroll_result(10)),
        );
        assert!(
            matches!(next.as_slice(), [ShellAction::Endpoint { request, .. }]
            if matches!(&request.action, crate::actions::Action::PaneScroll(p) if p.offset_from_bottom == 40))
        );
        if surface_first {
            state.set_surface(paint_at(40, 50));
        }
        let (_, more) =
            state.handle_endpoint_result("boot-1", request_id(&next), Ok(pane_scroll_result(40)));
        assert!(more.is_empty());
        assert_eq!(state.pane_scroll.has_target("pane_1"), !surface_first);
        if !surface_first {
            state.set_surface(paint_at(40, 50));
            assert!(!state.pane_scroll.has_target("pane_1"));
        }
    }
}

#[test]
fn a_new_revision_on_the_same_boot_preserves_pending_request_fences() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    let boot_id = state.endpoint.snapshot.as_ref().unwrap().boot_id.clone();
    let mut outcome = InputOutcome::default();
    state.push_endpoint_method(
        crate::actions::Action::PaneFocus(crate::actions::PaneTarget {
            pane_id: "pane_1".into(),
        }),
        &mut outcome,
    );
    let pending_id = request_id(&outcome.actions).to_owned();

    let mut next = snapshot();
    next.revision += 1;
    state.set_snapshot(Box::new(next));

    let pending = state.pending_requests.get(&pending_id).expect("fence kept");
    assert_eq!(pending.boot_id, boot_id);
    assert_eq!(pending.method_name, "pane.focus");

    // The fence still completes the request it was issued against.
    let (repaint, actions) = state.handle_endpoint_result(
        &boot_id,
        &pending_id,
        Ok(crate::actions::ActionResult::Ok {}),
    );
    assert!(!repaint && actions.is_empty());
    assert!(!state.pending_requests.contains_key(&pending_id));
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
            let [ShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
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
        assert!(state.pending_requests.is_empty());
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
    let actions = workspace_focus_actions(&mut state, "ws_stale");
    let stale_id = request_id(&actions).to_owned();
    let mut replacement = snapshot();
    replacement.boot_id = "replacement".into();
    state.set_snapshot(Box::new(replacement));
    let current = workspace_focus_actions(&mut state, "ws_1");
    let current_id = request_id(&current).to_owned();
    let mut commands = EndpointCommands::default();
    for action in actions.into_iter().chain(current) {
        let ShellAction::Endpoint { boot_id, request } = action else {
            panic!("expected endpoint request");
        };
        commands.enqueue(boot_id, request);
    }
    let (handle, probe) = crate::client::core::test_support::endpoint();
    let mut endpoints = EndpointConnection::new(handle);
    assert_eq!(
        commands.observe_snapshot("replacement").as_slice(),
        std::slice::from_ref(&stale_id)
    );
    state.cancel_endpoint_request(&stale_id);
    assert!(commands.send_next(&mut endpoints).is_empty());
    assert!(!commands.accepts_response("boot-1", &stale_id));
    assert!(commands.accepts_response("replacement", &current_id));
    assert!(state.pending_requests.contains_key(&current_id));
    assert_eq!(probe.drain().len(), 1, "only the current request is queued");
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
        "boot-1",
        request_id(&outcome.actions),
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
            state.handle_endpoint_result("boot-1", request_id(&outcome.actions), result);
        assert!(actions.is_empty());
        assert!(state.pending_requests.is_empty());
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
