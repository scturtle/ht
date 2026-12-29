use super::*;
use base64::Engine as _;

fn terminal() -> Terminal {
    let mut terminal = Terminal::new(20, 10, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.resize(20, 10, 8, 16).unwrap();
    terminal
}

#[test]
fn decoded_upload_remains_bytes_backed() {
    let mut terminal = terminal();
    let bytes = [17u8; 16];
    terminal.write(
        format!(
            "\x1b_Ga=T,f=32,s=2,v=2,i=7,q=2;{}\x1b\\",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
        .as_bytes(),
    );
    let metadata = terminal
        .kitty_image_placements_with_data_filter(|descriptor| {
            assert_eq!(descriptor.data_len, bytes.len());
            false
        })
        .unwrap();
    assert_eq!(metadata.len(), 1);
    assert!(metadata[0].data.is_none());
    let placements = terminal.kitty_image_placements().unwrap();
    let payload = placements[0].data.as_ref().unwrap();
    let engine = terminal
        .engine()
        .screen()
        .kitty_images
        .image_by_id(7)
        .unwrap();
    assert!(std::sync::Arc::ptr_eq(
        payload,
        engine.shared_render_data().unwrap()
    ));
    assert_eq!(payload.as_slice(), bytes);
    assert_eq!(placements[0].data_fingerprint, metadata[0].data_fingerprint);
}

#[test]
fn regular_file_placement_survives_alternate_screen_replacement() {
    use std::io::Write;
    let source = std::env::temp_dir().join(format!("herdr-kitty-alt-{}", std::process::id()));
    let mut terminal = terminal();
    terminal.write(b"\x1b[?1049h\x1b[2J\x1b[H");
    for value in [17u8, 99] {
        let bytes = [value; 16];
        let mut file = std::fs::File::create_new(&source).unwrap();
        file.write_all(&bytes).unwrap();
        drop(file);
        terminal.write(
            format!(
                "\x1b[H\x1b_Ga=T,t=f,f=32,s=2,v=2,i=77,p=1,c=2,r=1,C=1,q=2;{}\x1b\\",
                base64::engine::general_purpose::STANDARD
                    .encode(source.as_os_str().as_encoded_bytes())
            )
            .as_bytes(),
        );
        std::fs::remove_file(&source).unwrap();
        let placements = terminal.kitty_image_placements().unwrap();
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].data.as_ref().unwrap().as_slice(), bytes);
        assert_eq!(placements[0].render.viewport_row, 0);
        assert_eq!(placements[0].render.grid_rows, 1);
        assert_eq!(placements[0].render.grid_cols, 2);
    }
}
