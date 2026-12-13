use super::*;
use crate::actions::AgentStatus;
use crate::protocol::{
    SnapshotAgent, SnapshotPane, SnapshotTab, SnapshotWorkspace, SurfacePane, SurfaceRect,
};
use crossterm::event::MouseEvent;
mod no_sidebar;
mod pane_tabs;
mod text_editing;

pub(super) fn snapshot() -> Snapshot {
    Snapshot {
        boot_id: "boot-1".into(),
        revision: 1,
        focused_workspace_id: Some("ws_1".into()),
        focused_tab_id: Some("tab_1".into()),
        focused_pane_id: Some("pane_1".into()),
        workspaces: vec![SnapshotWorkspace {
            workspace_id: "ws_1".into(),
            new_workspace_cwd: "/repo".into(),
            label: "client-shell".into(),
            focused: true,
            agent_status: AgentStatus::Idle,
        }],
        tabs: vec![SnapshotTab {
            tab_id: "tab_1".into(),
            workspace_id: "ws_1".into(),
            label: "1".into(),
            custom_label: false,
            focused: true,
        }],
        panes: vec![SnapshotPane {
            pane_id: "pane_1".into(),
            workspace_id: "ws_1".into(),
            tab_id: "tab_1".into(),
            label: None,
            cwd: Some("/repo".into()),
            foreground_cwd: Some("/repo".into()),
            focused: true,
        }],
        agents: Vec::new(),
    }
}

fn surface() -> Surface {
    let surface_buffer = Buffer::with_lines(["LIVE", "PANE"]);
    Surface {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        surface_revision: 1,
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(
            &surface_buffer,
            Some(crate::protocol::CursorState {
                x: 1,
                y: 1,
                visible: true,
                shape: 2,
            }),
            &[],
        ),
        panes: vec![SurfacePane {
            pane_id: "pane_1".into(),
            content_revision: 0,
            rect: SurfaceRect {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            },
            inner_rect: SurfaceRect {
                x: 0,
                y: 0,
                width: 4,
                height: 2,
            },
            scrollbar_rect: None,
            scroll: None,
            focused: true,
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            alternate_screen_active: false,
            pixel_width: 0,
            pixel_height: 0,
        }],
        graphics: crate::protocol::GraphicsScene::default(),
    }
}

fn endpoint_request(mut actions: Vec<ShellAction>) -> Box<EndpointRequest> {
    assert_eq!(
        actions.len(),
        1,
        "expected one endpoint request: {actions:?}"
    );
    let Some(ShellAction::Endpoint(request)) = actions.pop() else {
        panic!("expected endpoint request");
    };
    request
}

fn state_with_snapshot(snapshot: Snapshot) -> ShellState {
    let mut state = ShellState::new(ShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot));
    state
}

fn close_state(tab_count: usize) -> ShellState {
    let mut projected = snapshot();
    for number in 2..=tab_count {
        let mut tab = projected.tabs[0].clone();
        tab.tab_id = format!("tab_{number}");
        tab.focused = false;
        projected.tabs.push(tab);
    }
    let mut state = state_with_snapshot(projected);
    state.set_surface(surface());
    state.compose(106, 24).unwrap();
    state
}

fn click_close_menu_row(state: &mut ShellState, rect: Rect) -> InputOutcome {
    state.handle_input(vec![InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::empty(),
    })])
}

fn frame_rows(frame: &FrameData) -> Vec<String> {
    frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol.as_str()).collect())
        .collect()
}

/// Absolute cell position of `needle` inside `area`, for style assertions.
fn cell_symbol_position(frame: &FrameData, area: Rect, needle: &str) -> (u16, u16) {
    let rows = frame_rows(frame);
    for y in area.y..area.bottom().min(frame.height) {
        let row = &rows[y as usize];
        let slice = row
            .chars()
            .skip(area.x as usize)
            .take(area.width as usize)
            .collect::<String>();
        if let Some(byte) = slice.find(needle) {
            let column = slice[..byte].chars().count() as u16 + area.x;
            return (column, y);
        }
    }
    let visible = (area.y..area.bottom().min(frame.height))
        .map(|y| {
            rows[y as usize]
                .chars()
                .skip(area.x as usize)
                .take(area.width as usize)
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    panic!("symbol {needle:?} not found in {area:?}: {visible:?}");
}

fn pane_scroll_result(offset_from_bottom: u64) -> crate::actions::ActionResult {
    crate::actions::ActionResult::PaneScrolled {
        pane_id: "pane_1".into(),
        offset_from_bottom: Some(offset_from_bottom.try_into().unwrap()),
    }
}

fn copy_search_result(
    matches: Vec<crate::actions::PaneTextRange>,
    current: Option<u32>,
) -> crate::actions::ActionResult {
    let total = matches.len() as u64;
    crate::actions::ActionResult::PaneCopySearch {
        pane_id: "pane_1".into(),
        content_revision: 0,
        matches,
        total,
        current,
        current_global: current.map(u64::from),
    }
}

mod chrome_context;
mod close_pane;
mod copy;
mod dialogs;
mod endpoint_requests;
mod graphics;
mod input_conformance;
#[path = "input.rs"]
mod input_domain;
mod keybindings_settings;
mod link_hover;
mod local_scroll;
mod menus;
mod mobile;
mod mouse_selection;
mod navigation;
mod navigation_actions;
mod snapshots;
mod startup_overlays;
mod workspace_navigation;
