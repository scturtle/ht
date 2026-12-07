use super::*;

impl ClientContextMenuOverlay {
    pub(super) fn items(&self) -> Vec<ClientContextMenuItem> {
        use ClientContextMenuAction as Action;

        let item = |label, action| ClientContextMenuItem { label, action };
        match &self.target {
            ClientContextMenuTarget::Workspace { .. } => {
                vec![item("Rename", Action::Rename), item("Close", Action::Close)]
            }
            ClientContextMenuTarget::Tab { close_pane_id, .. } => {
                let mut items = vec![
                    item("New tab", Action::NewTab),
                    item("Rename", Action::Rename),
                ];
                if close_pane_id.is_some() {
                    items.push(item("Close pane", Action::ClosePane));
                }
                items
            }
            ClientContextMenuTarget::Pane {
                has_manual_label, ..
            } => {
                let mut items = vec![item("Rename pane", Action::RenamePane)];
                if *has_manual_label {
                    items.push(item("Clear pane name", Action::ClearPaneName));
                }
                items.push(item("Close pane", Action::ClosePane));
                items.push(item("Rename tab", Action::RenameTab));
                items
            }
        }
    }
}

impl ClientShellState {
    pub(super) fn open_workspace_context_menu(&mut self, workspace_id: String, x: u16, y: u16) {
        if self
            .endpoint
            .snapshot
            .as_ref()
            .and_then(|s| s.workspace(&workspace_id))
            .is_some()
        {
            self.open_context_menu(ClientContextMenuTarget::Workspace { workspace_id }, x, y);
        }
    }

    pub(super) fn open_tab_context_menu(&mut self, tab_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.endpoint.snapshot.as_ref() else {
            return;
        };
        let Some(tab) = snapshot.tab(&tab_id) else {
            return;
        };
        let mut panes = snapshot.panes.iter().filter(|pane| pane.tab_id == tab_id);
        let close_pane_id = match (panes.next(), panes.next()) {
            (Some(pane), None) => Some(pane.pane_id.clone()),
            _ => None,
        };
        self.open_context_menu(
            ClientContextMenuTarget::Tab {
                tab_id,
                workspace_id: tab.workspace_id.clone(),
                close_pane_id,
            },
            x,
            y,
        );
    }

    pub(super) fn open_tab_pane_context_menu(&mut self, pane_id: String, x: u16, y: u16) {
        let Some(pane) = self
            .endpoint
            .snapshot
            .as_ref()
            .and_then(|s| s.pane(&pane_id))
        else {
            return;
        };
        self.open_context_menu(
            ClientContextMenuTarget::Pane {
                pane_id,
                tab_id: pane.tab_id.clone(),
                has_manual_label: pane.label.is_some(),
            },
            x,
            y,
        );
    }

    fn open_context_menu(&mut self, target: ClientContextMenuTarget, x: u16, y: u16) {
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target,
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn move_context_menu_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        let item_count = menu.items().len();
        if item_count == 0 {
            return;
        }
        menu.highlighted = (menu.highlighted as isize + delta)
            .clamp(0, item_count.saturating_sub(1) as isize) as usize;
    }

    pub(super) fn activate_context_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.take() else {
            return;
        };
        use crate::actions::{Action, PaneRenameParams, TabCreateParams, TabTarget};
        use ClientContextMenuAction as Item;
        use ClientContextMenuTarget::*;

        outcome.repaint = true;
        let Some(action) = menu.items().get(index).map(|item| item.action) else {
            return;
        };
        let snapshot = self.endpoint.snapshot.as_deref();
        match (action, menu.target) {
            (Item::Rename, Workspace { workspace_id }) => {
                self.overlay = snapshot
                    .and_then(|s| s.workspace(&workspace_id))
                    .map(ClientShellOverlay::rename_workspace);
            }
            (Item::Close, Workspace { workspace_id }) => {
                self.request_workspace_close(workspace_id, outcome)
            }
            (
                Item::ClosePane,
                Tab {
                    close_pane_id: Some(pane_id),
                    ..
                }
                | Pane { pane_id, .. },
            ) => self.request_pane_close(pane_id, outcome),
            (
                Item::NewTab,
                Tab {
                    tab_id,
                    workspace_id,
                    ..
                },
            ) => {
                self.push_endpoint_method(Action::TabFocus(TabTarget { tab_id }), outcome);
                self.push_endpoint_method(
                    Action::TabCreate(TabCreateParams {
                        workspace_id: Some(workspace_id),
                        cwd: None,
                        focus: true,
                        label: None,
                        env: Default::default(),
                    }),
                    outcome,
                );
            }
            (Item::Rename, Tab { tab_id, .. }) => self.focus_and_rename_tab(tab_id, outcome),
            (
                Item::RenameTab,
                Pane {
                    pane_id, tab_id, ..
                },
            ) if snapshot.is_some_and(|s| {
                s.panes
                    .iter()
                    .any(|p| p.pane_id == pane_id && p.tab_id == tab_id)
            }) =>
            {
                self.focus_and_rename_tab(tab_id, outcome);
            }
            (Item::RenamePane, Pane { pane_id, .. }) => {
                let label = snapshot
                    .and_then(|s| s.pane(&pane_id))
                    .and_then(|p| p.label.as_deref());
                self.overlay = Some(ClientShellOverlay::rename_pane(pane_id, label));
            }
            (Item::ClearPaneName, Pane { pane_id, .. }) => {
                self.push_endpoint_method(
                    Action::PaneRename(PaneRenameParams {
                        pane_id,
                        label: None,
                    }),
                    outcome,
                );
            }
            _ => {}
        }
    }

    fn focus_and_rename_tab(&mut self, tab_id: String, outcome: &mut ClientShellInput) {
        self.overlay = self
            .endpoint
            .snapshot
            .as_ref()
            .and_then(|s| s.tab(&tab_id))
            .map(ClientShellOverlay::rename_tab);
        self.push_endpoint_method(
            crate::actions::Action::TabFocus(crate::actions::TabTarget { tab_id }),
            outcome,
        );
    }
}
