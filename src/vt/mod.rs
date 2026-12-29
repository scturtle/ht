//! Native qwertty adapter for Herdr's pane terminal and retained renderer.
use qwertty_term_vt::{
    compress::CompressionMode,
    page::Capacity,
    screen::{semantic::Redraw, Scroll},
    stream::{Size, Stream, TerminalHandler},
    terminal::{CellSize, Options, Terminal as Engine, TerminalResize},
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;

mod effects;
mod graphics;
mod grid;
mod input;
mod link_selection;
mod render;

pub use graphics::*;
pub(crate) use grid::ScreenRow;
#[cfg(test)]
pub(crate) use grid::{ScreenTextCell, ScreenTextRow};
pub use input::*;
pub use link_selection::{LinkRegion, LinkTarget};
pub use qwertty_term_vt::{
    color::Rgb as RgbColor, compress::CompressionResult as TerminalCompressionResult,
    page::Wide as CellWide, stream::ColorScheme, terminal::ScreenKey as ActiveScreen,
};
pub use render::*;

#[cfg(test)]
mod image_delivery_tests;
#[cfg(test)]
mod png_forward_tests;
#[cfg(test)]
pub(crate) mod test_allocations;
#[cfg(test)]
mod tests;

/// Terminfo entry the terminal emulates; child processes should see it as TERM.
pub const TERM: &str = "xterm-kitty";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(&'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}

pub use qwertty_term_vt::modes::Mode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalScrollbar {
    pub total: usize,
    pub offset: usize,
    pub len: usize,
}

pub fn default_palette() -> [RgbColor; 256] {
    qwertty_term_vt::color::DEFAULT
}

pub fn unicode_codepoint_width(codepoint: u32) -> u8 {
    if codepoint > 0x10ffff {
        1
    } else {
        qwertty_term_vt::unicode::codepoint_width(codepoint)
    }
}

pub fn unicode_grapheme_width(codepoints: &[u32]) -> (usize, u8) {
    if codepoints.is_empty() {
        return (0, 0);
    }
    let result = qwertty_term_vt::unicode::grapheme_width(codepoints);
    (result.len, result.width)
}

pub struct Terminal {
    stream: OwnedStream,
    scrollback_target: usize,
    kitty_empty_generation: std::cell::Cell<Option<u64>>,
    kitty_fingerprints: RefCell<HashMap<u32, graphics::KittyImageFingerprintEntry>>,
}

// Keep the manual Send guarantee confined to the engine. Any new adapter
// fields still have to satisfy Send on their own.
struct OwnedStream(Box<Stream<TerminalHandler>>);

// SAFETY: In qwertty 0.5.1 the non-Send pointers are internal page, pin
// and arena references. The boxed stream exclusively owns their backing
// allocations, which stay put on transfer. Effects are Send, and neither
// grid references nor raw pins escape the adapter. This is not Sync.
unsafe impl Send for OwnedStream {}

impl Terminal {
    pub fn new(cols: u16, rows: u16, max_scrollback: usize) -> Result<Self, Error> {
        let mut engine = Engine::new(Options {
            cols,
            rows,
            max_scrollback_bytes: Some(max_scrollback),
            ..Default::default()
        })
        .map_err(|_| Error("invalid terminal dimensions"))?;
        engine.flags.shell_redraws_prompt = Redraw::False;
        engine.modes.set_default(Mode::GraphemeCluster, true);
        engine.set_kitty_graphics_size_limit(0);
        let mut handler = TerminalHandler::new(engine);
        handler.set_terminfo_name(TERM.as_bytes());
        handler.set_effects(Box::<effects::Host>::default());
        let mut stream = Box::new(Stream::new(handler));
        stream.set_glyph_protocol(false);
        let generation = stream.terminal().screen().kitty_images.generation;
        Ok(Self {
            stream: OwnedStream(stream),
            kitty_empty_generation: std::cell::Cell::new(Some(generation)),
            scrollback_target: usize::MAX,
            kitty_fingerprints: RefCell::default(),
        })
    }

    fn engine(&self) -> &Engine {
        self.stream.0.terminal()
    }
    fn engine_mut(&mut self) -> &mut Engine {
        self.stream.0.terminal_mut()
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.stream.0.feed(bytes);
        // The host consumes effects synchronously; don't retain the polling queues.
        self.stream.0.handler.discard_pending();
    }

    pub fn compression_activity(&self) -> u64 {
        self.engine().compression_activity()
    }

    pub fn compress_incremental(&mut self) -> TerminalCompressionResult {
        self.engine_mut().compress(CompressionMode::Incremental)
    }

    pub fn set_default_palette(&mut self, palette: &[RgbColor; 256]) {
        let engine = self.engine_mut();
        engine.colors.palette.change_default(*palette);
        engine.flags.dirty.palette = true;
    }

    pub fn default_palette(&self) -> &[RgbColor; 256] {
        &self.engine().colors.palette.original
    }

    pub fn resize(
        &mut self,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> Result<(), Error> {
        // Reflow prunes whole pages too. Restore the target against the
        // resulting page height, even when the resize fails.
        let reflow =
            cols != self.engine().cols() && !matches!(self.scrollback_target, 0 | usize::MAX);
        if reflow {
            self.engine_mut().set_scrollback_max_lines(None);
        }
        let result = self.stream.0.handler.resize(TerminalResize {
            cols,
            rows,
            cell_size_px: Some(CellSize {
                width: cell_width_px.max(1),
                height: cell_height_px.max(1),
            }),
        });
        if reflow {
            self.set_scrollback_limit_lines(self.scrollback_target);
        }
        result.map_err(|_| Error("terminal resize failed"))?;
        self.host().size = (cell_width_px != 0 && cell_height_px != 0).then_some(Size {
            columns: cols,
            rows,
            cell_width: cell_width_px,
            cell_height: cell_height_px,
        });
        Ok(())
    }

    pub fn mode_get(&self, mode: Mode) -> bool {
        self.engine().modes.get(mode)
    }
    pub fn mode_set(&mut self, mode: Mode, value: bool) {
        self.engine_mut().modes.set(mode, value);
    }
    pub fn kitty_keyboard_flags(&self) -> u8 {
        self.engine().screen().kitty_keyboard.current().int()
    }
    pub fn mouse_tracking_enabled(&self) -> bool {
        [
            Mode::MouseEventX10,
            Mode::MouseEventNormal,
            Mode::MouseEventButton,
            Mode::MouseEventAny,
        ]
        .into_iter()
        .any(|mode| self.mode_get(mode))
    }
    pub fn modify_other_keys_enabled(&self) -> bool {
        self.engine().flags.modify_other_keys_2
    }
    pub fn active_screen(&self) -> ActiveScreen {
        self.engine().screens.active_key()
    }
    pub fn total_rows(&self) -> usize {
        self.engine().screen().pages().total_rows()
    }
    pub fn scrollback_rows(&self) -> usize {
        self.total_rows() - usize::from(self.engine().rows())
    }

    /// Set the physical history-row target. Minimum page allocation and
    /// whole-page pruning can retain more rows than requested. Zero-byte storage
    /// is also required by callers that need to disable history completely.
    pub fn set_scrollback_limit_lines(&mut self, lines: usize) {
        // qwertty prunes the entire first page on the first excess row.
        // Reserve up to one page minus one so the requested history survives.
        let limit = match lines {
            0 | usize::MAX => lines,
            _ => {
                let page = Capacity::std();
                let cols = self.engine().cols();
                let rows = page.adjust_cols(cols).unwrap_or(page).rows;
                lines.saturating_add(usize::from(rows.saturating_sub(1)))
            }
        };
        self.engine_mut()
            .set_scrollback_max_lines((limit != usize::MAX).then_some(limit));
        self.scrollback_target = lines;
    }

    pub fn scrollbar(&mut self) -> TerminalScrollbar {
        let bar = self.engine_mut().screen_mut().scrollbar();
        TerminalScrollbar {
            total: bar.total,
            offset: bar.offset,
            len: bar.len,
        }
    }
    pub fn scroll_viewport_bottom(&mut self) {
        self.engine_mut().screen_mut().scroll(Scroll::Active);
    }
    pub fn scroll_viewport_delta(&mut self, delta: isize) {
        self.engine_mut()
            .screen_mut()
            .scroll(Scroll::DeltaRow(delta));
    }
    pub fn scroll_viewport_row(&mut self, row: usize) {
        self.engine_mut().screen_mut().scroll(Scroll::Row(row));
    }
    pub fn cols(&self) -> u16 {
        self.engine().cols()
    }
    pub fn rows(&self) -> u16 {
        self.engine().rows()
    }
    pub fn cursor_y(&self) -> u16 {
        self.engine().screen().cursor().y
    }
    pub fn effective_foreground_color(&self) -> Option<RgbColor> {
        self.engine().colors.foreground.get()
    }
    pub fn effective_cursor_color(&self) -> Option<RgbColor> {
        self.engine().colors.cursor.get()
    }
    pub fn width_px(&self) -> u32 {
        self.engine().width_px
    }
    pub fn height_px(&self) -> u32 {
        self.engine().height_px
    }
}
