//! Bounded Kitty flag-ring replay, including entries retained after overflow.
fn number(out: &mut Vec<u8>, value: u8) {
    if value >= 10 {
        out.push(b'0' + value / 10);
    }
    out.push(b'0' + value % 10);
}
fn push(out: &mut Vec<u8>, flags: u8) {
    out.extend_from_slice(b"\x1b[>");
    number(out, flags);
    out.push(b'u');
}
pub(super) fn restore(out: &mut Vec<u8>, (index, flags): (u8, [u8; 8])) {
    let current = usize::from(index);
    out.extend_from_slice(b"\x1b[<8u\x1b[=");
    number(out, flags[0]);
    out.extend_from_slice(b";1u");
    let last = if flags[current + 1..].iter().any(|f| *f != 0) {
        flags.len() - 1
    } else {
        current
    };
    for flags in &flags[1..last + 1] {
        push(out, *flags);
    }
    if last > current {
        // A pop would erase live entries above the current index. Wrap through
        // the ring with matching pushes instead, restoring every retained slot.
        for flags in &flags[..current + 1] {
            push(out, *flags);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::CoreTerminal as Terminal;

    fn flags(term: &mut Terminal) -> Vec<u8> {
        term.take_responses();
        term.write(b"\x1b[?u");
        term.take_responses()
    }

    #[test]
    fn paint_and_snapshot_preserve_both_stacks_through_overflow_and_pops() {
        for pushes in [0, 2, 7, 10] {
            for alt in [true, false] {
                let mut source = Terminal::new(40, 10, 0);
                source.write(b"PRIMARY\x1b[=1;1u");
                for n in 0..pushes {
                    source.write(format!("\x1b[>{}u", (n * 3 + 5) % 32).as_bytes());
                }
                source.write(b"\x1b[?1049hALTERNATE\x1b[=7;1u\x1b[>9u\x1b[>17u");
                if !alt {
                    source.write(b"\x1b[?1049l");
                }
                let mut restored = Terminal::restore(&source.snapshot().unwrap(), 0).unwrap();
                let mut fresh = Terminal::new(40, 10, 0);
                let mut dirty = Terminal::new(40, 10, 0);
                dirty.write(b"\x1b[=31;1u\x1b[>15u\x1b[?1049h\x1b[=25;1u\x1b[>30u");
                let paint = source.paint(0);
                fresh.write(&paint);
                dirty.write(&paint);
                let mut check = |change: &[u8]| {
                    source.write(change);
                    let expected = flags(&mut source);
                    for viewer in [&mut restored, &mut fresh, &mut dirty] {
                        viewer.write(change);
                        assert_eq!(viewer.alt_screen(), source.alt_screen());
                        assert_eq!(
                            flags(viewer),
                            expected,
                            "pushes={pushes} alt={alt} change={change:?}"
                        );
                        assert_eq!(viewer.plain_text(), source.plain_text());
                    }
                };
                check(b"");
                check(b"\x1b[?1049l");
                for _ in 0..10 {
                    check(b"\x1b[<u");
                }
                check(b"\x1b[?1049h");
                check(b"\x1b[<u");
                check(b"\x1b[<2u");
            }
        }
    }
}
