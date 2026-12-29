use super::{CoreTerminal, keyboard_replay};
use qwertty_term_vt::{
    formatter::{Content, Format, FormatOpt, Options, Output, TerminalExtra, TerminalFormatter},
    point::Point,
};
use qwertty_term_vt::{
    saved_state::State,
    stream::{Stream, TerminalHandler},
    terminal::ScreenKey,
};

impl CoreTerminal {
    pub fn plain_text(&self) -> String {
        self.engine().format(
            &Options {
                unwrap: true,
                trim: true,
                ..Default::default()
            },
            &TerminalExtra::none(),
        )
    }

    pub fn screen_rows(&self) -> Vec<String> {
        let (cols, rows) = self.size();
        let Some(content) = self.select(
            Point::active(0, 0),
            Point::active(cols - 1, u32::from(rows - 1)),
        ) else {
            return Vec::new();
        };
        let text = self.engine().format_content(
            &Options {
                unwrap: false,
                trim: false,
                ..Default::default()
            },
            &TerminalExtra::none(),
            content,
        );
        let mut out: Vec<String> = text
            .split('\n')
            .take(rows as usize)
            .map(|r| format!("{r:<w$}", w = cols as usize))
            .collect();
        out.resize(rows as usize, " ".repeat(cols as usize));
        out
    }

    fn select(&self, start: Point, end: Point) -> Option<Content> {
        self.selection(start, end, false)
            .ok()
            .map(Content::Selection)
    }

    pub(super) fn format(&self, content: Content, extras: bool) -> Vec<u8> {
        let opts = Options {
            emit: FormatOpt(Format::Vt),
            unwrap: false,
            trim: false,
            ..Default::default()
        };
        let mut formatter = TerminalFormatter::new(self.engine(), &opts);
        formatter.content = content;
        formatter.extra = if extras {
            TerminalExtra {
                palette: false,
                ..TerminalExtra::all()
            }
        } else {
            TerminalExtra::none()
        };
        let mut out = Output::new();
        formatter.format(&mut out);
        out.into_bytes()
    }

    // Format the hidden primary without serializing a checkpoint, copying
    // images or replaying an incomplete (possibly over-limit) parser suffix.
    fn hidden_primary(&self) -> Option<Self> {
        if !self.alt_screen() {
            return None;
        }
        let engine = State::capture_with_graphics(self.engine(), false)
            .restore()
            .ok()?;
        let mut primary = Self::wrap(Stream::new(TerminalHandler::new(engine)));
        primary.write(b"\x1b[?1049l");
        (!primary.alt_screen()).then_some(primary)
    }

    /// Bytes that repaint this terminal on a fresh viewer: up to `history`
    /// scrollback lines (main screen only), then the screen with its modes,
    /// cursor and title.
    pub fn paint(&self, history: usize) -> Vec<u8> {
        let (cols, rows) = self.size();
        let last = (cols.saturating_sub(1), rows.saturating_sub(1) as u32);
        // A soft reset leaves mouse, focus, paste, sync and key modes alone: turn
        // them off too, so a viewer that missed their "off" (a dropped backlog)
        // ends up with exactly the screen's own modes, replayed below.
        let mut out = b"\x1b[!p\x1b[?2026l\x1b[?9l\x1b[?1000l\x1b[?1001l\x1b[?1002l\x1b[?1003l\x1b[?1004l\
\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l\x1b[?2004l\x1b[?1l\x1b[?66l\x1b[?2031l\x1b[?2048l\x1b[=0;1u\
\x1b[?1049l\x1b[?1047l\x1b[?47l\x1b[H\x1b[2J"
            .to_vec();
        if let Some(primary) = self.hidden_primary() {
            out = primary.paint(history);
        }
        let available = self.scrollback_rows() as u32;
        if history > 0 && available > 0 && !self.alt_screen() {
            let from = available.saturating_sub(u32::try_from(history).unwrap_or(u32::MAX));
            if let Some(sel) = self.select(
                Point::history(0, from),
                Point::history(last.0, available - 1),
            ) {
                out.extend(self.format(sel, false));
                // Push those lines up into the viewer's scrollback before painting the screen.
                out.extend(b"\x1b[0m\r\n".iter().chain(&b"\n".repeat(rows as usize)));
                out.extend(b"\x1b[H\x1b[2J");
            }
        }
        let stack = |key| {
            self.engine()
                .screens
                .get(key)
                .map(|s| s.kitty_keyboard.snapshot())
                .unwrap_or_default()
        };
        if self.alt_screen() {
            // The primary paint above leaves the primary screen active. Restore
            // its stack before switching, and the alternate stack after DECSTR.
            keyboard_replay::restore(&mut out, stack(ScreenKey::Primary));
            // The primary screen's pen, margins and charsets must not leak into this one.
            out.extend(b"\x1b[?1049h\x1b[!p");
            keyboard_replay::restore(&mut out, stack(ScreenKey::Alternate));
        } else {
            // Temporary 47 switches restore inactive state without leaving an
            // alternate-screen alias enabled on the final primary-screen paint.
            out.extend_from_slice(b"\x1b[?47h");
            keyboard_replay::restore(&mut out, stack(ScreenKey::Alternate));
            out.extend_from_slice(b"\x1b[?47l");
            keyboard_replay::restore(&mut out, stack(ScreenKey::Primary));
        }
        if let Some(sel) = self.select(Point::active(0, 0), Point::active(last.0, last.1)) {
            let screen = self.format(sel, true);
            // Alternate-screen aliases can disagree with the active screen. Replay
            // only the screen chosen above, not the formatter's independent mode bits.
            // Synchronized output belongs to the old viewer and would freeze a new one.
            out.extend(strip(
                &screen,
                &[b"\x1b[?2026h", b"\x1b[?47h", b"\x1b[?1047h", b"\x1b[?1049h"],
            ));
        }
        let title = self.title();
        if !title.is_empty() {
            out.extend(format!("\x1b]2;{title}\x1b\\").as_bytes());
        }
        out
    }

    /// The active screen and its scrollback with their colors, but no modes,
    /// cursor or title: what a program left, to show above whatever runs next.
    pub fn replay(&self) -> Vec<u8> {
        let mut out = Vec::new();
        // A full-screen program's last frame goes below the primary screen and scrollback it hid.
        if let Some(primary) = self.hidden_primary() {
            out = primary.replay();
            out.extend(b"\x1b[0m\r\n");
        }
        out.extend(self.format(Content::All, false));
        while out.last().is_some_and(|b| b" \r\n".contains(b)) {
            out.pop();
        }
        out
    }
}

fn strip(haystack: &[u8], needles: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if let Some(needle) = needles
            .iter()
            .find(|needle| haystack[i..].starts_with(needle))
        {
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}
