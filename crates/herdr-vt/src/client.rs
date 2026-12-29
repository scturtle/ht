//! Local pane preferences, reflow and retained image delivery.
use super::{Error, RgbColor, TERM, Terminal, client_effects::Host, graphics};
use qwertty_term_vt::{
    page::Capacity,
    screen::{Scroll, semantic::Redraw},
    stream::{Size, Stream, TerminalHandler},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalScrollbar {
    pub total: usize,
    pub offset: usize,
    pub len: usize,
}

pub struct Client {
    scrollback_target: usize,
    pub(super) kitty_empty_generation: Cell<Option<u64>>,
    pub(super) kitty_fingerprints: RefCell<HashMap<u32, graphics::KittyImageFingerprintEntry>>,
}

impl Terminal {
    pub fn new(cols: u16, rows: u16, max_scrollback: usize) -> Result<Self, Error> {
        let mut engine = Self::new_engine(cols, rows, max_scrollback)?;
        engine.flags.shell_redraws_prompt = Redraw::False;
        engine.set_kitty_graphics_size_limit(0);
        let role = Client {
            scrollback_target: usize::MAX,
            kitty_empty_generation: Cell::new(Some(engine.screen().kitty_images.generation)),
            kitty_fingerprints: RefCell::default(),
        };
        let mut handler = TerminalHandler::new(engine);
        handler.set_terminfo_name(TERM.as_bytes());
        Ok(Self::from_stream(
            Stream::new(handler),
            role,
            Host::default(),
        ))
    }

    pub fn cursor_shape_overridden(&self) -> bool {
        !self.engine().cursor.is_default
    }

    /// Host refreshes change defaults without touching application overrides
    /// or feeding synthetic OSC into a potentially unfinished PTY sequence.
    pub fn set_default_colors(
        &mut self,
        foreground: Option<RgbColor>,
        background: Option<RgbColor>,
        palette: &[RgbColor; 256],
    ) {
        let engine = self.engine_mut();
        engine.colors.foreground.default = foreground;
        engine.colors.background.default = background;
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
            cols != self.engine().cols() && !matches!(self.role.scrollback_target, 0 | usize::MAX);
        if reflow {
            self.engine_mut().set_scrollback_max_lines(None);
        }
        let result = self.resize_grid(cols, rows, cell_width_px.max(1), cell_height_px.max(1));
        if reflow {
            self.set_scrollback_limit_lines(self.role.scrollback_target);
        }
        result?;
        self.host().size = (cell_width_px != 0 && cell_height_px != 0).then_some(Size {
            columns: cols,
            rows,
            cell_width: cell_width_px,
            cell_height: cell_height_px,
        });
        Ok(())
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
        self.role.scrollback_target = lines;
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
}
