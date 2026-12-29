//! Exercise the actual pair on either side of the VT byte stream.
use super::{ActiveScreen, CoreTerminal, Terminal};
use qwertty_term_vt::kitty::image::Limits;

#[test]
fn client_replays_core_screens_and_continues_a_split_keyboard_pop() {
    let mut core = CoreTerminal::new(40, 5, 1 << 20);
    core.write(b"main\x1b[>1u\x1b[?1049h\x1b[>3u\x1b[>7uALT\x1b[");
    let mut client = Terminal::new(40, 5, 1 << 20).unwrap();
    client.write(&core.paint(0));
    client.write(&core.continuation().unwrap());
    for change in [b"<u".as_slice(), b"\x1b[?1049l", b"\x1b[<u"] {
        core.write(change);
        client.write(change);
        assert_eq!(client.active_screen(), core.active_screen());
        assert_eq!(client.kitty_keyboard_flags(), core.kitty_keyboard_flags());
        assert_eq!(
            client.read_text_viewport((0, 0), (39, 4), false).unwrap(),
            core.plain_text()
        );
    }
    assert_eq!(client.active_screen(), ActiveScreen::Primary);
    assert_eq!(client.kitty_keyboard_flags(), 0);
}

#[test]
fn only_client_enables_local_image_media_even_after_core_restore() {
    let mut client = Terminal::new(40, 5, 0).unwrap();
    client.enable_kitty_graphics();
    let mut core = CoreTerminal::new(40, 5, 0);
    core.write(b"\x1b[?1049h");
    let mut restored = CoreTerminal::restore(&core.snapshot().unwrap(), 0).unwrap();
    for change in [b"\x1b[?1049h".as_slice(), b"\x1b[?1049l"] {
        client.write(change);
        assert!(client.engine().screen().kitty_images.image_limits.file);
        for screen in [&mut core, &mut restored] {
            screen.write(change);
            assert_eq!(
                screen.engine().screen().kitty_images.image_limits,
                Limits::DIRECT
            );
        }
    }
}
