use super::*;

/// The accepted snapshot and its client-local agent presentation state.
#[derive(Debug, Default)]
pub(crate) struct ClientShellEndpoint {
    pub(crate) snapshot: Option<Box<ClientShellSnapshot>>,
    pub(super) agent_presentation: super::endpoint_agent_state::EndpointAgentPresentation,
}

impl ClientShellSnapshot {
    pub(super) fn workspace(&self, id: &str) -> Option<&crate::protocol::ClientShellWorkspace> {
        self.workspaces.iter().find(|w| w.workspace_id == id)
    }
    pub(super) fn tab(&self, id: &str) -> Option<&ClientShellTab> {
        self.tabs.iter().find(|t| t.tab_id == id)
    }
    pub(super) fn pane(&self, id: &str) -> Option<&crate::protocol::ClientShellPane> {
        self.panes.iter().find(|p| p.pane_id == id)
    }
}

impl ClientShellState {
    pub(crate) fn has_snapshot(&self) -> bool {
        self.endpoint.snapshot.is_some()
    }

    /// Admit and project a snapshot. Returns whether the accepted scope changed
    /// and needs a full host redraw.
    pub(crate) fn set_snapshot(&mut self, mut snapshot: Box<ClientShellSnapshot>) -> bool {
        let new_scope = match self.endpoint.snapshot.as_deref() {
            None => true,
            Some(old) if old.boot_id != snapshot.boot_id => {
                self.reset_endpoint_projection();
                true
            }
            Some(old) if old.revision > snapshot.revision => return false,
            Some(_) => false,
        };
        if new_scope {
            self.graphics.set_scope(&snapshot.boot_id);
        }
        self.endpoint
            .agent_presentation
            .project_snapshot(&mut snapshot);
        if let Some(surface) = self.pane_surface.as_ref() {
            self.endpoint.agent_presentation.acknowledge_surface(
                &mut snapshot,
                surface,
                self.outer_focused,
            );
        }
        self.apply_snapshot(snapshot);
        new_scope
    }

    pub(crate) fn acknowledge_active_surface_agents(&mut self, surface: &PaneSurfaceFrame) -> bool {
        let Some(snapshot) = self.endpoint.snapshot.as_deref_mut() else {
            return false;
        };
        self.endpoint
            .agent_presentation
            .acknowledge_surface(snapshot, surface, self.outer_focused)
    }
}
