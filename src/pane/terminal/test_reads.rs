//! Test-only snapshots for comparing visible, live and retained text during replay.
use super::{read::vt_cell_symbol_into, PaneCore, TerminalReadSnapshot};

pub(super) fn vt_visible_text(core: &mut PaneCore) -> String {
    let PaneCore {
        terminal,
        render_state,
        ..
    } = core;
    render_state.update(terminal);
    let mut scratch = String::new();
    let lines: Vec<_> = render_state
        .rows()
        .map(|row| {
            let mut line = String::new();
            for cell in row.cells() {
                vt_cell_symbol_into(cell, &mut scratch);
                line.push_str(&scratch);
            }
            line.truncate(line.trim_end().len());
            line
        })
        .collect();
    lines_to_text(lines)
}

pub(super) fn vt_detection_text_for_cache(
    terminal: &crate::vt::Terminal,
) -> Result<(String, bool), crate::vt::Error> {
    let lines = usize::from(terminal.rows()).max(1);
    let text = vt_recent_text_for_terminal(terminal, lines)?;
    Ok(finish_detection_text(text))
}

pub(super) fn finish_detection_text(text: String) -> (String, bool) {
    let reusable = !text.trim().is_empty();
    (text, reusable)
}

pub(super) fn vt_recent_ansi_snapshot(
    terminal: &crate::vt::Terminal,
    lines: usize,
    unwrap: bool,
) -> Result<TerminalReadSnapshot, crate::vt::Error> {
    let text = vt_recent_ansi_for_terminal(terminal, lines, unwrap)?;
    Ok(finish_recent_snapshot(terminal, text, lines))
}

pub(super) fn finish_recent_snapshot(
    terminal: &crate::vt::Terminal,
    text: String,
    lines: usize,
) -> TerminalReadSnapshot {
    // Recent read limits are measured in rendered rows, including blank or styled rows.
    TerminalReadSnapshot {
        text,
        truncated: terminal.total_rows() > lines,
    }
}

pub(super) fn vt_recent_text_for_terminal(
    terminal: &crate::vt::Terminal,
    lines: usize,
) -> Result<String, crate::vt::Error> {
    let Some((start, end, _)) = vt_recent_read_range(terminal, lines)? else {
        return Ok(String::new());
    };
    let mut rows = Vec::with_capacity(end.saturating_sub(start).saturating_add(1));
    let mut scratch = Vec::new();
    for row in terminal.screen_rows(start..end + 1)? {
        rows.push(vt_screen_row(row, &mut scratch));
    }
    Ok(lines_to_text(rows))
}

fn vt_recent_ansi_for_terminal(
    terminal: &crate::vt::Terminal,
    lines: usize,
    unwrap: bool,
) -> Result<String, crate::vt::Error> {
    let Some((start, end, cols)) = vt_recent_read_range(terminal, lines)? else {
        return Ok(String::new());
    };
    terminal.read_ansi_screen(
        (0, start as u32),
        (cols.saturating_sub(1), end as u32),
        false,
        unwrap,
    )
}

pub(super) fn vt_recent_read_range(
    terminal: &crate::vt::Terminal,
    lines: usize,
) -> Result<Option<(usize, usize, u16)>, crate::vt::Error> {
    let total_rows = terminal.total_rows();
    let cols = terminal.cols();
    if total_rows == 0 || cols == 0 || lines == 0 {
        return Ok(None);
    }

    let physical_end = total_rows.saturating_sub(1);
    if terminal.active_screen() != crate::vt::ActiveScreen::Primary {
        let start = physical_end.saturating_add(1).saturating_sub(lines);
        return Ok(Some((start, physical_end, cols)));
    }

    let rows = usize::from(terminal.rows());
    if rows == 0 {
        return Ok(None);
    }
    let viewport_start = total_rows.saturating_sub(rows);
    let cursor_row = viewport_start
        .saturating_add(usize::from(terminal.cursor_y()))
        .min(total_rows.saturating_sub(1));
    let mut last_content_row = None;
    for (offset, row) in terminal
        .screen_rows_rev(viewport_start..total_rows)?
        .enumerate()
    {
        if !row.is_blank() {
            last_content_row = Some(physical_end - offset);
            break;
        }
    }
    let end = last_content_row
        .map(|row| row.max(cursor_row))
        .unwrap_or_else(|| total_rows.saturating_sub(1));
    let start = end.saturating_add(1).saturating_sub(lines);
    Ok(Some((start, end, cols)))
}

fn vt_screen_row(row: crate::vt::ScreenRow<'_>, scratch: &mut Vec<u32>) -> String {
    let mut line = String::new();
    row.for_each_cell(scratch, |_, wide, graphemes| {
        if wide == crate::vt::CellWide::SpacerTail {
            return;
        }
        if graphemes.is_empty()
            || graphemes.first().copied() == Some(crate::vt::KITTY_UNICODE_PLACEHOLDER)
        {
            line.push(' ');
        } else {
            for &codepoint in graphemes {
                if let Some(ch) = char::from_u32(codepoint) {
                    line.push(ch);
                }
            }
        }
    });
    line.truncate(line.trim_end().len());
    line
}

fn lines_to_text(mut rows: Vec<String>) -> String {
    while rows.last().is_some_and(|row| row.trim().is_empty()) {
        rows.pop();
    }
    let mut text = rows.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}
