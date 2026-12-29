//! PTY-side VT state and checkpointing. Rendering and presentation live in ht.
use effects::Host;
pub use effects::StatusReport;
pub use qwertty_term_input::key::Key;
use qwertty_term_vt::{
    color::Rgb as Color,
    kitty::image,
    modes::{Mode, mode_from_int},
    saved_state::State,
    stream::{Boundaries, Stream, TerminalHandler},
    terminal::{CellSize, Options, ScreenKey, Terminal as Engine, TerminalResize},
};

mod effects;
mod input;
mod keyboard_replay;
mod paint;
#[cfg(test)]
mod tests;

// Keep the existing TERM_PROGRAM compatibility identity for newly spawned programs.
pub const VERSION: &str = "1.3.2-dev";
const IMAGE_LIMIT: usize = 64 * 1024 * 1024;
const CONTINUATION_MAX_BYTES: usize = 64 * 1024;
pub type Rgb = [u8; 3];

pub struct Terminal {
    stream: Box<Stream<TerminalHandler>>,
}

// SAFETY: All page pointers refer to allocations owned by this stream. Moving
// the box doesn't move those allocations. No pins escape; Host is Send, not
// thread-affine, and the terminal is never shared across threads (not Sync).
unsafe impl Send for Terminal {}

impl Terminal {
    pub fn new(cols: u16, rows: u16, scrollback_bytes: usize) -> Self {
        let mut engine = Engine::new(Options {
            cols: cols.max(1),
            rows: rows.max(1),
            max_scrollback_bytes: Some(scrollback_bytes),
            ..Default::default()
        })
        .expect("valid terminal dimensions");
        engine.modes.set_default(Mode::GraphemeCluster, true);
        Self::wrap(Stream::new(TerminalHandler::new(engine)))
    }

    fn wrap(mut stream: Stream<TerminalHandler>) -> Self {
        stream.set_continuation_max_bytes(CONTINUATION_MAX_BYTES);
        stream.set_glyph_protocol(false);
        stream.handler.set_effects(Box::<Host>::default());
        // Only ht may open files or unlink shared memory. Core tracks direct
        // placements for cursor movement; the relay arbitrates image answers.
        let engine = stream.terminal_mut();
        engine.set_kitty_graphics_size_limit(IMAGE_LIMIT);
        engine.set_kitty_graphics_loading_limits(image::Limits::DIRECT);
        for key in [ScreenKey::Primary, ScreenKey::Alternate] {
            if let Some(screen) = engine.screens.get_mut(key) {
                screen.kitty_images.png_decoder = Some(|bytes| image::decode_png_limited(bytes, IMAGE_LIMIT));
            }
        }
        let mut term = Self { stream: Box::new(stream) };
        let engine = term.engine();
        let width = engine.width_px / u32::from(engine.cols());
        let height = engine.height_px / u32::from(engine.rows());
        let cell = if width > 0 && height > 0 { (width, height) } else { term.host().cell };
        let colors = &engine.colors;
        let rgb = |color: Option<Color>, fallback| color.map_or(fallback, |c| [c.r, c.g, c.b]);
        term.set_display(
            Some(rgb(colors.foreground.default, [255; 3])),
            Some(rgb(colors.background.default, [0x28, 0x2c, 0x34])),
            Some(rgb(colors.cursor.default, [255; 3])),
            Some(cell),
        );
        term.host_mut().responses.clear();
        term
    }

    fn engine(&self) -> &Engine {
        self.stream.terminal()
    }
    fn host(&self) -> &Host {
        self.stream.handler.effect_handler().expect("installed host")
    }
    fn host_mut(&mut self) -> &mut Host {
        self.stream.handler.effect_handler_mut().expect("installed host")
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.stream.feed(bytes);
        self.stream.handler.discard_pending();
    }

    pub fn continuation(&self) -> Option<Vec<u8>> {
        self.stream.continuation().ok()
    }

    pub fn write_until_ground(&mut self, bytes: &[u8]) -> Option<usize> {
        let stop = self.stream.feed_until(bytes, Boundaries::GROUND);
        self.stream.handler.discard_pending();
        stop.map(|s| s.consumed)
    }

    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.host_mut().responses)
    }
    pub fn pending_responses(&self) -> usize {
        self.host().responses.len()
    }
    pub fn drop_responses_after(&mut self, keep: usize) {
        self.host_mut().responses.truncate(keep);
    }
    pub fn take_status_reports(&mut self) -> Vec<StatusReport> {
        std::mem::take(&mut self.host_mut().statuses)
    }
    pub fn take_title_changed(&mut self) -> bool {
        std::mem::take(&mut self.host_mut().title_changed)
    }
    pub fn set_xtversion(&mut self, version: &str) {
        self.stream.handler.set_xtversion(version);
    }

    pub fn set_display(&mut self, fg: Option<Rgb>, bg: Option<Rgb>, cursor: Option<Rgb>, cell: Option<(u32, u32)>) {
        let colors = &mut self.stream.terminal_mut().colors;
        let mut changed = false;
        for (slot, value) in [(&mut colors.foreground, fg), (&mut colors.background, bg), (&mut colors.cursor, cursor)]
        {
            if let Some([r, g, b]) = value {
                let new = Color::new(r, g, b);
                changed |= slot.default != Some(new);
                slot.default = Some(new);
            }
        }
        if let Some([r, g, b]) = bg {
            self.host_mut().dark = (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000 < 128;
        }
        if let Some((w, h)) = cell {
            self.host_mut().cell = (w, h);
            self.stream.handler.set_cell_size(w, h);
            let engine = self.stream.terminal_mut();
            engine.width_px = w.saturating_mul(engine.cols().into());
            engine.height_px = h.saturating_mul(engine.rows().into());
        }
        if changed && self.engine().modes.get(Mode::ReportColorScheme) {
            let host = self.host_mut();
            host.responses.extend_from_slice(if host.dark { b"\x1b[?997;1n" } else { b"\x1b[?997;2n" });
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (width, height) = self.host().cell;
        let _ = self.stream.handler.resize(TerminalResize {
            cols: cols.max(1),
            rows: rows.max(1),
            cell_size_px: Some(CellSize { width, height }),
        });
    }
    pub fn size(&self) -> (u16, u16) {
        (self.engine().cols(), self.engine().rows())
    }
    pub fn alt_screen(&self) -> bool {
        self.engine().screens.active_key() == ScreenKey::Alternate
    }
    pub fn dec_mode(&self, mode: u16) -> bool {
        mode_from_int(mode & 0x7fff, false).is_some_and(|m| self.engine().modes.get(m))
    }
    pub fn title(&self) -> String {
        String::from_utf8_lossy(&self.engine().title).into_owned()
    }

    pub fn snapshot(&self) -> Option<Vec<u8>> {
        // Legacy GHOSTSNP v1 has no image records. Do not even clone the
        // pixel buffers when checkpointing or painting a hidden primary.
        let continuation = self.continuation()?;
        let mut state = State::capture_with_graphics(self.engine(), false);
        state.continuation = continuation;
        state.encode().ok()
    }

    pub fn restore(bytes: &[u8], scrollback_bytes: usize) -> Option<Self> {
        let mut stream = State::decode(bytes).ok()?.resume(CONTINUATION_MAX_BYTES).ok()?;
        stream.terminal_mut().set_scrollback_max_bytes(Some(scrollback_bytes));
        Some(Self::wrap(stream))
    }
}
