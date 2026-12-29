//! PTY-side host configuration. Only direct images affect this screen;
//! producer files and shared memory belong to the viewer.
use super::{CoreTerminal, RgbColor as Color, StatusReport, core_effects::Host};
use qwertty_term_vt::{
    modes::{Mode, mode_from_int},
    stream::{Stream, TerminalHandler},
    terminal::ScreenKey,
};

// Keep the existing TERM_PROGRAM compatibility identity for newly spawned programs.
pub const VERSION: &str = "1.3.2-dev";
pub(super) const CONTINUATION_MAX_BYTES: usize = 64 * 1024;
pub type Rgb = [u8; 3];

/// Core has no client presentation state.
pub struct Core;

impl CoreTerminal {
    pub fn new(cols: u16, rows: u16, scrollback_bytes: usize) -> Self {
        let engine = Self::new_engine(cols.max(1), rows.max(1), scrollback_bytes)
            .expect("valid terminal dimensions");
        Self::wrap(Stream::new(TerminalHandler::new(engine)))
    }

    pub(super) fn wrap(mut stream: Stream<TerminalHandler>) -> Self {
        stream.set_continuation_max_bytes(CONTINUATION_MAX_BYTES);
        let mut term = Self::from_stream(stream, Core, Host::default());
        term.enable_direct_graphics();
        let engine = term.engine();
        let width = engine.width_px / u32::from(engine.cols());
        let height = engine.height_px / u32::from(engine.rows());
        let cell = if width > 0 && height > 0 {
            (width, height)
        } else {
            term.host().cell
        };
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

    pub(super) fn host(&self) -> &Host {
        self.stream
            .0
            .handler
            .effect_handler()
            .expect("installed host")
    }
    fn host_mut(&mut self) -> &mut Host {
        self.stream
            .0
            .handler
            .effect_handler_mut()
            .expect("installed host")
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
        self.stream.0.handler.set_xtversion(version);
    }

    pub fn set_display(
        &mut self,
        fg: Option<Rgb>,
        bg: Option<Rgb>,
        cursor: Option<Rgb>,
        cell: Option<(u32, u32)>,
    ) {
        let colors = &mut self.engine_mut().colors;
        let mut changed = false;
        for (slot, value) in [
            (&mut colors.foreground, fg),
            (&mut colors.background, bg),
            (&mut colors.cursor, cursor),
        ] {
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
            self.stream.0.handler.set_cell_size(w, h);
            let engine = self.engine_mut();
            engine.width_px = w.saturating_mul(engine.cols().into());
            engine.height_px = h.saturating_mul(engine.rows().into());
        }
        if changed && self.mode_get(Mode::ReportColorScheme) {
            let host = self.host_mut();
            host.responses.extend_from_slice(if host.dark {
                b"\x1b[?997;1n"
            } else {
                b"\x1b[?997;2n"
            });
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (width, height) = self.host().cell;
        let _ = self.resize_grid(cols.max(1), rows.max(1), width, height);
    }
    pub fn alt_screen(&self) -> bool {
        self.active_screen() == ScreenKey::Alternate
    }
    pub fn dec_mode(&self, mode: u16) -> bool {
        mode_from_int(mode & 0x7fff, false).is_some_and(|m| self.mode_get(m))
    }
    pub fn title(&self) -> String {
        String::from_utf8_lossy(&self.engine().title).into_owned()
    }
}
