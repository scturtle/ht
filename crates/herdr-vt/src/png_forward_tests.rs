use super::*;
use base64::Engine as _;
use std::sync::Arc;

fn fixture() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 32, 16);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[42; 32 * 16 * 4])
            .unwrap();
    }
    bytes
}

fn upload(png: &[u8], budget: usize) -> Terminal {
    let mut terminal = Terminal::new(20, 10, 0).unwrap();
    terminal.enable_kitty_graphics();
    terminal.engine_mut().set_kitty_graphics_size_limit(budget);
    terminal.resize(20, 10, 8, 16).unwrap();
    terminal.write(
        format!(
            "\x1b_Ga=T,f=100,i=7,c=4,r=1,q=2;{}\x1b\\",
            base64::engine::general_purpose::STANDARD.encode(png)
        )
        .as_bytes(),
    );
    terminal
}

#[test]
fn quiet_png_is_decoded_once_and_shared_without_reencoding() {
    let png = fixture();
    let before = PNG_DECODE_CALLS.get();
    let terminal = upload(&png, 4096);
    let storage = &terminal.engine().screen().kitty_images;
    let image = storage.image_by_id(7).unwrap();
    assert_eq!(image.render_data().unwrap(), &[42; 32 * 16 * 4]);
    assert_eq!(storage.total_bytes, png.len() + 32 * 16 * 4);
    let placements = terminal.kitty_image_placements().unwrap();
    assert_eq!(placements.len(), 1);
    let placement = &placements[0];
    assert_eq!(placement.format, KittyImageFormat::Png);
    assert_eq!(placement.data_len, png.len());
    let data = placement.data.as_ref().unwrap();
    assert_eq!(**data, png);
    assert!(Arc::ptr_eq(data, image.delivery_data().unwrap().1));
    let metadata = terminal
        .kitty_image_placements_with_data_filter(|_| false)
        .unwrap();
    assert!(metadata[0].data.is_none());
    assert_eq!(metadata[0].data_fingerprint, placement.data_fingerprint);
    assert_eq!(PNG_DECODE_CALLS.get(), before + 1);
}

#[test]
fn png_missing_end_chunk_is_not_forwarded() {
    let png = fixture();
    let terminal = upload(&png[..png.len() - 12], 4096);
    assert!(terminal.kitty_image_placements().unwrap().is_empty());
}

#[test]
fn png_cache_never_overrides_the_pixel_budget() {
    let png = fixture();
    let size = 32 * 16 * 4;
    let terminal = upload(&png, size);
    let placement = terminal.kitty_image_placements().unwrap().pop().unwrap();
    assert_eq!(placement.format, KittyImageFormat::Rgba);
    assert_eq!(placement.data_len, size);
    assert_eq!(terminal.engine().screen().kitty_images.total_bytes, size);
    let too_small = upload(&png, size - 1);
    assert!(too_small.kitty_image_placements().unwrap().is_empty());
}

#[test]
fn updating_root_pixels_releases_png_and_preserves_queued_uploads() {
    let png = fixture();
    let mut terminal = upload(&png, 4096);
    let original = terminal.kitty_image_placements().unwrap().pop().unwrap();
    let pixels = Arc::clone(
        terminal
            .engine()
            .screen()
            .kitty_images
            .image_by_id(7)
            .unwrap()
            .shared_render_data()
            .unwrap(),
    );
    terminal.write(b"\x1b_Ga=f,i=7,r=1,f=24,s=1,v=1,q=2;AAD/\x1b\\");
    let edited = terminal.kitty_image_placements().unwrap().pop().unwrap();
    assert_eq!(edited.format, KittyImageFormat::Rgba);
    assert_ne!(original.data_fingerprint, edited.data_fingerprint);
    assert_eq!(&edited.data.unwrap()[..4], &[0, 0, 255, 255]);
    assert_eq!(
        terminal.engine().screen().kitty_images.total_bytes,
        32 * 16 * 4
    );
    assert_eq!(pixels[..4], [42; 4]);
    assert_eq!(*original.data.unwrap(), png);
}
