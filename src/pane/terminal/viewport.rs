//! Resize, scroll anchoring and cursor presentation.

use bytes::Bytes;

use super::{PaneTerminal, ScrollMetrics, TerminalCursorState};

impl PaneTerminal {
    pub fn resize(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> Vec<Bytes> {
        let Ok(mut core) = self.core.lock() else {
            return Vec::new();
        };
        let terminal = &mut core.terminal;
        let bar = terminal.scrollbar();
        let offset = bar.total.saturating_sub(bar.offset + bar.len);
        // Native reflow owns the grid. A blank viewport is valid, not a reason
        // to feed formatted history back through a possibly mid-sequence parser.
        if terminal
            .resize(cols, rows, cell_width_px, cell_height_px)
            .is_ok()
        {
            vt_set_scroll_offset_from_bottom(terminal, offset);
        }
        terminal
            .take_responses()
            .into_iter()
            .map(Bytes::from)
            .collect()
    }

    /// Returns whether restoring the row limit actually renumbered history.
    pub fn set_scrollback_limit_lines(&self, lines: usize) -> std::io::Result<bool> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| std::io::Error::other("terminal lock poisoned"))?;
        let before = core.terminal.scrollback_rows();
        core.terminal.set_scrollback_limit_lines(lines);
        Ok(before > lines && core.terminal.scrollback_rows() < before)
    }

    pub fn scroll_up(&self, lines: usize) {
        self.scroll_by(-(lines as isize));
    }

    pub fn scroll_down(&self, lines: usize) {
        self.scroll_by(lines as isize);
    }

    pub fn scroll_by(&self, rows: isize) {
        if let Ok(mut core) = self.core.lock() {
            core.terminal.scroll_viewport_delta(rows);
        }
    }

    pub fn scroll_reset(&self) {
        if let Ok(mut core) = self.core.lock() {
            core.terminal.scroll_viewport_bottom();
        }
    }

    pub fn set_scroll_offset_from_bottom(&self, lines: usize) {
        if let Ok(mut core) = self.core.lock() {
            vt_set_scroll_offset_from_bottom(&mut core.terminal, lines);
        }
    }

    pub fn scroll_metrics(&self) -> Option<ScrollMetrics> {
        #[cfg(test)]
        self.scroll_metrics_reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Ok(mut core) = self.core.lock() else {
            return None;
        };
        let scrollbar = core.terminal.scrollbar();
        Some(ScrollMetrics {
            offset_from_bottom: scrollbar
                .total
                .saturating_sub(scrollbar.offset + scrollbar.len),
            max_offset_from_bottom: scrollbar.total.saturating_sub(scrollbar.len),
            viewport_rows: scrollbar.len,
        })
    }

    pub fn alternate_screen_active(&self) -> bool {
        self.core
            .lock()
            .is_ok_and(|core| core.terminal.active_screen() == crate::vt::ActiveScreen::Alternate)
    }

    #[cfg(test)]
    pub fn cursor_state(&self) -> Option<TerminalCursorState> {
        let mut core = self.core.lock().ok()?;
        let super::PaneCore {
            terminal,
            render_state,
            ..
        } = &mut *core;
        render_state.update(terminal);
        cursor_state_from_render_state(render_state, terminal.cursor_shape_overridden())
    }
}

pub(super) fn decscusr_cursor_shape(style: crate::vt::CursorVisualStyle, blinking: bool) -> u8 {
    match (style, blinking) {
        (crate::vt::CursorVisualStyle::Block, true)
        | (crate::vt::CursorVisualStyle::BlockHollow, true) => 1,
        (crate::vt::CursorVisualStyle::Block, false)
        | (crate::vt::CursorVisualStyle::BlockHollow, false) => 2,
        (crate::vt::CursorVisualStyle::Underline, true) => 3,
        (crate::vt::CursorVisualStyle::Underline, false) => 4,
        (crate::vt::CursorVisualStyle::Bar, true) => 5,
        (crate::vt::CursorVisualStyle::Bar, false) => 6,
    }
}

pub(super) fn cursor_state_from_render_state(
    render_state: &crate::vt::RenderState,
    shape_overridden: bool,
) -> Option<TerminalCursorState> {
    let cursor = render_state.cursor();
    let viewport = cursor.viewport?;
    let shape = if shape_overridden {
        decscusr_cursor_shape(cursor.visual_style, cursor.blinking)
    } else {
        0
    };
    Some(TerminalCursorState {
        x: viewport.x,
        y: viewport.y,
        visible: cursor.visible,
        shape,
    })
}

fn vt_set_scroll_offset_from_bottom(terminal: &mut crate::vt::Terminal, offset_from_bottom: usize) {
    let scrollbar = terminal.scrollbar();
    let max_offset = scrollbar.total.saturating_sub(scrollbar.len);
    let offset_from_bottom = offset_from_bottom.min(max_offset);
    if offset_from_bottom == 0 {
        terminal.scroll_viewport_bottom();
    } else {
        terminal.scroll_viewport_row(max_offset - offset_from_bottom);
    }
}
