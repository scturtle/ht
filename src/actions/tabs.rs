use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabCreateParams {
    pub workspace_id: Option<String>,
    pub cwd: Option<String>,
    pub focus: bool,
    pub label: Option<String>,
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabRenameParams {
    pub tab_id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabMoveParams {
    pub tab_id: String,
    /// Zero-based gap in the visible tab order, before removing the source.
    pub insert_index: usize,
}
