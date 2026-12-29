use super::*;
use crate::protocol::{
    GraphicsAsset, GraphicsAssetKey, GraphicsFormat, GraphicsPlacement, GraphicsSource,
};

fn image(pane_id: &str, x: u16, y: u16, id: u32) -> (GraphicsAsset, GraphicsPlacement) {
    let key = GraphicsAssetKey {
        source: GraphicsSource {
            pane_id: pane_id.to_owned(),
            image_id: id,
        },
        image_width: 1,
        image_height: 1,
        format: GraphicsFormat::Rgba,
        data_len: 4,
        data_fingerprint: u64::from(id),
    };
    (
        GraphicsAsset {
            key: key.clone(),
            data: vec![1, 2, 3, 4].into(),
        },
        GraphicsPlacement {
            asset: key,
            logical_placement_id: id,
            native_size: false,
            x,
            y,
            cols: 1,
            rows: 1,
            source_x: 0,
            source_y: 0,
            source_width: 1,
            source_height: 1,
            x_offset: 0,
            y_offset: 0,
            z: 0,
            scrollback_offset: 0,
        },
    )
}

fn add_main_image(surface: &mut Surface, layout: ShellLayout, point: (u16, u16), id: u32) {
    let (asset, placement) = image(
        "pane_1",
        point.0 - layout.surface.x,
        point.1 - layout.surface.y,
        id,
    );
    surface.graphics.assets.push(asset);
    surface.graphics.placements.push(placement);
}

#[test]
fn unpaired_snapshot_preserves_pixels_for_next_coherent_frame() {
    let mut state = state_with_snapshot(snapshot());
    let mut pane = surface();
    let (asset, placement) = image("pane_1", 0, 0, 71);
    pane.graphics.assets.push(asset);
    pane.graphics.placements.push(placement.clone());
    state.set_surface(pane);

    let mut next = snapshot();
    next.revision += 1;
    let revision = next.revision;
    state.set_snapshot(Box::new(next));
    assert!(state.compose(106, 20).is_none());

    let mut retained = surface();
    retained.projection_revision = revision;
    retained.graphics.placements.push(placement);
    state.set_surface(retained);
    let retry = state.compose(106, 20).expect("paired frame");
    assert!(String::from_utf8_lossy(&retry.graphics.into_inline_bytes()).contains("a=t"));
}

fn is_placed(bytes: &[u8], point: (u16, u16)) -> bool {
    String::from_utf8_lossy(bytes).contains(&format!("\x1b[{};{}H", point.1 + 1, point.0 + 1))
}

fn assert_graphics_cover(state: &mut ShellState, covered: Rect, cols: u16, rows: u16) {
    let layout = state.layout(cols, rows);
    let covered = covered.intersection(layout.surface);
    assert!(!covered.is_empty());
    let inside = (covered.right() - 1, covered.bottom() - 1);
    let outside = (layout.surface.y..layout.surface.bottom())
        .find_map(|y| {
            (layout.surface.x..layout.surface.right())
                .find(|&x| !covered.contains((x, y).into()))
                .map(|x| (x, y))
        })
        .unwrap();
    let mut surface = surface();
    add_main_image(&mut surface, layout, outside, 1);
    add_main_image(&mut surface, layout, inside, 2);
    state.set_surface(surface);
    let frame = state.compose(cols, rows).unwrap();
    assert!(
        is_placed(&frame.graphics.clone().into_inline_bytes(), outside),
        "outside={outside:?} cover={covered:?}"
    );
    assert!(
        !is_placed(&frame.graphics.clone().into_inline_bytes(), inside),
        "inside={inside:?} cover={covered:?}"
    );
}

#[test]
fn clipboard_feedback_only_covers_its_drawn_corner() {
    use crate::config::ToastPosition;
    for (cols, rows) in [(106, 40), (40, 24)] {
        for position in [
            ToastPosition::TopLeft,
            ToastPosition::TopCenter,
            ToastPosition::TopRight,
            ToastPosition::BottomLeft,
            ToastPosition::BottomCenter,
            ToastPosition::BottomRight,
        ] {
            let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
            state.config.toast.position = position;
            state.set_snapshot(Box::new(snapshot()));
            state.set_surface(surface());
            assert!(state.show_copy_notice());
            let layout = state.layout(cols, rows);
            let area = layout.surface;
            let rect =
                crate::ui::toast_rect(area, "copied to clipboard".len() as u16 + 4, 3, 0, position);
            state.compose(cols, rows).unwrap();
            assert_eq!(state.hits.notification_toast, rect);
            assert_graphics_cover(&mut state, rect, cols, rows);
        }
    }
}

#[test]
fn endpoint_notice_and_multiline_diagnostic_cover_the_actual_rows() {
    let mut state = state_with_snapshot(snapshot());
    state.set_surface(surface());
    state.visible_notice = Some(VisibleNotice {
        key: NoticeKey {
            boot_id: "boot-1".into(),
            kind: NoticeKind::Rejected,
            code: "test".into(),
        },
        title: "error".into(),
        body: "body".into(),
        deadline: std::time::Instant::now(),
    });
    state.compose(106, 20).unwrap();
    let rect = state.hits.notification_toast;
    assert_graphics_cover(&mut state, rect, 106, 20);
    state.visible_notice = None;
    state.config_diagnostic = Some("first\nsecond warning".into());
    assert_graphics_cover(&mut state, Rect::new(90, 1, 16, 1), 106, 20);
}

#[test]
fn every_dialog_and_menu_occludes_its_panel_not_the_whole_screen() {
    let overlays = vec![
        Overlay::Rename(RenameOverlay {
            title: "rename",
            input: "name".into(),
            target: RenameTarget::Pane {
                pane_id: "pane_1".into(),
            },
        }),
        Overlay::Help(HelpOverlay {
            query: TextEditor::default(),
            search_focused: false,
            scroll: 0,
        }),
        Overlay::Navigator(NavigatorOverlay::default()),
        Overlay::ContextMenu(ContextMenuOverlay {
            target: ContextMenuTarget::Tab {
                tab_id: "tab_1".into(),
                workspace_id: "ws_1".into(),
                close_pane_id: Some("pane_1".into()),
            },
            x: 35,
            y: 8,
            highlighted: 0,
        }),
        Overlay::GlobalMenu(GlobalMenuOverlay { highlighted: 0 }),
    ];
    for overlay in overlays {
        let mut state = state_with_snapshot(snapshot());
        state.set_surface(surface());
        state.compose(106, 40).unwrap();
        let layout = state.layout(106, 40);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 106, 40));
        let rendered = match &overlay {
            Overlay::ContextMenu(menu) => {
                render::render_context_menu(&mut buffer, menu, &state.config.palette)
            }
            Overlay::GlobalMenu(menu) => render::render_global_menu(
                &mut buffer,
                state.hits.global_launcher,
                menu,
                &state.config.palette,
            ),
            _ => render::render_client_overlay(
                &mut buffer,
                &overlay,
                &state.endpoint,
                &state.config.keybinds,
                &state.config.palette,
                !layout.mobile_header.is_empty(),
            ),
        }
        .unwrap();
        let area = rendered.area;
        assert!(!area.is_empty(), "{overlay:?}");
        let covered = area.intersection(layout.surface);
        let outside = (layout.surface.y..layout.surface.bottom())
            .find_map(|y| {
                (layout.surface.x..layout.surface.right())
                    .find(|&x| !area.contains((x, y).into()))
                    .map(|x| (x, y))
            })
            .unwrap();
        let mut surface = surface();
        add_main_image(&mut surface, layout, outside, 1);
        let border = (!covered.is_empty()).then(|| (covered.right() - 1, covered.bottom() - 1));
        if let Some(border) = border {
            add_main_image(&mut surface, layout, border, 2);
        }
        state.set_surface(surface);
        state.compose(106, 40).unwrap();
        state.overlay = Some(overlay);
        let frame = state.compose(106, 40).unwrap();
        assert!(
            is_placed(&frame.graphics.clone().into_inline_bytes(), outside),
            "{:?}",
            state.overlay
        );
        if let Some(border) = border {
            assert!(
                !is_placed(&frame.graphics.clone().into_inline_bytes(), border),
                "{:?}",
                state.overlay
            );
            assert!(
                String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes())
                    .contains("a=d,d=i")
            );
        }
        state.overlay = None;
        let restored = state.compose(106, 40).unwrap();
        assert!(is_placed(
            &restored.graphics.clone().into_inline_bytes(),
            outside
        ));
        if let Some(border) = border {
            assert!(is_placed(
                &restored.graphics.clone().into_inline_bytes(),
                border
            ));
        }
        assert!(
            !String::from_utf8_lossy(&restored.graphics.clone().into_inline_bytes())
                .contains("a=t")
        );
    }
}

#[test]
fn selection_copy_cursor_and_search_hide_only_the_highlighted_images() {
    let mut state = state_with_snapshot(snapshot());
    let layout = state.layout(106, 20);
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::SurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    let points =
        [(0, 0), (1, 1), (2, 0), (3, 0)].map(|(x, y)| (layout.surface.x + x, layout.surface.y + y));
    for (id, point) in points.iter().enumerate() {
        add_main_image(&mut surface, layout, *point, id as u32 + 1);
    }
    state.set_surface(surface);
    state.compose(106, 20).unwrap();
    assert!(state.enter_copy_mode(&mut InputOutcome::default()));
    state.selection.range = Some(crate::selection::Selection::absolute_range(
        "pane_1".into(),
        (0, 0),
        (0, 0),
    ));
    state
        .copy_mode
        .as_mut()
        .unwrap()
        .search_matches
        .push(crate::actions::PaneTextRange {
            start: crate::actions::PaneTextPoint { row: 0, col: 2 },
            end: crate::actions::PaneTextPoint { row: 0, col: 2 },
        });
    let frame = state.compose(106, 20).unwrap();
    for point in &points[..3] {
        assert!(
            !is_placed(&frame.graphics.clone().into_inline_bytes(), *point),
            "{point:?}"
        );
    }
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        points[3]
    ));
    state.mode = ShellMode::Terminal;
    state.copy_mode = None;
    state.selection.range = None;
    let frame = state.compose(106, 20).unwrap();
    for point in points {
        assert!(is_placed(
            &frame.graphics.clone().into_inline_bytes(),
            point
        ));
    }
    assert!(!String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes()).contains("a=t"));
}

#[test]
fn mobile_switcher_still_hides_the_entire_underlying_surface() {
    let mut state = state_with_snapshot(snapshot());
    let layout = state.layout(40, 24);
    let point = (layout.surface.x, layout.surface.y);
    let mut surface = surface();
    add_main_image(&mut surface, layout, point, 1);
    state.set_surface(surface);
    let frame = state.compose(40, 24).unwrap();
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        point
    ));
    state.mode = ShellMode::Navigate;
    let frame = state.compose(40, 24).unwrap();
    assert!(!is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        point
    ));
    assert!(
        String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes()).contains("a=d,d=i")
    );
    state.mode = ShellMode::Terminal;
    let frame = state.compose(40, 24).unwrap();
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        point
    ));
    assert!(!String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes()).contains("a=t"));
}
