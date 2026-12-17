//! Typed UI actions for the sole Core runtime, not a public JSON API.
//!
//! Names identify capability gates and diagnostics. The Core wire protocol is
//! implemented independently in client/core/transport.rs.

mod common;
mod panes;
mod result;
mod tabs;
mod workspaces;

pub(crate) use common::*;
pub(crate) use panes::*;
pub(crate) use result::*;
pub(crate) use tabs::*;
pub(crate) use workspaces::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActionRequest {
    pub id: String,
    pub action: Action,
}

macro_rules! actions {
    ($( $variant:ident($params:ty) => $name:literal; )*) => {
        // Direct variants avoid extra boxes on every UI action.
        #[derive(Debug, Clone, PartialEq)]
        #[allow(clippy::large_enum_variant)]
        pub(crate) enum Action {
            $($variant($params),)*
        }

        impl Action {
            pub(crate) fn name(&self) -> &'static str {
                match self {
                    $(Self::$variant(_) => $name,)*
                }
            }

            #[cfg(test)]
            pub(crate) const NAMES: &'static [&'static str] = &[$($name,)*];
        }
    };
}

// Keep these variants exhaustive in the Core adapter's dispatch match.
actions! {
    WorkspaceCreate(WorkspaceCreateParams) => "workspace.create";
    WorkspaceFocus(WorkspaceTarget) => "workspace.focus";
    WorkspaceRename(WorkspaceRenameParams) => "workspace.rename";
    WorkspaceClose(WorkspaceCloseParams) => "workspace.close";
    TabCreate(TabCreateParams) => "tab.create";
    TabFocus(TabTarget) => "tab.focus";
    TabRename(TabRenameParams) => "tab.rename";
    TabMove(TabMoveParams) => "tab.move";
    PaneScroll(PaneScrollParams) => "pane.scroll";
    PaneSelectionRead(PaneSelectionReadParams) => "pane.selection.read";
    PaneCopyEnter(PaneTarget) => "pane.copy_enter";
    PaneCopyExit(PaneCopyExitParams) => "pane.copy_exit";
    PaneCopyMotion(PaneCopyMotionParams) => "pane.copy_motion";
    PaneCopySearch(PaneCopySearchParams) => "pane.copy_search";
    PaneFocus(PaneTarget) => "pane.focus";
    PaneFocusPrevious(()) => "pane.focus_previous";
    PaneRename(PaneRenameParams) => "pane.rename";
    PaneClose(PaneTarget) => "pane.close";
    PaneEditScrollback(PaneTarget) => "pane.edit_scrollback";
}

#[cfg(test)]
mod tests;
