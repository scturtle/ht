use super::panes::{PaneTextPoint, PaneTextRange};

/// The snapshot carries organization and terminal metadata. Only return data
/// required to finish an individual request before the next paint.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ActionResult {
    PaneScrolled {
        pane_id: String,
        offset_from_bottom: Option<usize>,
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
