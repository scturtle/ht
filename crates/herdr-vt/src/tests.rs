use super::client_effects::MAX_CLIPBOARD_BYTES;
use super::graphics::kitty_image_fingerprint;
use super::*;
use qwertty_term_vt::{
    clipboard::{ClipboardWrite, Content, Location, WriteReply},
    formatter::Format,
    point::Point,
};
use std::sync::{Arc, Mutex};

fn write_numbered_lines(terminal: &mut Terminal, count: usize) {
    for i in 0..count {
        terminal.write(format!("{i:06}\r\n").as_bytes());
    }
}

fn write_padded_lines(terminal: &mut Terminal, count: usize, width: usize) {
    let line = format!("{}\r\n", "x".repeat(width));
    terminal.write(line.repeat(count).as_bytes());
}

fn first_rendered_row_text(terminal: &mut Terminal) -> String {
    let mut render_state = RenderState::default();
    render_state.update(terminal);

    let mut cell_text = String::new();
    let mut row_text = String::new();

    for cell in render_state.rows().next().unwrap().cells() {
        cell.grapheme_text_into(&mut cell_text);
        row_text.push_str(&cell_text);
    }
    row_text.trim_end().to_owned()
}

#[test]
fn incremental_compression_preserves_cold_scrollback() {
    let mut terminal = Terminal::new(80, 24, 20_000_000).unwrap();
    let initial_activity = terminal.compression_activity();
    let suffix = "x".repeat(66);
    for line in 1..=10_000 {
        terminal.write(format!("{line:05} {suffix}\r\n").as_bytes());
    }
    assert_ne!(terminal.compression_activity(), initial_activity);

    let mut complete = false;
    for _ in 0..10_000 {
        match terminal.compress_incremental() {
            TerminalCompressionResult::Unsupported => return,
            TerminalCompressionResult::Pending => {}
            TerminalCompressionResult::Complete => {
                complete = true;
                break;
            }
        }
    }
    assert!(complete, "incremental compression did not converge");

    let oldest = terminal.read_text_screen((0, 0), (79, 0), false).unwrap();
    assert!(oldest.starts_with("00001 "));
    let last_row = terminal.total_rows() as u32 - 1;
    let newest = terminal
        .read_text_screen((0, last_row - 1), (79, last_row), false)
        .unwrap();
    assert!(newest.contains("10000"));
}

#[test]
fn kitty_png_replacement_rejects_invalid_payload_without_placing_it() {
    use base64::Engine as _;
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[255, 0, 0, 255, 0, 0, 255, 255])
            .unwrap();
    }
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    let upload = |payload: &[u8]| {
        format!(
            "\x1b[H\x1b_Ga=T,f=100,i=7,p=3,c=2,r=1,q=2;{}\x1b\\",
            base64::engine::general_purpose::STANDARD.encode(payload)
        )
    };
    terminal.write(upload(&png).as_bytes());
    let before = terminal.kitty_image_placements().unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!((before[0].image_width, before[0].image_height), (2, 1));
    assert_eq!(
        before[0].data.as_ref().unwrap().as_slice(),
        [255, 0, 0, 255, 0, 0, 255, 255]
    );
    // The parser retires the old placement, but never places corrupt data.
    terminal.write(upload(&png[..png.len() / 2]).as_bytes());
    assert!(terminal.kitty_image_placements().unwrap().is_empty());
}

#[test]
fn kitty_file_image_survives_source_mutation_and_unlink() {
    use base64::Engine as _;
    let path = std::path::PathBuf::from(format!(
        "/var/tmp/herdr-kitty-source-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&path, [255, 0, 0, 255]).unwrap();
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.write(
        format!(
            "\x1b_Ga=T,f=32,t=f,i=7,p=3,s=1,v=1,c=1,r=1,q=2;{}\x1b\\",
            base64::engine::general_purpose::STANDARD.encode(path.to_str().unwrap())
        )
        .as_bytes(),
    );
    std::fs::write(&path, [0, 0, 255, 255]).unwrap();
    std::fs::remove_file(&path).unwrap();
    let placements = terminal.kitty_image_placements().unwrap();
    assert_eq!(placements.len(), 1);
    assert_eq!(
        placements[0].data.as_ref().unwrap().as_slice(),
        [255, 0, 0, 255]
    );
}

#[test]
fn kitty_image_fingerprint_covers_full_payload() {
    let mut data = vec![1u8; 4096 * 4];
    let original = kitty_image_fingerprint(&data, 100, 50, KittyImageFormat::Png);

    data[4096 + 123] = 2;
    let changed_outside_sampled_windows =
        kitty_image_fingerprint(&data, 100, 50, KittyImageFormat::Png);
    assert_ne!(original, changed_outside_sampled_windows);
}

#[test]
fn kitty_image_fingerprint_refreshes_on_retransmission() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.write(b"\x1b_Ga=T,f=32,t=d,i=7,p=3,s=1,v=1,c=10,r=5,q=2;/wAA/w==\x1b\\");
    let first = terminal
        .kitty_image_placements_with_data_filter(|_| true)
        .unwrap();
    assert_eq!(first.len(), 1);
    let first_generation = terminal
        .role
        .kitty_fingerprints
        .borrow()
        .get(&7)
        .unwrap()
        .generation;
    assert_ne!(first_generation, 0);

    // Retransmission removes old placements; transmit-and-display replaces it.
    terminal.write(b"\x1b[H\x1b_Ga=T,f=32,t=d,i=7,p=3,s=1,v=1,c=10,r=5,q=2;AAAAAA==\x1b\\");
    let second = terminal
        .kitty_image_placements_with_data_filter(|_| true)
        .unwrap();
    assert_eq!(second.len(), 1);
    assert_ne!(first[0].data_fingerprint, second[0].data_fingerprint);
    let second_generation = terminal
        .role
        .kitty_fingerprints
        .borrow()
        .get(&7)
        .unwrap()
        .generation;
    assert_ne!(first_generation, second_generation);

    // No retransmission, so the fingerprint and generation stay stable.
    let third = terminal
        .kitty_image_placements_with_data_filter(|_| true)
        .unwrap();
    assert_eq!(second[0].data_fingerprint, third[0].data_fingerprint);
    assert_eq!(
        terminal
            .role
            .kitty_fingerprints
            .borrow()
            .get(&7)
            .unwrap()
            .generation,
        second_generation
    );
}

#[test]
fn kitty_image_fingerprint_survives_hidden_placements_until_the_image_is_deleted() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    let cached = |terminal: &Terminal| terminal.role.kitty_fingerprints.borrow().contains_key(&7);
    terminal.write(b"\x1b_Ga=T,f=32,t=d,i=7,p=3,s=1,v=1,c=10,r=5,q=2;/wAA/w==\x1b\\");
    assert_eq!(
        terminal
            .kitty_image_placements_with_data_filter(|_| false)
            .unwrap()
            .len(),
        1
    );
    assert!(cached(&terminal));

    terminal.write(b"\x1b_Ga=d,d=a,q=2\x1b\\");
    assert!(
        terminal
            .kitty_image_placements_with_data_filter(|_| false)
            .unwrap()
            .is_empty()
    );
    assert!(cached(&terminal), "a hidden image must not be re-hashed");

    terminal.write(b"\x1b_Ga=d,d=I,i=7,q=2\x1b\\");
    let _ = terminal.kitty_image_placements_with_data_filter(|_| false);
    assert!(!cached(&terminal));
}

#[test]
fn kitty_storage_generation_skips_only_proven_empty_storage() {
    let mut terminal = Terminal::new(10, 5, 1_000_000).unwrap();
    assert!(!terminal.kitty_graphics_may_have_placements());
    terminal.enable_kitty_graphics();
    terminal.resize(10, 5, 8, 16).unwrap();

    let initial_generation = terminal.kitty_graphics_generation();
    assert!(!terminal.kitty_graphics_may_have_placements());
    assert!(terminal.kitty_image_placements().unwrap().is_empty());

    terminal.write(b"\x1b_Ga=t,t=d,f=24,i=1,s=1,v=2;////////\x1b\\");
    let transmitted = terminal.kitty_graphics_generation();
    assert_ne!(transmitted, initial_generation);
    assert!(terminal.kitty_graphics_may_have_placements());
    assert!(terminal.kitty_image_placements().unwrap().is_empty());
    assert_eq!(
        terminal.role.kitty_empty_generation.get(),
        Some(transmitted)
    );
    assert!(!terminal.kitty_graphics_may_have_placements());

    terminal.write(b"plain text");
    assert_eq!(terminal.kitty_graphics_generation(), transmitted);
    assert!(terminal.kitty_image_placements().unwrap().is_empty());

    terminal.write(b"\x1b_Ga=p,i=1,p=1,c=1,r=1;\x1b\\");
    let placed = terminal.kitty_graphics_generation();
    assert_ne!(placed, transmitted);
    assert!(terminal.kitty_graphics_may_have_placements());
    assert_eq!(terminal.kitty_image_placements().unwrap().len(), 1);

    terminal.resize(10, 5, 12, 24).unwrap();
    assert_eq!(terminal.kitty_graphics_generation(), placed);
    assert_eq!(terminal.kitty_image_placements().unwrap().len(), 1);

    write_numbered_lines(&mut terminal, 20);
    assert_eq!(terminal.kitty_graphics_generation(), placed);
    assert!(terminal.kitty_image_placements().unwrap().is_empty());
    assert_ne!(terminal.role.kitty_empty_generation.get(), Some(placed));
    assert!(terminal.kitty_graphics_may_have_placements());
    terminal.scroll_viewport_row(0);
    assert_eq!(terminal.kitty_image_placements().unwrap().len(), 1);

    // Delete-visible must preserve images in scrollback, even while viewed.
    terminal.write(b"\x1b_Ga=d,d=A\x1b\\");
    assert_eq!(terminal.kitty_graphics_generation(), placed);
    assert_eq!(terminal.kitty_image_placements().unwrap().len(), 1);
    terminal.write(b"\x1b_Ga=d,d=I,i=1\x1b\\");
    let deleted = terminal.kitty_graphics_generation();
    assert_ne!(deleted, placed);
    assert!(terminal.kitty_graphics_may_have_placements());
    assert!(terminal.kitty_image_placements().unwrap().is_empty());
    assert_eq!(terminal.role.kitty_empty_generation.get(), Some(deleted));
    assert!(!terminal.kitty_graphics_may_have_placements());
}

#[test]
fn kitty_graphics_direct_rgba_placement_is_queryable() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.resize(10, 5, 8, 16).unwrap();
    terminal.write(b"\x1b_Ga=T,f=32,t=d,i=7,p=3,s=1,v=1,c=10,r=5,q=2;/wAA/w==\x1b\\");

    let placements = terminal.kitty_image_placements().unwrap();
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].image_id, 7);
    assert_eq!(placements[0].placement_id, 3);
    assert_eq!(placements[0].image_width, 1);
    assert_eq!(placements[0].image_height, 1);
    assert_eq!(placements[0].format, KittyImageFormat::Rgba);
    assert_eq!(
        placements[0].data.as_ref().unwrap().as_slice(),
        [255, 0, 0, 255]
    );
    assert_eq!(placements[0].render.grid_cols, 10);
    assert_eq!(placements[0].render.grid_rows, 5);
}

#[test]
fn kitty_graphics_queries_require_explicit_enablement() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    let responses = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let sink = responses.clone();
    terminal.set_write_pty_callback(move |bytes| sink.lock().unwrap().extend_from_slice(bytes));
    // The reporter's direct, compressed RGBA capability probe followed by DA1.
    let query = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=32,o=z;eAFjYGBgAAAABAAB\x1b\\\x1b[c";

    for enabled in [false, true] {
        if enabled {
            terminal.enable_kitty_graphics();
        }
        for reset in [false, true] {
            if reset {
                terminal.write(b"\x1bc");
            }
            responses.lock().unwrap().clear();
            terminal.write(query);
            let expected: &[u8] = if enabled {
                b"\x1b_Gi=31;OK\x1b\\\x1b[?62;22c"
            } else {
                b"\x1b[?62;22c"
            };
            assert_eq!(
                responses.lock().unwrap().as_slice(),
                expected,
                "enabled={enabled}, reset={reset}"
            );
        }
    }
}

#[test]
fn disabled_kitty_graphics_discards_uploads_across_screen_changes() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    for sequence in [b"".as_slice(), b"\x1b[?1049h", b"\x1b[?1049l"] {
        terminal.write(sequence);
        terminal.resize(12, 6, 8, 16).unwrap();
        terminal.write(b"\x1b_Ga=T,f=32,t=d,i=7,p=3,s=1,v=1,c=1,r=1;/wAA/w==\x1b\\");
        assert!(terminal.kitty_image_placements().unwrap().is_empty());
    }
}

#[test]
fn kitty_graphics_local_media_are_enabled() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();

    let limits = &terminal.engine().screen().kitty_images.image_limits;
    assert!(limits.file && limits.shared_memory);
    assert_eq!(
        limits.temporary_directory.as_deref(),
        Some(std::env::temp_dir().as_path())
    );
}

#[test]
fn kitty_graphics_file_medium_rgba_placement_is_queryable() {
    use base64::Engine;

    let dir = std::env::temp_dir().join(format!(
        "herdr-kitty-file-medium-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pixel.rgba");
    std::fs::write(&path, [255, 0, 0, 255]).unwrap();

    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.resize(10, 5, 8, 16).unwrap();
    let encoded_path =
        base64::engine::general_purpose::STANDARD.encode(path.as_os_str().as_encoded_bytes());
    let command = format!("\x1b_Ga=T,f=32,t=f,i=9,p=4,s=1,v=1,c=10,r=5,q=2;{encoded_path}\x1b\\");
    terminal.write(command.as_bytes());
    terminal.write(b"\x1b_Ga=p,U=1,i=9,c=10,r=5\x1b\\");

    let placements = terminal.kitty_image_placements().unwrap();
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].image_id, 9);
    assert_eq!(placements[0].placement_id, 4);
    assert_eq!(placements[0].image_width, 1);
    assert_eq!(placements[0].image_height, 1);
    assert_eq!(placements[0].format, KittyImageFormat::Rgba);
    assert_eq!(
        placements[0].data.as_ref().unwrap().as_slice(),
        [255, 0, 0, 255]
    );
    assert_eq!(placements[0].render.grid_cols, 10);
    assert_eq!(placements[0].render.grid_rows, 5);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn kitty_graphics_file_upload_can_be_placed_later() {
    use base64::Engine as _;

    let dir = std::env::temp_dir().join(format!(
        "herdr-kitty-file-upload-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pixel.rgba");
    std::fs::write(&path, [255, 0, 0, 255]).unwrap();

    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.resize(10, 5, 8, 16).unwrap();
    let payload =
        base64::engine::general_purpose::STANDARD.encode(path.to_str().unwrap().as_bytes());
    let upload = format!("\x1b7\x1b_Ga=t,f=32,s=1,v=1,i=10,q=0,t=f;{payload}\x1b\\\x1b8");
    terminal.write(upload.as_bytes());
    assert!(terminal.kitty_image_placements().unwrap().is_empty());

    terminal.write(b"\x1b_Ga=p,i=10,p=5,c=10,r=5,C=1,q=2\x1b\\");
    let placements = terminal.kitty_image_placements().unwrap();
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].image_id, 10);
    assert_eq!(placements[0].placement_id, 5);
    assert_eq!(placements[0].image_width, 1);
    assert_eq!(placements[0].image_height, 1);
    assert_eq!(placements[0].format, KittyImageFormat::Rgba);
    assert_eq!(
        placements[0].data.as_ref().unwrap().as_slice(),
        [255, 0, 0, 255]
    );

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn kitty_graphics_unicode_placeholder_placement_is_queryable() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.resize(10, 5, 8, 16).unwrap();
    terminal.write(b"\x1b_Gq=2,a=t,t=d,f=32,s=1,v=1,i=1193046,m=0;/wAA/w==\x1b\\");
    terminal.write(b"\x1b_Gq=2,a=p,U=1,i=1193046,c=2,r=1\x1b\\");
    terminal.write(
        "\x1b[2;3H\x1b[38;2;18;52;86m\u{10eeee}\u{0305}\u{0305}\u{10eeee}\u{0305}\u{030d}\x1b[0m"
            .as_bytes(),
    );

    let placements = terminal.kitty_image_placements().unwrap();
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].image_id, 1193046);
    assert_ne!(placements[0].placement_id, 0);
    assert_eq!(placements[0].image_width, 1);
    assert_eq!(placements[0].image_height, 1);
    assert_eq!(placements[0].format, KittyImageFormat::Rgba);
    assert_eq!(
        placements[0].data.as_ref().unwrap().as_slice(),
        [255, 0, 0, 255]
    );
    assert_eq!(placements[0].render.viewport_col, 2);
    assert_eq!(placements[0].render.viewport_row, 1);
    assert_eq!(placements[0].render.grid_cols, 2);
    assert_eq!(placements[0].render.grid_rows, 1);
}

#[test]
fn unicode_width_helpers_match_terminal_layout_rules() {
    assert_eq!(unicode_codepoint_width('A' as u32), 1);
    assert_eq!(unicode_codepoint_width('\u{301}' as u32), 0);
    assert_eq!(unicode_codepoint_width('界' as u32), 2);
    assert_eq!(unicode_codepoint_width(0x11_0000), 1);

    let cases: &[(&[u32], usize, u8)] = &[
        (&[], 0, 0),
        (&['e' as u32, '\u{301}' as u32], 2, 1),
        (&['⚠' as u32, '\u{fe0f}' as u32], 2, 2),
        (&['⚠' as u32, '\u{fe0e}' as u32], 2, 1),
        (&['🇧' as u32, '🇷' as u32], 2, 2),
        (&['👍' as u32, '🏽' as u32], 2, 2),
        (
            &[
                '👨' as u32,
                '\u{200d}' as u32,
                '👩' as u32,
                '\u{200d}' as u32,
                '👧' as u32,
            ],
            5,
            2,
        ),
        (&[0x11_0000, 'A' as u32], 1, 1),
    ];
    for &(codepoints, consumed, width) in cases {
        assert_eq!(unicode_grapheme_width(codepoints), (consumed, width));
    }
}

#[test]
fn focus_encoding_matches_expected_sequences() {
    assert_eq!(encode_focus(FocusEvent::Gained), b"\x1b[I");
    assert_eq!(encode_focus(FocusEvent::Lost), b"\x1b[O");
}

#[test]
fn terminal_callbacks_report_pty_responses() {
    let mut terminal = Terminal::new(8, 3, 100).unwrap();
    let responses = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let sink = responses.clone();
    terminal.set_write_pty_callback(move |bytes| sink.lock().unwrap().extend_from_slice(bytes));

    terminal.write(b"\x1b[6n\x1b]7;file:///tmp/herdr\x07");

    let output = responses.lock().unwrap().clone();
    assert!(!output.is_empty());
    assert!(String::from_utf8_lossy(&output).contains("R"));
}

#[test]
fn key_and_mouse_encoders_follow_terminal_state() {
    let mut terminal = Terminal::new(80, 24, 0).unwrap();
    terminal.mode_set(Mode::CursorKeys, true);
    terminal.write(b"\x1b[>1u\x1b[?1000h\x1b[?1006h");

    assert!(terminal.mode_get(Mode::CursorKeys));
    assert_eq!(terminal.kitty_keyboard_flags(), 1);
    assert!(terminal.mouse_tracking_enabled());

    let key_event = KeyEvent {
        action: KeyAction::Press,
        key: Key::KeyA,
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Default::default()
        },
        utf8: "A".into(),
        unshifted_codepoint: 'a' as u32,
        ..Default::default()
    };
    let encoded_key = key_encode::encode(&key_event, &terminal.key_options());
    assert_eq!(encoded_key, b"\x1b[97;6u");

    let mouse_event = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::Left),
        mods: Default::default(),
        pos: Default::default(),
    };
    let encoded_mouse = mouse_encode::encode(
        mouse_event,
        &terminal.mouse_options(cell_mouse_size(80, 24)),
        &mut None,
    );
    assert_eq!(encoded_mouse, b"\x1b[<0;1;1M");
}

#[test]
fn modify_other_keys_query_tracks_mode_two() {
    let mut terminal = Terminal::new(80, 24, 0).unwrap();

    assert!(!terminal.modify_other_keys_enabled());
    terminal.write(b"\x1b[>4;2m");
    assert!(terminal.modify_other_keys_enabled());
    terminal.write(b"\x1b[>4;0m");
    assert!(!terminal.modify_other_keys_enabled());
}

#[test]
fn link_target_includes_offscreen_wrapped_rows() {
    let url = "https://example.com/abcdefghijklmnopqrstuv";
    let mut terminal = Terminal::new(20, 2, 1024 * 1024).unwrap();
    terminal.write(url.as_bytes());
    let expected = LinkTarget::Text {
        text: url.to_owned(),
        clicked_byte: 20,
    };
    assert_eq!(terminal.viewport_link_target(0, 0).unwrap(), Some(expected));
    terminal.scroll_viewport_row(0);
    assert_eq!(
        terminal.viewport_link_target(0, 0).unwrap(),
        Some(LinkTarget::Text {
            text: url.to_owned(),
            clicked_byte: 0
        })
    );
}

#[test]
fn link_target_skips_wide_spacers_across_a_soft_wrap() {
    let mut terminal = Terminal::new(8, 3, 1024).unwrap();
    // A wide glyph at the last column wraps, leaving a spacer head.
    terminal.write("1234567界x ".as_bytes());
    for x in [0, 1] {
        assert_eq!(
            terminal.viewport_link_target(x, 1).unwrap(),
            Some(LinkTarget::Text {
                text: "1234567界x".into(),
                clicked_byte: 7,
            })
        );
    }
}

#[test]
fn link_target_prefers_explicit_uri_and_does_not_join_hard_lines() {
    let mut terminal = Terminal::new(20, 4, 1024).unwrap();
    terminal.write(b"\x1b]8;;https://example.com/real\x1b\\label\x1b]8;;\x1b\\\r\nhttps://example.com/\r\ntail");
    assert_eq!(
        terminal.viewport_link_target(2, 0).unwrap(),
        Some(LinkTarget::Uri("https://example.com/real".into()))
    );
    assert_eq!(
        terminal.viewport_link_target(1, 2).unwrap(),
        Some(LinkTarget::Text {
            text: "tail".into(),
            clicked_byte: 1
        })
    );
}

#[test]
fn link_target_stops_at_hard_line_when_clicking_last_column() {
    let mut terminal = Terminal::new(20, 3, 1024).unwrap();
    terminal.write(b"https://example.com/x\r\nnot-part-of-url");
    assert_eq!(
        terminal.viewport_link_target(19, 0).unwrap(),
        Some(LinkTarget::Text {
            text: "https://example.com/x".into(),
            clicked_byte: 19
        })
    );
}

#[test]
fn link_target_wide_explicit_label_works_on_both_cell_halves() {
    let mut terminal = Terminal::new(20, 2, 1024).unwrap();
    terminal.write("\x1b]8;;https://example.com/\x1b\\路径\x1b]8;;\x1b\\".as_bytes());
    for col in 0..4 {
        assert_eq!(
            terminal.viewport_link_target(col, 0).unwrap(),
            Some(LinkTarget::Uri("https://example.com/".into()))
        );
    }
}

#[test]
fn link_target_selection_budget_is_shared_across_both_directions() {
    let mut terminal = Terminal::new(20, 2, 1024).unwrap();
    terminal.write(b" abc ");
    let clicked = terminal.grid_ref(Point::viewport(2, 0)).unwrap();
    for budget in 0..=5 {
        let selection = terminal.link_word(clicked, budget).unwrap();
        if budget < 5 {
            assert!(selection.is_none(), "budget={budget}");
        } else {
            let selection = selection.unwrap();
            assert_eq!(
                terminal.format_selection(selection, Format::Plain, true, false),
                "abc"
            );
        }
    }
}

#[test]
fn link_target_rejects_oversized_token_without_returning_a_prefix() {
    let mut terminal = Terminal::new(100, 4, 16 * 1024 * 1024).unwrap();
    let text = format!("https://example.com/{}", "a".repeat(1_000_000));
    terminal.write(text.as_bytes());
    let started = std::time::Instant::now();
    let target = terminal.viewport_link_target(0, 0).unwrap();
    eprintln!("million-byte token lookup: {:?}", started.elapsed());
    assert!(target.is_none());
}

#[test]
fn terminal_read_text_viewport_unwraps_soft_wrapped_selection() {
    let mut terminal = Terminal::new(5, 3, 0).unwrap();
    terminal.write("1ABCD2EFGH3IJKL".as_bytes());

    let text = terminal.read_text_viewport((0, 1), (2, 2), false).unwrap();
    assert_eq!(text, "2EFGH3IJ");
}

#[test]
fn terminal_extracts_viewport_hyperlink_uri() {
    let mut terminal = Terminal::new(20, 3, 0).unwrap();
    terminal.write(b"\x1b]8;;https://example.com\x1b\\Link\x1b]8;;\x1b\\");

    assert_eq!(
        terminal.viewport_hyperlink_uri(0, 0).unwrap().as_deref(),
        Some("https://example.com")
    );
    assert_eq!(terminal.viewport_hyperlink_uri(4, 0).unwrap(), None);
}

#[test]
fn terminal_read_text_viewport_handles_wide_chars() {
    let mut terminal = Terminal::new(5, 3, 0).unwrap();
    terminal.write("1A⚡".as_bytes());

    let full = terminal.read_text_viewport((0, 0), (3, 0), false).unwrap();
    assert_eq!(full, "1A⚡");

    let through_wide_head = terminal.read_text_viewport((0, 0), (2, 0), false).unwrap();
    assert_eq!(through_wide_head, "1A⚡");

    let wide_only = terminal.read_text_viewport((3, 0), (3, 0), false).unwrap();
    assert_eq!(wide_only, "⚡");
}

#[test]
fn zero_max_scrollback_disables_history() {
    let mut terminal = Terminal::new(80, 3, 0).unwrap();
    write_numbered_lines(&mut terminal, 3000);
    assert_eq!(terminal.scrollback_rows(), 0);
}

#[test]
fn scrollback_row_target_survives_page_height_changes() {
    let mut terminal = Terminal::new(200, 24, usize::MAX).unwrap();
    terminal.set_scrollback_limit_lines(2000);
    for cols in [200, 60, 160] {
        terminal.resize(cols, 24, 8, 16).unwrap();
        write_numbered_lines(&mut terminal, 3500);
        let page = qwertty_term_vt::page::Capacity::std()
            .adjust_cols(cols)
            .unwrap()
            .rows;
        let rows = terminal.scrollback_rows();
        assert!(
            (2000..2000 + usize::from(page)).contains(&rows),
            "cols={cols} rows={rows}"
        );
    }
}

#[test]
fn max_scrollback_limit_bytes_retains_more_history_for_larger_limits() {
    let mut small = Terminal::new(80, 3, 1_000_000).unwrap();
    let mut large = Terminal::new(80, 3, 10_000_000).unwrap();

    write_padded_lines(&mut small, 1_250, 70);
    write_padded_lines(&mut large, 1_250, 70);

    let small_scrollback = small.scrollback_rows();
    let large_scrollback = large.scrollback_rows();

    assert!(
        large_scrollback > small_scrollback,
        "expected larger byte limit to retain more history, got small={small_scrollback}, large={large_scrollback}"
    );
}

#[test]
fn large_negative_scroll_delta_reaches_top_of_scrollback() {
    let mut terminal = Terminal::new(80, 3, 1_000_000).unwrap();
    write_numbered_lines(&mut terminal, 1000);

    let before = terminal.scrollbar();
    assert!(before.total > before.len);

    terminal.scroll_viewport_bottom();
    terminal.scroll_viewport_delta(-10_000);

    let after = terminal.scrollbar();
    assert_eq!(after.offset, 0);
    assert_eq!(after.len, before.len);
}

#[test]
fn absolute_scroll_row_round_trips_and_clamps() {
    let mut terminal = Terminal::new(80, 3, 1_000_000).unwrap();
    write_numbered_lines(&mut terminal, 1000);

    let before = terminal.scrollbar();
    let max_row = before.total.saturating_sub(before.len);
    assert!(max_row > 0);

    for row in [0, max_row / 2, max_row, usize::MAX] {
        terminal.scroll_viewport_row(row);
        let after = terminal.scrollbar();
        assert_eq!(after.offset, row.min(max_row));
        assert_eq!(after.len, before.len);
    }
}

#[test]
fn deep_scrollback_resize_preserves_unicode_and_hyperlinks() {
    use std::fmt::Write as _;

    let mut terminal = Terminal::new(20, 5, 100_000_000).unwrap();
    let mut input = String::from("\x1b]8;;https://example.com\x1b\\FIRST 🇧🇷\x1b]8;;\x1b\\\r\n");
    for line in 0..70_000 {
        writeln!(input, "{line:05} 👨‍👩‍👧").unwrap();
    }
    terminal.write(input.as_bytes());

    assert!(terminal.scrollback_rows() > u16::MAX as usize);
    terminal.scroll_viewport_delta(-100_000);
    assert_eq!(terminal.scrollbar().offset, 0);
    assert!(
        terminal
            .read_text_viewport((0, 0), (19, 0), false)
            .unwrap()
            .starts_with("FIRST 🇧🇷")
    );
    assert_eq!(
        terminal.viewport_hyperlink_uri(0, 0).unwrap().as_deref(),
        Some("https://example.com")
    );

    terminal.resize(10, 5, 8, 16).unwrap();
    terminal.scroll_viewport_delta(-100_000);
    let metrics = terminal.scrollbar();
    assert_eq!(metrics.offset, 0);
    assert_eq!(metrics.len, 5);
    assert!(
        terminal
            .read_text_viewport((0, 0), (9, 0), false)
            .unwrap()
            .starts_with("FIRST 🇧🇷")
    );
    assert_eq!(
        terminal.viewport_hyperlink_uri(0, 0).unwrap().as_deref(),
        Some("https://example.com")
    );
}

#[test]
fn raw_resize_preserves_content_without_replaying_terminal_effects() {
    let mut terminal = Terminal::new(20, 6, 100_000).unwrap();
    terminal.write(b"header\r\n\x1b[6;1Htail\x1b[6;18H");
    for (cols, rows) in [(10, 3), (30, 8), (8, 4), (20, 6)] {
        terminal.resize(cols, rows, 8, 16).unwrap();
        terminal.write(b"X");
        let text = terminal
            .read_text_screen((0, 0), (cols - 1, terminal.total_rows() as u32 - 1), false)
            .unwrap();
        assert!(
            text.contains("tail"),
            "lost tail after {cols}x{rows}: {text:?}"
        );
        assert_eq!(text.matches("tail").count(), 1);
        assert!(terminal.cursor_y() < rows);
    }
    terminal.write(b"\x1b[2J\x1b[H");
    terminal.resize(12, 3, 8, 16).unwrap();
    assert!(
        terminal
            .read_text_viewport((0, 0), (11, 2), false)
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[test]
fn clipboard_queries_never_disclose_contents_and_split_writes_complete_once() {
    for suffix in [b"\x07".as_slice(), b"\x1b\\".as_slice()] {
        let bytes = [b"\x1b]52;c;YQBi".as_slice(), suffix].concat();
        for split in 0..=bytes.len() {
            let mut terminal = Terminal::new(10, 3, 0).unwrap();
            let replies = Arc::new(Mutex::new(Vec::new()));
            let captured = Arc::clone(&replies);
            terminal.set_write_pty_callback(move |bytes| {
                captured.lock().unwrap().extend_from_slice(bytes)
            });
            terminal.write(&bytes[..split]);
            terminal.write(&bytes[split..]);
            assert_eq!(terminal.take_clipboard_writes(), vec![b"a\0b".to_vec()]);
            terminal.write(b"\x1b]52;c;?\x07\x1b]52;p;YQBi\x07");
            assert!(terminal.take_clipboard_writes().is_empty());
            assert!(replies.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn active_screen_and_cursor_visibility_contract() {
    let mut terminal = Terminal::new(12, 3, 0).unwrap();
    let mut render_state = RenderState::default();

    terminal.write(b"primary");
    assert_eq!(terminal.active_screen(), ActiveScreen::Primary);
    assert_eq!(
        terminal.read_text_viewport((0, 0), (6, 0), false).unwrap(),
        "primary"
    );

    render_state.update(&mut terminal);
    assert!(render_state.cursor().visible);
    terminal.write(b"\x1b[?25l");
    render_state.update(&mut terminal);
    assert!(!render_state.cursor().visible);

    terminal.write(b"\x1b[?1049h\x1b[HALT");
    assert_eq!(terminal.active_screen(), ActiveScreen::Alternate);
    assert_eq!(
        terminal.read_text_viewport((0, 0), (2, 0), false).unwrap(),
        "ALT"
    );

    terminal.write(b"\x1b[?1049l");
    assert_eq!(terminal.active_screen(), ActiveScreen::Primary);
    assert_eq!(
        terminal.read_text_viewport((0, 0), (6, 0), false).unwrap(),
        "primary"
    );
}

#[test]
fn terminal_and_render_state_smoke_test() {
    let mut terminal = Terminal::new(8, 3, 100).unwrap();
    assert_eq!(terminal.cols(), 8);
    assert_eq!(terminal.rows(), 3);

    terminal.write(b"hello\r\nworld");

    let mut render_state = RenderState::default();
    render_state.update(&mut terminal);
    assert_eq!(render_state.cols(), 8);
    assert_eq!(render_state.height(), 3);
    assert_ne!(render_state.dirty(), Dirty::False);

    let mut found_hello = false;
    let mut found_world = false;
    for (row_index, row) in render_state.rows().enumerate() {
        let mut line = String::new();
        for cell in row.cells() {
            let text = cell.grapheme_text();
            if text.is_empty() {
                line.push(' ');
            } else {
                line.push_str(&text);
            }
        }
        let trimmed = line.trim_end().to_string();
        if row_index == 0 {
            found_hello = trimmed.starts_with("hello");
        }
        if row_index == 1 {
            found_world = trimmed.starts_with("world");
        }
    }

    assert!(found_hello);
    assert!(found_world);

    render_state.finish_paint(3);
    assert_eq!(render_state.dirty(), Dirty::False);
}

#[test]
fn retained_rows_reuse_grapheme_scratch_without_allocations() {
    let mut terminal = Terminal::new(80, 1, 0).unwrap();
    let text = "Ae\u{301}".repeat(40);
    terminal.write(text.as_bytes());
    let mut state = RenderState::default();
    state.update(&mut terminal);
    let mut scratch = String::with_capacity(4);
    let mut line = String::with_capacity(text.len());
    let (_, allocations) = test_allocations::count(|| {
        for cell in state.rows().next().unwrap().cells() {
            cell.grapheme_text_into(&mut scratch);
            line.push_str(&scratch);
        }
    });
    assert_eq!(line, text);
    assert_eq!(allocations, 0);
}

#[test]
fn live_stream_and_retained_rows_survive_endpoint_thread_handoff() {
    let mut terminal = Terminal::new(10, 3, 1_000_000).unwrap();
    write_numbered_lines(&mut terminal, 100);
    terminal.write(b"A\x1b[3");
    let mut state = RenderState::default();
    state.update(&mut terminal);
    state.finish_paint(3);

    std::thread::spawn(move || {
        terminal.write(b"1mB\x07");
        assert_eq!(terminal.take_bell_count(), 1);
        state.update(&mut terminal);
        let (y, row) = state.dirty_rows().next().unwrap();
        assert_eq!(y, 2);
        let cell = row.cells().nth(1).unwrap();
        assert_eq!(cell.grapheme_text(), "B");
        assert_eq!(
            cell.basic_data().style.fg_color,
            Some(CellColor::Palette(1))
        );

        terminal.resize(8, 4, 8, 16).unwrap();
        terminal.scroll_viewport_row(0);
        state.update(&mut terminal);
        assert_eq!(
            terminal.read_text_viewport((0, 0), (5, 0), false).unwrap(),
            "000000"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn render_cells_preserve_issue_453_unicode_payload_exactly() {
    const PAYLOAD: &str = "README 👨‍👩‍👧‍👦 🧑‍💻 ✅ ⚡ 漢字 café é 🏳️‍🌈 🚀";
    let mut terminal = Terminal::new(80, 3, 100).unwrap();
    assert!(terminal.mode_get(Mode::GraphemeCluster));
    terminal.write(format!("{PAYLOAD}\r\n").as_bytes());

    assert_eq!(first_rendered_row_text(&mut terminal), PAYLOAD);
}

#[test]
fn grapheme_cluster_mode_is_default_and_survives_full_reset() {
    let mut terminal = Terminal::new(80, 3, 100).unwrap();
    assert!(terminal.mode_get(Mode::GraphemeCluster));
    terminal.mode_set(Mode::GraphemeCluster, false);
    assert!(!terminal.mode_get(Mode::GraphemeCluster));

    terminal.write(b"\x1bc");

    assert!(terminal.mode_get(Mode::GraphemeCluster));
}

#[test]
fn screen_text_rows_preserve_wrap_and_grapheme_cells() {
    let mut terminal = Terminal::new(5, 3, 100).unwrap();
    terminal.write("abcdef\r\n界e\u{301}".as_bytes());

    let rows = terminal.screen_text_rows().unwrap();

    assert_eq!(rows.len(), 3);
    assert!(rows[0].soft_wrapped);
    assert!(!rows[0].wrap_continuation);
    assert!(!rows[1].soft_wrapped);
    assert!(rows[1].wrap_continuation);
    assert!(!rows[2].wrap_continuation);
    assert_eq!(rows[2].cells[0].wide, CellWide::Wide);
    assert_eq!(rows[2].cells[0].graphemes, vec!['界' as u32]);
    assert_eq!(rows[2].cells[1].wide, CellWide::SpacerTail);
    assert_eq!(rows[2].cells[2].graphemes, vec!['e' as u32, 0x301]);
}

#[test]
fn owned_cell_graphemes_keep_tight_capacity() {
    let mut terminal = Terminal::new(8, 1, 100).unwrap();
    terminal.write("xe\u{301}".as_bytes());

    let rows = terminal.screen_text_rows().unwrap();
    assert_eq!(rows[0].cells[0].graphemes, vec!['x' as u32]);
    assert_eq!(rows[0].cells[1].graphemes, vec!['e' as u32, 0x301]);
    for cell in &rows[0].cells {
        assert_eq!(cell.graphemes.capacity(), cell.graphemes.len());
    }
}

#[test]
fn borrowed_screen_row_cells_match_owned_cells() {
    let mut terminal = Terminal::new(12, 4, 100).unwrap();
    let content = format!(
        "abcdefghi界Z\r\ne{} X\r\n{}\r\n",
        "\u{301}".repeat(40),
        char::from_u32(KITTY_UNICODE_PLACEHOLDER).unwrap()
    );
    for screen in ["", "\x1b[?1049h"] {
        terminal.write(screen.as_bytes());
        terminal.write(content.as_bytes());
        let expected = terminal.screen_text_rows().unwrap();
        assert!(
            expected
                .iter()
                .flat_map(|row| &row.cells)
                .any(|cell| cell.graphemes.len() > 4)
        );
        for (y, row) in expected.iter().enumerate() {
            let mut actual = Vec::new();
            terminal
                .for_each_screen_row_cell(y as u32, |wide, graphemes| {
                    actual.push((wide, graphemes.to_vec()));
                })
                .unwrap();
            let expected: Vec<_> = row
                .cells
                .iter()
                .map(|cell| (cell.wide, cell.graphemes.clone()))
                .collect();
            assert_eq!(actual, expected);
        }
        terminal
            .for_each_screen_row_cell(u32::MAX, |_, _| panic!("out-of-range row"))
            .unwrap();
    }
}

#[test]
fn borrowed_ranges_match_point_reads_across_pruning_reflow_and_page_boundaries() {
    fn check(expected: &ScreenTextRow, row: ScreenRow<'_>) {
        assert_eq!(row.soft_wrapped(), expected.soft_wrapped);
        assert_eq!(row.wrap_continuation(), expected.wrap_continuation);
        let mut count = 0;
        row.for_each_cell(&mut Vec::new(), |col, wide, cps| {
            let cell = &expected.cells[usize::from(col)];
            assert_eq!(cell.wide, wide);
            assert_eq!(cell.graphemes, cps);
            count += 1;
        });
        assert_eq!(count, expected.cells.len());
    }
    let mut vt = Terminal::new(48, 7, usize::MAX).unwrap();
    vt.set_scrollback_limit_lines(900);
    for i in 0..1500 {
        vt.write(format!("{i:04} 界 e\u{301} long wrapped line 👩‍💻\r\n").as_bytes());
    }
    for cols in [48, 19, 60] {
        vt.resize(cols, 7, 8, 16).unwrap();
        vt.scroll_viewport_row(3);
        let expected = vt.screen_text_rows().unwrap();
        let end = expected.len();
        for range in [0..end, 7..end - 2, end - 4..end, end..end] {
            let mut forward = vt.screen_rows(range.clone()).unwrap();
            let mut backward = vt.screen_rows_rev(range.clone()).unwrap();
            for i in range.clone() {
                check(&expected[i], forward.next().unwrap());
                check(
                    &expected[range.end - 1 - (i - range.start)],
                    backward.next().unwrap(),
                );
            }
            assert!(forward.next().is_none());
            assert!(backward.next().is_none());
        }
        assert!(vt.screen_rows(end..end + 1).is_err());
        assert!(vt.screen_rows_rev(end..end + 1).is_err());
    }
}

#[test]
fn borrowed_screen_row_allocations_do_not_scale_with_cell_count() {
    for cols in [80, 330] {
        let mut terminal = Terminal::new(cols, 1, 100).unwrap();
        terminal.write("x".repeat(usize::from(cols)).as_bytes());
        let mut cells = 0;
        let (result, allocations) = test_allocations::count(|| {
            terminal.for_each_screen_row_cell(0, |_, graphemes| {
                std::hint::black_box(graphemes);
                cells += 1;
            })
        });
        result.unwrap();
        assert_eq!(cells, cols);
        assert!(
            allocations <= 1,
            "one reusable grapheme buffer per ASCII row, got {allocations} allocations for {cols} cells"
        );
    }
}

#[test]
fn render_state_row_dirty_can_be_cleared_independently() {
    let mut terminal = Terminal::new(8, 3, 100).unwrap();
    let mut render_state = RenderState::default();

    render_state.update(&mut terminal);
    render_state.clear_rows(3);
    assert!(render_state.rows().all(|row| !row.dirty()));
    assert_eq!(
        render_state
            .dirty_rows()
            .map(|(y, _)| y)
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    render_state.finish_paint(3);
    assert_eq!(render_state.dirty(), Dirty::False);
    assert!(render_state.dirty_rows().next().is_none());

    terminal.write(b"A");
    render_state.update(&mut terminal);
    assert_eq!(render_state.dirty(), Dirty::Partial);

    assert_eq!(
        render_state
            .dirty_rows()
            .map(|(y, _)| y)
            .collect::<Vec<_>>(),
        [0]
    );
    assert!(render_state.rows().next().unwrap().dirty());
    render_state.clear_rows(1);
    assert!(!render_state.rows().next().unwrap().dirty());
    assert_eq!(render_state.dirty(), Dirty::Partial);
    render_state.finish_paint(3);
    assert_eq!(render_state.dirty(), Dirty::False);
}

#[test]
fn row_selection_returns_none_without_selection() {
    let mut terminal = Terminal::new(8, 3, 100).unwrap();
    let mut render_state = RenderState::default();
    render_state.update(&mut terminal);

    assert_eq!(render_state.rows().next().unwrap().selection(), None);
}

fn test_clipboard_content<'a>(mime: &'a [u8], data: &'a [u8]) -> Content<'a> {
    Content { mime, data }
}
fn invoke_clipboard_callback(terminal: &mut Terminal, contents: &[Content<'_>]) -> WriteReply {
    terminal.host().capture(&ClipboardWrite {
        location: Location::Standard,
        contents,
        name: "",
        granted: false,
        can_remember: false,
    })
}
#[test]
fn clipboard_callback_ignores_clear_and_rejects_unsupported_writes() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    let success = WriteReply::Success { remember: false };
    let unsupported = WriteReply::Unsupported;

    assert_eq!(invoke_clipboard_callback(&mut terminal, &[]), success);
    assert!(terminal.take_clipboard_writes().is_empty());

    let empty = test_clipboard_content(b"text/plain", b"");
    assert_eq!(
        invoke_clipboard_callback(&mut terminal, &[empty]),
        unsupported
    );
    let text = test_clipboard_content(b"text/plain", b"text");
    let image = test_clipboard_content(b"image/png", b"image");
    assert_eq!(
        invoke_clipboard_callback(&mut terminal, &[text, image]),
        unsupported
    );
    assert!(terminal.take_clipboard_writes().is_empty());
}

#[test]
fn clipboard_callback_enforces_decoded_limit() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    let bytes = vec![b'x'; MAX_CLIPBOARD_BYTES + 1];
    let at_limit = test_clipboard_content(b"text/plain", &bytes[..MAX_CLIPBOARD_BYTES]);
    assert_eq!(
        invoke_clipboard_callback(&mut terminal, &[at_limit]),
        WriteReply::Success { remember: false }
    );
    let writes = terminal.take_clipboard_writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].len(), MAX_CLIPBOARD_BYTES);
    assert!(writes[0] == bytes[..MAX_CLIPBOARD_BYTES]);

    let oversized = test_clipboard_content(b"text/plain", &bytes);
    assert_eq!(
        invoke_clipboard_callback(&mut terminal, &[oversized]),
        WriteReply::InvalidData
    );
    assert!(terminal.take_clipboard_writes().is_empty());
}

#[test]
fn osc52_writes_follow_engine_encoded_limit() {
    use base64::Engine as _;

    // The capture contains "c;", padded base64, and a parser-added NUL.
    // This is the largest decoded payload that fits the engine's 8 MiB.
    let max_decoded = (8 * 1024 * 1024 - 3) / 4 * 3;
    assert!(max_decoded <= MAX_CLIPBOARD_BYTES);
    let bytes = vec![b'x'; max_decoded + 1];
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    for terminator in [b"\x07".as_slice(), b"\x1b\\".as_slice()] {
        for len in [max_decoded, max_decoded + 1] {
            terminal.write(b"\x1b]52;c;");
            // Feed PTY-sized chunks without building a huge sequence.
            // Non-final chunks must be divisible by 3 for base64 padding.
            for chunk in bytes[..len].chunks(48 * 1024) {
                let encoded = base64::engine::general_purpose::STANDARD.encode(chunk);
                terminal.write(encoded.as_bytes());
                assert!(terminal.take_clipboard_writes().is_empty());
            }
            terminal.write(terminator);
            let writes = terminal.take_clipboard_writes();
            if len == max_decoded {
                assert_eq!(writes.len(), 1);
                assert_eq!(writes[0].len(), len);
                assert!(writes[0] == bytes[..len]);
            } else {
                assert!(writes.is_empty());
            }
            // Oversize input must not poison the next clipboard write.
            terminal.write(b"\x1b]52;c;b2s=\x07");
            assert_eq!(terminal.take_clipboard_writes(), vec![b"ok".to_vec()]);
        }
    }
}

#[test]
fn engine_completes_osc52_writes_for_bel_and_st_without_queries() {
    let mut terminal = Terminal::new(10, 5, 0).unwrap();
    terminal.write(b"\x1b]52;c;aGVs");
    assert!(terminal.take_clipboard_writes().is_empty());
    terminal.write(b"bG8=\x07");
    assert_eq!(terminal.take_clipboard_writes(), vec![b"hello".to_vec()]);

    terminal.write(b"\x1b]52;c;d29ybGQ=\x1b\\");
    assert_eq!(terminal.take_clipboard_writes(), vec![b"world".to_vec()]);

    terminal.write(b"\x1b]52;c;?\x07");
    assert!(terminal.take_clipboard_writes().is_empty());

    terminal.write(b"\x1b]52;c;\x07");
    assert!(terminal.take_clipboard_writes().is_empty());
}

#[test]
fn row_cell_basic_data_preserves_style() {
    let mut terminal = Terminal::new(8, 3, 100).unwrap();
    terminal.write(b"\x1b[31mA\x1b[0m");

    let mut render_state = RenderState::default();
    render_state.update(&mut terminal);

    let basic = render_state
        .rows()
        .next()
        .unwrap()
        .cells()
        .next()
        .unwrap()
        .basic_data();
    assert_eq!(basic.wide, CellWide::Narrow);
    assert!(basic.has_styling);
    assert_eq!(basic.style.fg_color, Some(CellColor::Palette(1)));
    assert!(!basic.has_hyperlink);
}
