//! Release-only measurements, never part of the interactive read path.
use super::{PaneTerminal, TerminalSearchDirection, TerminalTextPoint};
use crate::vt::{test_allocations, Terminal};
use std::hint::black_box;
use std::time::Instant;

const COLS: u16 = 120;
const ROWS: u16 = 40;
const MIB: usize = 1024 * 1024;

fn measure<T>(label: &str, operation: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let (result, allocations) = test_allocations::count(operation);
    eprintln!(
        "{label} us={} allocations={allocations}",
        start.elapsed().as_micros()
    );
    result
}

#[test]
#[ignore = "run via just bench-history"]
fn history_profile_feed() {
    for (kind, line) in [
        (
            "ascii",
            "test: streaming log output at 120 columns, no errors\r\n",
        ),
        (
            "ansi",
            "\x1b[32mtest\x1b[0m: \x1b[1mstreaming log output\x1b[0m\r\n",
        ),
        ("mixed", "**输出**：中文日志，e\u{301} 👩‍💻 `fn main()`\r\n"),
    ] {
        let bytes = line.repeat(2 * MIB / line.len());
        for chunk in [256, 16384] {
            let mut terminal = Terminal::new(COLS, ROWS, 8 * MIB).unwrap();
            let start = Instant::now();
            let (_, allocations) = test_allocations::count(|| {
                for input in bytes.as_bytes().chunks(chunk) {
                    terminal.write(input);
                }
            });
            let rate = bytes.len() as f64 / MIB as f64 / start.elapsed().as_secs_f64();
            eprintln!("feed={kind} chunk={chunk} MiB/s={rate:.2} allocations={allocations}");
        }
    }
}

// Includes the pane lock, protocol handling and reply delivery, not rendering.
#[test]
#[ignore = "run via just bench-pty"]
fn pty_profile_feed() {
    use crate::layout::PaneId;
    use base64::Engine;

    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 640, 360);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_compression(png::Compression::NoCompression);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![255; 640 * 360 * 4])
            .unwrap();
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    let mut image = Vec::new();
    for (i, data) in encoded.as_bytes().chunks(4096).enumerate() {
        image.extend_from_slice(if i == 0 {
            b"\x1b_Ga=T,f=100,i=1,q=2,m="
        } else {
            b"\x1b_Gm="
        });
        image.extend_from_slice(if (i + 1) * 4096 < encoded.len() {
            b"1;"
        } else {
            b"0;"
        });
        image.extend_from_slice(data);
        image.extend_from_slice(b"\x1b\\");
    }
    for (kind, input, count) in [
        (
            "ascii",
            b"test: streaming log output at 120 columns, no errors\r\n".repeat(32768),
            0,
        ),
        (
            "ansi",
            b"\x1b[32mtest\x1b[0m: \x1b[1mstreaming log output\x1b[0m\r\n".repeat(32768),
            0,
        ),
        (
            "mixed",
            "**输出**：中文日志，e\u{301} 👩‍💻 fn main()\r\n"
                .as_bytes()
                .repeat(32768),
            0,
        ),
        (
            "redraw",
            b"\x1b[?2026h\x1b[H\x1b[2K\x1b[32m> \x1b[0mworking...\x1b[?2026l".repeat(32768),
            0,
        ),
        ("png", image, 0),
        (
            "queries",
            b"\x1b]4;3;?\x07\x1b[6n\x1bP+q5463\x1b\\\x1bP+q524742\x1b\\".repeat(2048),
            8192,
        ),
    ] {
        for chunk in [256, 16384] {
            let pane = PaneTerminal::new(Terminal::new(COLS, ROWS, 8 * MIB).unwrap());
            let id = PaneId::from_raw(1);
            let replies = measure(
                &format!("pty={kind} chunk={chunk} bytes={}", input.len()),
                || {
                    input
                        .chunks(chunk)
                        .map(|bytes| {
                            black_box(pane.process_pty_bytes(id, bytes))
                                .terminal_responses
                                .len()
                        })
                        .sum::<usize>()
                },
            );
            assert_eq!(replies, count, "{kind}");
        }
    }
}

#[test]
#[ignore = "run via just bench-history"]
fn history_profile_pane_resize() {
    // Measure the full pane path, including scroll anchoring and PTY replies,
    // separately from the engine-only reflow benchmark below.
    let mut terminal = Terminal::new(COLS, ROWS, 8 * MIB).unwrap();
    terminal
        .write(&b"\x1b[32mlog\x1b[0m: a line of text in the scrollback buffer\r\n".repeat(1000));
    let pane = PaneTerminal::new(terminal);
    pane.scroll_up(100);
    for (label, widths) in [("pane_pixels", [COLS, COLS]), ("pane_reflow", [80, COLS])] {
        measure(label, || {
            for _ in 0..20 {
                for (width, pixels) in widths.into_iter().zip([9, 8]) {
                    assert!(pane.resize(ROWS, width, pixels, 16).is_empty());
                }
            }
        });
        assert_eq!(pane.scroll_metrics().unwrap().offset_from_bottom, 100);
    }
}

#[test]
#[ignore = "run via just bench-history"]
fn history_profile_reads() {
    let count = std::env::var("HT_PROFILE_ROWS").map_or(10_000, |s| s.parse::<usize>().unwrap());
    assert!((256..=100_000).contains(&count));
    let mut terminal = Terminal::new(COLS, ROWS, 256 * MIB).unwrap();
    terminal.set_scrollback_limit_lines(count * 2);
    for i in 0..count {
        let line = if i % 100 == 0 {
            "needle 中文 e\u{301} 👩‍💻: diagnostic message\r\n"
        } else {
            "info: processing batch with a long line of text for the retained history test\r\n"
        };
        terminal.write(line.as_bytes());
    }
    assert_eq!(terminal.total_rows(), count + 1);
    eprintln!("history rows={count} cols={COLS}");
    for (label, first) in [("first64", 0), ("deep64", count - 128)] {
        measure(label, || {
            let mut scratch = Vec::new();
            for row in terminal.screen_rows(first..first + 64).unwrap() {
                row.for_each_cell(&mut scratch, |_, wide, cps| {
                    black_box((wide, cps));
                });
            }
        });
    }
    let pane = PaneTerminal::new(terminal);
    let found = measure("search", || {
        pane.search_text_window(
            "needle",
            false,
            TerminalSearchDirection::Backward,
            TerminalTextPoint {
                row: count as u32,
                col: 0,
            },
            None,
            64,
        )
    });
    assert_eq!(found.total, count.div_ceil(100));
    assert_eq!(found.current_global, Some(found.total - 1));
    let mut core = pane.core.lock().unwrap();
    measure("reflow_120_60_180_120", || {
        for width in [60, 180, COLS] {
            core.terminal.resize(width, ROWS, 8, 16).unwrap();
        }
    });
}
