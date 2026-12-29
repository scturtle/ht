//! Real PTY parsing, scene collection and Kitty output, without a display or SSH.
use super::frame_output::write_composed_frame;
use crate::kitty_graphics::{
    surface::{collect_scene, ClientState, DeliveryCache, Occlusion, ScenePane},
    write_kitty_data, GraphicsOperation, HostCellSize,
};
use crate::{
    layout::PaneId,
    pane::PaneTerminal,
    vt::{test_allocations, Terminal},
};
use base64::Engine;
use ratatui::layout::Rect;
use std::{hint::black_box, io::Write, path::PathBuf, time::Instant};

const CELL: HostCellSize = HostCellSize {
    width_px: 8,
    height_px: 16,
};

struct Pipeline {
    pane: PaneTerminal,
    delivered: DeliveryCache,
    host: ClientState,
    wire: Vec<u8>,
}

impl Pipeline {
    fn new() -> Self {
        let mut terminal = Terminal::new(120, 40, 0).unwrap();
        terminal.enable_kitty_graphics();
        terminal
            .resize(120, 40, CELL.width_px, CELL.height_px)
            .unwrap();
        let mut host = ClientState::new();
        host.set_scope("graphics-profile");
        Self {
            pane: PaneTerminal::new(terminal),
            delivered: DeliveryCache::default(),
            host,
            wire: Vec::new(),
        }
    }

    fn frame(&mut self, input: &[u8], placements: usize, uploads: usize) -> [u64; 6] {
        let id = PaneId::from_raw(1);
        self.wire.clear();
        let (times, allocations) = test_allocations::count(|| {
            let start = Instant::now();
            for chunk in input.chunks(16384) {
                self.pane.process_pty_bytes(id, chunk);
            }
            let parsed = Instant::now();
            let panes = [ScenePane {
                id,
                public_id: "t1",
                inner_rect: Rect::new(0, 0, 120, 40),
                terminal: &self.pane,
            }];
            let (scene, next) = collect_scene(&panes, &[], CELL, &self.delivered);
            assert_eq!(scene.placements.len(), placements);
            self.delivered = next;
            let collected = Instant::now();
            self.host.set_scene(scene);
            let out = self.host.encode_output((0, 0), CELL, &Occlusion::default());
            assert_eq!(
                out.operations
                    .iter()
                    .filter(|op| matches!(op, GraphicsOperation::Upload { .. }))
                    .count(),
                uploads
            );
            let planned = Instant::now();
            write_composed_frame(&mut self.wire, b"", &out).unwrap();
            let end = Instant::now();
            [
                parsed - start,
                collected - parsed,
                planned - collected,
                end - planned,
                end - start,
            ]
            .map(|d| d.as_nanos() as u64)
        });
        black_box(&self.wire);
        let [parse, collect, plan, write, total] = times;
        [parse, collect, plan, write, total, allocations as u64]
    }
}

fn profile(name: &str, rounds: usize, mut run: impl FnMut(usize) -> ([u64; 6], usize)) {
    run(0);
    let mut samples = Vec::new();
    for i in 1..=rounds {
        samples.push(run(i));
    }
    let [parse, collect, plan, write, total, alloc] = std::array::from_fn(|index| {
        samples.sort_unstable_by_key(|s| s.0[index]);
        samples[rounds / 2].0[index]
    });
    let bytes = samples[0].1;
    assert!(
        samples.iter().all(|s| s.1 == bytes),
        "{name}: inconsistent output size"
    );
    eprintln!("graphics={name} parse_ns={parse} collect_ns={collect} plan_ns={plan} write_ns={write} total_ns={total} allocations={alloc} bytes={bytes}");
}

struct RgbaFile(PathBuf);
impl Drop for RgbaFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl RgbaFile {
    fn new(value: u8) -> Self {
        let path =
            std::env::temp_dir().join(format!("ht-bench-{}-{value}.rgba", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        let source = Self(path);
        let mut pixels = vec![255; 1920 * 1080 * 4];
        // One changed pixel halfway into the file, not a new solid color.
        pixels[1920 * 540 * 4] = value;
        file.write_all(&pixels).unwrap();
        source
    }

    fn command(&self) -> Vec<u8> {
        let path =
            base64::engine::general_purpose::STANDARD.encode(self.0.as_os_str().as_encoded_bytes());
        format!("\x1b[H\x1b_Ga=T,t=f,f=32,s=1920,v=1080,i=7,p=1,c=80,r=24,C=1,q=2;{path}\x1b\\")
            .into_bytes()
    }
}

#[test]
#[ignore = "run via just bench-graphics"]
fn graphics_pipeline() {
    for (width, height) in [(640, 360), (1920, 1080), (3840, 2160)] {
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, width, height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_compression(png::Compression::Fast);
            enc.write_header()
                .unwrap()
                .write_image_data(&vec![42; (width * height * 4) as usize])
                .unwrap();
        }
        let mut cmd = Vec::new();
        write_kitty_data(&mut cmd, "a=T,f=100,i=7,p=1,c=80,r=24,C=1,q=2", &png).unwrap();
        profile(&format!("png{height}"), 5, |_| {
            let mut p = Pipeline::new();
            (p.frame(&cmd, 1, 1), p.wire.len())
        });
    }

    let files = [RgbaFile::new(1), RgbaFile::new(2)];
    let inputs = files.each_ref().map(RgbaFile::command);
    let mut p = Pipeline::new();
    p.frame(&inputs[1], 1, 1);
    profile("rgba_change", 9, |i| {
        (p.frame(&inputs[i % 2], 1, 1), p.wire.len())
    });
    profile("rgba_same", 9, |_| {
        (p.frame(&inputs[1], 1, 0), p.wire.len())
    });
    let movement = [b"\x1b[2;1H".as_slice(), b"\x1b[1;1H"];
    profile("move", 101, |i| {
        let input = [
            movement[i % 2],
            b"\x1b_Ga=p,i=7,p=1,c=80,r=24,C=1,q=2;\x1b\\",
        ]
        .concat();
        (p.frame(&input, 1, 0), p.wire.len())
    });
    profile("delete", 5, |_| {
        // Start each deletion with the same already-delivered replacement.
        p.frame(&inputs[1], 1, 0);
        let stats = p.frame(b"\x1b_Ga=d,d=I,i=7,q=2\x1b\\", 0, 0);
        let len = p.wire.len();
        p.frame(&inputs[1], 1, 1);
        (stats, len)
    });
    let mut p = Pipeline::new();
    let mut many = Vec::new();
    for id in 1..=32 {
        write!(
            many,
            "\x1b[{id};1H\x1b_Ga=T,f=32,i={id},p=1,s=1,v=1,C=1,q=2;/wAA/w==\x1b\\"
        )
        .unwrap();
    }
    p.frame(&many, 32, 32);
    profile("static32", 101, |_| (p.frame(b"", 32, 0), p.wire.len()));
}
