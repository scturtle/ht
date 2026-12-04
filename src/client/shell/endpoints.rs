use super::*;

/// This client's sole accepted UI snapshot and its Core connection metadata.
/// Pane surfaces are paired separately by boot ID and projection revision.
#[derive(Debug)]
pub(crate) struct ClientShellEndpoint {
    pub(crate) label: String,
    pub(crate) status: ClientEndpointStatus,
    pub(crate) snapshot: Option<Box<ClientShellSnapshot>>,
    pub(super) agent_presentation: super::endpoint_agent_state::EndpointAgentPresentation,
}
impl ClientShellState {
    pub(crate) fn set_endpoint_status(&mut self, status: ClientEndpointStatus) {
        if status != ClientEndpointStatus::Online {
            self.pending_workspace_highlight = None;
        }
        self.endpoint.status = status;
    }
    #[cfg(test)]
    pub(crate) fn mark_endpoint_disconnected(&mut self) {
        self.set_endpoint_status(ClientEndpointStatus::Reconnecting);
        let pending = self.pending_requests.keys().cloned().collect::<Vec<_>>();
        for request in pending {
            self.cancel_endpoint_request(&request);
        }
        self.pane_scroll_in_flight.clear();
        self.pane_scroll_queued.clear();
    }
    pub(crate) fn endpoint_status(&self) -> ClientEndpointStatus {
        self.endpoint.status
    }

    pub(crate) fn endpoint_is_online(&self) -> bool {
        self.endpoint.status == ClientEndpointStatus::Online && self.endpoint.snapshot.is_some()
    }
    pub(crate) fn endpoint_label(&self) -> &str {
        &self.endpoint.label
    }
    /// Admit and project a snapshot. Returns whether the accepted scope changed
    /// and needs a full host redraw.
    pub(crate) fn set_snapshot(&mut self, mut snapshot: Box<ClientShellSnapshot>) -> bool {
        if self
            .endpoint
            .snapshot
            .as_deref()
            .is_some_and(|s| s.boot_id == snapshot.boot_id && s.revision > snapshot.revision)
        {
            return false;
        }
        if self.endpoint.status != ClientEndpointStatus::Online {
            self.set_endpoint_status(ClientEndpointStatus::Online);
        }
        let epoch_changed = self
            .endpoint
            .snapshot
            .as_ref()
            .is_none_or(|old| old.boot_id != snapshot.boot_id);
        if self
            .endpoint
            .snapshot
            .as_deref()
            .is_some_and(|s| s.boot_id != snapshot.boot_id)
        {
            self.retire_endpoint_notifications();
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
        epoch_changed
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
pub(super) fn endpoint_status_presentation(
    status: ClientEndpointStatus,
    palette: &Palette,
) -> (&'static str, &'static str, ratatui::style::Color) {
    match status {
        ClientEndpointStatus::Connecting => ("◐", "connecting", palette.yellow),
        ClientEndpointStatus::Online => ("●", "online", palette.green),
        #[cfg(test)]
        ClientEndpointStatus::Reconnecting => ("◐", "reconnecting", palette.yellow),
    }
}
pub(super) fn local_endpoint() -> ClientShellEndpoint {
    ClientShellEndpoint {
        label: "Local".into(),
        status: ClientEndpointStatus::Connecting,
        snapshot: None,
        agent_presentation: Default::default(),
    }
}
