//! Cross-layer atomic-paint regressions: real parser/renderer, mock Core sink.
use super::*;
use crate::client::core::transport::{DATA, RESIZE};
use ratatui::layout::Rect;
use std::time::Duration;

pub(in crate::client::core) fn fixture(count: usize) -> (Session, Vec<PaneId>) {
    let mut model = Model::new("synchronized-test".into());
    let ids = model.add_test_tab(
        "space",
        "main",
        (0..count).map(|i| json!({"address":format!("p{i}"), "state":"live", "pid":7+i})),
    );
    let config = crate::config::Config::default();
    let views = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let mut view = View::new(80, 24, index as u32 + 1).unwrap();
            view.visible = index == 0;
            (*id, view)
        })
        .collect::<HashMap<_, _>>();
    let channels = views.iter().map(|(id, v)| (v.channel, *id)).collect();
    let (_send, receive) = std::sync::mpsc::channel();
    let mut renderer = Renderer::default();
    renderer.set_cell_size((8, 16));
    (
        Session {
            core: super::super::transport::test_core(receive),
            options: None,
            model,
            shell: Vec::new(),
            scrollback: config.advanced.clone(),
            views,
            channels,
            document_version: 1,
            exit_when_empty: false,
            size: SurfaceSize { cols: 80, rows: 24 },
            cells: (8, 16),
            renderer,
            dirty: true,
            snapshot_dirty: true,
            synchronized_deadline: None,
            focused: true,
            last_focus: None,
            home: None,
            _lock: None,
            events: Vec::new(),
            seq: 0,
            theme: Default::default(),
            display: json!({}),
        },
        ids,
    )
}

#[test]
fn offline_theme_updates_keep_independent_colors_and_the_latest_palette_entries() {
    use super::super::CoreCommand::HostTheme;
    let (mut session, ids) = fixture(2);
    let first = ClientHostColor { r: 1, g: 2, b: 3 };
    let last = ClientHostColor { r: 4, g: 5, b: 6 };
    let changes = [
        HostThemeUpdate::DefaultColor {
            kind: ClientHostDefaultColorKind::Foreground,
            color: first,
        },
        HostThemeUpdate::PaletteColors(vec![(1, first), (2, first)]),
        HostThemeUpdate::DefaultColor {
            kind: ClientHostDefaultColorKind::Background,
            color: last,
        },
        HostThemeUpdate::PaletteColors(vec![(2, last)]),
    ];
    assert_eq!(
        session.retain_host(changes.map(|update| HostTheme { update })),
        0
    );
    assert_eq!(session.display, json!({"fg":"#010203","bg":"#040506"}));
    assert_eq!(session.theme.palette[1], Some(first));
    assert_eq!(session.theme.palette[2], Some(last));
    assert_eq!(session.views[&ids[1]].requested, (80, 24, 0, 0));
}

#[test]
fn only_agent_state_changes_advance_the_completion_sequence() {
    let (mut session, _) = fixture(2);
    session.core.events_channel = Some(90);
    for (seq, kind, data, expected) in [
        (1, "status", json!({"status":{"state":"working"}}), 1),
        (2, "status", json!({"status":{"state":"done"}}), 2),
        (3, "turn", json!({"turn":1,"state":"done"}), 2),
        (
            4,
            "label",
            json!({"labels":{"herdr.display_name":"renamed"}}),
            2,
        ),
        (5, "foreground", json!({"pid":23,"cwd":"/tmp"}), 2),
        (
            6,
            "status",
            json!({"status":{"state":"done","message":"finished"}}),
            2,
        ),
        (7, "status", json!({"status":{"state":"working"}}), 7),
        (8, "status", json!({"status":{"state":"idle"}}), 8),
    ] {
        let event = json!({"method":"event","params":{
            "seq":seq,"terminal":"p1","type":kind,"data":data
        }});
        session
            .consume(Frame {
                channel: 90,
                kind: DATA,
                payload: format!("{event}\n").into_bytes(),
            })
            .unwrap();
        let snapshot = session.model.snapshot();
        assert_eq!(snapshot.agents[0].state_change_seq, expected, "{event}");
        assert_eq!(session.seq, seq);
    }
}

#[test]
fn presentation_bytes_do_not_override_core_metadata() {
    let (mut session, ids) = fixture(1);
    let id = ids[0];
    let facts = &mut session.model.records.get_mut(&id).unwrap().facts;
    facts["cwd"] = json!("/core");
    facts["title"] = json!("from Core");
    facts["status"] = json!({"state":"working"});
    let before = session.model.records[&id].facts.clone();
    data(&mut session, id, b"before\x1b]0;partial");
    data(&mut session, id, b" title\x07\x1b]2;other\x07\x1b]7;file:///tmp\x07\x1b]9;4;3;\x07\x1b]7501;state=done\x07after");
    assert_eq!(session.model.records[&id].facts, before);
    assert!(text(&surface(&mut session).unwrap()).contains("beforeafter"));
}

#[test]
fn turn_status_does_not_close_a_live_pane_or_corrupt_its_lifecycle() {
    for state in [
        json!("done"),
        json!("blocked"),
        json!("error"),
        json!("idle"),
        json!(null),
    ] {
        let (mut session, ids) = fixture(1);
        let id = ids[0];
        session.core.events_channel = Some(90);
        data(&mut session, id, b"COMMITTED_ANSWER");
        surface(&mut session).unwrap();
        let channel = session.views[&id].channel;
        session
            .consume(Frame {
                channel: 90,
                kind: DATA,
                payload: serde_json::to_vec(&json!({
                    "method":"event", "params": {
                        "seq":1, "terminal":"p0", "type":"turn",
                        "data":{"turn":1,"state":state}
                    }
                }))
                .unwrap()
                .into_iter()
                .chain(b"\n".as_slice().iter().copied())
                .collect(),
            })
            .unwrap();
        let facts = &session.model.records[&id].facts;
        assert_eq!(facts["state"], "live", "turn state is not process state");
        assert_eq!(facts["turn"], 1);
        assert_eq!(facts["pid"], 7);
        assert!(!session.views[&id].closed, "a completed task is not CLOSE");
        assert_eq!(session.views[&id].channel, channel);
        // If no footer DATA follows, ordinary input must still be admitted;
        // previously it incorrectly reported "Core program has finished".
        let input = super::super::input::for_target(
            &session.model,
            &session.views,
            "p0",
            &[crate::protocol::PaneInput::Paste("x".into())],
        )
        .unwrap();
        assert_eq!(input, Some((channel, b"x".to_vec())));
        // Pi's final footer often follows the turn event. It must not cause a
        // transport failure/recovery that wipes and replays the committed pane.
        data(&mut session, id, b" FINAL_FOOTER");
        let frame = surface(&mut session).unwrap();
        assert!(text(&frame).contains("COMMITTED_ANSWER FINAL_FOOTER"));
    }
}

#[test]
fn fresh_public_cwd_is_available_to_creation_before_foreground_events() {
    let (mut session, ids) = fixture(1);
    let facts = &mut session.model.records.get_mut(&ids[0]).unwrap().facts;
    facts["cwd"] = json!("/launch");
    facts["foreground"] = json!({"cwd":"/working","pid":42});
    assert!(facts.get("last_cwd").is_none());
    assert_eq!(
        session
            .cwd_for_workspace(&session.model.active_workspace)
            .as_deref(),
        Some("/working")
    );
}

#[test]
fn foreground_event_updates_nested_facts_not_the_program_identity() {
    let (mut session, ids) = fixture(1);
    let id = ids[0];
    session.core.events_channel = Some(90);
    session.model.records.get_mut(&id).unwrap().facts["cwd"] = json!("/launch");
    session.model.records.get_mut(&id).unwrap().facts["argv"] = json!(["shell"]);
    for (i, foreground) in [
        json!({"pid":42,"cwd":"/working","argv":["pi"],"name":"pi"}),
        json!(null),
    ]
    .into_iter()
    .enumerate()
    {
        session
            .consume(Frame {
                channel: 90,
                kind: DATA,
                payload: serde_json::to_vec(&json!({
                    "method":"event", "params": {
                        "seq":i+1, "terminal":"p0", "type":"foreground",
                        "data":foreground
                    }
                }))
                .unwrap()
                .into_iter()
                .chain(b"\n".as_slice().iter().copied())
                .collect(),
            })
            .unwrap();
        let facts = &session.model.records[&id].facts;
        assert_eq!(facts["foreground"], foreground);
        assert_eq!(facts["last_cwd"], "/working");
        assert_eq!(facts["pid"], 7);
        assert_eq!(facts["cwd"], "/launch");
        assert_eq!(facts["argv"], json!(["shell"]));
        assert_eq!(facts["state"], "live");
        assert!(!session.views[&id].closed);
    }
}

fn data(session: &mut Session, id: PaneId, bytes: &[u8]) -> Vec<CoreEvent> {
    session
        .consume(Frame {
            channel: session.views[&id].channel,
            kind: DATA,
            payload: bytes.to_vec(),
        })
        .unwrap()
}
fn surface(session: &mut Session) -> Option<Surface> {
    session.publish().into_iter().find_map(|m| match m {
        CoreEvent::Surface(s) => Some(s),
        _ => None,
    })
}
fn text(frame: &Surface) -> String {
    frame
        .frame
        .cells
        .iter()
        .map(|c| c.symbol.as_str())
        .collect()
}

#[test]
fn publish_orders_new_and_retained_surfaces_after_their_snapshot() {
    let (mut session, _) = fixture(1);
    let assert_snapshot_first = |events: &[CoreEvent], revision| {
        let [CoreEvent::Snapshot(snapshot), CoreEvent::Surface(surface), ..] = events else {
            panic!("expected snapshot followed by pane surface");
        };
        assert_eq!(snapshot.revision, revision);
        assert_eq!(surface.projection_revision, revision);
        assert_eq!(surface.boot_id, snapshot.boot_id);
    };
    assert_snapshot_first(&session.publish(), session.model.revision);

    // Metadata-only publication reuses the previous paint.
    assert!(!session.dirty);
    session.model.revision += 1;
    session.snapshot_dirty = true;
    assert_snapshot_first(&session.publish(), session.model.revision);
}

#[test]
fn synchronized_scroll_serial_advances_only_with_committed_cells() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(&mut s, id, b"committed");
    surface(&mut s).unwrap();
    data(&mut s, id, b"\x1b[?2026h");
    s.views.get_mut(&id).unwrap().scroll_serial = 12;
    s.dirty = true;
    assert_eq!(surface(&mut s).unwrap().panes[0].scroll_serial, 0);
    data(&mut s, id, b"new\x1b[?2026l");
    assert_eq!(surface(&mut s).unwrap().panes[0].scroll_serial, 12);
}

#[test]
fn pending_dirty_cannot_publish_synchronized_intermediate_clear() {
    for pending in [false, true] {
        let (mut s, ids) = fixture(1);
        let id = ids[0];
        data(&mut s, id, b"BEFORE_SYNCHRONIZED_PAINT");
        let before = surface(&mut s).unwrap();
        if pending {
            data(&mut s, id, b"\x1b[0m");
        }
        data(&mut s, id, b"\x1b[?2026h\x1b[2J\x1b[H");
        if let Some(held) = surface(&mut s) {
            assert_eq!(held.frame, before.frame);
            assert_eq!(
                held.panes[0].content_revision,
                before.panes[0].content_revision
            );
        }
        assert!(!s.dirty, "holding must not busy-loop the worker");
        assert!(s.synchronized_deadline.is_some());
        data(&mut s, id, b"AFTER_SYNCHRONIZED_PAINT\x1b[?2026l");
        assert!(text(&surface(&mut s).unwrap()).contains("AFTER_SYNCHRONIZED_PAINT"));
        assert!(s.synchronized_deadline.is_none());
    }
}

#[test]
fn synchronized_pane_does_not_block_switching_to_another_pane_or_snapshot_revisions() {
    let (mut s, ids) = fixture(2);
    data(&mut s, ids[0], b"FIRST_COMMITTED");
    data(&mut s, ids[1], b"SECOND_OLD");
    let before = surface(&mut s).unwrap();
    data(&mut s, ids[0], b"\x1b[?2026h\x1b[2J\x1b[HFIRST_PARTIAL");
    assert!(surface(&mut s).is_none());
    s.dirty = true; // A forced compose must still use the committed pane.
    let held = surface(&mut s).unwrap();
    assert!(text(&held).contains("FIRST_COMMITTED"));
    assert!(!text(&held).contains("FIRST_PARTIAL"));
    assert_eq!(
        held.panes[0].content_revision,
        before.panes[0].content_revision
    );
    s.model.revision += 1;
    s.snapshot_dirty = true;
    let metadata = surface(&mut s).unwrap();
    assert_eq!(metadata.projection_revision, s.model.revision);
    assert_eq!(metadata.frame, held.frame);

    s.model.focus(ids[1]).unwrap();
    s.views.get_mut(&ids[0]).unwrap().visible = false;
    s.views.get_mut(&ids[1]).unwrap().visible = true;
    data(&mut s, ids[1], b"\rSECOND_NEW");
    let selected = surface(&mut s).unwrap();
    assert_eq!(selected.panes.len(), 1);
    assert_eq!(selected.panes[0].pane_id, "p1");
    assert!(text(&selected).contains("SECOND_NEW"));
    assert!(!text(&selected).contains("FIRST"));
    data(&mut s, ids[0], b"\x1b[?2026l");
    assert!(surface(&mut s).is_none());
}

#[test]
fn synchronized_cursor_links_and_styles_stay_committed_until_end() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(
        &mut s,
        id,
        b"\x1b[31m\x1b]8;;https://old.example\x07OLD_LINK\x1b]8;;\x07\x1b[6 q",
    );
    let before = surface(&mut s).unwrap();
    assert_eq!(before.frame.hyperlinks, vec!["https://old.example"]);
    data(&mut s, id, b"\x1b[0m");
    data(&mut s,id,b"\x1b[?2026h\x1b[2J\x1b[H\x1b[32m\x1b]8;;https://new.example\x07NEW_LINK\x1b]8;;\x07\x1b[2 q");
    let held = surface(&mut s).unwrap();
    assert!(std::sync::Arc::ptr_eq(&held.frame, &before.frame));
    data(&mut s, id, b"\x1b[?2026l");
    let after = surface(&mut s).unwrap();
    assert_eq!(after.frame.hyperlinks, vec!["https://new.example"]);
    assert!(text(&after).contains("NEW_LINK"));
    assert_ne!(after.frame.cursor, before.frame.cursor);
}

#[test]
fn synchronized_geometry_uses_latest_grid_and_clips_wide_cells_without_leaking() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(
        &mut s,
        id,
        "\x1b]8;;https://old.example\x07A中文\x1b]8;;\x07".as_bytes(),
    );
    let original = surface(&mut s).unwrap();
    data(&mut s, id, b"\x1b[?2026h\x1b[2J\x1b[H");
    s.consume(Frame {
        channel: s.views[&id].channel,
        kind: RESIZE,
        payload: [2u16.to_le_bytes(), 5u16.to_le_bytes()].concat(),
    })
    .unwrap();
    s.size = SurfaceSize { cols: 2, rows: 5 };
    let held = surface(&mut s).unwrap();
    assert_eq!((held.frame.width, held.frame.height), (2, 5));
    assert_eq!((s.views[&id].size.0, s.views[&id].size.1), (2, 5));
    assert_eq!(held.frame.cells[0].symbol, "A");
    assert_eq!(
        held.frame.cells[1].symbol, " ",
        "cannot leave half a wide glyph"
    );
    assert_eq!(held.frame.cells[0].hyperlink, Some(0));
    assert_eq!(held.frame.cells[1].hyperlink, None);
    assert!(!held.frame.cursor.as_ref().unwrap().visible);
    s.size = SurfaceSize { cols: 80, rows: 24 };
    s.dirty = true;
    let restored = surface(&mut s).unwrap();
    assert!(std::sync::Arc::ptr_eq(&restored.frame, &original.frame));
    assert_eq!(restored.frame.cells[1].symbol, "中");
    assert!(restored.frame.cursor.as_ref().unwrap().visible);
    data(&mut s, id, b"OK\x1b[?2026l");
    assert!(text(&surface(&mut s).unwrap()).contains("OK"));
}

#[test]
fn synchronized_timeout_wakes_and_releases_only_the_local_paint_hold() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(&mut s, id, b"COMMITTED");
    surface(&mut s).unwrap();
    data(&mut s, id, b"\x1b[0m");
    data(&mut s, id, b"\x1b[?2026h\x1b[2J\x1b[HPARTIAL");
    surface(&mut s).unwrap();
    let until = s.synchronized_deadline.unwrap();
    assert!(until.saturating_duration_since(Instant::now()) <= Duration::from_secs(1));
    assert!(s.wait_deadline().is_some_and(|t| t <= until));
    assert!(!s.dirty);
    s.expire_synchronized(until);
    assert!(s.dirty);
    assert!(s.synchronized_deadline.is_none());
    assert!(!s.views[&id].terminal.synchronized_output_state());
    assert!(text(&surface(&mut s).unwrap()).contains("PARTIAL"));
    data(&mut s, id, b"_CONTINUED");
    assert!(s.synchronized_deadline.is_none());
    assert!(text(&surface(&mut s).unwrap()).contains("PARTIAL_CONTINUED"));
    data(&mut s, id, b"\x1b[?2026l");
    surface(&mut s).unwrap();
    data(&mut s, id, b"\x1b[?2026h");
    assert!(
        s.synchronized_deadline.is_some(),
        "a new update gets its own bounded wait"
    );
}

#[test]
fn close_and_replaced_attach_cannot_keep_a_frozen_pane_or_stale_timer() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(&mut s, id, b"OLD_ATTACHMENT");
    surface(&mut s).unwrap();
    data(&mut s, id, b"\x1b[0m");
    data(&mut s, id, b"\x1b[?2026h\x1b[2J\x1b[H");
    assert!(text(&surface(&mut s).unwrap()).contains("OLD_ATTACHMENT"));
    s.consume(Frame {
        channel: s.views[&id].channel,
        kind: CLOSE,
        payload: vec![],
    })
    .unwrap();
    surface(&mut s).unwrap();
    assert!(s.synchronized_deadline.is_none());
    s.views.insert(id, View::new(80, 24, 42).unwrap());
    s.channels.clear();
    s.channels.insert(42, id);
    data(&mut s, id, b"\x1b[?2026h\x1b[2J\x1b[HUNCOMMITTED");
    s.dirty = true;
    let first = surface(&mut s).unwrap();
    assert!(!text(&first).contains("OLD_ATTACHMENT"));
    assert!(!text(&first).contains("UNCOMMITTED"));
    data(&mut s, id, b"\x1b[?2026l");
    assert!(text(&surface(&mut s).unwrap()).contains("UNCOMMITTED"));
}

#[test]
fn synchronized_effects_and_input_protocols_are_not_gated_on_paint() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(&mut s, id, b"COMMITTED");
    surface(&mut s).unwrap();
    data(&mut s, id, b"\x1b[0m");
    let effects = data(
        &mut s,
        id,
        b"\x1b[?2026h\x1b[2J\x1b[H\x07\x1b]52;c;Y29weQ==\x07\x1b[?1000h",
    );
    assert!(effects
        .iter()
        .any(|m| matches!(m, CoreEvent::TerminalBell { .. })));
    assert!(effects
        .iter()
        .any(|m| matches!(m, CoreEvent::Clipboard { .. })));
    let messages = s.publish();
    assert!(messages
        .iter()
        .any(|m| matches!(m, CoreEvent::MouseCapture { enabled: true, .. })));
    assert!(!s.dirty);
}

#[test]
fn synchronized_images_keep_the_committed_scene_without_reuploading_or_losing_delivery() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(
        &mut s,
        id,
        b"\x1b_Ga=T,f=32,i=1,p=1,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\",
    );
    let before = surface(&mut s).unwrap();
    assert_eq!(before.graphics.assets.len(), 1);
    assert_eq!(before.graphics.placements.len(), 1);
    s.model.revision += 1;
    s.snapshot_dirty = true;
    let metadata = surface(&mut s).unwrap();
    assert!(std::sync::Arc::ptr_eq(&before.frame, &metadata.frame));
    assert_eq!(metadata.graphics.placements, before.graphics.placements);
    assert!(metadata.graphics.assets.is_empty());
    data(&mut s, id, b"\x1b[0m");
    data(&mut s,id,b"\x1b[?2026h\x1b[2J\x1b[H\x1b_Ga=d,d=A,q=2;\x1b\\\x1b_Ga=T,f=32,i=2,p=1,s=1,v=1,c=1,r=1,q=2;AP8A/w==\x1b\\");
    let held = surface(&mut s).unwrap();
    assert_eq!(held.graphics.placements, before.graphics.placements);
    assert!(held.graphics.assets.is_empty());
    s.dirty = true;
    let again = surface(&mut s).unwrap();
    assert_eq!(again.graphics.placements, before.graphics.placements);
    assert!(again.graphics.assets.is_empty());
    data(&mut s, id, b"\x1b[?2026l");
    let after = surface(&mut s).unwrap();
    assert_eq!(after.graphics.assets.len(), 1);
    assert_eq!(after.graphics.placements.len(), 1);
    assert_ne!(
        after.graphics.placements[0].asset,
        before.graphics.placements[0].asset
    );
}

#[test]
fn synchronized_hidden_output_keeps_early_exit_and_reveal_uses_completed_content() {
    let (mut s, ids) = fixture(2);
    data(&mut s, ids[0], b"FIRST_OLD");
    data(&mut s, ids[1], b"SECOND_ONLY");
    surface(&mut s).unwrap();
    s.model.focus(ids[1]).unwrap();
    s.views.get_mut(&ids[0]).unwrap().visible = false;
    s.views.get_mut(&ids[1]).unwrap().visible = true;
    s.dirty = true;
    assert!(text(&surface(&mut s).unwrap()).contains("SECOND_ONLY"));
    data(&mut s, ids[0], b"\x1b[?2026h\x1b[2J\x1b[HFIRST_FINISHED");
    assert!(surface(&mut s).is_none());
    data(&mut s, ids[0], b"\x1b[?2026l");
    assert!(surface(&mut s).is_none());
    assert!(s.synchronized_deadline.is_none());
    s.model.focus(ids[0]).unwrap();
    s.views.get_mut(&ids[1]).unwrap().visible = false;
    s.views.get_mut(&ids[0]).unwrap().visible = true;
    s.dirty = true;
    assert!(text(&surface(&mut s).unwrap()).contains("FIRST_FINISHED"));
}

#[test]
fn complete_sync_in_one_data_frame_needs_no_wait_and_recovery_clears_frozen_content() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(&mut s, id, b"\x1b[?2026hCOMPLETE\x1b[?2026l");
    assert!(text(&surface(&mut s).unwrap()).contains("COMPLETE"));
    assert!(s.synchronized_deadline.is_none());
    data(&mut s, id, b"\x1b[0m");
    data(&mut s, id, b"\x1b[?2026h\x1b[2J\x1b[HUNCOMMITTED");
    assert!(text(&surface(&mut s).unwrap()).contains("COMPLETE"));
    s.renderer.resume_connection();
    s.dirty = true;
    let fresh = surface(&mut s).unwrap();
    assert!(!text(&fresh).contains("COMPLETE"));
    assert!(!text(&fresh).contains("UNCOMMITTED"));
    data(&mut s, id, b"\x1b[?2026l");
    assert!(text(&surface(&mut s).unwrap()).contains("UNCOMMITTED"));
}

#[test]
fn reserved_graphics_slots_do_not_upload_or_spin_on_unrepresentable_assets() {
    use crate::kitty_graphics::{surface::*, HostCellSize};
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(
        &mut s,
        id,
        b"\x1b_Ga=T,f=32,i=1,p=1,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\",
    );
    let panes = [ScenePane {
        id,
        public_id: "p0",
        inner_rect: Rect::new(0, 0, 80, 24),
        terminal: &s.views[&id].terminal,
    }];
    let cells = HostCellSize {
        width_px: 8,
        height_px: 16,
    };
    let (none, cache, _) = collect_scene_with_limit(&panes, &[], cells, &Default::default(), 0);
    assert!(none.placements.is_empty() && none.assets.is_empty());
    assert!(!cache.has_pending());
    let (one, _, _) = collect_scene_with_limit(&panes, &[], cells, &cache, 1);
    assert_eq!(one.placements.len(), 1);
    assert_eq!(one.assets.len(), 1);
}

#[test]
fn synchronized_native_image_clips_at_the_pixel_edge_of_the_last_cell() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    s.views.get_mut(&id).unwrap().display_cells(8, 16);
    data(
        &mut s,
        id,
        b"\x1b[1;40H\x1b_Ga=T,f=24,i=1,p=1,s=4,v=1,X=7,q=2;////////////////\x1b\\",
    );
    let before = surface(&mut s).unwrap();
    assert_eq!(before.graphics.placements[0].cols, 2);
    data(&mut s, id, b"\x1b[?2026h\x1b[2J");
    s.size.cols = 40;
    s.dirty = true;
    let held = surface(&mut s).unwrap();
    let patch = &held.graphics.placements[0];
    assert_eq!((patch.cols, patch.source_width, patch.x_offset), (1, 1, 7));
    assert!(held.graphics.assets.is_empty());
}

#[test]
fn synchronized_image_clips_and_restores_with_latest_pane_geometry() {
    let (mut s, ids) = fixture(1);
    let id = ids[0];
    data(
        &mut s,
        id,
        b"\x1b[1;39H\x1b_Ga=T,f=32,i=1,p=1,s=1,v=1,c=4,r=1,q=2;/wAA/w==\x1b\\",
    );
    let before = surface(&mut s).unwrap();
    assert_eq!(before.graphics.placements[0].x, 38);
    data(&mut s, id, b"\x1b[?2026h\x1b[2J\x1b_Ga=d,d=A,q=2;\x1b\\");
    s.consume(Frame {
        channel: s.views[&id].channel,
        kind: RESIZE,
        payload: [20u16.to_le_bytes(), 24u16.to_le_bytes()].concat(),
    })
    .unwrap();
    s.size.cols = 40;
    let held = surface(&mut s).unwrap();
    assert_eq!(held.graphics.placements.len(), 1);
    let image = &held.graphics.placements[0];
    assert_eq!(image.asset, before.graphics.placements[0].asset);
    assert_eq!((image.x, image.cols), (38, 2));
    assert!(u32::from(image.x) + image.cols <= 40);
    assert!(held.graphics.assets.is_empty());
    s.size.cols = 20;
    s.dirty = true;
    let cropped = surface(&mut s).unwrap();
    assert!(cropped.graphics.placements.is_empty());
    assert!(cropped.graphics.retained_assets.contains(&image.asset));
    s.size.cols = 40;
    s.dirty = true;
    let restored = surface(&mut s).unwrap();
    assert_eq!(restored.graphics.placements, held.graphics.placements);
    assert!(restored.graphics.assets.is_empty());
    data(&mut s, id, b"\x1b[?2026l");
    assert!(surface(&mut s).unwrap().graphics.placements.is_empty());
}
