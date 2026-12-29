//! Native VT state for ht and herdr-core. The role is fixed at construction:
//! only clients can read image files, and only Core can restore checkpoints.
use qwertty_term_vt::{
    stream::{Effects, Stream, TerminalHandler},
    terminal::{CellSize, Options, Terminal as Engine, TerminalResize},
};
use std::fmt;

mod client;
mod client_effects;
mod core;
mod core_effects;
mod graphics;
mod grid;
mod input;
mod keyboard_replay;
mod link_selection;
mod paint;
mod render;
mod snapshot;

pub use client::{Client, TerminalScrollbar};
pub use core::{Core, Rgb, VERSION};
pub use core_effects::StatusReport;
pub use graphics::*;
pub use grid::ScreenRow;
#[cfg(any(test, feature = "test-support"))]
pub use grid::{ScreenTextCell, ScreenTextRow};
pub use input::*;
pub use link_selection::{LinkRegion, LinkTarget};
pub use qwertty_term_vt::{
    color::Rgb as RgbColor, compress::CompressionResult as TerminalCompressionResult,
    page::Wide as CellWide, stream::ColorScheme, terminal::ScreenKey as ActiveScreen,
};
pub use render::*;

#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod image_delivery_tests;
#[cfg(test)]
mod png_forward_tests;
#[cfg(test)]
mod role_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_allocations;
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

/// ht pane, with local scrollback preferences and image delivery caches.
pub type Terminal = TerminalState<Client>;
/// PTY-side screen. Does not allocate client caches or expose host file access.
pub type CoreTerminal = TerminalState<Core>;

pub struct TerminalState<R> {
    stream: OwnedStream,
    role: R,
}

// Keep the manual Send guarantee confined to the engine. Any new adapter
// fields still have to satisfy Send on their own.
struct OwnedStream(Box<Stream<TerminalHandler>>);

// SAFETY: In qwertty 0.5.1 the non-Send pointers are internal page, pin
// and arena references. The boxed stream exclusively owns their backing
// allocations, which stay put on transfer. Effects are Send, and neither
// grid references nor raw pins escape the adapter. This is not Sync.
unsafe impl Send for OwnedStream {}

impl<R> TerminalState<R> {
    fn new_engine(cols: u16, rows: u16, max_scrollback: usize) -> Result<Engine, Error> {
        let mut engine = Engine::new(Options {
            cols,
            rows,
            max_scrollback_bytes: Some(max_scrollback),
            ..Default::default()
        })
        .map_err(|_| Error("invalid terminal dimensions"))?;
        engine.modes.set_default(Mode::GraphemeCluster, true);
        Ok(engine)
    }

    fn from_stream(
        mut stream: Stream<TerminalHandler>,
        role: R,
        host: impl Effects + Send,
    ) -> Self {
        stream.handler.set_effects(Box::new(host));
        stream.set_glyph_protocol(false);
        Self {
            stream: OwnedStream(Box::new(stream)),
            role,
        }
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

    fn resize_grid(&mut self, cols: u16, rows: u16, width: u32, height: u32) -> Result<(), Error> {
        self.stream
            .0
            .handler
            .resize(TerminalResize {
                cols,
                rows,
                cell_size_px: Some(CellSize { width, height }),
            })
            .map_err(|_| Error("terminal resize failed"))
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
    pub fn size(&self) -> (u16, u16) {
        (self.cols(), self.rows())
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
