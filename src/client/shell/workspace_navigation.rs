use super::*;

/// A client-only preview. Snapshot identity prevents Enter from using a reused workspace ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkspaceNavigationTarget {
    pub(super) workspace_id: String,
    boot_id: String,
}

/// Display-only continuity while a direct focus request awaits its authoritative snapshot.
pub(super) struct PendingWorkspaceHighlight {
    pub(super) target: WorkspaceNavigationTarget,
    pub(super) request_id: String,
    expires_at: std::time::Instant,
}

impl WorkspaceNavigationTarget {
    pub(super) fn matches(&self, workspace_id: &str) -> bool {
        self.workspace_id == workspace_id
    }
}

impl ClientShellState {
    pub(crate) fn tick_workspace_highlight(&mut self, now: std::time::Instant) -> bool {
        if self
            .pending_workspace_highlight
            .as_ref()
            .is_some_and(|pending| now >= pending.expires_at)
        {
            self.pending_workspace_highlight = None;
            return true;
        }
        false
    }

    pub(super) fn reconcile_pending_workspace_highlight(&mut self) {
        if self
            .pending_workspace_highlight
            .as_ref()
            .is_some_and(|pending| {
                !self.navigation_target_valid(&pending.target)
                    || self.endpoint.snapshot.as_deref().is_some_and(|snapshot| {
                        snapshot.focused_workspace_id.as_deref()
                            == Some(pending.target.workspace_id.as_str())
                    })
            })
        {
            self.pending_workspace_highlight = None;
        }
    }

    pub(super) fn navigation_target(
        &self,
        workspace_id: &str,
    ) -> Option<WorkspaceNavigationTarget> {
        let endpoint = &self.endpoint;
        let snapshot = endpoint.snapshot.as_deref()?;
        Some(WorkspaceNavigationTarget {
            workspace_id: workspace_id.to_owned(),
            boot_id: snapshot.boot_id.clone(),
        })
    }

    pub(super) fn focused_navigation_target(&self) -> Option<WorkspaceNavigationTarget> {
        let workspace_id = self
            .endpoint
            .snapshot
            .as_deref()?
            .focused_workspace_id
            .as_deref()?;
        self.navigation_target(workspace_id)
    }

    pub(super) fn navigation_target_valid(&self, target: &WorkspaceNavigationTarget) -> bool {
        self.endpoint.status == ClientEndpointStatus::Online
            && self.endpoint.snapshot.as_deref().is_some_and(|s| {
                s.boot_id == target.boot_id
                    && s.workspaces
                        .iter()
                        .any(|w| w.workspace_id == target.workspace_id)
            })
    }

    pub(super) fn workspace_preview_action_blocked(&self) -> bool {
        self.navigate_workspace_id
            .as_ref()
            .is_some_and(|target| !self.navigation_target_valid(target))
    }

    pub(super) fn move_navigate_workspace(&mut self, delta: isize) {
        let mobile = self.mobile_layout_active();
        let Some(snapshot) = self
            .endpoint
            .snapshot
            .as_deref()
            .filter(|_| self.endpoint.status == ClientEndpointStatus::Online)
        else {
            return;
        };
        let workspaces = &snapshot.workspaces;
        if workspaces.is_empty() {
            return;
        }
        let current = self
            .navigate_workspace_id
            .as_ref()
            .filter(|selected| selected.boot_id == snapshot.boot_id)
            .and_then(|selected| {
                workspaces
                    .iter()
                    .position(|workspace| selected.matches(&workspace.workspace_id))
            });
        let next = match current {
            Some(current) if mobile => {
                (current as isize + delta).clamp(0, workspaces.len() as isize - 1) as usize
            }
            Some(current) => {
                (current as isize + delta).rem_euclid(workspaces.len() as isize) as usize
            }
            None if delta < 0 => workspaces.len() - 1,
            None => 0,
        };
        self.navigate_workspace_id = Some(WorkspaceNavigationTarget {
            workspace_id: workspaces[next].workspace_id.clone(),
            boot_id: snapshot.boot_id.clone(),
        });
        self.reveal_mobile_workspace = true;
    }

    pub(super) fn accept_navigate_workspace(&mut self, outcome: &mut ClientShellInput) {
        let Some(target) = self.navigate_workspace_id.clone() else {
            self.mode = self.copy_or_terminal_mode();
            outcome.repaint = true;
            return;
        };
        if !self.navigation_target_valid(&target) {
            self.receive_endpoint_unavailable(
                "Workspace is no longer available; select a connected workspace".into(),
            );
            outcome.repaint = true;
            return;
        }
        let action_index = outcome.actions.len();
        self.push_endpoint_method(
            crate::actions::Action::WorkspaceFocus(crate::actions::WorkspaceTarget {
                workspace_id: target.workspace_id.clone(),
            }),
            outcome,
        );
        // Only retain a highlight if a focus request was actually enqueued.
        if let Some(ClientShellAction::Endpoint { request, .. }) = outcome.actions.get(action_index)
        {
            self.pending_workspace_highlight = Some(PendingWorkspaceHighlight {
                target,
                request_id: request.id.clone(),
                // A later focus can be coalesced with this one before a snapshot is sent.
                expires_at: std::time::Instant::now() + std::time::Duration::from_secs(1),
            });
            self.reconcile_pending_workspace_highlight();
        }
        self.mode = ClientShellMode::Terminal;
        self.navigate_workspace_id = None;
        outcome.repaint = true;
    }
}
