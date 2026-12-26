use std::collections::{HashMap, HashSet};

mod actions;
use actions::UiAction;
mod navigator;
mod workspace_navigation;
use workspace_navigation::{PendingWorkspaceHighlight, WorkspaceNavigationTarget};
mod composition;
mod config;
mod context_menu;
mod copy_mode;
mod endpoint_agent_state;
mod notices;
use notices::{NoticeKey, NoticeKind, VisibleNotice};
mod endpoints;
pub(super) use endpoints::*;
mod global_menu;
mod graphics;
mod input;
mod keybind_help;
mod keybindings;
mod link_hover;
pub(super) use link_hover::safe_web_url;
mod local_scroll;
mod mobile;
mod mouse;
mod overlay_input;
mod pane_scroll;
mod render;
mod selection;
mod state;
mod text_editor;
mod word_selection;
use text_editor::TextEditor;
use word_selection::WordSelection;

pub(crate) use state::*;

use crossterm::event::KeyCode;
#[cfg(test)]
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use super::events::{CoreActionError, CoreCommand};
use crate::config::{Config, LiveKeybindConfig, TabBarPositionConfig};
use crate::protocol::{
    FrameData, MousePosition, PaneInput, Snapshot, SnapshotTab, Surface, SurfaceSize,
};
#[cfg(test)]
use crate::raw_input::InputEvent;
use crate::ui::{panel_contrast_fg, Palette};

fn push_pane_event(pane_id: String, event: PaneInput, outcome: &mut InputOutcome) {
    if let Some(CoreCommand::PaneInput {
        pane_id: pending_pane,
        events,
    }) = outcome.last_core_mut()
    {
        if *pending_pane == pane_id {
            events.push(event);
            return;
        }
    }
    outcome.push_core(CoreCommand::PaneInput {
        pane_id,
        events: vec![event],
    });
}

fn contains(rect: Rect, point: (u16, u16)) -> bool {
    rect.width > 0
        && rect.height > 0
        && point.0 >= rect.x
        && point.0 < rect.right()
        && point.1 >= rect.y
        && point.1 < rect.bottom()
}

fn status_icon(
    status: crate::actions::AgentStatus,
    style: crate::config::StatusIndicatorStyle,
) -> &'static str {
    use crate::actions::AgentStatus;
    use crate::config::StatusIndicatorStyle;
    match (style, status) {
        (
            StatusIndicatorStyle::Dots,
            AgentStatus::Working | AgentStatus::Blocked | AgentStatus::Done,
        ) => "●",
        (StatusIndicatorStyle::Dots, AgentStatus::Idle) => "○",
        (StatusIndicatorStyle::Dots, AgentStatus::Unknown) => "·",
        (StatusIndicatorStyle::Symbols, AgentStatus::Blocked) => "✕",
        (StatusIndicatorStyle::Symbols, AgentStatus::Working) => "◐",
        (StatusIndicatorStyle::Symbols, AgentStatus::Done) => "✓",
        (StatusIndicatorStyle::Symbols, AgentStatus::Idle) => "○",
        (StatusIndicatorStyle::Symbols, AgentStatus::Unknown) => "·",
    }
}

fn status_dot(status: crate::actions::AgentStatus) -> &'static str {
    status_icon(status, crate::config::StatusIndicatorStyle::Dots)
}

fn status_priority(status: crate::actions::AgentStatus) -> u8 {
    use crate::actions::AgentStatus;
    match status {
        AgentStatus::Blocked => 4,
        AgentStatus::Done => 3,
        AgentStatus::Working => 2,
        AgentStatus::Idle => 1,
        AgentStatus::Unknown => 0,
    }
}

fn status_text(status: crate::actions::AgentStatus) -> &'static str {
    use crate::actions::AgentStatus;
    match status {
        AgentStatus::Working => "working",
        AgentStatus::Blocked => "blocked",
        AgentStatus::Done => "done",
        AgentStatus::Idle => "idle",
        AgentStatus::Unknown => "unknown",
    }
}

fn status_color(status: crate::actions::AgentStatus, palette: &Palette) -> ratatui::style::Color {
    use crate::actions::AgentStatus;
    match status {
        AgentStatus::Working => palette.yellow,
        AgentStatus::Blocked => palette.red,
        AgentStatus::Done => palette.teal,
        AgentStatus::Idle => palette.green,
        AgentStatus::Unknown => palette.overlay0,
    }
}

/// ShellLayout stacks full-width chrome and pane rows. Chrome has no OSC 8
/// targets, so pane cells keep their link IDs even when cropped or padded.
fn blit_surface(chrome: &Buffer, source: &FrameData, area: Rect, rows: u16) -> FrameData {
    use crate::protocol::CellData;
    let copy_width = source.width.min(area.width);
    let copy_height = source.height.min(area.height);
    let width = usize::from(area.width);
    let mut cells = Vec::with_capacity(width * usize::from(rows));
    for y in 0..rows {
        if (area.y..area.bottom()).contains(&y) {
            let row_end = cells.len() + width;
            if y - area.y < copy_height {
                let start = usize::from(y - area.y) * usize::from(source.width);
                let row = source.cells.get(start..).unwrap_or_default();
                cells.extend_from_slice(&row[..row.len().min(usize::from(copy_width))]);
            }
            cells.resize_with(row_end, || {
                CellData::from_ratatui_cell(&ratatui::buffer::Cell::EMPTY)
            });
        } else {
            let start = usize::from(y - chrome.area.y) * width;
            cells.extend(
                chrome.content[start..start + width]
                    .iter()
                    .map(CellData::from_ratatui_cell),
            );
        }
    }
    let cursor = source.cursor.as_ref().and_then(|cursor| {
        (cursor.x < copy_width && cursor.y < copy_height).then(|| crate::protocol::CursorState {
            x: area.x + cursor.x,
            y: area.y + cursor.y,
            visible: cursor.visible,
            shape: cursor.shape,
        })
    });
    FrameData {
        cells,
        width: area.width,
        height: rows,
        cursor,
        hyperlinks: source.hyperlinks.clone(),
        graphics: Vec::new(),
    }
}

#[cfg(test)]
mod tests;
