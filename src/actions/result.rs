use super::panes::{PaneInfo, PaneTextPoint, PaneTextRange};
use super::tabs::TabInfo;
use super::workspaces::WorkspaceInfo;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ActionResult {
    WorkspaceInfo {
        workspace: WorkspaceInfo,
    },
    WorkspaceCreated {
        // Only creation needs all three records; keep other action results compact.
        workspace: Box<WorkspaceInfo>,
        tab: TabInfo,
        root_pane: PaneInfo,
    },
    TabInfo {
        tab: TabInfo,
    },
    TabCreated {
        tab: TabInfo,
        root_pane: PaneInfo,
    },
    PaneInfo {
        pane: PaneInfo,
    },
    PaneSelection {
        pane_id: String,
        text: String,
    },
    PaneCopyMotion {
        pane_id: String,
        cursor: PaneTextPoint,
        content_revision: u64,
    },
    PaneCopySearch {
        pane_id: String,
        content_revision: u64,
        matches: Vec<PaneTextRange>,
        total: u64,
        current: Option<u32>,
        current_global: Option<u64>,
    },
    Ok {},
}
