use super::*;

#[test]
fn selection_repaint_cadence_keeps_one_deadline_and_flushes_when_input_stops() {
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    let now = std::time::Instant::now();
    let ms = std::time::Duration::from_millis;
    state.last_composed_at = Some(now);
    for elapsed in [1, 4, 8, 12, 15] {
        assert!(!state.request_selection_drag_repaint(now + ms(elapsed)));
        assert_eq!(state.selection.repaint_deadline, Some(now + ms(16)));
    }
    assert_eq!(state.timer_delay(now + ms(8)), Some(ms(8)));
    assert!(!state.tick_selection(now + ms(15)).repaint);
    assert!(state.tick_selection(now + ms(16)).repaint);
    assert!(state.selection.repaint_deadline.is_none());
    assert!(!state.tick_selection(now + ms(17)).repaint);
    assert_eq!(state.timer_delay(now + ms(17)), None);
}

#[test]
fn selection_repaint_cadence_allows_immediate_paint_when_due() {
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    let now = std::time::Instant::now();
    assert!(state.request_selection_drag_repaint(now));
    state.last_composed_at = Some(now);
    assert!(state.request_selection_drag_repaint(now + std::time::Duration::from_millis(16)));
    assert!(state.selection.repaint_deadline.is_none());
}

#[test]
fn selection_repaint_cadence_does_not_leave_work_after_another_composition() {
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    let now = std::time::Instant::now();
    state.selection.repaint_deadline = Some(now);
    state.compose(106, 20).expect("frame");
    assert!(state.selection.repaint_deadline.is_none());
    assert!(!state.tick_selection(now).repaint);
}

#[test]
fn selection_release_copies_latest_position_before_deferred_paint() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.compose(106, 20).expect("pane frame");
    let pane = state.hits.panes[0].clone();
    let mut mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x,
        row: pane.inner_rect.y,
        modifiers: KeyModifiers::empty(),
    };
    state.handle_input(vec![InputEvent::Mouse(mouse)]);
    mouse.kind = MouseEventKind::Drag(MouseButton::Left);
    mouse.column += 2;
    state.handle_input(vec![InputEvent::Mouse(mouse)]);
    state.selection.repaint_deadline = Some(std::time::Instant::now());
    mouse.kind = MouseEventKind::Up(MouseButton::Left);
    let release = state.handle_input(vec![InputEvent::Mouse(mouse)]);
    assert!(release.repaint);
    assert!(matches!(
        &release.actions[..],
        [ShellAction::Endpoint { request, .. }]
            if matches!(&request.action,
                crate::actions::Action::PaneSelectionRead(params)
                    if params.cursor == crate::actions::PaneTextPoint { row: 0, col: 2 })
    ));
    state.compose(106, 20).expect("release frame");
    assert!(state.selection.repaint_deadline.is_none());
}

#[test]
fn ctrl_click_opens_a_surface_osc8_link_and_owns_only_its_gesture() {
    let mut state = state_with_snapshot(snapshot());
    let mut paint = surface();
    paint.panes[0].mouse_reporting = true;
    paint.frame.hyperlinks.push("https://example.test/".into());
    paint.frame.cells[1].hyperlink = Some(0);
    state.set_surface(paint);
    state.compose(106, 20).expect("pane frame");
    let pane = state.hits.panes[0].clone();
    let down = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + 1,
        row: pane.inner_rect.y,
        modifiers: KeyModifiers::CONTROL,
    };
    let outcome = state.handle_input(vec![InputEvent::Mouse(down)]);
    assert!(
        matches!(&outcome.actions[..], [ShellAction::OpenSafeWebUrl(url)]
        if url == "https://example.test/")
    );
    assert!(state.pending_requests.is_empty());

    for kind in [
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        let outcome = state.handle_input(vec![InputEvent::Mouse(MouseEvent {
            kind,
            modifiers: KeyModifiers::empty(),
            ..down
        })]);
        assert!(outcome.actions.is_empty());
    }
    assert!(!state.url_click_consumes_until_up);

    let ordinary = state.handle_input(vec![InputEvent::Mouse(MouseEvent {
        modifiers: KeyModifiers::empty(),
        ..down
    })]);
    assert!(matches!(
        &ordinary.actions[..],
        [
            ShellAction::Core(CoreCommand::PaneInput { .. }),
            ShellAction::Endpoint { .. }
        ]
    ));
}

#[test]
fn ctrl_click_without_a_web_link_keeps_normal_pane_mouse_routing() {
    for (url, mouse_reporting) in [
        (None, false),
        (None, true),
        (Some("file:///tmp/test"), true),
    ] {
        let mut state = state_with_snapshot(snapshot());
        let mut paint = surface();
        paint.panes[0].mouse_reporting = mouse_reporting;
        if let Some(url) = url {
            paint.frame.hyperlinks.push(url.into());
            paint.frame.cells[1].hyperlink = Some(0);
        }
        state.set_surface(paint);
        state.compose(106, 20).expect("pane frame");
        let pane = &state.hits.panes[0];
        let down = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: pane.inner_rect.x + 1,
            row: pane.inner_rect.y,
            modifiers: KeyModifiers::CONTROL,
        };
        let outcome = state.handle_input(vec![InputEvent::Mouse(down)]);
        assert!(
            matches!(outcome.actions.last(), Some(ShellAction::Endpoint { request, .. })
            if matches!(&request.action, crate::actions::Action::PaneFocus(_)))
        );
        assert!(!state.url_click_consumes_until_up);
        if mouse_reporting {
            assert!(matches!(&outcome.actions[..],
            [ShellAction::Core(CoreCommand::PaneInput { events, .. }), ShellAction::Endpoint { .. }] if matches!(
                &events[..],
                [PaneInput::Mouse { modifiers, .. }] if *modifiers == KeyModifiers::CONTROL
            )));
            let outcome = state.handle_input(vec![InputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                ..down
            })]);
            assert!(matches!(
                &outcome.actions[..],
                [ShellAction::Core(CoreCommand::PaneInput { .. })]
            ));
        } else {
            assert_eq!(outcome.actions.len(), 1);
            assert!(state.selection.range.is_some());
        }
    }
}

#[test]
fn client_double_click_selects_word_and_copies_only_after_release() {
    for release_before_response in [false, true] {
        let mut state = word_drag_state();
        let initial = start_word_drag(&mut state);
        let release = MouseEventKind::Up(MouseButton::Left);
        if release_before_response {
            assert!(word_drag_mouse(&mut state, release, 0, 8)
                .actions
                .is_empty());
        }
        let mut actions = word_row_reply(&mut state, &initial, "alpha bravo charlie");
        if !release_before_response {
            assert!(actions.is_empty(), "holding the second press must not copy");
            assert!(state.selection.range.as_ref().unwrap().is_in_progress());
            state.tick_selection(std::time::Instant::now() + std::time::Duration::from_secs(1));
            assert!(state.selection.range.as_ref().unwrap().is_visible());
            assert!(state.visible_notice.is_none());
            actions = word_drag_mouse(&mut state, release, 0, 8).actions;
        }
        assert!(state.selection.range.as_ref().unwrap().is_finalized());
        assert_eq!(
            state.selection.range.as_ref().unwrap().ordered_cells(),
            ((0, 6), (0, 10))
        );
        assert!(
            word_drag_mouse(&mut state, release, 0, 8)
                .actions
                .is_empty(),
            "copy only once"
        );
        assert!(
            matches!(&actions[..], [ShellAction::Endpoint { request, .. }]
                if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
                    if params.anchor.col == 6 && params.cursor.col == 10))
        );
        let copied = word_row_reply(&mut state, &word_read_id(&actions), "bravo");
        assert!(matches!(&copied[..], [ShellAction::ClipboardWrite(bytes)] if bytes == b"bravo"));
        assert!(
            state
                .tick_selection(state.selection.highlight_clear_deadline.unwrap())
                .repaint
        );
        assert!(state.selection.range.is_none());
    }
}

fn word_drag_state() -> ShellState {
    let config = Config::default();
    let mut state = ShellState::new(ShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    let mut surface = surface();
    let buffer = Buffer::with_lines([
        "alpha bravo charlie",
        "delta echo foxtrot ",
        "golf hotel india   ",
    ]);
    surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
    surface.panes[0].rect.width = 19;
    surface.panes[0].rect.height = 3;
    surface.panes[0].inner_rect = surface.panes[0].rect;
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    state
}

fn word_drag_mouse(
    state: &mut ShellState,
    kind: MouseEventKind,
    row: u16,
    col: u16,
) -> InputOutcome {
    let pane = state.hits.panes[0].clone();
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind,
        column: pane.inner_rect.x + col,
        row: pane.inner_rect.y + row,
        modifiers: KeyModifiers::empty(),
    })])
}

fn word_read_id(actions: &[ShellAction]) -> String {
    actions
        .iter()
        .find_map(|action| match action {
            ShellAction::Endpoint { request, .. }
                if matches!(request.action, crate::actions::Action::PaneSelectionRead(_)) =>
            {
                Some(request.id.clone())
            }
            _ => None,
        })
        .expect("selection read")
}

fn word_row_reply(state: &mut ShellState, id: &str, text: &str) -> Vec<ShellAction> {
    state
        .handle_endpoint_result(
            "boot-1",
            id,
            Ok(crate::actions::ActionResult::PaneSelection {
                pane_id: "pane_1".into(),
                text: text.into(),
            }),
        )
        .1
}

fn start_word_drag(state: &mut ShellState) -> String {
    word_drag_mouse(state, MouseEventKind::Down(MouseButton::Left), 0, 8);
    word_drag_mouse(state, MouseEventKind::Up(MouseButton::Left), 0, 8);
    assert!(
        state.selection.range.is_none(),
        "plain clicks must not select"
    );
    let second = word_drag_mouse(state, MouseEventKind::Down(MouseButton::Left), 0, 8);
    assert!(second.actions.iter().any(|action| matches!(action, ShellAction::Endpoint { request, .. }
        if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
            if params.anchor.col == 0 && params.cursor.col == state.hits.panes[0].inner_rect.width - 1))));
    word_read_id(&second.actions)
}

#[test]
fn double_click_drag_selects_whole_words_in_both_directions() {
    let mut state = word_drag_state();
    let initial = start_word_drag(&mut state);
    word_row_reply(&mut state, &initial, "alpha bravo charlie");
    for (col, expected) in [
        (14, ((0, 6), (0, 18))),
        (2, ((0, 0), (0, 10))),
        (8, ((0, 6), (0, 10))),
        (11, ((0, 6), (0, 11))),
        (16, ((0, 6), (0, 18))),
    ] {
        let motion = word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 0, col);
        assert!(
            motion.actions.is_empty(),
            "reuse the row while dragging within it"
        );
        assert_eq!(
            state.selection.range.as_ref().unwrap().ordered_cells(),
            expected
        );
    }
    let released = word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 0, 16);
    assert!(matches!(released.actions.as_slice(),
        [ShellAction::Endpoint { request, .. }]
        if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
            if params.anchor.col == 6 && params.cursor.col == 18)));
    assert!(state.selection.range.is_none());
}

#[test]
fn double_click_drag_waits_for_latest_row_before_copying() {
    for release_before_anchor in [false, true] {
        let mut state = word_drag_state();
        let initial = start_word_drag(&mut state);
        if !release_before_anchor {
            assert!(word_row_reply(&mut state, &initial, "alpha bravo charlie").is_empty());
        }
        let first_motion =
            word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 1, 8);
        for col in [1, 3, 7] {
            assert!(
                word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 2, col)
                    .actions
                    .is_empty()
            );
        }
        assert!(
            word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 2, 7)
                .actions
                .is_empty()
        );
        let final_read = if release_before_anchor {
            word_row_reply(&mut state, &initial, "alpha bravo charlie")
        } else {
            word_row_reply(
                &mut state,
                &word_read_id(&first_motion.actions),
                "delta echo foxtrot",
            )
        };
        assert!(
            matches!(&final_read[..], [ShellAction::Endpoint { request, .. }]
            if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
                if params.anchor.row == 2 && params.cursor.row == 2))
        );
        let copy = word_row_reply(&mut state, &word_read_id(&final_read), "golf hotel india");
        assert!(matches!(&copy[..], [ShellAction::Endpoint { request, .. }]
            if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
                if params.anchor == crate::actions::PaneTextPoint { row: 0, col: 6 }
                    && params.cursor == crate::actions::PaneTextPoint { row: 2, col: 9 })));
        let copied = word_row_reply(
            &mut state,
            &word_read_id(&copy),
            "bravo charlie\ndelta echo foxtrot\ngolf hotel",
        );
        assert!(matches!(&copied[..], [ShellAction::ClipboardWrite(bytes)]
            if bytes == b"bravo charlie\ndelta echo foxtrot\ngolf hotel"));
    }
}

#[test]
fn double_click_drag_ignores_row_reply_after_typing_or_new_click() {
    for typing in [false, true] {
        let mut state = word_drag_state();
        let initial = start_word_drag(&mut state);
        word_row_reply(&mut state, &initial, "alpha bravo charlie");
        let drag = word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 1, 8);
        let row_id = word_read_id(&drag.actions);
        if typing {
            state.handle_input_bytes(b"x");
        } else {
            word_drag_mouse(&mut state, MouseEventKind::Down(MouseButton::Left), 0, 0);
            word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 0, 0);
        }
        assert!(word_row_reply(&mut state, &row_id, "delta echo foxtrot").is_empty());
        assert!(state.selection.range.is_none());
    }
}

#[test]
fn double_click_drag_survives_focus_lag_after_anchor_reply() {
    let mut state = word_drag_state();
    let initial = start_word_drag(&mut state);
    word_row_reply(&mut state, &initial, "alpha bravo charlie");
    let mut lagging = snapshot();
    lagging.focused_pane_id = None;
    lagging.panes[0].focused = false;
    state.set_snapshot(Box::new(lagging));
    assert!(state.selection.range.is_some());
    word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 0, 14);
    assert_eq!(
        state.selection.range.as_ref().unwrap().ordered_cells(),
        ((0, 6), (0, 18))
    );
    let released = word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 0, 14);
    assert_eq!(released.actions.len(), 1);
}

#[test]
fn double_click_drag_invalidates_cached_boundaries_outside_selected_cells() {
    let mut state = word_drag_state();
    let initial = start_word_drag(&mut state);
    word_row_reply(&mut state, &initial, "alpha bravo charlie");
    let mut changed = state.surface.as_ref().unwrap().clone();
    changed.surface_revision += 1;
    changed.panes[0].content_revision += 2;
    changed.frame.cells[14].symbol = " ".into();
    state.set_surface(changed);
    assert!(
        state.selection.range.is_none(),
        "unchanged selected cells do not validate cached boundaries outside the selection"
    );
    assert!(
        word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 0, 14)
            .actions
            .is_empty()
    );
    assert!(
        word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 0, 14)
            .actions
            .is_empty()
    );
    assert!(state.selection.range.is_none());
}

#[test]
fn same_boot_word_selection_tracks_content_changes() {
    for content_changed in [false, true] {
        let mut state = word_drag_state();
        let initial = start_word_drag(&mut state);
        word_row_reply(&mut state, &initial, "alpha bravo charlie");
        let mut next_surface = state.surface.as_ref().unwrap().clone();
        if content_changed {
            next_surface.panes[0].content_revision += 2;
            next_surface.frame.cells[14].symbol = " ".into();
        }
        let snapshot = state.endpoint.snapshot.as_ref().unwrap().clone();
        state.set_snapshot(snapshot);
        state.set_surface(next_surface);

        assert_eq!(state.selection.range.is_some(), !content_changed);
        assert_eq!(state.selection.word_gesture.is_some(), !content_changed);
    }
}

#[test]
fn double_click_release_ignores_reply_after_focus_or_content_changes() {
    for focus_changed in [false, true] {
        let mut state = word_drag_state();
        let initial = start_word_drag(&mut state);
        word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 0, 8);
        if focus_changed {
            let mut lagging = snapshot();
            lagging.focused_pane_id = None;
            lagging.panes[0].focused = false;
            state.set_snapshot(Box::new(lagging));
            let mut unfocused = snapshot();
            unfocused.focused_pane_id = Some("pane_2".into());
            unfocused.panes[0].focused = false;
            let mut other = unfocused.panes[0].clone();
            other.pane_id = "pane_2".into();
            other.focused = true;
            unfocused.panes.push(other);
            state.set_snapshot(Box::new(unfocused));
        } else {
            let mut changed = state.surface.as_ref().unwrap().clone();
            changed.surface_revision += 1;
            changed.panes[0].content_revision += 2;
            state.set_surface(changed);
        }
        assert!(
            word_row_reply(&mut state, &initial, "alpha bravo charlie").is_empty(),
            "a stale released gesture must not copy"
        );
        assert!(state.selection.range.is_none());
    }
}

#[test]
fn double_click_drag_resize_cancels_pending_word_lookup() {
    for anchor_ready in [false, true] {
        let mut state = word_drag_state();
        let initial = start_word_drag(&mut state);
        let pending = if anchor_ready {
            word_row_reply(&mut state, &initial, "alpha bravo charlie");
            let motion = word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 1, 8);
            word_read_id(&motion.actions)
        } else {
            initial
        };
        word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 1, 8);
        let mut resized = state.surface.as_ref().unwrap().clone();
        resized.surface_revision += 1;
        resized.panes[0].rect.width += 5;
        resized.panes[0].inner_rect.width += 5;
        state.set_surface(resized);
        assert!(word_row_reply(&mut state, &pending, "alpha bravo charlie extra").is_empty());
        assert!(
            state.selection.range.is_none(),
            "a late reply must not restore a resized selection"
        );
        assert!(state.selection.autoscroll.is_none());
    }
}

#[test]
fn double_click_drag_autoscroll_keeps_absolute_word_anchor() {
    let mut state = word_drag_state();
    state.hits.panes[0].scroll = Some(crate::pane::ScrollMetrics {
        max_offset_from_bottom: 10,
        offset_from_bottom: 5,
        viewport_rows: 3,
    });
    let initial = start_word_drag(&mut state);
    word_row_reply(&mut state, &initial, "alpha bravo charlie");
    word_drag_mouse(&mut state, MouseEventKind::Drag(MouseButton::Left), 0, 14);
    let tick = state.tick_selection(state.selection.autoscroll_deadline.unwrap());
    word_row_reply(
        &mut state,
        &word_read_id(&tick.actions),
        "delta echo foxtrot",
    );
    assert_eq!(
        state.selection.range.as_ref().unwrap().ordered_cells(),
        ((4, 11), (5, 10))
    );
    let released = word_drag_mouse(&mut state, MouseEventKind::Up(MouseButton::Left), 0, 14);
    assert!(matches!(released.actions.as_slice(),
        [ShellAction::Endpoint { request, .. }]
        if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
            if params.anchor.row == 4 && params.cursor.row == 5)));
    assert!(state.selection.range.is_none());
    assert!(state.selection.autoscroll.is_none());
}

#[test]
fn pane_content_updates_preserve_live_ranges_until_geometry_or_screen_changes() {
    let mut state = state_with_snapshot(snapshot());
    let surface_at = |surface_revision, content_revision, alternate_screen_active| {
        let mut surface = surface();
        surface.surface_revision = surface_revision;
        surface.panes[0].content_revision = content_revision;
        surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
            offset_from_bottom: 0,
            max_offset_from_bottom: 11,
            viewport_rows: 2,
        });
        surface.panes[0].alternate_screen_active = alternate_screen_active;
        surface
    };
    state.set_surface(surface_at(1, 0, true));
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].clone();
    let mouse = |kind, column, row| {
        InputEvent::Mouse(crossterm::event::MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        })
    };

    state.handle_input(vec![mouse(
        MouseEventKind::Down(MouseButton::Left),
        pane.inner_rect.x,
        pane.inner_rect.y + 1,
    )]);
    let mut updated_surface = surface_at(2, 2, true);
    updated_surface.frame.cells[0].symbol = "W".into();
    state.set_surface(updated_surface);
    state.compose(106, 20).expect("updated frame");

    let drag = state.handle_input(vec![mouse(
        MouseEventKind::Drag(MouseButton::Left),
        pane.inner_rect.x + 1,
        pane.inner_rect.y + 1,
    )]);

    assert!(drag.repaint || state.selection.repaint_deadline.is_some());
    let selection = state.selection.range.as_ref().expect("visible selection");
    assert!(selection.is_visible());
    assert_eq!(selection.ordered_cells(), ((12, 0), (12, 1)));

    let mut replaced_surface = surface_at(3, 4, true);
    replaced_surface.frame.cells[4].symbol = "X".into();
    state.set_surface(replaced_surface);
    assert_eq!(
        state.selection.range.as_ref().unwrap().ordered_cells(),
        ((12, 0), (12, 1))
    );

    // The selected row can leave the viewport during a drag. A later surface,
    // including an in-flight content revision, must keep that absolute range.
    let mut scrolled = surface_at(4, 5, true);
    scrolled.panes[0]
        .scroll
        .as_mut()
        .unwrap()
        .offset_from_bottom = 2;
    state.set_surface(scrolled);
    assert!(state.selection.range.as_ref().unwrap().is_in_progress());
    assert_eq!(
        state.selection.range.as_ref().unwrap().ordered_cells(),
        ((12, 0), (12, 1))
    );

    for (surface_revision, content_revision, width, alternate_screen_active) in
        [(5, 6, 4, false), (6, 8, 3, false)]
    {
        state.selection.range = Some(crate::selection::Selection::absolute_anchor(
            "pane_1".to_owned(),
            (12, 0),
        ));
        let mut changed_surface =
            surface_at(surface_revision, content_revision, alternate_screen_active);
        changed_surface.panes[0].inner_rect.width = width;
        changed_surface.panes[0].alternate_screen_active = alternate_screen_active;
        state.set_surface(changed_surface);
        assert!(state.selection.range.is_none());
    }
}

#[test]
fn pane_mouse_input_keeps_stable_target_and_endpoint_encoding() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].mouse_reporting = true;
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].clone();

    let click = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x + 2,
        row: pane.inner_rect.y + 1,
        modifiers: KeyModifiers::ALT,
    })]);
    let [ShellAction::Core(CoreCommand::PaneInput { pane_id, events }), ShellAction::Endpoint { .. }] =
        &click.actions[..]
    else {
        panic!("pane application click should use targeted canonical input");
    };
    assert_eq!(pane_id, "pane_1");
    assert!(matches!(
        &events[..],
        [PaneInput::Mouse {
            kind: crate::protocol::ClientMouseKind::Down(
                crate::protocol::ClientMouseButton::Left
            ),
            position: MousePosition { column: 2, row: 1, pixels: None },
            modifiers,
            ..
        }] if *modifiers == KeyModifiers::ALT
    ));
    let moved = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Moved,
        column: 0,
        row: state.hits.new_tab.y,
        modifiers: KeyModifiers::ALT,
    })]);
    assert!(moved.actions.is_empty());
    assert!(state.pane_mouse_gesture.is_some());
    state.hits.panes.clear();
    let release = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: 0,
        row: 0,
        modifiers: KeyModifiers::ALT,
    })]);
    assert!(matches!(
        &release.actions[..],
        [ShellAction::Core(CoreCommand::PaneInput { pane_id, events })]
            if pane_id == "pane_1"
                && matches!(
                    &events[..],
                    [PaneInput::Mouse {
                        kind: crate::protocol::ClientMouseKind::Up(
                            crate::protocol::ClientMouseButton::Left
                        ),
                        ..
                    }]
                )
    ));
    assert!(state.pane_mouse_gesture.is_none());
}

#[test]
fn pane_pixel_mouse_preserves_pane_relative_pixel_coordinates() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].mouse_reporting = true;
    surface.panes[0].sgr_pixel_mouse = true;
    surface.panes[0].pixel_width = 39;
    surface.panes[0].pixel_height = 38;
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].clone();
    let geometry =
        crate::client::host_terminal::HostGeometry::new(106, 20, 1060, 400).expect("host geometry");
    let x = u32::from(pane.inner_rect.x) * 10 + 21;
    let y = u32::from(pane.inner_rect.y) * 20 + 21;
    let report = format!("\x1b[<0;{x};{y}M");

    let outcome = state.handle_input([geometry
        .pixel_mouse(crate::raw_input::parse_sgr_mouse_report(report.as_bytes()).unwrap())
        .unwrap()]);
    assert!(matches!(
        &outcome.actions[..],
        [ShellAction::Core(CoreCommand::PaneInput { pane_id, events }), ShellAction::Endpoint { .. }]
            if pane_id == "pane_1"
                && matches!(
                    &events[..],
                    [PaneInput::Mouse {
                        kind: crate::protocol::ClientMouseKind::Down(
                            crate::protocol::ClientMouseButton::Left
                        ),
                        position: MousePosition { pixels: Some(crate::input::mouse::Pixels {x: 20, y: 20, ..}), .. },
                        ..
                    }]
                )
    ));

    let lost = state.handle_input(vec![InputEvent::OuterFocusLost]);
    assert!(matches!(
        &lost.actions[..],
        [
            ShellAction::Core(CoreCommand::PaneInput { pane_id, events }),
            ShellAction::Core(CoreCommand::Focus { focused: false })
        ] if pane_id == "pane_1" && matches!(
            &events[..],
            [PaneInput::Mouse {
                kind: crate::protocol::ClientMouseKind::Up(
                    crate::protocol::ClientMouseButton::Left
                ),
                position: MousePosition { pixels: Some(crate::input::mouse::Pixels {x: 20, y: 20, ..}), .. },
                ..
            }]
        )
    ));
}

#[test]
fn pixel_coordinates_only_apply_to_their_own_event_in_a_batch() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].mouse_reporting = true;
    surface.panes[0].sgr_pixel_mouse = true;
    surface.panes[0].pixel_width = 39;
    surface.panes[0].pixel_height = 38;
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let inner = state.hits.panes[0].inner_rect;
    let geometry = crate::client::host_terminal::HostGeometry::new(106, 20, 1060, 400).unwrap();
    let x = u32::from(inner.x) * 10 + 21;
    let y = u32::from(inner.y) * 20 + 21;
    let report =
        crate::raw_input::parse_sgr_mouse_report(format!("\x1b[<35;{x};{y}M").as_bytes()).unwrap();
    let outside = crate::raw_input::parse_sgr_mouse_report(b"\x1b[<35;1061;1M").unwrap();
    assert!(geometry.pixel_mouse(outside).is_none());
    let outcome = state.handle_input([
        geometry.pixel_mouse(report).unwrap(),
        InputEvent::Mouse(report.at_cell(inner.x + 2, inner.y + 1)),
    ]);
    let [ShellAction::Core(CoreCommand::PaneInput { events, .. })] = &outcome.actions[..] else {
        panic!("expected one batch of pane mouse events");
    };
    assert!(matches!(
        &events[..],
        [
            PaneInput::Mouse {
                position: MousePosition {
                    column: 2,
                    row: 1,
                    pixels: Some(_)
                },
                ..
            },
            PaneInput::Mouse {
                position: MousePosition {
                    column: 2,
                    row: 1,
                    pixels: None
                },
                ..
            },
        ]
    ));
}

#[test]
fn right_click_forwards_the_complete_gesture_without_a_pane_menu() {
    use crate::protocol::{ClientMouseButton, ClientMouseKind};

    for (reporting, modifiers) in [(true, KeyModifiers::ALT), (false, KeyModifiers::empty())] {
        let mut state = state_with_snapshot(snapshot());
        let mut surface = surface();
        surface.panes[0].mouse_reporting = reporting;
        state.set_surface(surface);
        state.compose(106, 20).expect("composed frame");
        let pane = state.hits.panes[0].inner_rect;

        for (kind, expected, (column, row)) in [
            (
                MouseEventKind::Down(MouseButton::Right),
                ClientMouseKind::Down(ClientMouseButton::Right),
                (pane.x + 1, pane.y),
            ),
            (
                MouseEventKind::Drag(MouseButton::Right),
                ClientMouseKind::Drag(ClientMouseButton::Right),
                (0, 0),
            ),
            (
                MouseEventKind::Up(MouseButton::Right),
                ClientMouseKind::Up(ClientMouseButton::Right),
                (0, 0),
            ),
        ] {
            let outcome = state.handle_input(vec![InputEvent::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers,
            })]);
            assert!(matches!(
                &outcome.actions[..],
                [ShellAction::Core(CoreCommand::PaneInput { pane_id, events }), ..] if pane_id == "pane_1"
                    && matches!(&events[..], [PaneInput::Mouse { kind, modifiers: actual, .. }]
                        if *kind == expected && *actual == modifiers)
            ));
            assert!(state.overlay.is_none());
            assert_eq!(
                state.pane_mouse_gesture.is_some(),
                kind != MouseEventKind::Up(MouseButton::Right)
            );
        }
    }
}

#[test]
fn tab_click_waits_for_release_and_drag_reorders_by_stable_id() {
    let mut projected = snapshot();
    for index in 2..=3 {
        let mut tab = projected.tabs[0].clone();
        tab.tab_id = format!("tab_{index}");
        tab.label = index.to_string();
        tab.focused = false;
        projected.tabs.push(tab);
    }
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.set_surface(surface());
    state.compose(106, 20).expect("three tabs");
    let first = state.hits.tabs[0].0;
    let third = state.hits.tabs[2].0;

    let down = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: first.x + 1,
        row: first.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(down.actions.is_empty());
    let drag = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: third.right().saturating_sub(1),
        row: third.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(drag.repaint);
    assert!(matches!(
        state.chrome_drag,
        Some(ChromeDrag::Tab {
            ref tab_id,
            insert_index: Some(3),
            ..
        }) if tab_id == "tab_1"
    ));
    let frame = state.compose(106, 20).expect("tab drop indicator");
    assert!(frame_rows(&frame)[usize::from(first.y)].contains('│'));

    let release = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: third.right().saturating_sub(1),
        row: third.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let [ShellAction::Endpoint { request, .. }] = &release.actions[..] else {
        panic!("tab drag should use endpoint API");
    };
    assert!(matches!(
        &request.action,
        crate::actions::Action::TabMove(params)
            if params.tab_id == "tab_1" && params.insert_index == 3
    ));

    state.compose(106, 20).expect("tabs after drag");
    let second = state.hits.tabs[1].0;
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: second.x + 1,
        row: second.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let click = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: second.x + 1,
        row: second.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        &click.actions[0],
        ShellAction::Endpoint { request, .. }
            if matches!(&request.action, crate::actions::Action::TabFocus(target) if target.tab_id == "tab_2")
    ));
}

#[test]
fn tab_drag_clears_its_drop_target_after_leaving_the_tab_row() {
    let mut projected = snapshot();
    for index in 2..=3 {
        let mut tab = projected.tabs[0].clone();
        tab.tab_id = format!("tab_{index}");
        tab.label = index.to_string();
        tab.focused = false;
        projected.tabs.push(tab);
    }
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.set_surface(surface());
    state.compose(106, 20).expect("three tabs");
    let first = state.hits.tabs[0].0;
    let third = state.hits.tabs[2].0;
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: first.x + 1,
        row: first.y,
        modifiers: KeyModifiers::empty(),
    })]);
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: third.x,
        row: third.y,
        modifiers: KeyModifiers::empty(),
    })]);
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: third.x,
        row: third.y + 1,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        state.chrome_drag,
        Some(ChromeDrag::Tab {
            insert_index: None,
            ..
        })
    ));
    let release = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: third.x,
        row: third.y + 1,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(release.actions.is_empty());
}

#[test]
fn tab_wheel_switches_tabs_without_changing_overflow_scroll() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.compose(106, 20).expect("tab bar");
    let tab = state.hits.tabs[0].0;

    let outcome = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: tab.x,
        row: tab.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        &outcome.actions[..],
        [ShellAction::Endpoint { request, .. }]
            if matches!(
                &request.action,
                crate::actions::Action::TabFocus(target) if target.tab_id == "tab_1"
            )
    ));
    assert_eq!(state.tab_bar.scroll, 0);
    state.compose(106, 20).expect("tab bar after wheel");
    assert!(state.hits.tabs.iter().any(|(_, tab_id)| tab_id == "tab_1"));
}

#[test]
fn context_menu_keyboard_and_outside_click_are_client_owned() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.compose(106, 20).expect("composed frame");
    let tab = state.hits.tabs[0].0;
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: tab.x + 1,
        row: tab.y,
        modifiers: KeyModifiers::empty(),
    })]);
    state.compose(106, 20).expect("tab context menu");
    let moved = state.handle_input_bytes(b"\x1b[B");
    assert!(moved.repaint);
    assert!(matches!(
        state.overlay,
        Some(Overlay::ContextMenu(ContextMenuOverlay {
            highlighted: 1,
            ..
        }))
    ));
    let text = state.handle_input(vec![InputEvent::Text("not pane input".into())]);
    assert!(text.actions.is_empty());
    let paste = state.handle_input(vec![InputEvent::Paste("not pane input".into())]);
    assert!(paste.actions.is_empty());
    let outside = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 105,
        row: 19,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(outside.repaint);
    assert!(state.overlay.is_none());
}
