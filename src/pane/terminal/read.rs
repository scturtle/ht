//! Locked text capture, selection and copy-mode queries.
//! Pure search/motion algorithms remain in text.rs; bounded scans stay bounded here.

use super::text::{RetainedTextBuffer, TextBuilder};
use super::{
    PaneTerminal, TerminalSearchDirection, TerminalSearchWindow, TerminalTextPoint,
    TerminalWordMotion,
};

impl PaneTerminal {
    pub(crate) fn search_text_window(
        &self,
        query: &str,
        case_sensitive: bool,
        direction: TerminalSearchDirection,
        cursor: TerminalTextPoint,
        previous: Option<(TerminalTextPoint, TerminalTextPoint)>,
        limit: usize,
    ) -> TerminalSearchWindow {
        if query.is_empty() || limit == 0 {
            return TerminalSearchWindow::default();
        }
        let Some((buffer, active_screen)) = self.retained_text_buffer() else {
            return TerminalSearchWindow::default();
        };
        buffer.search_window(
            query,
            case_sensitive,
            active_screen,
            direction,
            cursor,
            previous,
            limit,
        )
    }

    pub(crate) fn horizontal_motion_target(
        &self,
        origin: TerminalTextPoint,
        right: bool,
    ) -> Option<TerminalTextPoint> {
        let core = self.core.lock().ok()?;
        let last_col = core.terminal.cols().checked_sub(1)?;
        let next = if right {
            origin.col.saturating_add(1).min(last_col)
        } else {
            origin.col.saturating_sub(1)
        };
        // A wide glyph's trailing cell is not a cursor stop. At the right
        // margin stay on its leading cell rather than wrapping to the next row.
        let col = if core.terminal.screen_cell_width(next, origin.row).ok()?
            == crate::vt::CellWide::SpacerTail
        {
            if right && next < last_col {
                next + 1
            } else {
                next.saturating_sub(1)
            }
        } else {
            next
        };
        Some(TerminalTextPoint { col, ..origin })
    }

    pub(crate) fn word_motion_target(
        &self,
        row: u32,
        col: u16,
        motion: TerminalWordMotion,
    ) -> Option<TerminalTextPoint> {
        let core = self.core.lock().ok()?;
        let cols = core.terminal.cols();
        let total_rows = core.terminal.total_rows();
        let row = usize::try_from(row).ok()?;
        if row >= total_rows {
            return None;
        }

        let mut window_rows = 64usize;
        loop {
            let (start_row, end_row) = match motion {
                TerminalWordMotion::PreviousStart | TerminalWordMotion::PreviousBigStart => {
                    (row.saturating_sub(window_rows.saturating_sub(1)), row + 1)
                }
                TerminalWordMotion::NextStart
                | TerminalWordMotion::NextEnd
                | TerminalWordMotion::NextBigStart
                | TerminalWordMotion::NextBigEnd => {
                    (row, row.saturating_add(window_rows).min(total_rows))
                }
            };
            let mut starts_in_continuation = false;
            let mut ends_in_continuation = false;
            let mut builder = TextBuilder::words(cols);
            let mut scratch = Vec::new();
            for (y, data) in
                (start_row..end_row).zip(core.terminal.screen_rows(start_row..end_row).ok()?)
            {
                if y == start_row {
                    starts_in_continuation = start_row > 0 && data.wrap_continuation();
                }
                if y + 1 == end_row {
                    ends_in_continuation = end_row < total_rows && data.soft_wrapped();
                }
                capture_row(&mut builder, data, y, &mut scratch)?;
            }
            let buffer = builder.finish();
            let target = buffer.word_motion(u32::try_from(row).ok()?, col, motion);
            let needs_more_history = (motion == TerminalWordMotion::PreviousStart
                || motion == TerminalWordMotion::PreviousBigStart)
                && target
                    .is_some_and(|target| starts_in_continuation && target.row == start_row as u32);
            let needs_more_future = (motion == TerminalWordMotion::NextEnd
                || motion == TerminalWordMotion::NextBigEnd)
                && ends_in_continuation
                && target.is_some_and(|target| buffer.point_is_final_atom(target));
            if target.is_some() && !needs_more_history && !needs_more_future {
                return target;
            }

            let reached_edge = match motion {
                TerminalWordMotion::PreviousStart | TerminalWordMotion::PreviousBigStart => {
                    start_row == 0
                }
                TerminalWordMotion::NextStart
                | TerminalWordMotion::NextEnd
                | TerminalWordMotion::NextBigStart
                | TerminalWordMotion::NextBigEnd => end_row == total_rows,
            };
            if reached_edge {
                return target;
            }
            window_rows = window_rows.saturating_mul(2).min(total_rows);
        }
    }

    /// Retained-buffer coordinates, independent of the user's scroll viewport.
    pub(crate) fn text_dimensions(&self) -> Option<(u16, usize)> {
        let core = self.core.lock().ok()?;
        Some((core.terminal.cols(), core.terminal.total_rows()))
    }

    pub(crate) fn paragraph_motion_target(
        &self,
        row: u32,
        direction: i8,
    ) -> Option<TerminalTextPoint> {
        let core = self.core.lock().ok()?;
        let total_rows = core.terminal.total_rows();
        let current = usize::try_from(row).ok()?;
        if current >= total_rows || direction == 0 {
            return None;
        }
        // Preserve the bounded scan of the existing copy-mode implementation.
        let distance = total_rows.min(1000) - 1;
        let candidate = if direction < 0 {
            let range = current.saturating_sub(distance)..current;
            range
                .clone()
                .rev()
                .zip(core.terminal.screen_rows_rev(range).ok()?)
                .find(|(_, row)| row.is_blank())
        } else {
            let range = current + 1..current.saturating_add(1 + distance).min(total_rows);
            range
                .clone()
                .zip(core.terminal.screen_rows(range).ok()?)
                .find(|(_, row)| row.is_blank())
        }?;
        Some(TerminalTextPoint {
            row: u32::try_from(candidate.0).ok()?,
            col: 0,
        })
    }

    fn retained_text_buffer(&self) -> Option<(RetainedTextBuffer, crate::vt::ActiveScreen)> {
        let core = self.core.lock().ok()?;
        let terminal = &core.terminal;
        let mut builder = TextBuilder::search(terminal.cols());
        let mut scratch = Vec::new();
        for (y, data) in terminal
            .screen_rows(0..terminal.total_rows())
            .ok()?
            .enumerate()
        {
            capture_row(&mut builder, data, y, &mut scratch)?;
        }
        Some((builder.finish(), terminal.active_screen()))
    }

    pub fn extract_selection(&self, selection: &crate::selection::Selection) -> Option<String> {
        let ((start_row, start_col), (end_row, end_col)) = selection.ordered_cells();
        self.core
            .lock()
            .ok()?
            .terminal
            .read_text_screen((start_col, start_row), (end_col, end_row), false)
            .ok()
    }
}

fn capture_row(
    builder: &mut TextBuilder,
    data: crate::vt::ScreenRow<'_>,
    y: usize,
    scratch: &mut Vec<u32>,
) -> Option<()> {
    let row = u32::try_from(y).ok()?;
    data.for_each_cell(scratch, |col, wide, graphemes| {
        builder.cell(TerminalTextPoint { row, col }, wide, graphemes);
    });
    builder.end_row(data.soft_wrapped());
    Some(())
}

pub(super) fn vt_cell_symbol(cell: crate::vt::RenderCell<'_>) -> String {
    let mut text = String::new();
    vt_cell_symbol_into(cell, &mut text);
    text
}

pub(super) fn vt_cell_symbol_into(cell: crate::vt::RenderCell<'_>, text: &mut String) {
    if cell.wide() == crate::vt::CellWide::SpacerTail {
        text.clear();
        return;
    }
    cell.grapheme_text_into(text);
    if text.is_empty()
        || text.chars().next().map(u32::from) == Some(crate::vt::KITTY_UNICODE_PLACEHOLDER)
    {
        text.clear();
        text.push(' ');
    }
}
