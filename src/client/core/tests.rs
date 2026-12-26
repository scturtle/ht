use super::session::replay_lines;
use super::view::View;
use super::*;
use crate::{layout::PaneId, protocol::SurfaceSize};
use ratatui::layout::Rect;
use serde_json::json;
use std::collections::HashMap;

#[test]
fn a_shared_launch_without_an_override_uses_the_core_default() {
    assert_eq!(selected_socket(None, "default", false).unwrap(), None);
    let command = transport::command(
        std::path::Path::new("herdr-core"),
        std::path::Path::new("/client/state"),
        None,
        false,
    );
    assert!(!command.get_envs().any(|(key, value)| {
        value.is_some() && matches!(key.to_str(), Some("HC_SOCKET" | "HC_SESSION"))
    }));
}

#[test]
fn hc_socket_selects_an_external_core_without_creating_a_session_socket() {
    // No directory creation or existence check: `hc connect` handles the target.
    let socket = PathBuf::from("/external/nonexistent/runtime/other.sock");
    assert_eq!(
        selected_socket(Some(socket.clone()), "default", false).unwrap(),
        Some(socket)
    );
    // Match hc's support for paths relative to the caller's working directory.
    let relative = PathBuf::from("other.sock");
    assert_eq!(
        selected_socket(Some(relative.clone()), "default", false).unwrap(),
        Some(relative)
    );
}

#[test]
fn hc_socket_rejects_empty_paths_and_private_session_conflicts() {
    for (socket, isolate) in [
        (PathBuf::new(), false),
        (PathBuf::from("/external/core.sock"), true),
    ] {
        assert_eq!(
            selected_socket(Some(socket), "private", isolate)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn relay_receives_the_selected_socket_without_private_xdg_overrides() {
    let socket = PathBuf::from("/external/core.sock");
    let command = transport::command(
        std::path::Path::new("herdr-core"),
        std::path::Path::new("/client/state"),
        Some(&socket),
        false,
    );
    let env = command.get_envs().collect::<HashMap<_, _>>();
    assert_eq!(
        env.get(std::ffi::OsStr::new("HC_SOCKET")),
        Some(&Some(socket.as_os_str()))
    );
    for key in ["XDG_RUNTIME_DIR", "XDG_STATE_HOME", "XDG_CONFIG_HOME"] {
        assert!(!env.contains_key(std::ffi::OsStr::new(key)));
    }
}

fn endpoint() -> (EndpointHandle, mpsc::Receiver<WorkerCommand>) {
    EndpointHandle::channel(Default::default())
}

#[test]
fn revealing_a_passive_pane_announces_its_grid_without_resizing_hidden_programs() {
    let mut view = view::View::new(50, 27, 1).unwrap();
    assert_eq!(
        view.request_visible_size(true, (50, 27, 0, 0)),
        Some((false, false))
    );
    assert_eq!(view.request_visible_size(false, (100, 27, 8, 16)), None);
    assert_eq!(
        view.requested,
        (50, 27, 0, 0),
        "hidden panes must not overwrite remembered requests"
    );
    view.authoritative_size((100, 27, 0, 0));
    assert_eq!(
        view.request_visible_size(true, (50, 27, 0, 0)),
        Some((true, false)),
        "revealing after another client resized must send RESIZE even for an unchanged request"
    );
    assert_eq!(
        view.size,
        (100, 27, 0, 0),
        "only Core's ordered RESIZE updates the parser grid"
    );
    assert_eq!(
        view.request_visible_size(true, (50, 27, 0, 0)),
        Some((false, false)),
        "ordinary snapshots must not fight the geometry leader"
    );
}

#[test]
fn configured_shell_is_an_executable_not_a_command_string_or_runtime_fallback() {
    let mut config = crate::config::Config::default();
    assert!(session::configured_shell(&config).is_empty());
    for shell in ["fish", "/a path/fish", "powershell.exe"] {
        config.terminal.default_shell = shell.into();
        assert_eq!(session::configured_shell(&config), vec![shell.to_owned()]);
    }
}

#[test]
fn tiny_input_bursts_are_batched_and_keep_order() {
    let (mut endpoint, receiver) = endpoint();
    for i in 0..1000 {
        endpoint
            .send(CoreCommand::Focus {
                focused: i % 2 == 0,
            })
            .unwrap();
    }
    let mut count = 0;
    let mut batches = 0;
    while let Ok(WorkerCommand::Input(batch)) = receiver.try_recv() {
        let batch = std::mem::take(&mut *batch.lock().unwrap());
        endpoint.queued.fetch_sub(batch.bytes, Ordering::AcqRel);
        for message in batch.messages {
            assert!(matches!(message,CoreCommand::Focus{focused} if focused==(count%2==0)));
            count += 1;
        }
        batches += 1;
    }
    assert_eq!(count, 1000);
    assert!(batches < 64);
    assert_eq!(endpoint.queued.load(Ordering::Acquire), 0);
}

#[test]
fn recovery_drain_does_not_leave_new_input_in_an_orphaned_batch() {
    let (mut endpoint, receiver) = endpoint();
    let (mut session, _) = session::test_session(1);
    endpoint.send(CoreCommand::Focus { focused: true }).unwrap();
    assert_eq!(drain_input(&mut session, &receiver, &endpoint.queued), 0);
    assert_eq!(endpoint.queued.load(Ordering::Acquire), 0);
    endpoint
        .send(CoreCommand::Focus { focused: false })
        .unwrap();
    let WorkerCommand::Input(batch) = receiver
        .try_recv()
        .expect("new input must enqueue a live batch after recovery")
    else {
        panic!("input batch")
    };
    let batch = std::mem::take(&mut *batch.lock().unwrap());
    assert_eq!(batch.messages.len(), 1);
    assert!(matches!(
        batch.messages[0],
        CoreCommand::Focus { focused: false }
    ));
    assert_eq!(endpoint.queued.load(Ordering::Acquire), batch.bytes);
}

#[test]
fn queued_input_memory_is_bounded() {
    let (mut endpoint, _receiver) = endpoint();
    let paste = CoreCommand::PaneInput {
        pane_id: "opaque/terminal".into(),
        events: vec![crate::protocol::PaneInput::Paste("a".repeat(512 * 1024))],
    };
    let mut accepted = 0;
    while endpoint.send(paste.clone()).is_ok() {
        accepted += 1;
        assert!(accepted < 9);
    }
    assert!(accepted > 0);
    assert!(endpoint.queued.load(Ordering::Acquire) <= 4 * 1024 * 1024);
}

#[test]
fn large_paste_slot_lasts_until_worker_finishes_or_discards_the_batch() {
    let (mut endpoint, receiver) = endpoint();
    let paste = || CoreCommand::PaneInput {
        pane_id: "terminal".into(),
        events: vec![crate::protocol::PaneInput::Paste("a".repeat(2 << 20))],
    };
    assert!(endpoint.send(paste()).unwrap());
    let WorkerCommand::Input(batch) = receiver.try_recv().unwrap() else {
        panic!("input")
    };
    let input = std::mem::take(&mut *batch.lock().unwrap());
    endpoint.queued.fetch_sub(input.bytes, Ordering::AcqRel);
    assert!(matches!(
        endpoint.send(paste()),
        Err(SendError::Rejected(_))
    ));
    drop(batch);
    assert!(endpoint.send(paste()).unwrap());
    let (mut session, _) = session::test_session(1);
    assert_eq!(drain_input(&mut session, &receiver, &endpoint.queued), 1);
    assert!(endpoint.send(paste()).unwrap());
}

#[test]
fn client_presentation_identity_is_scoped_and_cannot_escape_its_directory() {
    let a = presentation_identity(None, Some("/dev/pts/4".into()))
        .unwrap()
        .unwrap();
    assert_eq!(
        Some(a.clone()),
        presentation_identity(None, Some("/dev/pts/4".into())).unwrap()
    );
    assert_ne!(
        Some(a),
        presentation_identity(None, Some("/dev/pts/5".into())).unwrap()
    );
    assert_eq!(presentation_identity(None, None).unwrap(), None);
    assert_eq!(
        presentation_identity(Some("client-A".into()), None)
            .unwrap()
            .as_deref(),
        Some("client-A")
    );
    for invalid in ["", "..", "../other", "/tmp/other", "one/two", "a\n"] {
        assert!(presentation_identity(Some(invalid.into()), None).is_err());
    }
    let root = std::env::temp_dir().join(format!(
        "herdr-client-prefs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    session::ensure_private_directory(&root).unwrap();
    let first = session::client_preferences(&root, Some("client-A")).unwrap();
    let second = session::client_preferences(&root, Some("client-B")).unwrap();
    assert!(session::client_preferences(&root, Some("client-A")).is_err());
    assert!(
        !root.join("client.lock").exists(),
        "no runtime-wide client lock"
    );
    drop(first);
    assert!(session::client_preferences(&root, Some("client-A")).is_ok());
    assert!(session::client_preferences(&root, None).unwrap().is_none());
    drop(second);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn desired_geometry_never_infers_the_authoritative_grid_or_fights_another_client() {
    let mut view = view::View::new(80, 24, 2).unwrap();
    let revision = view.revision;
    assert_eq!(view.request_size((100, 30, 8, 16)), (true, true));
    assert_eq!(
        view.size,
        (80, 24, 0, 0),
        "a desired size is never the parser grid"
    );
    assert_eq!(view.revision, revision);
    assert_eq!(view.resize_request(), [100, 0, 30, 0]);
    view.display_cells(8, 16);
    assert_eq!(view.size, (80, 24, 8, 16), "host pixels are not a grid");
    // Another client wins the pane: only its RESIZE may move the parser.
    view.authoritative_size((60, 12, 8, 16));
    assert_eq!(view.size, (60, 12, 8, 16));
    assert_eq!(view.requested, (100, 30, 8, 16));
    assert_eq!(
        view.request_size((100, 30, 8, 16)),
        (false, false),
        "do not echo a feedback resize when another viewer wins"
    );
    assert_eq!(view.size, (60, 12, 8, 16));
    assert_eq!(view.request_size((110, 30, 8, 16)), (true, false));
    assert_eq!(view.size, (60, 12, 8, 16));
}

#[test]
fn ordered_frames_apply_resize_output_and_close_without_a_paint_boundary() {
    let id = PaneId::from_raw(1);
    let mut view = view::View::new(80, 24, 7).unwrap();
    // Malformed or zero geometry fails closed instead of adopting a bad grid.
    for payload in [&b""[..], b"\x50", b"\x50\x00\x18"] {
        assert!(
            view::apply_frame(
                &mut view::View::new(80, 24, 7).unwrap(),
                id,
                3,
                payload,
                (0, 0)
            )
            .is_err(),
            "{payload:?}"
        );
    }
    assert!(
        view::apply_frame(
            &mut view::View::new(80, 24, 7).unwrap(),
            id,
            3,
            &[0, 0, 24, 0],
            (0, 0)
        )
        .is_err(),
        "zero columns is not a grid"
    );
    // An authoritative RESIZE moves the parser even while it is the desired size.
    assert_eq!(view.size, (80, 24, 0, 0));
    view::apply_frame(&mut view, id, 3, &[60, 0, 12, 0], (8, 16)).unwrap();
    assert_eq!(view.size, (60, 12, 8, 16));
    // The first paint is ordinary DATA: it feeds the parser immediately.
    let outcome = view::apply_frame(&mut view, id, 0, b"HELLO", (8, 16)).unwrap();
    assert!(matches!(
        outcome,
        Some(view::FrameOutcome::Output(result)) if result.request_render
    ));
    assert_eq!(view.terminal.cursor_state().unwrap().x, 5);
    assert!(!view.closed);
    // CLOSE retires presentation and nothing afterwards is accepted.
    assert!(matches!(
        view::apply_frame(&mut view, id, 2, b"", (8, 16)).unwrap(),
        Some(view::FrameOutcome::Changed)
    ));
    assert!(view.closed);
    assert!(view::apply_frame(&mut view, id, 0, b"late", (8, 16)).is_err());
    assert!(
        view::apply_frame(&mut view::View::new(80, 24, 7).unwrap(), id, 6, b"", (0, 0)).is_err()
    );
}

#[test]
fn focus_claims_the_pane_grid_under_the_latest_policy() {
    let mut view = view::View::new(80, 24, 7).unwrap();
    assert_eq!(view.resize_request(), [80, 0, 24, 0]);
    // The layout changed while this pane was showing another client's grid.
    view.request_size((100, 30, 8, 16));
    assert_eq!(view.size, (80, 24, 0, 0), "requesting is not adopting");
    assert_eq!(
        view.resize_request(),
        [100, 0, 30, 0],
        "focus sends the reclaimed grid, not the old one"
    );
}

#[test]
fn core_directory_can_reopen_but_not_replace_a_file() {
    let path = std::env::temp_dir().join(format!(
        "herdr-core-directory-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    session::ensure_private_directory(&path).unwrap();
    session::ensure_private_directory(&path).unwrap();
    let file = path.join("not-a-directory");
    std::fs::write(&file, b"unchanged").unwrap();
    assert!(session::ensure_private_directory(&file).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"unchanged");
    std::fs::remove_dir_all(path).unwrap();
}

fn fixture(count: usize) -> (model::Model, HashMap<PaneId, view::View>) {
    let mut model = model::Model::new("core-test".into());
    let ids = model.add_test_tab(
        "space",
        "main",
        (0..count).map(|i| json!({"address":format!("opaque/t{i}"),"state":"live"})),
    );
    let mut views = HashMap::new();
    for (i, id) in ids.into_iter().enumerate() {
        let mut view = view::View::new(120, 40, i as u32 + 2).unwrap();
        view.visible = i == 0;
        for n in 0..30 {
            view.terminal.process_pty_bytes(
                id,
                format!("\x1b[32mpane {i} populated {n}\x1b[0m\r\n").as_bytes(),
            );
        }
        views.insert(id, view);
    }
    (model, views)
}

#[test]
fn retained_projection_keeps_hidden_status_updates_from_freezing_client_overlays() {
    use crate::client::shell::{ShellConfig, ShellState};
    let (mut model, views) = fixture(1);
    let hidden = model.add_test_tab(
        "space",
        "hidden",
        [json!({"address":"hidden","state":"live"})],
    )[0];
    let mut renderer = view::Renderer::default();
    let size = SurfaceSize {
        cols: 120,
        rows: 40,
    };
    let first = renderer.compose(&model, &views, size);
    let config = toml::from_str("[keys]\nrename_workspace = 'f8'\n").unwrap();
    let mut shell = ShellState::new(ShellConfig::from_config(&config));
    shell.set_snapshot(Box::new(model.snapshot()));
    shell.set_surface(first.clone());
    assert!(shell.compose(120, 40).is_some());
    model.records.get_mut(&hidden).unwrap().facts["status"] = json!({"state":"working"});
    model.revision += 1;
    shell.set_snapshot(Box::new(model.snapshot()));
    assert!(
        shell.compose(120, 40).is_none(),
        "snapshots require a matching surface revision"
    );
    // No views are passed: this path cannot traverse, lock or paint terminal cores.
    let retained = renderer.retain_projection(&model).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first.frame, &retained.frame));
    assert_eq!(first.panes, retained.panes);
    assert_eq!(retained.projection_revision, model.revision);
    assert!(retained.surface_revision > first.surface_revision);
    shell.set_surface(retained);
    assert!(shell.handle_input_bytes(b"\x1b[19~").repaint);
    let frame = shell
        .compose(120, 40)
        .expect("matching retained projection must allow overlays");
    let text = frame
        .cells
        .iter()
        .map(|c| c.symbol.as_str())
        .collect::<String>();
    assert!(text.contains("rename workspace"));
}

#[test]
fn pane_name_updates_reuse_retained_surface_and_original_rename_dialog() {
    use crate::client::shell::{ShellConfig, ShellState};
    let (mut model, views) = fixture(1);
    let id = model.focused().unwrap();
    let mut renderer = view::Renderer::default();
    let first = renderer.compose(
        &model,
        &views,
        SurfaceSize {
            cols: 120,
            rows: 40,
        },
    );
    model.records.get_mut(&id).unwrap().facts["labels"]["herdr.display_name"] =
        json!("manual-pane-name");
    model.revision += 1;
    // No terminal views/locks or paint are available to this metadata-only path.
    let retained = renderer.retain_projection(&model).unwrap();
    assert_eq!(retained.frame, first.frame);
    assert_eq!(retained.panes, first.panes);
    let config = toml::from_str("[keys]\nrename_pane = 'f8'\n").unwrap();
    let mut shell = ShellState::new(ShellConfig::from_config(&config));
    shell.set_snapshot(Box::new(model.snapshot()));
    shell.set_surface(retained);
    assert!(shell.handle_input_bytes(b"\x1b[19~").repaint);
    let frame = shell.compose(120, 40).unwrap();
    let text = frame
        .cells
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect::<String>();
    assert!(text.contains("rename pane") && text.contains("manual-pane-name"));
}

#[test]
fn reused_renderer_retains_semantic_cells_not_backend_diff_residue() {
    let (model, mut views) = fixture(1);
    let id = model.focused().unwrap();
    let size = SurfaceSize {
        cols: 120,
        rows: 40,
    };
    let mut renderer = view::Renderer::default();
    for text in ["abcdefgh", "中文测试", "a中b文c", "中文测试", "abcdefgh"] {
        views
            .get_mut(&id)
            .unwrap()
            .process_output(id, format!("\x1b[2J\x1b[H{text}").as_bytes());
        let surface = renderer.compose(&model, &views, size);
        let fresh = view::Renderer::default().compose(&model, &views, size);
        assert_eq!(surface.frame, fresh.frame, "{text}");
        let retained = renderer.retain_projection(&model).unwrap();
        assert_eq!(surface.frame, retained.frame, "metadata-only: {text}");
    }
    renderer.resume_connection();
    assert!(renderer.retain_projection(&model).is_none());
    let empty = renderer.compose(&model, &HashMap::new(), size);
    assert!(empty.frame.cells.iter().all(|cell| cell.symbol == " "));
    assert!(empty.frame.cursor.is_none());
}

#[test]
fn hidden_output_updates_parser_without_presentation_invalidation() {
    let (model, mut views) = fixture(1);
    let id = model.focused().unwrap();
    let view = views.get_mut(&id).unwrap();
    view.visible = false;
    let revision = view.revision;
    let result = view.process_output(id, b"\rhidden-output");
    assert!(!result.request_render);
    assert_eq!(view.terminal.cursor_state().unwrap().x, 13);
    assert!(view.revision > revision);
    view.visible = true;
    assert!(view.process_output(id, b"visible-output").request_render);
}

#[test]
fn presentation_surface_preserves_geometry_and_cannot_infer_agent_status() {
    let (model, views) = fixture(15);
    let mut renderer = view::Renderer::default();
    let size = SurfaceSize {
        cols: 120,
        rows: 40,
    };
    let first = renderer.compose(&model, &views, size);
    assert_eq!(first.frame.cells.len(), 4800);
    let [pane] = first.panes.as_slice() else {
        panic!("expected one presented pane")
    };
    assert_eq!(pane.pane_id, "opaque/t0");
    assert_eq!(pane.inner_rect, Rect::new(0, 0, 120, 40).into());
    assert!(pane.focused);
    assert!(first.frame.cells.iter().any(|cell| cell.symbol == "p"));
    let second = renderer.compose(&model, &views, size);
    assert_eq!(first.frame, second.frame);
    assert_eq!(first.projection_revision, second.projection_revision);
    assert!(second.surface_revision > first.surface_revision);
    assert!(model
        .records
        .values()
        .all(|record| model::status(&record.facts) == crate::actions::AgentStatus::Unknown));
}

#[test]
#[ignore = "manual fixed-geometry scaling profile; run just bench-render-scale"]
fn render_scale_profile_core() {
    for (count, hidden_tabs, named) in [
        (1, 0, false),
        (15, 0, false),
        (1, 14, false),
        (15, 14, false),
        (1, 0, true),
        (15, 0, true),
        (1, 14, true),
        (15, 14, true),
    ] {
        let (mut model, mut views) = fixture(count);
        for index in 0..hidden_tabs {
            let id = model.add_test_tab(
                "space",
                &format!("tab-{index}"),
                [json!({"address":format!("background/{index}"),"state":"live"})],
            )[0];
            let mut view = view::View::new(120, 40, 200 + index).unwrap();
            view.visible = false;
            for row in 0..30 {
                view.terminal.process_pty_bytes(
                    id,
                    format!("background {index} populated {row}\r\n").as_bytes(),
                );
            }
            views.insert(id, view);
        }
        if named {
            for record in model.records.values_mut() {
                record.facts["labels"] =
                    json!({"herdr":"tui", "herdr.display_name":format!("pane {}",record.address)});
            }
        }
        let mut renderer = view::Renderer::default();
        renderer.set_cell_size((8, 16));
        let size = SurfaceSize {
            cols: 120,
            rows: 40,
        };
        for _ in 0..20 {
            std::hint::black_box(renderer.compose(&model, &views, size));
        }
        let start = Instant::now();
        for _ in 0..200 {
            std::hint::black_box(renderer.compose(&model, &views, size));
        }
        eprintln!(
            "core_render_scale panes={count} hidden_tabs={hidden_tabs} named={named} geometry=120x40 mean_us={:.2}",
            start.elapsed().as_secs_f64() * 1e6 / 200.0
        );
        let start = Instant::now();
        for _ in 0..200 {
            std::hint::black_box(renderer.retain_projection(&model).unwrap());
        }
        eprintln!("core_retained_projection panes={count} hidden_tabs={hidden_tabs} named={named} geometry=120x40 mean_us={:.2}", start.elapsed().as_secs_f64() * 1e6 / 200.0);
    }
}

#[test]
#[ignore = "manual retained-image profile; run just bench-retained-graphics"]
fn render_scale_profile_retained_graphics() {
    let size = SurfaceSize {
        cols: 120,
        rows: 40,
    };
    for count in [1, 15] {
        let (mut model, mut views) = fixture(count);
        let id = model.focused().unwrap();
        let mut renderer = view::Renderer::default();
        renderer.set_cell_size((8, 16));
        for image in [false, true] {
            if image {
                views.get_mut(&id).unwrap().process_output(
                    id,
                    b"\x1b[H\x1b_Ga=T,f=32,i=1,p=1,s=1,v=1,c=8,r=4,q=2;/wAA/w==\x1b\\",
                );
            }
            let first = renderer.compose(&model, &views, size);
            assert_eq!(first.graphics.assets.len(), usize::from(image));
            let steady = renderer.compose(&model, &views, size);
            assert_eq!(steady.graphics.placements.len(), usize::from(image));
            assert!(steady.graphics.assets.is_empty());
            for retained in [false, true] {
                let start = Instant::now();
                for _ in 0..200 {
                    let surface = if retained {
                        model.revision += 1;
                        renderer.retain_projection(&model).unwrap()
                    } else {
                        renderer.compose(&model, &views, size)
                    };
                    assert_eq!(surface.graphics.placements, steady.graphics.placements);
                    assert!(surface.graphics.assets.is_empty());
                    std::hint::black_box(surface);
                }
                eprintln!(
                    "core_graphics panes={count} image={image} retained={retained} mean_us={:.2}",
                    start.elapsed().as_secs_f64() * 1e6 / 200.0
                );
            }
        }
    }
}

/// Include shell composition and ANSI diffing, not just the adapter. Reuse an
/// in-memory output sink so the host terminal doesn't dominate these timings.
#[test]
#[ignore = "manual client pipeline profile; run just bench-render-scale"]
fn client_render_scale_profile() {
    let size = SurfaceSize {
        cols: 120,
        rows: 40,
    };
    for count in [1, 15] {
        let (mut model, mut views) = fixture(count);
        let id = model.focused().unwrap();
        let mut renderer = view::Renderer::default();
        renderer.set_cell_size((8, 16));
        let mut client = crate::client::state::ClientState::test_new();
        client.shell.set_snapshot(Box::new(model.snapshot()));
        let mut output = Vec::new();
        for metadata in [false, true] {
            let mut draw = |i: usize| {
                let surface = if metadata {
                    let state = if i.is_multiple_of(2) {
                        "working"
                    } else {
                        "done"
                    };
                    model.revision += 1;
                    let record = model.records.get_mut(&id).unwrap();
                    record.facts["status"] = json!({"state":state});
                    record.status_change_seq = model.revision;
                    client.shell.set_snapshot(Box::new(model.snapshot()));
                    renderer.retain_projection(&model).unwrap()
                } else {
                    let bytes = if i.is_multiple_of(2) {
                        b"\x1b[HA"
                    } else {
                        b"\x1b[HB"
                    };
                    views.get_mut(&id).unwrap().process_output(id, bytes);
                    renderer.compose(&model, &views, size)
                };
                client.shell.set_surface(surface);
                let frame = client.shell.compose(120, 41).unwrap();
                output.clear();
                assert!(client.try_present_frame_to(&mut output, frame));
                std::hint::black_box(&output);
            };
            (0..20).for_each(&mut draw);
            let start = Instant::now();
            (0..300).for_each(draw);
            eprintln!(
                "client_pipeline panes={count} metadata={metadata} mean_us={:.2}",
                start.elapsed().as_secs_f64() * 1e6 / 300.0
            );
        }
    }
}

#[test]
#[ignore = "explicit render-stage profiling, no production instrumentation"]
fn render_stage_profile() {
    for count in [1, 15] {
        let (model, views) = fixture(count);
        let mut renderer = view::Renderer::default();
        renderer.set_cell_size((8, 16));
        let size = SurfaceSize {
            cols: 120,
            rows: 40,
        };
        for _ in 0..20 {
            std::hint::black_box(renderer.compose(&model, &views, size));
        }
        renderer.profile_ns = [0; 4];
        // Dropping the publication only releases its Arc. The previous grid's
        // final release is timed inside the next compose's replacement stage.
        let mut drop_ns = 0;
        for _ in 0..1000 {
            let frame = std::hint::black_box(renderer.compose(&model, &views, size));
            let start = std::time::Instant::now();
            drop(frame);
            drop_ns += start.elapsed().as_nanos();
        }
        eprintln!(
            "render_publication_drop panes={count} mean_us={}",
            drop_ns as f64 / 1_000_000.0
        );
        eprintln!(
            "render_stages panes={count} geometry/paint_with_links/frame/metadata_graphics_replace mean_us={:?}",
            renderer.profile_ns.map(|n| n as f64 / 1_000_000.0)
        );
    }
}

#[test]
fn a_finished_screen_replays_each_row_from_column_zero() {
    // Core joins rows with a bare newline; a terminal would keep the column and
    // staircase the pane, which is what the client used to draw.
    assert_eq!(replay_lines("first\nsecond"), b"first\r\nsecond");
    assert_eq!(replay_lines("only"), b"only");
    assert_eq!(replay_lines(""), b"");
    assert_eq!(replay_lines("a\n\nb"), b"a\r\n\r\nb");
}

#[test]
fn a_replayed_finished_screen_keeps_rows_at_column_zero() {
    let id = PaneId::from_raw(1);
    let mut view = View::new(40, 8, 0).expect("view");
    view.process_output(id, &replay_lines("AAA\nBBB\nCCC"));
    let text = view.terminal.visible_text();
    let rows: Vec<&str> = text.lines().take(3).collect();
    assert_eq!(rows[0].trim_end(), "AAA");
    assert_eq!(
        rows[1].trim_end(),
        "BBB",
        "row two must start at column zero"
    );
    assert_eq!(
        rows[2].trim_end(),
        "CCC",
        "row three must start at column zero"
    );
}

#[test]
fn raw_newline_separated_rows_would_staircase_without_the_replay_fix() {
    // Characterizes the bug: a bare `\n` keeps the cursor column, so each row
    // drifts right. This is what the client drew before replay_lines.
    let id = PaneId::from_raw(1);
    let mut view = View::new(40, 8, 0).expect("view");
    view.process_output(id, b"AAA\nBBB");
    let text = view.terminal.visible_text();
    let rows: Vec<&str> = text.lines().take(2).collect();
    assert_eq!(rows[0].trim_end(), "AAA");
    assert!(
        rows[1].starts_with("   BBB"),
        "an LF-only row keeps the column: {:?}",
        rows[1]
    );
}
