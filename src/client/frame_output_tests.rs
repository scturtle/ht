use super::frame_output::*;
use crate::kitty_graphics::{GraphicsOperation, GraphicsOutput};
use std::sync::Arc;

fn output(format: u32) -> GraphicsOutput {
    GraphicsOutput {
        operations: vec![
            GraphicsOperation::Bytes(b"before".to_vec()),
            GraphicsOperation::Upload {
                control: format!("a=t,t=d,f={format},s=1,v=1,i=42,q=2"),
                data: Arc::new(vec![1, 2, 3, 4]),
            },
            GraphicsOperation::Bytes(b"after".to_vec()),
        ],
    }
}

#[test]
fn deferred_inline_output_matches_existing_frame_envelope() {
    let graphics = output(32);
    let encoded = b"\x1b[?2026htext\x1b[?2026l";
    let mut expected = Vec::new();
    write_encoded_frame_with_graphics(
        &mut expected,
        encoded,
        &graphics.clone().into_inline_bytes(),
    )
    .unwrap();
    let mut actual = Vec::new();
    write_composed_frame(&mut actual, encoded, &graphics).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn native_swap_cleanup_and_placements_share_the_frame_sync_envelope() {
    let graphics = GraphicsOutput::from_bytes(
        concat!(
            "\x1b_Ga=d,d=I,i=41,q=2;\x1b\\",
            "\x1b_Ga=p,i=42,p=1,q=2;\x1b\\",
            "\x1b_Ga=p,i=42,p=2,q=2;\x1b\\",
        )
        .as_bytes()
        .to_vec(),
    );
    let mut actual = Vec::new();
    write_composed_frame(&mut actual, b"\x1b[?2026hframe\x1b[?2026l", &graphics).unwrap();
    let text = std::str::from_utf8(&actual).unwrap();
    let sync_begin = text.find("\x1b[?2026h").unwrap();
    let sync_end = text.rfind("\x1b[?2026l").unwrap();
    let deletion = text.find("a=d,d=I,i=41").unwrap();
    let placements = text
        .match_indices("a=p,i=42")
        .map(|(at, _)| at)
        .collect::<Vec<_>>();
    assert!(deletion > sync_begin && deletion < sync_end);
    assert!(placements.len() >= 2);
    assert!(placements
        .iter()
        .all(|placement| *placement > sync_begin && *placement < sync_end));
}

#[test]
fn deferred_output_propagates_write_failure() {
    struct Broken;
    impl std::io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert_eq!(
        write_composed_frame(Broken, b"text", &output(32))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::BrokenPipe
    );
}
