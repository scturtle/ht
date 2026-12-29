//! Resize recovery, scroll viewport and cursor presentation state.
//! Preserve resize replay ordering and keep all terminal accesses under the same lock.

use bytes::Bytes;

use super::read::{vt_detection_text, vt_recent_ansi, vt_visible_text, DEFAULT_DETECTION_ROWS};
use super::{PaneTerminal, ScrollMetrics, TerminalCursorState};
use crate::pane::cursor::DecscusrTracker;

impl PaneTerminal {
    pub fn resize(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> Vec<Bytes> {
        if let Ok(mut core) = self.core.lock() {
            let bar = core.terminal.scrollbar();
            let offset_from_bottom = bar.total.saturating_sub(bar.offset + bar.len);
            let bottom_before_resize = vt_detection_text(&core.terminal)
                .map(|text| !text.trim().is_empty())
                .unwrap_or(false);
            let resize_recovery_probe_lines = usize::from(rows)
                .saturating_mul(8)
                .max(DEFAULT_DETECTION_ROWS);
            let replay_ansi = if core.terminal.active_screen() == crate::vt::ActiveScreen::Primary
                && bottom_before_resize
            {
                vt_recent_ansi(&core.terminal, resize_recovery_probe_lines, true)
                    .ok()
                    .filter(|ansi| !ansi.trim().is_empty())
            } else {
                None
            };

            let _ = core
                .terminal
                .resize(cols, rows, cell_width_px, cell_height_px);
            let terminal_responses = self.drain_pending_pty_responses();

            let bottom_is_blank = vt_detection_text(&core.terminal)
                .map(|text| text.trim().is_empty())
                .unwrap_or(false);
            if bottom_is_blank {
                if let Some(ansi) = replay_ansi.as_deref() {
                    core.terminal.scroll_viewport_bottom();
                    core.terminal.write(ansi.as_bytes());
                }
            }
            vt_set_scroll_offset_from_bottom(&mut core.terminal, offset_from_bottom);
            if offset_from_bottom > 0 {
                let mut remaining = offset_from_bottom.min(resize_recovery_probe_lines);
                while remaining > 0 && vt_visible_text(&mut core).trim().is_empty() {
                    core.terminal.scroll_viewport_delta(1);
                    remaining -= 1;
                }
            }
            terminal_responses
        } else {
            Vec::new()
        }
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
            decscusr_tracker,
            ..
        } = &mut *core;
        render_state.update(terminal);
        cursor_state_from_render_state(render_state, decscusr_tracker)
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
    decscusr_tracker: &DecscusrTracker,
) -> Option<TerminalCursorState> {
    let cursor = render_state.cursor();
    let viewport = cursor.viewport?;
    let shape = if decscusr_tracker.cursor_shape_overridden() {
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
