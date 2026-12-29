//! Surface graphics collection tests using real terminal image uploads.

use super::*;
use crate::layout::PaneId;
use crate::pane::PaneTerminal;

/// One 1x1 RGBA image placed at the cursor, exactly as a program uploads it.
const UPLOAD: &[u8] = b"\x1b[H\x1b_Ga=T,f=32,i=7,p=1,s=1,v=1,c=1,r=1,q=2;/wAA/w==\x1b\\";
const CELL: HostCellSize = HostCellSize {
    width_px: 8,
    height_px: 16,
};

fn pane(width: u16, height: u16) -> PaneTerminal {
    let mut terminal = crate::vt::Terminal::new(width, height, 0).unwrap();
    terminal.enable_kitty_graphics();
    // A real attach resizes the pane to the client grid with its cell pixels.
    terminal
        .resize(width, height, CELL.width_px, CELL.height_px)
        .unwrap();
    PaneTerminal::new(terminal)
}

fn collect_for(
    pane: &PaneTerminal,
    rect: Rect,
    delivered: &DeliveryCache,
) -> (GraphicsScene, DeliveryCache) {
    let panes = [ScenePane {
        id: PaneId::from_raw(1),
        public_id: "t1",
        inner_rect: rect,
        terminal: pane,
    }];
    let (scene, cache) = collect_scene(&panes, &[], CELL, delivered);
    (scene, cache)
}

#[test]
fn an_uploaded_image_becomes_one_asset_and_one_placement_at_its_pane_origin() {
    let pane = pane(20, 5);
    pane.process_pty_bytes(PaneId::from_raw(1), UPLOAD);

    let (scene, cache) = collect_for(&pane, Rect::new(3, 2, 20, 5), &DeliveryCache::default());
    assert_eq!(scene.assets.len(), 1, "{scene:?}");
    assert_eq!(
        scene.assets[0].data.len() as u64,
        scene.assets[0].key.data_len
    );
    assert_eq!(scene.placements.len(), 1, "{scene:?}");
    let placement = &scene.placements[0];
    assert_eq!(placement.asset, scene.assets[0].key);
    assert_eq!(
        (placement.x, placement.y),
        (3, 2),
        "pane origin + viewport cell"
    );
    assert_eq!((placement.cols, placement.rows), (1, 1));
    assert_eq!(placement.logical_placement_id, 1);
    assert!(cache.assets.contains(&placement.asset));

    // The same scene again delivers geometry only, never the payload twice.
    let (again, cache) = collect_for(&pane, Rect::new(3, 2, 20, 5), &cache);
    assert!(again.assets.is_empty(), "{again:?}");
    assert_eq!(again.placements, scene.placements);
    assert!(!cache.has_pending());
}

#[test]
fn repeated_uploads_reuse_resident_bytes_but_not_a_changed_pixel() {
    use crate::kitty_graphics::GraphicsOperation;
    let pane = pane(20, 5);
    let mut state = ClientState::new();
    state.set_scope("retransmit");
    let mut delivered = DeliveryCache::default();
    let mut frame = |input: &[u8], uploads: usize| {
        pane.process_pty_bytes(PaneId::from_raw(1), input);
        let (scene, next) = collect_for(&pane, Rect::new(0, 0, 20, 5), &delivered);
        assert_eq!(scene.assets.len(), uploads);
        delivered = next;
        state.set_scene(scene);
        let out = state.encode_output((0, 0), CELL, &Occlusion::default());
        let sent = out
            .operations
            .iter()
            .filter(|op| matches!(op, GraphicsOperation::Upload { .. }))
            .count();
        assert_eq!(sent, uploads);
        String::from_utf8(out.into_inline_bytes()).unwrap()
    };

    frame(UPLOAD, 1);
    for _ in 0..3 {
        let commands = frame(UPLOAD, 0);
        assert!(!commands.contains("a=d,"));
        assert!(commands.contains("a=p,"));
    }
    let changed = frame(
        b"\x1b[H\x1b_Ga=T,f=32,i=7,p=1,s=1,v=1,c=1,r=1,q=2;/wAB/w==\x1b\\",
        1,
    );
    assert!(changed.contains("/wAB/w=="));
    assert!(changed.contains("a=d,d=I,"));
    frame(b"\x1b_Ga=d,d=I,i=7,q=2\x1b\\", 0);
    frame(UPLOAD, 1);
}

#[test]
fn adjacent_pixel_patches_keep_their_native_size_and_cell_offsets() {
    use super::tests::encode_with_cover;
    use base64::Engine;

    let pane = pane(20, 6);
    // Like terminal-browser, join two patches inside a cell: the first ends
    // at y=21, exactly where the second starts (row 2 plus five pixels).
    let pixels = base64::engine::general_purpose::STANDARD.encode([255; 11 * 9 * 4]);
    let output = format!(
        "\x1b[H\x1b_Ga=T,f=32,s=11,v=9,i=7,p=1,C=1,X=3,Y=12,q=2;{pixels}\x1b\\\
         \x1b[2;1H\x1b_Ga=p,i=7,p=2,C=1,X=3,Y=5,q=2;\x1b\\\
         \x1b[4;1H\x1b_Ga=p,i=7,p=3,C=1,c=2,r=2,q=2;\x1b\\"
    );
    pane.process_pty_bytes(PaneId::from_raw(1), output.as_bytes());
    let (scene, _) = collect_for(&pane, Rect::new(0, 0, 20, 6), &DeliveryCache::default());
    let (_, pieces) = encode_with_cover(scene.clone(), &[]);
    assert_eq!(
        pieces,
        [
            "1;1 w=11,h=9,X=3,Y=12",
            "2;1 w=11,h=9,X=3,Y=5",
            "4;1 c=2,r=2,w=11,h=9",
        ]
    );

    // Only four source pixels fit above the first row boundary. Hiding
    // that row must not rescale the remaining five.
    let (_, pieces) = encode_with_cover(scene, &[Rect::new(0, 0, 2, 1)]);
    assert!(pieces.iter().any(|piece| piece == "2;1 y=4,w=11,h=5,X=3"));

    let (cropped, _) = collect_for(&pane, Rect::new(0, 0, 1, 1), &DeliveryCache::default());
    let (_, pieces) = encode_with_cover(cropped, &[]);
    assert_eq!(pieces, ["1;1 w=5,h=4,X=3,Y=12"]);
}

#[test]
fn compressed_4k_upload_shares_the_original_png_through_host_output() {
    use crate::kitty_graphics::{GraphicsOperation, HEADLESS_GRAPHICS_TRANSACTION_BUDGET};

    let (width, height) = (3840, 2160);
    let pixel_bytes = (width * height * 4) as usize;
    assert!(pixel_bytes > HEADLESS_GRAPHICS_TRANSACTION_BUDGET);
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_compression(png::Compression::Fast);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![42; pixel_bytes])
            .unwrap();
    }
    let pane = pane(80, 24);
    let mut upload = Vec::new();
    super::super::write_kitty_data(&mut upload, "a=T,f=100,i=7,p=1,c=64,r=16,q=2", &png).unwrap();
    for chunk in upload.chunks(4096) {
        pane.process_pty_bytes(PaneId::from_raw(1), chunk);
    }
    let placement = pane
        .kitty_image_placements_with_data_filter(|_| true)
        .pop()
        .unwrap();
    let original = placement.data.unwrap();
    let rect = Rect::new(0, 0, 80, 24);
    let (scene, delivered) = collect_for(&pane, rect, &DeliveryCache::default());
    assert_eq!(scene.assets.len(), 1);
    let asset = &scene.assets[0];
    assert_eq!(asset.key.format, GraphicsFormat::Png);
    assert_eq!(asset.key.data_len, png.len() as u64);
    assert!(Arc::ptr_eq(&asset.data, &original));
    assert!(!delivered.has_pending());
    assert!(collect_for(&pane, rect, &delivered).0.assets.is_empty());

    let mut state = ClientState::default();
    state.set_scope("png");
    state.set_scene(scene);
    let output = state.encode_output((0, 0), CELL, &Occlusion::default());
    let mut uploads = output.operations.iter().filter_map(|op| match op {
        GraphicsOperation::Upload { control, data } => Some((control, data)),
        _ => None,
    });
    let (control, bytes) = uploads.next().unwrap();
    assert!(control.contains("t=d,f=100,"));
    assert!(Arc::ptr_eq(bytes, &original));
    assert_eq!(bytes.as_slice(), png);
    assert!(uploads.next().is_none());
    assert!(String::from_utf8(output.into_inline_bytes())
        .unwrap()
        .contains("a=p,"));
}

#[test]
fn a_pane_leaving_the_surface_retains_its_delivered_image() {
    let pane = pane(20, 5);
    pane.process_pty_bytes(PaneId::from_raw(1), UPLOAD);
    let (_, cache) = collect_for(&pane, Rect::new(0, 0, 20, 5), &DeliveryCache::default());

    // Hidden: not composed, but still alive, so its image stays retained.
    let retained = [ScenePane {
        id: PaneId::from_raw(1),
        public_id: "t1",
        inner_rect: Rect::default(),
        terminal: &pane,
    }];
    let (hidden, _) = collect_scene(&[], &retained, CELL, &cache);
    assert!(hidden.placements.is_empty());
    assert_eq!(hidden.retained_assets.len(), 1, "{hidden:?}");

    // A deleted image cannot be retained.
    pane.process_pty_bytes(PaneId::from_raw(1), b"\x1b_Ga=d,d=I,i=7,q=2\x1b\\");
    let (gone, _) = collect_scene(&[], &retained, CELL, &cache);
    assert!(gone.retained_assets.is_empty(), "{gone:?}");
}

#[test]
fn unknown_cell_size_collects_nothing() {
    let pane = pane(20, 5);
    pane.process_pty_bytes(PaneId::from_raw(1), UPLOAD);
    let panes = [ScenePane {
        id: PaneId::from_raw(1),
        public_id: "t1",
        inner_rect: Rect::new(0, 0, 20, 5),
        terminal: &pane,
    }];
    let (scene, cache) = collect_scene(
        &panes,
        &[],
        HostCellSize::default(),
        &DeliveryCache::default(),
    );
    assert_eq!(scene, GraphicsScene::default());
    assert!(cache.assets.is_empty());
}
