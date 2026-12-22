use super::*;
use crate::actions::ScrollTarget;
use crate::client::shell::local_scroll::LocalScrollTarget;

#[test]
fn pasted_help_and_copy_queries_normalize_single_line_text() {
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.overlay = Some(Overlay::Help(HelpOverlay {
        query: TextEditor::default(),
        search_focused: true,
        scroll: 0,
    }));

    assert!(state.insert_overlay_text("work\nspace"));
    assert!(matches!(
        state.overlay,
        Some(Overlay::Help(HelpOverlay { ref query, .. }))
            if query.as_str() == "work space"
    ));

    state.overlay = None;
    state.mode = ShellMode::Copy;
    state.copy_mode = Some(CopyModeState {
        pane_id: "pane_1".into(),
        content_revision: 0,
        viewport: copy_mode::CopyViewport::new(80, 24, 0, 0, (0, 0)),
        alternate_screen_active: false,
        selection: None,
        search_prompt: Some(CopySearchPrompt {
            direction: crate::actions::PaneCopySearchDirection::Forward,
            query: TextEditor::default(),
        }),
        search_query: String::new(),
        search_direction: None,
        search_matches: Vec::new(),
        search_total: 0,
        search_current: None,
        search_current_global: None,
        search_generation: 0,
    });

    assert!(state.insert_copy_search_text("needle\r\n"));
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .and_then(|copy_mode| copy_mode.search_prompt.as_ref())
            .map(|prompt| prompt.query.as_str()),
        Some("needle ")
    );
}

#[test]
fn client_selection_uses_host_background_and_repaints_when_it_changes() {
    use crate::terminal::{DefaultColorKind, RgbColor};
    use ratatui::style::Color;

    let mut config = ShellConfig::from_config(&Config::default());
    config.palette = Palette::terminal();
    let mut state = ShellState::new(config);
    state.set_snapshot(Box::new(snapshot()));
    state.set_surface(surface());
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].clone();
    for (kind, column) in [
        (MouseEventKind::Down(MouseButton::Left), pane.inner_rect.x),
        (
            MouseEventKind::Drag(MouseButton::Left),
            pane.inner_rect.x + 2,
        ),
    ] {
        state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
            kind,
            column,
            row: pane.inner_rect.y,
            modifiers: KeyModifiers::empty(),
        })]);
    }
    let cell_index = usize::from(pane.inner_rect.y) * 106 + usize::from(pane.inner_rect.x);
    let fallback = state.compose(106, 20).expect("fallback frame");
    assert_eq!(
        fallback.cells[cell_index].bg,
        crate::protocol::color_to_u32(Color::DarkGray)
    );
    for (background, selected_bg, selected_fg) in [
        ((237, 237, 234), (171, 171, 168), (0, 0, 0)),
        ((26, 27, 38), (90, 91, 99), (255, 255, 255)),
    ] {
        let (r, g, b) = background;
        let outcome = state.handle_input(vec![InputEvent::HostDefaultColor {
            kind: DefaultColorKind::Background,
            color: RgbColor { r, g, b },
        }]);
        assert!(outcome
            .actions
            .iter()
            .any(|action| matches!(action, ShellAction::Core(CoreCommand::HostTheme { .. }))));
        let frame = state.compose(106, 20).expect("host-colored selection");
        let cell = &frame.cells[cell_index];
        assert_eq!(
            cell.bg,
            crate::protocol::color_to_u32(Color::Rgb(selected_bg.0, selected_bg.1, selected_bg.2))
        );
        assert_eq!(
            cell.fg,
            crate::protocol::color_to_u32(Color::Rgb(selected_fg.0, selected_fg.1, selected_fg.2))
        );
        assert!(
            outcome.repaint,
            "host background changes must repaint selection"
        );
    }
}

#[test]
fn client_mouse_selection_highlights_and_copies_through_endpoint_extraction() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].clone();

    let down = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x,
        row: pane.inner_rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        &down.actions[..],
        [ShellAction::Endpoint(request)]
            if matches!(
                &request.action,
                crate::actions::Action::PaneFocus(target) if target.pane_id == "pane_1"
            )
    ));
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(|selection| !selection.is_visible()));

    let drag = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: pane.inner_rect.x + 2,
        row: pane.inner_rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(drag.repaint || state.selection.repaint_deadline.is_some());
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(crate::selection::Selection::is_visible));
    let selected = state.compose(106, 20).expect("selected frame");
    let selected_cell =
        &selected.cells[usize::from(pane.inner_rect.y) * 106 + usize::from(pane.inner_rect.x)];
    assert_ne!(
        selected_cell.bg,
        crate::protocol::color_to_u32(ratatui::style::Color::Reset)
    );

    let release = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: pane.inner_rect.x + 2,
        row: pane.inner_rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(state.selection.range.is_none());
    let request = endpoint_request(release.actions);
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneSelectionRead(params)
            if params.pane_id == "pane_1"
                && params.anchor == crate::actions::PaneTextPoint { row: 0, col: 0 }
                && params.cursor == crate::actions::PaneTextPoint { row: 0, col: 2 }
                && params.content_revision.is_none()
    ));

    let (repaint, actions) = state.handle_endpoint_result(
        request.context,
        Ok(crate::actions::ActionResult::PaneSelection {
            pane_id: "pane_1".into(),
            text: "LIV".into(),
        }),
    );
    assert!(!repaint);
    assert!(matches!(
        &actions[..],
        [ShellAction::ClipboardWrite(bytes)] if bytes == b"LIV"
    ));
    assert!(
        state.visible_notice.is_none(),
        "feedback must wait for clipboard dispatch"
    );
}

#[test]
fn clipboard_feedback_is_client_local_and_respects_config() {
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    let before = std::time::Instant::now();
    assert!(state.show_copy_notice());
    let notice = state.visible_notice.as_ref().unwrap();
    assert_eq!(notice.key.kind, NoticeKind::Clipboard);
    assert_eq!(notice.title, "copied to clipboard");
    let lifetime = state.config.toast.duration();
    assert!(notice.deadline >= before + lifetime);
    assert!(notice.deadline <= std::time::Instant::now() + lifetime);
    assert!(state.show_copy_notice(), "repeat copies refresh the notice");
    state.config.toast.clipboard_enabled = false;
    state.visible_notice = None;
    assert!(!state.show_copy_notice());
    assert!(state.visible_notice.is_none());
}

#[test]
fn selection_edge_drag_requests_scroll_and_timer_continues_it() {
    let mut state = state_with_snapshot(snapshot());
    // The top tab bar gives the pointer a screen row above the pane.
    state.config.tab_bar_position = TabBarPositionConfig::Top;
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let pane = state.hits.panes[0].clone();
    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane.inner_rect.x,
        row: pane.inner_rect.y + 1,
        modifiers: KeyModifiers::empty(),
    })]);
    let drag = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: pane.inner_rect.x,
        row: pane.inner_rect.y.saturating_sub(1),
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        &drag.actions[..],
        [ShellAction::Endpoint(request)]
            if matches!(
                &request.action,
                crate::actions::Action::PaneScroll(params)
                    if params.target == ScrollTarget::FromBottom(3)
            )
    ));
    let context = endpoint_request(drag.actions).context;
    let now = std::time::Instant::now();
    state.selection.autoscroll_deadline = Some(now);
    let tick = state.tick_selection(now);
    assert!(tick.actions.is_empty());
    let (_, next_scroll) = state.handle_endpoint_result(context, Ok(pane_scroll_result()));
    assert!(matches!(
        &next_scroll[..],
        [ShellAction::Endpoint(request)]
            if matches!(
                &request.action,
                crate::actions::Action::PaneScroll(params)
                    if params.target == ScrollTarget::FromBottom(4)
            )
    ));
}

#[test]
fn keyboard_copy_mode_owns_cursor_selection_copy_and_scroll_to_bottom() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");

    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);
    assert_eq!(state.mode, ShellMode::Copy);
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|mode| mode.viewport.cursor.row),
        Some(21)
    );
    assert!(matches!(
        endpoint_request(enter.actions).action,
        crate::actions::Action::PaneCopyEnter(p) if p.pane_id == "pane_1"
    ));

    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('a'),
        KeyModifiers::CONTROL,
    ))]);
    assert_eq!(state.mode, ShellMode::Prefix);
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert_eq!(state.mode, ShellMode::Copy);

    let page = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::PageUp,
        KeyModifiers::empty(),
    ))]);
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|mode| mode.viewport.cursor.row),
        Some(20)
    );
    assert!(matches!(
        &page.actions[..],
        [ShellAction::Endpoint(request)]
            if matches!(
                &request.action,
                crate::actions::Action::PaneScroll(params)
                    if params.target == ScrollTarget::Delta(-1)
            )
    ));
    let context = endpoint_request(page.actions).context;

    let top = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('g'),
        KeyModifiers::empty(),
    ))]);
    assert!(top.actions.is_empty());
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|mode| mode.viewport.cursor.row),
        Some(0)
    );
    let (_, top_actions) = state.handle_endpoint_result(context, Ok(pane_scroll_result()));
    let request = endpoint_request(top_actions);
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneScroll(params)
            if params.pane_id == "pane_1" && params.target == ScrollTarget::Top
    ));
    state.handle_endpoint_result(request.context, Ok(pane_scroll_result()));

    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('v'),
        KeyModifiers::empty(),
    ))]);
    let motion = state.handle_input_bytes(b"l");
    finish_copy_right(&mut state, motion.actions, 1);
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(crate::selection::Selection::is_visible));

    let copy = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('y'),
        KeyModifiers::empty(),
    ))]);
    assert_eq!(state.mode, ShellMode::Terminal);
    assert!(state.copy_mode.is_none());
    assert!(state.selection.range.is_none());
    let [ShellAction::Endpoint(read), ShellAction::Endpoint(exit)] = &copy.actions[..] else {
        panic!("selection read must precede history cleanup")
    };
    assert!(
        matches!(&read.action, crate::actions::Action::PaneSelectionRead(params)
        if params.content_revision.is_none())
    );
    assert!(
        matches!(&exit.action, crate::actions::Action::PaneCopyExit(p)
        if p.pane_id == "pane_1")
    );
}

fn copy_viewport_state(position: TabBarPositionConfig, offset: u64, cursor_y: u16) -> ShellState {
    let mut state = state_with_snapshot(snapshot());
    state.config.tab_bar_position = position;
    let mut frame = surface();
    frame.panes[0].rect.height = 10;
    frame.panes[0].inner_rect.height = 10;
    frame.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: offset,
        max_offset_from_bottom: 20,
        viewport_rows: 10,
    });
    let cursor = crate::protocol::CursorState {
        x: 1,
        y: cursor_y,
        visible: true,
        shape: 2,
    };
    frame.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &Buffer::empty(Rect::new(0, 0, 4, 10)),
        Some(cursor),
        &[],
    );
    state.set_surface(frame);
    state.compose(106, 11).expect("composed viewport");
    state.handle_input_bytes(b"\x01[");
    assert_eq!(state.mode, ShellMode::Copy);
    state
}

fn assert_copy_cursor(state: &ShellState, row: u32, col: u16, offset: u64) {
    let copy_mode = state.copy_mode.as_ref().expect("copy mode");
    assert_eq!(
        copy_mode.viewport.cursor,
        crate::actions::PaneTextPoint { row, col }
    );
    assert_eq!(copy_mode.viewport.offset() as u64, offset);
}

fn finish_copy_right(state: &mut ShellState, actions: Vec<ShellAction>, col: u16) {
    let request = endpoint_request(actions);
    let mode = state.copy_mode.as_ref().expect("copy mode");
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneCopyMotion(params)
            if params.motion == crate::actions::PaneCopyMotion::Right
                && params.cursor == mode.viewport.cursor
    ));
    let (repaint, actions) = state.handle_endpoint_result(
        request.context,
        Ok(crate::actions::ActionResult::PaneCopyMotion {
            pane_id: mode.pane_id.clone(),
            cursor: crate::actions::PaneTextPoint {
                col,
                ..mode.viewport.cursor
            },
            content_revision: mode.content_revision,
        }),
    );
    assert!(repaint);
    assert!(actions.is_empty());
}

fn press_copy_scroll(state: &mut ShellState, key: &[u8], offset: u64) {
    let before = state.copy_mode.as_ref().unwrap().viewport.offset();
    let outcome = state.handle_input_bytes(key);
    assert!(outcome.repaint);
    let request = endpoint_request(outcome.actions);
    assert!(
        matches!(&request.action, crate::actions::Action::PaneScroll(params)
        if params.pane_id == "pane_1" && params.target == ScrollTarget::Delta(before as isize - offset as isize))
    );
    state.handle_endpoint_result(request.context, Ok(pane_scroll_result()));
}

fn paint_copy_output(state: &mut ShellState, max: u64, offset: u64, serial: u64) {
    let mut frame = state.surface.clone().unwrap();
    frame.surface_revision += 1;
    frame.panes[0].content_revision += 2;
    frame.panes[0].scroll_serial = serial;
    frame.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: offset,
        max_offset_from_bottom: max,
        viewport_rows: 10,
    });
    state.set_surface(frame);
    state.compose(106, 11).expect("copy viewport");
}

#[test]
fn rapid_reentry_uses_the_paint_that_committed_exit_not_the_old_history() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 8, 9);
    let commands = state.handle_input_bytes(b"q\x01[HVy");
    let [ShellAction::Endpoint(exit), ShellAction::Endpoint(enter)] = &commands.actions[..] else {
        panic!("the selection must wait for the exit paint");
    };
    assert!(matches!(
        exit.action,
        crate::actions::Action::PaneCopyExit(_)
    ));
    assert!(matches!(
        enter.action,
        crate::actions::Action::PaneCopyEnter(_)
    ));
    paint_copy_output(&mut state, 25, 13, 0);
    assert!(state.resume_copy_after_paint().is_none());
    paint_copy_output(&mut state, 15, 0, 1);
    let resumed = state.resume_copy_after_paint().unwrap();
    assert!(matches!(&resumed.actions[0], ShellAction::Endpoint(read)
        if matches!(&read.action, crate::actions::Action::PaneSelectionRead(p)
            if p.anchor.row == 15 && p.cursor.row == 15)));
    assert_eq!(state.mode, ShellMode::Terminal);
}

#[test]
fn rapid_copy_reentry_replays_search_against_the_committed_viewport() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 8, 9);
    let commands = state.handle_input_bytes(b"q\x01[/needle\r");
    assert_eq!(commands.actions.len(), 2, "only exit and enter can run");
    paint_copy_output(&mut state, 25, 13, 0);
    assert!(state.resume_copy_after_paint().is_none());
    paint_copy_output(&mut state, 15, 0, 1);
    let request = endpoint_request(state.resume_copy_after_paint().unwrap().actions);
    let crate::actions::Action::PaneCopySearch(params) = request.action else {
        panic!("expected the queued search");
    };
    assert_eq!(params.query, "needle");
    assert_eq!(params.cursor.row, 24);
    assert_eq!(
        params.content_revision,
        state.surface.as_ref().unwrap().panes[0].content_revision
    );
    let found = crate::actions::PaneTextRange {
        start: crate::actions::PaneTextPoint { row: 17, col: 0 },
        end: crate::actions::PaneTextPoint { row: 17, col: 2 },
    };
    let mut result = copy_search_result(vec![found], Some(0));
    if let crate::actions::ActionResult::PaneCopySearch {
        content_revision, ..
    } = &mut result
    {
        *content_revision = params.content_revision;
    }
    state.handle_endpoint_result(request.context, Ok(result));
    let mode = state.copy_mode.as_ref().unwrap();
    assert_eq!(mode.search_query, "needle");
    assert_eq!(mode.search_matches, [found]);
    assert_eq!(mode.viewport.cursor, found.start);
}

#[test]
fn stale_copy_errors_do_not_notify_or_unblock_the_new_session() {
    for keys in [b"w".as_slice(), b"/old\r"] {
        let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 0, 4);
        let old = endpoint_request(state.handle_input_bytes(keys).actions);
        state.exit_copy_mode(false, &mut InputOutcome::default());
        state.handle_input_bytes(b"\x01[lk");
        paint_copy_output(&mut state, 20, 0, 1);
        let current = state.resume_copy_after_paint().unwrap();
        let (repaint, actions) = state.handle_endpoint_result(
            old.context,
            Err(CoreActionError {
                code: Some("endpoint_timeout".into()),
                message: "old copy session".into(),
            }),
        );
        assert!(!repaint && actions.is_empty());
        assert!(state.visible_notice.is_none());
        assert!(state.copy_pipeline.busy());
        assert_copy_cursor(&state, 24, 1, 0);
        finish_copy_right(&mut state, current.actions, 2);
        assert_copy_cursor(&state, 23, 2, 0);
    }
}

#[test]
fn copy_j_after_live_output_and_page_up_advances_one_row() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 0, 9);
    paint_copy_output(&mut state, 80, 0, 0);
    press_copy_scroll(&mut state, b"\x1b[5~", 8);
    paint_copy_output(&mut state, 80, 8, 1);
    paint_copy_output(&mut state, 170, 98, 1);
    press_copy_scroll(&mut state, b"j", 97);
    assert_copy_cursor(&state, 82, 1, 97);
}

#[test]
fn copy_j_coalesces_relative_steps_across_output_before_and_after_the_reply() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 10, 9);
    let first = endpoint_request(state.handle_input_bytes(b"jjj").actions);
    assert!(matches!(first.action, crate::actions::Action::PaneScroll(p)
        if p.target == ScrollTarget::Delta(1)));

    // Output overtakes the first request. Keep the projection for all three keys.
    paint_copy_output(&mut state, 60, 50, 0);
    assert_copy_cursor(&state, 22, 1, 7);
    let (_, actions) = state.handle_endpoint_result(first.context, Ok(pane_scroll_result()));
    let queued = endpoint_request(actions);
    assert!(
        matches!(queued.action, crate::actions::Action::PaneScroll(p)
        if p.target == ScrollTarget::Delta(2))
    );
    state.handle_endpoint_result(queued.context, Ok(pane_scroll_result()));

    // More output before the first paint means offset 47 is never observed.
    paint_copy_output(&mut state, 160, 147, 2);
    assert!(!state.pane_scroll.has_target("pane_1"));
    assert_copy_cursor(&state, 22, 1, 147);
    press_copy_scroll(&mut state, b"j", 146);
    assert_copy_cursor(&state, 23, 1, 146);
}

#[test]
fn copy_live_output_does_not_silently_extend_an_active_selection() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 0, 9);
    state.handle_input_bytes(b"Vk");
    let before = state.selection.range.as_ref().unwrap().ordered_cells();
    paint_copy_output(&mut state, 80, 0, 0);
    assert_eq!(
        state.selection.range.as_ref().unwrap().ordered_cells(),
        before
    );
    assert!(state.handle_input_bytes(b"j").actions.is_empty());
    assert_copy_cursor(&state, 29, 1, 0);
    let range = state.selection.range.as_ref().unwrap().ordered_cells();
    assert_eq!(range, ((29, 0), (29, 3)));
}

#[test]
fn restoring_copy_selection_distinguishes_an_anchor_from_a_single_cell_range() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 0, 9);
    state.handle_input_bytes(b"v");
    // Focus changes drop the shared highlight, not the keyboard selection.
    state.selection.discard_range();
    state.set_snapshot(Box::new(snapshot()));
    assert!(!state.selection.range.as_ref().unwrap().is_visible());

    // Moving against the bottom edge activates the anchor without changing cells.
    state.handle_input_bytes(b"j");
    state.selection.discard_range();
    state.set_snapshot(Box::new(snapshot()));
    let range = state.selection.range.as_ref().unwrap();
    assert!(range.is_visible());
    assert_eq!(range.ordered_cells(), ((29, 1), (29, 1)));
}

#[test]
fn copy_wheel_preserves_both_keyboard_selection_endpoints() {
    for (kind, keys, row) in [
        (MouseEventKind::ScrollUp, b"LV", 19),
        (MouseEventKind::ScrollDown, b"HV", 10),
    ] {
        let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 10, 4);
        state.handle_input_bytes(keys);
        let before = state.selection.range.as_ref().unwrap().ordered_cells();
        let rect = state.hits.panes[0].inner_rect;
        let wheel = state.handle_input(vec![InputEvent::Mouse(MouseEvent {
            kind,
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        })]);
        let offset = state.copy_mode.as_ref().unwrap().viewport.offset() as u64;
        assert_ne!(offset, 10);
        state.handle_endpoint_result(
            endpoint_request(wheel.actions).context,
            Ok(pane_scroll_result()),
        );
        paint_copy_output(&mut state, 20, offset, 1);
        assert_eq!(
            state.selection.range.as_ref().unwrap().ordered_cells(),
            before
        );
        assert_copy_cursor(&state, row, 0, offset);
        assert_eq!(
            state.copy_mode.as_ref().unwrap().viewport.screen_row(),
            None
        );
    }
}

#[test]
fn host_focus_cleanup_preserves_copy_viewport_while_output_continues() {
    use crate::client::core::{input::encode, view::View};
    use crate::protocol::{ClientKeyCode, ClientKeyKind, PaneInput};

    let mut state = state_with_snapshot(snapshot());
    state.set_host_reports_key_releases(true);
    // A legacy CR before entering copy mode leaves a forwarded Enter lease.
    state.handle_input_bytes(b"\r");
    let id = crate::layout::PaneId::alloc();
    let mut view = View::new(4, 10, 1).unwrap();
    for line in 0..30 {
        view.process_output(id, format!("{line}\r\n").as_bytes());
    }
    view.terminal.scroll_up(12);
    let before = view.terminal.scroll_metrics().unwrap();
    let text_before = view.terminal.visible_text();
    let mut frame = surface();
    frame.panes[0].rect.height = 10;
    frame.panes[0].inner_rect.height = 10;
    frame.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: before.offset_from_bottom as u64,
        max_offset_from_bottom: before.max_offset_from_bottom as u64,
        viewport_rows: 10,
    });
    frame.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &Buffer::empty(Rect::new(0, 0, 4, 10)),
        None,
        &[],
    );
    state.set_surface(frame.clone());
    state.compose(106, 11).expect("composed viewport");
    state.handle_input_bytes(b"\x01[");
    assert_eq!(state.mode, ShellMode::Copy);
    let cursor = state.copy_mode.as_ref().unwrap().viewport.cursor;

    let blur = state.handle_input_bytes(b"\x1b[O");
    let mut releases = 0;
    for action in &blur.actions {
        if let ShellAction::Core(CoreCommand::PaneInput { pane_id, events }) = action {
            assert_eq!(pane_id, "pane_1");
            assert!(matches!(
                events.as_slice(),
                [PaneInput::Key(crate::input::TerminalKey {
                    code: ClientKeyCode::Enter,
                    kind: ClientKeyKind::Release,
                    ..
                })]
            ));
            releases += 1;
            assert!(encode(&view, events).is_empty());
        }
    }
    assert_eq!(releases, 1, "exercise the first-blur synthetic release");
    assert_eq!(view.terminal.scroll_metrics().unwrap(), before);

    for line in 30..35 {
        view.process_output(id, format!("{line}\r\n").as_bytes());
    }
    assert_eq!(view.terminal.visible_text(), text_before);
    let after = view.terminal.scroll_metrics().unwrap();
    assert_eq!(
        after.max_offset_from_bottom - after.offset_from_bottom,
        before.max_offset_from_bottom - before.offset_from_bottom
    );
    frame.surface_revision += 1;
    frame.panes[0].content_revision = view.revision;
    frame.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: after.offset_from_bottom as u64,
        max_offset_from_bottom: after.max_offset_from_bottom as u64,
        viewport_rows: 10,
    });
    state.set_surface(frame);
    state.handle_input_bytes(b"\x1b[I");
    assert_eq!(state.mode, ShellMode::Copy);
    let copy = state.copy_mode.as_ref().unwrap();
    assert_eq!(copy.viewport.cursor, cursor);
    assert_eq!(copy.viewport.offset() as usize, after.offset_from_bottom);
    // A second blur has no release left to forward.
    let blur = state.handle_input_bytes(b"\x1b[O");
    assert!(!blur
        .actions
        .iter()
        .any(|action| matches!(action, ShellAction::Core(CoreCommand::PaneInput { .. }))));
}

#[test]
fn copy_exit_overrides_queued_page_scroll_to_return_to_live_output() {
    for (entry_offset, key) in [
        (0, b"\r"),
        (10, b"\r"),
        (10, b"y"),
        (10, b"q"),
        (10, b"\x1b"),
    ] {
        let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, entry_offset, 4);
        let pages = state.handle_input_bytes(b"\x1b[5~\x1b[5~");
        let request = endpoint_request(pages.actions);
        assert!(matches!(
            &request.action,
            crate::actions::Action::PaneScroll(params) if params.target == ScrollTarget::Delta(-8)
        ));

        let exit = state.handle_input_bytes(key);
        assert_eq!(state.mode, ShellMode::Terminal);
        assert!(state.copy_mode.is_none());
        assert!(matches!(
            endpoint_request(exit.actions).action,
            crate::actions::Action::PaneCopyExit(p) if p.pane_id == "pane_1"
        ));

        let (_, actions) = state.handle_endpoint_result(request.context, Ok(pane_scroll_result()));
        assert!(actions.is_empty(), "late scroll after exit key {key:?}");
    }
}

#[test]
fn copy_first_held_motion_keeps_extending_character_selection() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 10, 4);
    state.set_host_reports_key_releases(true);
    state.handle_input_bytes(b"\x1b[118;1;118u\x1b[118;1:3u"); // v

    let press = state.handle_input_bytes(b"\x1b[108;1;108u"); // l
    finish_copy_right(&mut state, press.actions, 2);
    let repeat = state.handle_input_bytes(b"\x1b[108;1:2;108u");
    finish_copy_right(&mut state, repeat.actions, 3);
    assert_eq!(
        state.selection.range.as_ref().unwrap().ordered_cells(),
        ((14, 1), (14, 3))
    );
}

#[test]
fn copy_line_scroll_keeps_content_cursor_until_the_viewport_edge() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 10, 4);
    for (key, offset) in [(b"\x05", 9), (b"J", 8), (b"\x19", 9), (b"K", 10)] {
        press_copy_scroll(&mut state, key, offset);
        assert_copy_cursor(&state, 14, 1, offset);
    }

    let motion = state.handle_input_bytes(b"Hlv");
    finish_copy_right(&mut state, motion.actions, 1);
    press_copy_scroll(&mut state, b"\x05", 9);
    assert_copy_cursor(&state, 11, 1, 9);
    assert!(state
        .selection
        .range
        .as_ref()
        .expect("extended selection")
        .is_visible());

    let motion = state.handle_input_bytes(b"Ll");
    finish_copy_right(&mut state, motion.actions, 1);
    press_copy_scroll(&mut state, b"K", 10);
    assert_copy_cursor(&state, 19, 1, 10);
}

#[test]
fn copy_viewport_jumps_do_not_scroll_or_land_under_the_mode_bar() {
    for (position, cols, rows, last) in [
        (TabBarPositionConfig::Top, 106, 11, 19),
        (TabBarPositionConfig::Bottom, 106, 11, 19),
        (TabBarPositionConfig::Top, 64, 12, 19),
    ] {
        let mut state = copy_viewport_state(position, 10, 3);
        state.compose(cols, rows).expect("copy viewport");
        for (key, row) in [(b"H", 10), (b"M", 14), (b"L", last)] {
            let moved = state.handle_input_bytes(key);
            assert!(moved.repaint && moved.actions.is_empty());
            assert_copy_cursor(&state, row, 0, 10);
            let motion = state.handle_input_bytes(b"l");
            finish_copy_right(&mut state, motion.actions, 1);
        }
    }
}

#[test]
fn desktop_copy_hints_and_search_prompt_follow_plus() {
    for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
        let mut state = copy_viewport_state(position, 10, 3);
        let tabs = state.hits.tabs.clone();
        let new_tab = state.hits.new_tab;
        let frame = state.compose(106, 11).expect("copy hints");
        let rows = frame_rows(&frame);
        let bar = &rows[usize::from(new_tab.y)];
        let hint_x = usize::from(new_tab.right());
        assert!(bar[..hint_x].trim_end().ends_with('+'), "{bar:?}");
        assert!(
            bar[hint_x..].starts_with(" COPY  J/K ^e/^y scroll  H/M/L jump  z center"),
            "{bar:?}"
        );
        assert!(rows
            .iter()
            .enumerate()
            .all(|(y, row)| y == usize::from(new_tab.y) || !row.contains(" COPY ")));
        assert_eq!(state.hits.tabs, tabs);
        assert_eq!(state.hits.new_tab, new_tab);

        state.handle_input_bytes(b"/needle");
        let frame = state.compose(106, 11).expect("copy search prompt");
        let search_rows = frame_rows(&frame);
        let search_bar = &search_rows[usize::from(new_tab.y)];
        assert_eq!(&search_bar[..hint_x], &bar[..hint_x]);
        assert!(search_bar[hint_x..].starts_with(" COPY  /needle"));
        assert!(search_bar.ends_with("enter search  esc cancel"));
        assert!(search_rows
            .iter()
            .enumerate()
            .all(|(y, row)| y == usize::from(new_tab.y) || !row.contains(" COPY ")));
        assert_eq!(state.hits.tabs, tabs);
        assert_eq!(state.hits.new_tab, new_tab);
        state.handle_input_bytes(b"\x1b");
        let restored = state.compose(106, 11).expect("copy hints after search");
        assert_eq!(frame_rows(&restored)[usize::from(new_tab.y)], *bar);
        assert_eq!(state.hits.tabs, tabs);
    }
}

#[test]
fn copy_search_falls_back_to_pane_footer_when_tab_space_is_too_narrow() {
    let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, 10, 3);
    state.config.mobile_width_threshold = 0;
    let cols = state.hits.new_tab.right() + 10;
    state.handle_input_bytes(b"?needle");
    let frame = state.compose(cols, 11).expect("narrow copy search");
    let rows = frame_rows(&frame);
    assert!(rows[9].starts_with(" COPY  ?needle"));
    assert!(rows[10].trim_end().ends_with('+'));
    assert_eq!(state.hits.tabs.len(), 1);
    assert!(!state.hits.new_tab.is_empty());
}

#[test]
fn copy_center_keeps_cursor_and_clamps_to_history_bounds() {
    for (offset, y, expected_offset, outward_key) in [
        (10, 8, 6, None),
        (19, 0, 20, Some(b"K")),
        (1, 9, 0, Some(b"J")),
    ] {
        let mut state = copy_viewport_state(TabBarPositionConfig::Bottom, offset, y);
        let row = (20 - offset) as u32 + u32::from(y);
        press_copy_scroll(&mut state, b"z", expected_offset);
        assert_copy_cursor(&state, row, 1, expected_offset);
        assert!(state.handle_input_bytes(b"z").actions.is_empty());
        if let Some(key) = outward_key {
            assert!(state.handle_input_bytes(key).actions.is_empty());
            assert_copy_cursor(&state, row, 1, expected_offset);
        }
    }
}

#[test]
fn keyboard_selections_survive_output_and_copy_live_ranges() {
    // Character and linewise selections have distinct anchor/range projections.
    for selection_key in [b"v", b"V"] {
        let mut state = state_with_snapshot(snapshot());
        let mut surface = surface();
        surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
            offset_from_bottom: 0,
            max_offset_from_bottom: 0,
            viewport_rows: 2,
        });
        state.set_surface(surface.clone());
        state.compose(106, 20).expect("composed frame");
        state.handle_input_bytes(b"\x01[");
        state.handle_input_bytes(selection_key);
        state.handle_input_bytes(b"k");
        let range = state
            .selection
            .range
            .as_ref()
            .expect("selected range")
            .ordered_cells();

        surface.surface_revision += 1;
        surface.panes[0].content_revision += 2;
        surface.frame.cells[0].symbol = "X".into();
        state.set_surface(surface);
        assert_eq!(state.mode, ShellMode::Copy);
        assert!(state.copy_mode.as_ref().unwrap().selection.is_some());
        assert_eq!(
            state
                .selection
                .range
                .as_ref()
                .expect("retained range")
                .ordered_cells(),
            range
        );

        let copied = state.handle_input_bytes(b"y");
        assert!(copied.actions.iter().any(|action| matches!(
            action,
            ShellAction::Endpoint(request)
                if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
                    if params.content_revision.is_none()
                        && (params.anchor.row, params.anchor.col) == range.0
                        && (params.cursor.row, params.cursor.col) == range.1)
        )));
        assert_eq!(state.mode, ShellMode::Terminal);
        assert!(state.selection.range.is_none());
        assert!(state.copy_mode.is_none());
    }
}

#[test]
fn empty_keyboard_anchor_keeps_search_fallback_revision_guard() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    state.handle_input_bytes(b"\x01[");
    let search = state.handle_input_bytes(b"/LIVE\r");
    let request = endpoint_request(search.actions);
    let found = crate::actions::PaneTextRange {
        start: crate::actions::PaneTextPoint { row: 0, col: 0 },
        end: crate::actions::PaneTextPoint { row: 0, col: 3 },
    };
    state.handle_endpoint_result(
        request.context,
        Ok(copy_search_result(vec![found], Some(0))),
    );
    state.handle_input_bytes(b"v");
    assert!(!state.selection.range.as_ref().unwrap().is_visible());
    let copy = state.handle_input_bytes(b"y");
    assert!(copy.actions.iter().any(|action| matches!(
        action,
        ShellAction::Endpoint(request)
            if matches!(&request.action, crate::actions::Action::PaneSelectionRead(params)
                if params.anchor == found.start
                    && params.cursor == found.end
                    && params.content_revision == Some(0))
    )));
}

#[test]
fn keyboard_selection_does_not_return_after_resize_or_screen_switch() {
    for screen_switch in [false, true] {
        let mut state = state_with_snapshot(snapshot());
        let mut surface = surface();
        surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
            offset_from_bottom: 0,
            max_offset_from_bottom: 0,
            viewport_rows: 2,
        });
        state.set_surface(surface.clone());
        state.compose(106, 20).expect("composed frame");
        state.handle_input_bytes(b"\x01[");
        state.handle_input_bytes(b"vk");
        assert!(state.selection.range.is_some());
        surface.surface_revision += 1;
        surface.panes[0].content_revision += 2;
        if screen_switch {
            surface.panes[0].alternate_screen_active = true;
        } else {
            surface.panes[0].inner_rect.width -= 1;
        }
        state.set_surface(surface);
        assert!(state.selection.range.is_none());
        assert!(state.copy_mode.as_ref().unwrap().selection.is_none());
        state.compose(106, 20).expect("changed frame");
        let col = state.copy_mode.as_ref().unwrap().viewport.cursor.col + 1;
        let motion = state.handle_input_bytes(b"l");
        finish_copy_right(&mut state, motion.actions, col);
        assert!(
            state.selection.range.is_none(),
            "movement must not resurrect the old anchor"
        );
    }
}

#[test]
fn keyboard_copy_mode_content_motion_is_endpoint_backed_and_stale_safe() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);
    let origin = state.copy_mode.as_ref().expect("copy mode").viewport.cursor;

    let motion = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('w'),
        KeyModifiers::empty(),
    ))]);
    let request = endpoint_request(motion.actions);
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneCopyMotion(params)
            if params.cursor == origin
                && params.motion == crate::actions::PaneCopyMotion::NextWordStart
    ));
    let (repaint, actions) = state.handle_endpoint_result(
        request.context,
        Ok(crate::actions::ActionResult::PaneCopyMotion {
            pane_id: "pane_1".into(),
            cursor: crate::actions::PaneTextPoint {
                row: origin.row,
                col: 3,
            },
            content_revision: 0,
        }),
    );
    assert!(repaint);
    assert!(actions.is_empty());
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|mode| mode.viewport.cursor.col),
        Some(3)
    );
}

#[test]
fn copy_search_owns_prompt_repeat_highlights_selection_and_restore() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 20,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);
    let origin = state.copy_mode.as_ref().expect("copy mode").viewport.cursor;

    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('?'),
        KeyModifiers::SHIFT,
    ))]);
    assert!(state.copy_mode.as_ref().is_some_and(|mode| {
        mode.search_prompt.as_ref().is_some_and(|prompt| {
            prompt.direction == crate::actions::PaneCopySearchDirection::Backward
        })
    }));
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert!(state
        .copy_mode
        .as_ref()
        .is_some_and(|mode| mode.search_prompt.is_none()));

    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('/'),
        KeyModifiers::empty(),
    ))]);
    state.handle_input(vec![InputEvent::Text("junk".into())]);
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    ))]);
    state.handle_input(vec![InputEvent::Text("nee".into())]);
    state.handle_input(vec![InputEvent::Paste("dleX".into())]);
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Backspace,
        KeyModifiers::empty(),
    ))]);
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .and_then(|mode| mode.search_prompt.as_ref())
            .map(|prompt| prompt.query.as_str()),
        Some("needle")
    );

    let search = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Enter,
        KeyModifiers::empty(),
    ))]);
    let request = endpoint_request(search.actions);
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneCopySearch(params)
            if params.pane_id == "pane_1"
                && params.query == "needle"
                && params.direction == crate::actions::PaneCopySearchDirection::Forward
                && params.cursor == origin
                && params.previous.is_none()
    ));
    let matches = vec![
        crate::actions::PaneTextRange {
            start: crate::actions::PaneTextPoint { row: 5, col: 2 },
            end: crate::actions::PaneTextPoint { row: 5, col: 7 },
        },
        crate::actions::PaneTextRange {
            start: crate::actions::PaneTextPoint { row: 15, col: 1 },
            end: crate::actions::PaneTextPoint { row: 15, col: 6 },
        },
    ];
    let (repaint, actions) = state.handle_endpoint_result(
        request.context,
        Ok(copy_search_result(matches.clone(), Some(0))),
    );
    assert!(repaint);
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|mode| mode.viewport.cursor.row),
        Some(5)
    );
    assert!(actions.iter().any(|action| matches!(
        action,
        ShellAction::Endpoint(request)
            if matches!(
                &request.action,
                crate::actions::Action::PaneScroll(params)
                    if params.target == ScrollTarget::Delta(-15)
            )
    )));
    let scroll = endpoint_request(actions);
    state.handle_endpoint_result(scroll.context, Ok(pane_scroll_result()));
    let mut scrolled_surface = state.surface.clone().expect("pane surface");
    scrolled_surface.panes[0].scroll_serial = 1;
    scrolled_surface.panes[0]
        .scroll
        .as_mut()
        .expect("scroll metrics")
        .offset_from_bottom = 15;
    state.set_surface(scrolled_surface);
    let frame = state.compose(106, 20).expect("search frame");
    let hit = state.hits.panes[0].clone();
    let viewport_top = 5u16;
    let restored = frame.to_ratatui_buffer().expect("search frame buffer");
    let highlighted = restored
        .cell((hit.inner_rect.x + 2, hit.inner_rect.y + (5 - viewport_top)))
        .expect("highlighted search cell");
    assert_eq!(highlighted.bg, state.config.palette.accent);

    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('v'),
        KeyModifiers::empty(),
    ))]);
    let repeat = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('n'),
        KeyModifiers::empty(),
    ))]);
    let request = endpoint_request(repeat.actions);
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneCopySearch(params)
            if params.direction == crate::actions::PaneCopySearchDirection::Forward
                && params.previous == Some(matches[0])
    ));
    let (_, repeat_actions) = state.handle_endpoint_result(
        request.context,
        Ok(copy_search_result(matches.clone(), Some(1))),
    );
    if let Some(context) = repeat_actions.into_iter().find_map(|action| match action {
        ShellAction::Endpoint(request)
            if matches!(request.action, crate::actions::Action::PaneScroll(_)) =>
        {
            Some(request.context)
        }
        _ => None,
    }) {
        state.handle_endpoint_result(context, Ok(pane_scroll_result()));
    }
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|mode| mode.viewport.cursor.row),
        Some(15)
    );
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(crate::selection::Selection::is_visible));

    let reverse = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('N'),
        KeyModifiers::SHIFT,
    ))]);
    let request = endpoint_request(reverse.actions);
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneCopySearch(params)
            if params.direction == crate::actions::PaneCopySearchDirection::Backward
                && params.previous == Some(matches[1])
    ));
    let (_, reverse_actions) = state.handle_endpoint_result(
        request.context,
        Ok(copy_search_result(matches.clone(), Some(0))),
    );
    if let Some(context) = reverse_actions.into_iter().find_map(|action| match action {
        ShellAction::Endpoint(request)
            if matches!(request.action, crate::actions::Action::PaneScroll(_)) =>
        {
            Some(request.context)
        }
        _ => None,
    }) {
        state.handle_endpoint_result(context, Ok(pane_scroll_result()));
    }

    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert_eq!(state.mode, ShellMode::Copy);
    assert!(state
        .copy_mode
        .as_ref()
        .is_some_and(|mode| mode.search_query.is_empty() && mode.selection.is_none()));
    let exit = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert_eq!(state.mode, ShellMode::Terminal);
    assert!(matches!(
        endpoint_request(exit.actions).action,
        crate::actions::Action::PaneCopyExit(_)
    ));
}

#[test]
fn navigator_workspace_headings_use_the_active_themes_primary_text() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.open_navigator_overlay();
    for palette in [
        Palette::test_palette(),
        {
            let mut palette = Palette::terminal();
            palette.text = ratatui::style::Color::Rgb(10, 20, 30);
            palette
        },
        Palette::terminal(),
    ] {
        state.config.palette = palette;
        let frame = state.compose(106, 30).expect("navigator");
        let (rect, _) = state
            .hits
            .navigator_rows
            .iter()
            .find(|(_, target)| matches!(target, NavigatorTarget::Workspace { .. }))
            .expect("workspace heading");
        let position = cell_symbol_position(&frame, *rect, "client-shell");
        let buffer = frame.to_ratatui_buffer().expect("buffer");
        assert_eq!(buffer[position].fg, state.config.palette.text);
        assert!(buffer[position].modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn navigator_renders_every_terminal_in_workspace_sections() {
    let mut snapshot = snapshot();
    snapshot.focused_pane_id = None;
    snapshot.tabs[0].label = "editor".into();
    snapshot.panes[0].label = Some("agent".into());
    snapshot.panes[0].focused = false;
    let mut shell = snapshot.panes[0].clone();
    shell.pane_id = "pane_shell".into();
    shell.label = Some("shell".into());
    snapshot.panes.push(shell);
    for label in ["notes", "logs"] {
        let mut tab = snapshot.tabs[0].clone();
        tab.tab_id = format!("tab_{label}");
        tab.label = label.into();
        tab.focused = false;
        let mut pane = snapshot.panes[0].clone();
        pane.pane_id = format!("pane_{label}");
        pane.tab_id = tab.tab_id.clone();
        pane.label = Some(label.into());
        pane.focused = false;
        snapshot.tabs.push(tab);
        snapshot.panes.push(pane);
    }
    let mut workspace = snapshot.workspaces[0].clone();
    workspace.workspace_id = "ws_2".into();
    workspace.label = "second".into();
    workspace.focused = false;
    let mut tab = snapshot.tabs[0].clone();
    tab.workspace_id = workspace.workspace_id.clone();
    tab.tab_id = "tab_last".into();
    tab.label = "last".into();
    tab.focused = false;
    let mut pane = snapshot.panes[0].clone();
    pane.workspace_id = workspace.workspace_id.clone();
    pane.tab_id = tab.tab_id.clone();
    pane.pane_id = "pane_last".into();
    snapshot.workspaces.push(workspace);
    snapshot.tabs.push(tab);
    snapshot.panes.push(pane);
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot));
    state.set_surface(surface());
    state.open_navigator_overlay();
    let visible_rows = |state: &mut ShellState, height| {
        let frame = state.compose(106, height).expect("navigator frame");
        state
            .hits
            .navigator_rows
            .iter()
            .map(|(rect, _)| {
                frame.cells[rect.y as usize * frame.width as usize + rect.x as usize..]
                    .iter()
                    .take(rect.width as usize)
                    .map(|cell| cell.symbol.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
    };
    let visible = visible_rows(&mut state, 30);
    assert_eq!(visible.len(), 7);
    for (row, prefix) in visible
        .iter()
        .zip([" client", " ├─ ", " ├─ ", " ├─ ", " └─ ", " second", " └─ "])
    {
        assert!(
            row.starts_with(prefix),
            "{row:?} should start with {prefix:?}"
        );
    }
    for (row, label) in visible.iter().zip([
        "client-shell",
        "editor · agent · 1",
        "editor · shell · 2",
        "notes",
        "logs",
        "second",
        "agent",
    ]) {
        assert!(row.contains(label), "{row:?} should contain {label}");
        assert!(!row.contains("/repo"));
        assert!(!row.contains("──"));
        assert!(
            !row.contains("─ · "),
            "shell must not have a status dot: {row}"
        );
        assert!(!row.contains('◆'));
    }

    let Some(Overlay::Navigator(navigator)) = state.overlay.as_mut() else {
        panic!("expected navigator");
    };
    navigator.scroll = 2;
    navigator.selected = Some(NavigatorTarget::Pane {
        pane_id: "pane_shell".into(),
    });
    let visible = visible_rows(&mut state, 9);
    assert_eq!(visible.len(), 2);
    assert!(visible.iter().any(|row| row.contains("editor · shell · 2")));
    assert!(visible[0].starts_with(" ├─ "));
    assert!(visible[1].starts_with(" ├─ "));
}

#[test]
fn navigator_keeps_split_agents_individually_actionable() {
    let mut projected = snapshot();
    projected.tabs[0].label = "review".into();
    projected.tabs[0].custom_label = true;
    let mut second = projected.panes[0].clone();
    second.pane_id = "pane_2".into();
    second.focused = false;
    second.foreground_cwd = Some("/repo/subproject".into());
    projected.panes.push(second);
    let first_agent = SnapshotAgent {
        pane_id: "pane_1".into(),
        workspace_id: "ws_1".into(),
        display_agent: Some("pi".into()),
        title: None,
        terminal_title: Some("writer".into()),
        agent_status: AgentStatus::Working,
        state_change_seq: 1,
    };
    let mut second_agent = first_agent.clone();
    second_agent.pane_id = "pane_2".into();
    second_agent.display_agent = Some("claude".into());
    second_agent.title = Some("reviewer".into());
    second_agent.agent_status = AgentStatus::Blocked;
    projected.agents = vec![first_agent, second_agent];
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.set_surface(surface());
    state.open_navigator_overlay();
    let rows = super::super::navigator::navigator_rows(&state.endpoint);
    let pane_ids = rows
        .iter()
        .filter_map(|row| match &row.target {
            NavigatorTarget::Pane { pane_id } => Some(pane_id.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(pane_ids, ["pane_1", "pane_2"]);
    let frame = state.compose(160, 48).expect("navigator");
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    let palette = &state.config.palette;
    assert_eq!(state.hits.navigator_popup.width, 116);
    assert!(frame.cells.iter().all(|cell| cell.symbol != "◆"));
    let pane_rows = state
        .hits
        .navigator_rows
        .iter()
        .filter(|(_, target)| matches!(target, NavigatorTarget::Pane { .. }))
        .collect::<Vec<_>>();
    assert_eq!(pane_rows.len(), 2);
    for ((rect, _), (name, kind, status, fg, bg)) in pane_rows.iter().zip([
        (
            "writer",
            "pi",
            "working",
            panel_contrast_fg(palette),
            palette.accent,
        ),
        (
            "reviewer",
            "claude",
            "blocked",
            palette.red,
            palette.active_row_bg,
        ),
    ]) {
        cell_symbol_position(&frame, *rect, name);
        cell_symbol_position(&frame, *rect, kind);
        cell_symbol_position(&frame, *rect, status);
        let dot = cell_symbol_position(&frame, *rect, "●");
        assert_eq!(buffer[dot].fg, fg);
        for x in rect.x..rect.right() {
            assert_eq!(buffer[(x, rect.y)].bg, bg);
        }
    }
    let first = cell_symbol_position(&frame, pane_rows[0].0, "writer");
    let second = cell_symbol_position(&frame, pane_rows[1].0, "reviewer");
    assert!(!buffer[first].modifier.contains(Modifier::BOLD));
    assert!(!buffer[second].modifier.contains(Modifier::BOLD));
    let rect = pane_rows[1].0;
    let outcome = state.handle_input(vec![InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.right() - 1,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(
        matches!(outcome.actions.as_slice(), [ShellAction::Endpoint(request)]
        if matches!(&request.action, crate::actions::Action::PaneFocus(target) if target.pane_id == "pane_2"))
    );
}

#[test]
fn navigator_omits_tab_numbers_from_unnamed_single_pane_rows() {
    let mut projected = snapshot();
    for (number, label) in [(2, "2"), (3, "logs")] {
        let mut tab = projected.tabs[0].clone();
        tab.tab_id = format!("tab_{number}");
        tab.label = label.into();
        tab.custom_label = number == 3;
        tab.focused = false;
        let mut pane = projected.panes[0].clone();
        pane.pane_id = format!("pane_{number}");
        pane.tab_id = tab.tab_id.clone();
        pane.focused = false;
        projected.tabs.push(tab);
        projected.panes.push(pane);
    }
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.open_navigator_overlay();
    let rows = super::super::navigator::navigator_rows(&state.endpoint);
    let labels = rows
        .iter()
        .filter(|row| matches!(row.target, NavigatorTarget::Pane { .. }))
        .map(|row| row.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(labels, ["terminal", "terminal", "logs"]);
}

#[test]
fn navigator_keeps_empty_workspaces_actionable() {
    let mut projected = snapshot();
    projected.tabs.clear();
    projected.panes.clear();
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.open_navigator_overlay();
    let Some(Overlay::Navigator(navigator)) = state.overlay.as_ref() else {
        panic!("navigator");
    };
    let rows = super::super::navigator::navigator_rows(&state.endpoint);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        super::super::navigator::selected_navigator_target(&rows, navigator),
        Some(NavigatorTarget::Workspace {
            workspace_id: "ws_1".into()
        })
    );
}

#[test]
fn navigator_vertical_movement_counts_only_panes() {
    let mut projected = navigator_scale_snapshot(5, 2, 1);
    let mut empty = projected.workspaces[1].clone();
    empty.workspace_id = "ws_empty".into();
    projected.workspaces.insert(1, empty.clone());
    empty.workspace_id = "ws_trailing".into();
    projected.workspaces.push(empty);
    let mut state = state_with_snapshot(projected);
    state.open_navigator_overlay();
    let assert_pane = |state: &ShellState, id: &str| {
        let Some(Overlay::Navigator(nav)) = &state.overlay else {
            panic!("navigator");
        };
        assert_eq!(
            nav.selected,
            Some(NavigatorTarget::Pane { pane_id: id.into() })
        );
    };
    for (delta, id) in [
        (-1, "pane_0_0_0"),
        (1, "pane_0_1_0"),
        (1, "pane_1_0_0"),
        (-1, "pane_0_1_0"),
        (3, "pane_2_0_0"),
        (8, "pane_4_1_0"),
        (-8, "pane_0_1_0"),
    ] {
        state.move_navigator_selection(delta);
        assert_pane(&state, id);
    }
    state.scroll_navigator_to(3, 4);
    assert_pane(&state, "pane_1_0_0");
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::End,
        KeyModifiers::empty(),
    ))]);
    assert_pane(&state, "pane_4_1_0");
}

#[test]
fn navigator_horizontal_arrows_and_shift_jk_jump_workspace_sections() {
    let mut projected = snapshot();
    projected.panes[0].label = Some("needle-first".into());
    let mut sibling = projected.panes[0].clone();
    sibling.pane_id = "pane_sibling".into();
    sibling.label = Some("other".into());
    sibling.focused = false;
    projected.panes.push(sibling);
    let mut empty = projected.workspaces[0].clone();
    empty.workspace_id = "ws_empty".into();
    empty.label = "empty".into();
    empty.focused = false;
    projected.workspaces.push(empty);
    let mut last = projected.workspaces[0].clone();
    last.workspace_id = "ws_last".into();
    last.label = "last".into();
    last.focused = false;
    let mut tab = projected.tabs[0].clone();
    tab.workspace_id = last.workspace_id.clone();
    tab.tab_id = "tab_last".into();
    tab.focused = false;
    for (id, label) in [
        ("pane_last", "needle-last"),
        ("pane_last_sibling", "other-last"),
    ] {
        let mut pane = projected.panes[0].clone();
        pane.pane_id = id.into();
        pane.label = Some(label.into());
        pane.workspace_id = last.workspace_id.clone();
        pane.tab_id = tab.tab_id.clone();
        pane.focused = false;
        projected.panes.push(pane);
    }
    projected.workspaces.push(last);
    projected.tabs.push(tab);
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.set_surface(surface());
    state.open_navigator_overlay();
    let press = |state: &mut ShellState, code, modifiers| {
        let outcome = state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
            code, modifiers,
        ))]);
        assert!(outcome.actions.is_empty());
    };
    let selected = |state: &ShellState| {
        let Some(Overlay::Navigator(navigator)) = &state.overlay else {
            panic!("navigator");
        };
        navigator.selected.clone()
    };
    let target = |id: &str| Some(NavigatorTarget::Pane { pane_id: id.into() });
    let plain = KeyModifiers::empty();
    for (code, modifiers, expected) in [
        (KeyCode::Left, plain, "pane_1"),
        (KeyCode::Char('d'), KeyModifiers::CONTROL, "pane_1"),
        (KeyCode::Right, plain, "pane_last"),
        (KeyCode::Char('u'), KeyModifiers::CONTROL, "pane_last"),
        (KeyCode::Down, plain, "pane_last_sibling"),
        (KeyCode::Right, plain, "pane_last_sibling"),
        (KeyCode::Left, plain, "pane_1"),
        (KeyCode::Char('j'), KeyModifiers::SHIFT, "pane_last"),
        (KeyCode::Char('k'), KeyModifiers::SHIFT, "pane_1"),
        (KeyCode::Char('J'), plain, "pane_last"),
        (KeyCode::Char('K'), plain, "pane_1"),
    ] {
        press(&mut state, code, modifiers);
        assert_eq!(selected(&state), target(expected), "{code:?} {modifiers:?}");
    }
}

#[test]
fn navigator_scrollbar_click_and_drag_scroll_without_opening_a_destination() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.open_navigator_overlay();
    state.compose(106, 24).expect("small navigator");
    assert!(state.hits.navigator_scrollbar.is_empty());

    let mut projected = snapshot();
    for index in 2..=60 {
        let mut pane = projected.panes[0].clone();
        pane.pane_id = format!("pane_{index}");
        pane.label = Some(format!("agent {index}"));
        pane.focused = false;
        projected.panes.push(pane);
    }
    state.set_snapshot(Box::new(projected));
    let frame = state.compose(106, 24).expect("overflowing navigator");
    let track = state.hits.navigator_scrollbar;
    let metrics = state.hits.navigator_scroll_metrics.expect("scroll metrics");
    assert!(!track.is_empty());
    assert_eq!(metrics.offset_from_bottom, metrics.max_offset_from_bottom);
    assert!(track.y > state.hits.navigator_popup.y);
    assert!(track.bottom() < state.hits.navigator_popup.bottom() - 3);
    assert!(state
        .hits
        .navigator_rows
        .iter()
        .all(|(rect, _)| rect.right() == track.x));
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    assert_eq!(buffer[(track.x, track.y)].fg, state.config.palette.overlay1);
    assert_eq!(
        buffer[(track.x, track.bottom() - 1)].fg,
        state.config.palette.overlay0
    );
    let mouse = |state: &mut ShellState, kind, row| {
        let outcome = state.handle_input(vec![InputEvent::Mouse(MouseEvent {
            kind,
            column: track.x,
            row,
            modifiers: KeyModifiers::empty(),
        })]);
        assert!(outcome.actions.is_empty());
        assert!(matches!(state.overlay, Some(Overlay::Navigator(_))));
    };
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        track.bottom() - 1,
    );
    state.compose(106, 24).expect("track jump");
    assert_eq!(
        state
            .hits
            .navigator_scroll_metrics
            .expect("metrics")
            .offset_from_bottom,
        0
    );
    assert!(state.hits.navigator_rows.iter().any(|(_, target)| matches!(target, NavigatorTarget::Pane { pane_id, .. } if pane_id == "pane_60")));
    mouse(&mut state, MouseEventKind::Down(MouseButton::Left), track.y);
    state.compose(106, 24).expect("jump back to top");
    assert_eq!(
        state
            .hits
            .navigator_scroll_metrics
            .expect("metrics")
            .offset_from_bottom,
        metrics.max_offset_from_bottom
    );
    let thumb = crate::ui::scrollbar_thumb(metrics, track).expect("thumb");
    let grab = thumb.len - 1;
    mouse(
        &mut state,
        MouseEventKind::Down(MouseButton::Left),
        thumb.top + grab,
    );
    assert!(
        matches!(state.chrome_drag, Some(ChromeDrag::LocalScrollbar {
            target: LocalScrollTarget::Navigator,
            grab_row_offset,
        }) if grab_row_offset == grab)
    );
    mouse(
        &mut state,
        MouseEventKind::Drag(MouseButton::Left),
        thumb.top + grab,
    );
    state.compose(106, 24).expect("grab does not move viewport");
    assert_eq!(
        state
            .hits
            .navigator_scroll_metrics
            .expect("metrics")
            .offset_from_bottom,
        metrics.max_offset_from_bottom
    );
    mouse(
        &mut state,
        MouseEventKind::Drag(MouseButton::Left),
        track.bottom() + 5,
    );
    state.compose(106, 24).expect("drag to bottom");
    assert_eq!(
        state
            .hits
            .navigator_scroll_metrics
            .expect("metrics")
            .offset_from_bottom,
        0
    );
    mouse(
        &mut state,
        MouseEventKind::Up(MouseButton::Left),
        track.bottom() + 5,
    );
    assert!(state.chrome_drag.is_none());
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Up,
        KeyModifiers::empty(),
    ))]);
    state.compose(106, 24).expect("keyboard resumes after drag");
    assert_eq!(
        state
            .hits
            .navigator_scroll_metrics
            .expect("metrics")
            .offset_from_bottom,
        1
    );

    let mut replacement = snapshot();
    replacement.revision = 2;
    let mut replacement_surface = surface();
    replacement_surface.projection_revision = 2;
    state.set_snapshot(Box::new(replacement));
    state.set_surface(replacement_surface);
    state.compose(106, 24).expect("shorter navigator");
    assert!(state.hits.navigator_scrollbar.is_empty());
    assert_eq!(state.hits.navigator_rows.len(), 2);
    state.compose(106, 90).expect("tall shorter navigator");
    assert!(state.hits.navigator_scrollbar.is_empty());
}

#[test]
fn navigator_narrow_layout_and_long_labels_stay_inside_the_popup() {
    let mut projected = snapshot();
    projected.panes[0].label = Some("界".repeat(100));
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(projected));
    state.set_surface(surface());
    state.open_navigator_overlay();
    for (width, height) in [(24, 9), (24, 12), (50, 24), (106, 30)] {
        let frame = state.compose(width, height).expect("navigator frame");
        let popup = state.hits.navigator_popup;
        assert!(frame.cursor.is_none());
        assert_eq!(state.hits.navigator_rows.len(), 2);
        for (rect, _) in &state.hits.navigator_rows {
            assert_eq!(rect.intersection(popup), *rect);
        }
        assert!(popup.right() <= width && popup.bottom() <= height);
    }
}

fn navigator_scale_snapshot(workspaces: usize, tabs: usize, panes: usize) -> Snapshot {
    let mut result = snapshot();
    let workspace_template = result.workspaces[0].clone();
    let tab_template = result.tabs[0].clone();
    let pane_template = result.panes[0].clone();
    result.workspaces.clear();
    result.tabs.clear();
    result.panes.clear();
    for w in 0..workspaces {
        let mut workspace = workspace_template.clone();
        workspace.workspace_id = format!("workspace_{w}");
        workspace.label = format!("workspace {w}");
        workspace.focused = w == 0;
        for t in 0..tabs {
            let mut tab = tab_template.clone();
            tab.workspace_id = workspace.workspace_id.clone();
            tab.tab_id = format!("tab_{w}_{t}");
            tab.label = format!("tab {t}");
            tab.focused = w == 0 && t == 0;
            for p in 0..panes {
                let mut pane = pane_template.clone();
                pane.workspace_id = workspace.workspace_id.clone();
                pane.tab_id = tab.tab_id.clone();
                pane.pane_id = format!("pane_{w}_{t}_{p}");
                pane.label = Some(format!("terminal {p}"));
                pane.focused = w == 0 && t == 0 && p == 0;
                result.panes.push(pane);
            }
            result.tabs.push(tab);
        }
        result.workspaces.push(workspace);
    }
    result.focused_workspace_id = Some(result.workspaces[0].workspace_id.clone());
    result.focused_tab_id = Some(result.tabs[0].tab_id.clone());
    result.focused_pane_id = Some(result.panes[0].pane_id.clone());
    result
}

#[test]
#[ignore = "manual navigator composition scaling profile"]
fn navigator_render_scale_profile() {
    for (workspaces, tabs, panes) in [
        (1, 1, 1),
        (1, 1, 15),
        (1, 1, 52),
        (1, 1, 512),
        (1, 128, 4),
        (64, 2, 4),
        (128, 4, 1),
    ] {
        let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(navigator_scale_snapshot(workspaces, tabs, panes)));
        let mut surface = surface();
        surface.panes[0].pane_id = "pane_0_0_0".into();
        state.set_surface(surface);
        state.open_navigator_overlay();
        for _ in 0..20 {
            std::hint::black_box(state.compose(106, 30).expect("navigator frame"));
        }
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(state.compose(106, 30).expect("navigator frame"));
        }
        eprintln!(
            "navigator: {workspaces}x{tabs}x{panes}, {:.1} us/frame",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
}

#[test]
fn navigator_owns_mouse_selection_and_stable_target_focus() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    let mut open = InputOutcome::default();
    state.handle_action(UiAction::OpenNavigator, &mut open);
    let navigator = state.compose(106, 30).expect("navigator overlay");
    let navigator_text = navigator
        .cells
        .chunks(navigator.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(navigator_text.contains("client-shell"));
    assert!(navigator_text.contains("terminal"));
    assert!(!navigator_text.contains("pane 1"));

    let pane_target = {
        super::super::navigator::navigator_rows(&state.endpoint)
            .iter()
            .find(|row| matches!(row.target, NavigatorTarget::Pane { .. }))
            .map(|row| row.target.clone())
            .expect("pane row")
    };
    let pane_rect = state
        .hits
        .navigator_rows
        .iter()
        .find(|(_, target)| *target == pane_target)
        .map(|(rect, _)| *rect)
        .expect("visible pane row");
    let select = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Moved,
        column: pane_rect.x + 6,
        row: pane_rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(select.repaint);
    let accept = state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pane_rect.x + 6,
        row: pane_rect.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let request = endpoint_request(accept.actions);
    assert!(matches!(
        &request.action,
        crate::actions::Action::PaneFocus(target) if target.pane_id == "pane_1"
    ));
    assert!(state.overlay.is_none());
}

#[test]
fn copy_mode_survives_mouse_motion_and_parks_across_focus_changes() {
    let mut state = state_with_snapshot(snapshot());
    let mut initial_surface = surface();
    initial_surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 10,
        viewport_rows: 2,
    });
    state.set_surface(initial_surface);
    state.compose(106, 20).expect("composed frame");
    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);

    state.handle_input(vec![InputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Moved,
        column: 0,
        row: 0,
        modifiers: KeyModifiers::empty(),
    })]);
    assert_eq!(state.mode, ShellMode::Copy);
    assert!(state.copy_mode.is_some());

    state.handle_input_bytes(b"v");
    assert!(state
        .copy_mode
        .as_ref()
        .is_some_and(|copy_mode| copy_mode.selection.is_some()));

    let mut unfocused = snapshot();
    unfocused.focused_pane_id = Some("pane_2".into());
    unfocused.panes[0].focused = false;
    unfocused.panes.push(SnapshotPane {
        pane_id: "pane_2".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        label: None,
        cwd: Some("/repo".into()),
        foreground_cwd: Some("/repo".into()),
        focused: true,
    });
    state.set_snapshot(Box::new(unfocused.clone()));
    assert_eq!(state.mode, ShellMode::Terminal);
    assert!(state
        .copy_mode
        .as_ref()
        .is_some_and(|copy_mode| copy_mode.selection.is_some()));

    let (prefix_key, prefix_modifiers) = state.config.keybinds.prefix[0];
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        prefix_key,
        prefix_modifiers,
    ))]);
    state.set_snapshot(Box::new(unfocused.clone()));
    assert_eq!(state.mode, ShellMode::Prefix);
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert_eq!(state.mode, ShellMode::Terminal);

    let mut other_selection =
        crate::selection::Selection::absolute_range("pane_2".to_owned(), (0, 0), (0, 1));
    assert!(other_selection.finish());
    state.selection.range = Some(other_selection);
    state.set_snapshot(Box::new(unfocused));
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(|selection| selection.pane_id == "pane_2"));

    let mut other_surface = surface();
    other_surface.panes[0].pane_id = "pane_2".into();
    state.set_surface(other_surface.clone());
    other_surface.surface_revision += 1;
    other_surface.panes[0].content_revision = 1;
    state.set_surface(other_surface);
    assert!(state.selection.range.is_some());
    state.set_snapshot(Box::new(snapshot()));
    assert_eq!(state.mode, ShellMode::Copy);
    assert!(state.copy_mode.is_some());
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(|selection| selection.pane_id == "pane_1"));
    state.handle_input(vec![InputEvent::Text("ignored".into())]);
    state.handle_input(vec![InputEvent::Paste("ignored".into())]);
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(|selection| selection.pane_id == "pane_1"));

    state.mode = ShellMode::Navigate;
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert_eq!(state.mode, ShellMode::Copy);
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(|selection| selection.pane_id == "pane_1"));
}

#[test]
fn rapid_copy_motions_are_chained_from_the_previous_result() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);
    let origin = state.copy_mode.as_ref().expect("copy mode").viewport.cursor;

    let first = state.handle_input_bytes(b"w");
    let second = state.handle_input_bytes(b"w");
    assert_eq!(first.actions.len(), 1);
    assert!(second.actions.is_empty());
    let context = endpoint_request(first.actions).context;
    let intermediate = crate::actions::PaneTextPoint {
        row: origin.row,
        col: 2,
    };
    let (_, follow_up) = state.handle_endpoint_result(
        context,
        Ok(crate::actions::ActionResult::PaneCopyMotion {
            pane_id: "pane_1".into(),
            cursor: intermediate,
            content_revision: 0,
        }),
    );
    assert!(matches!(
        &follow_up[..],
        [ShellAction::Endpoint(request)]
            if matches!(
                &request.action,
                crate::actions::Action::PaneCopyMotion(params)
                    if params.cursor == intermediate
            )
    ));
}

#[test]
fn queued_copy_keys_preserve_prefix_order() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 10,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);
    let origin = state.copy_mode.as_ref().expect("copy mode").viewport.cursor;
    let motion = state.handle_input_bytes(b"w");
    state.handle_input_bytes(b"l");
    let (prefix_key, prefix_modifiers) = state.config.keybinds.prefix[0];
    state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
        prefix_key,
        prefix_modifiers,
    ))]);
    let context = endpoint_request(motion.actions).context;
    let (_, actions) = state.handle_endpoint_result(
        context,
        Ok(crate::actions::ActionResult::PaneCopyMotion {
            pane_id: "pane_1".into(),
            cursor: origin,
            content_revision: 0,
        }),
    );
    assert_eq!(state.mode, ShellMode::Copy);
    finish_copy_right(&mut state, actions, origin.col + 1);
    assert_eq!(state.mode, ShellMode::Prefix);
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|copy_mode| copy_mode.viewport.cursor.col),
        Some(origin.col.saturating_add(1))
    );
}

#[test]
fn reentering_copy_mode_on_the_same_pane_is_a_no_op() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 10,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let mut first = InputOutcome::default();
    assert!(state.enter_copy_mode(&mut first));
    state.copy_mode.as_mut().expect("copy mode").viewport.top = 0;
    let mut reenter = InputOutcome::default();
    assert!(state.enter_copy_mode(&mut reenter));
    assert!(reenter.actions.is_empty());
    assert_eq!(
        state
            .copy_mode
            .as_ref()
            .map(|copy_mode| copy_mode.viewport.offset()),
        Some(10)
    );
}

#[test]
fn copy_waits_for_endpoint_motion_before_copying_selection() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    state.set_surface(surface);
    state.compose(106, 20).expect("composed frame");
    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);
    state.handle_input_bytes(b"v");
    let origin = state.copy_mode.as_ref().expect("copy mode").viewport.cursor;
    let motion = state.handle_input_bytes(b"w");
    let queued_copy = state.handle_input_bytes(b"y");
    assert!(queued_copy.actions.is_empty());
    let context = endpoint_request(motion.actions).context;
    let target = crate::actions::PaneTextPoint {
        row: origin.row,
        col: 2,
    };
    let (_, actions) = state.handle_endpoint_result(
        context,
        Ok(crate::actions::ActionResult::PaneCopyMotion {
            pane_id: "pane_1".into(),
            cursor: target,
            content_revision: 0,
        }),
    );
    assert_eq!(state.mode, ShellMode::Terminal);
    assert!(actions.iter().any(|action| matches!(
        action,
        ShellAction::Endpoint(request)
            if matches!(
                &request.action,
                crate::actions::Action::PaneSelectionRead(params)
                    if params.anchor == origin && params.cursor == target
            )
    )));
}

#[test]
fn new_content_revision_invalidates_copy_search_coordinates() {
    let mut state = state_with_snapshot(snapshot());
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    state.set_surface(surface.clone());
    state.compose(106, 20).expect("composed frame");
    let mut enter = InputOutcome::default();
    state.handle_action(UiAction::CopyMode, &mut enter);
    let copy_mode = state.copy_mode.as_mut().expect("copy mode");
    copy_mode.search_query = "needle".into();
    copy_mode
        .search_matches
        .push(crate::actions::PaneTextRange {
            start: crate::actions::PaneTextPoint { row: 0, col: 0 },
            end: crate::actions::PaneTextPoint { row: 0, col: 1 },
        });
    copy_mode.search_total = 1;
    copy_mode.search_current = Some(0);
    copy_mode.search_current_global = Some(0);

    surface.panes[0].content_revision = 2;
    state.set_surface(surface);
    let copy_mode = state.copy_mode.as_ref().expect("copy mode retained");
    assert!(copy_mode.search_matches.is_empty());
    assert_eq!(copy_mode.search_total, 0);
    assert_eq!(copy_mode.search_current, None);
}

#[test]
fn word_selection_result_survives_focus_snapshot_lag() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.compose(106, 20).expect("composed frame");
    let hit = state.hits.panes[0].clone();
    let mut request = InputOutcome::default();
    state.request_word_selection(&hit, 0, 1, &mut request);
    let context = endpoint_request(request.actions).context;
    let mut lagging = snapshot();
    lagging.focused_pane_id = None;
    lagging.panes[0].focused = false;
    state.set_snapshot(Box::new(lagging));
    let (repaint, _) = state.handle_endpoint_result(
        context,
        Ok(crate::actions::ActionResult::PaneSelection {
            pane_id: "pane_1".into(),
            text: "hello world".into(),
        }),
    );
    assert!(repaint);
    assert!(state
        .selection
        .range
        .as_ref()
        .is_some_and(crate::selection::Selection::is_visible));
}

#[test]
fn copy_mode_repeat_during_projection_gap_stays_active() {
    for selection_before_gap in [None, Some(true), Some(false)] {
        let mut state = state_with_snapshot(snapshot());
        let mut surface = surface();
        surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
            offset_from_bottom: 0,
            max_offset_from_bottom: 20,
            viewport_rows: 2,
        });
        state.set_surface(surface);
        state.compose(106, 20).expect("composed frame");
        let mut enter = InputOutcome::default();
        state.handle_action(UiAction::CopyMode, &mut enter);
        if selection_before_gap == Some(true) {
            state.handle_input_bytes(b"V");
        }
        state.handle_input(vec![InputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Char('k'),
            KeyModifiers::empty(),
        ))]);

        let end_col = state.copy_mode.as_ref().expect("copy mode").viewport.width - 1;
        let mut next = snapshot();
        next.revision += 1;
        state.set_snapshot(Box::new(next));
        assert!(state.hits.panes.is_empty());
        assert_eq!(state.mode, ShellMode::Copy);
        if selection_before_gap == Some(false) {
            state.handle_input_bytes(b"V");
            assert_eq!(
                state
                    .selection
                    .range
                    .as_ref()
                    .expect("linewise selection")
                    .ordered_cells(),
                ((20, 0), (20, end_col))
            );
        }

        let kind = if selection_before_gap == Some(false) {
            crossterm::event::KeyEventKind::Press
        } else {
            crossterm::event::KeyEventKind::Repeat
        };
        let moved = state.handle_input(vec![InputEvent::Key(
            crate::input::TerminalKey::new(KeyCode::Char('k'), KeyModifiers::empty())
                .with_kind(kind),
        )]);
        assert!(moved.actions.iter().any(|action| matches!(
            action,
            ShellAction::Endpoint(request)
                if matches!(&request.action, crate::actions::Action::PaneScroll(params)
                    if params.pane_id == "pane_1" && params.target == ScrollTarget::Delta(-1))
        )));
        if selection_before_gap.is_some() {
            assert_eq!(
                state
                    .selection
                    .range
                    .as_ref()
                    .expect("linewise selection")
                    .ordered_cells(),
                (
                    (19, 0),
                    (
                        if selection_before_gap == Some(true) {
                            21
                        } else {
                            20
                        },
                        end_col
                    )
                )
            );
        }

        assert_eq!(state.mode, ShellMode::Copy);
        assert!(state.copy_mode.is_some());
        assert_eq!(
            state
                .copy_mode
                .as_ref()
                .map(|copy_mode| copy_mode.viewport.cursor.row),
            Some(19)
        );
    }
}
