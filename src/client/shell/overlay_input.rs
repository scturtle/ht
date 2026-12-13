use super::*;

impl ClientShellOverlay {
    pub(super) fn rename_workspace(w: &crate::protocol::ClientShellWorkspace) -> Self {
        Self::Rename(ClientRenameOverlay {
            title: "rename workspace",
            input: TextEditor::new(&w.label, false),
            target: ClientRenameTarget::Workspace {
                workspace_id: w.workspace_id.clone(),
            },
        })
    }

    pub(super) fn rename_tab(tab: &ClientShellTab) -> Self {
        Self::Rename(ClientRenameOverlay {
            title: "rename tab",
            input: TextEditor::new(&tab.label, false),
            target: ClientRenameTarget::Tab {
                tab_id: tab.tab_id.clone(),
                auto_name: !tab.custom_label,
                original_name: tab.label.clone(),
            },
        })
    }

    pub(super) fn rename_pane(pane_id: String, label: Option<&str>) -> Self {
        Self::Rename(ClientRenameOverlay {
            title: "rename pane",
            input: TextEditor::new(label.unwrap_or_default(), label.is_none()),
            target: ClientRenameTarget::Pane { pane_id },
        })
    }
}

impl ClientHelpOverlay {
    fn scroll_by(&mut self, delta: isize, max: usize) {
        self.scroll = self.scroll.saturating_add_signed(delta).min(max);
    }

    pub(super) fn reset_search(&mut self) {
        self.search_focused = false;
        self.query.clear();
        self.scroll = 0;
    }
}

impl ClientShellState {
    pub(super) fn open_navigator_overlay(&mut self) {
        let mut navigator = ClientNavigatorOverlay::default();
        let rows = super::navigator::navigator_rows(&self.endpoint);
        navigator.selected = rows
            .iter()
            .find(|row| row.current)
            .map(|row| row.target.clone());
        self.overlay = Some(ClientShellOverlay::Navigator(navigator));
    }

    pub(super) fn move_navigator_selection(&mut self, delta: isize) {
        let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() else {
            return;
        };
        let rows = super::navigator::navigator_rows(&self.endpoint);
        if rows.is_empty() {
            navigator.selected = None;
            return;
        }
        let selected = super::navigator::navigator_selected_index(&rows, navigator).unwrap_or(0);
        // Count pane stops, not the workspace headings between them.
        let steps = delta.unsigned_abs();
        let next = if delta < 0 {
            rows[..selected]
                .iter()
                .rev()
                .filter(|row| row.is_pane())
                .take(steps)
                .last()
        } else {
            rows[selected + 1..]
                .iter()
                .filter(|row| row.is_pane())
                .take(steps)
                .last()
        };
        navigator.selected = next
            .or_else(|| rows.get(selected).filter(|row| row.is_pane()))
            .map(|row| row.target.clone());
    }

    pub(super) fn scroll_navigator_to(&mut self, scroll: usize, viewport_rows: usize) {
        let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() else {
            return;
        };
        let rows = super::navigator::navigator_rows(&self.endpoint);
        let viewport_rows = viewport_rows.max(1);
        navigator.scroll = scroll.min(rows.len().saturating_sub(viewport_rows));
        let selected = super::navigator::navigator_selected_index(&rows, navigator).unwrap_or(0);
        // Keep the selection in the dragged viewport so rendering does not snap back to it.
        let visible = &rows[navigator.scroll..rows.len().min(navigator.scroll + viewport_rows)];
        let offset = selected.saturating_sub(navigator.scroll);
        navigator.selected = visible
            .iter()
            .enumerate()
            .filter(|(_, row)| row.is_pane())
            .min_by_key(|(index, _)| index.abs_diff(offset))
            .map(|(_, row)| row)
            .or_else(|| visible.first())
            .map(|row| row.target.clone());
    }

    fn move_navigator_workspace(&mut self, forward: bool) {
        let Some(ClientShellOverlay::Navigator(navigator)) = self.overlay.as_mut() else {
            return;
        };
        let rows = super::navigator::navigator_rows(&self.endpoint);
        let Some(selected) = super::navigator::navigator_selected_index(&rows, navigator) else {
            return;
        };
        let section = rows[..=selected]
            .iter()
            .rposition(|row| !row.is_pane())
            .unwrap_or(selected);
        let mut destinations = rows.windows(2).enumerate().filter(|(index, pair)| {
            matches!(pair[0].target, ClientNavigatorTarget::Workspace { .. })
                && pair[1].is_pane()
                && if forward {
                    *index > section
                } else {
                    *index < section
                }
        });
        let destination = if forward {
            destinations.next()
        } else {
            destinations.next_back()
        };
        if let Some((_, pair)) = destination {
            navigator.selected = Some(pair[1].target.clone());
        }
    }

    pub(super) fn accept_navigator_selection(&mut self, outcome: &mut ClientShellInput) {
        let target = self.overlay.as_ref().and_then(|overlay| match overlay {
            ClientShellOverlay::Navigator(navigator) => {
                let rows = super::navigator::navigator_rows(&self.endpoint);
                super::navigator::selected_navigator_target(&rows, navigator)
            }
            _ => None,
        });
        let Some(target) = target else {
            return;
        };
        let method = match target {
            ClientNavigatorTarget::Workspace { workspace_id } => {
                crate::actions::Action::WorkspaceFocus(crate::actions::WorkspaceTarget {
                    workspace_id,
                })
            }
            ClientNavigatorTarget::Pane { pane_id } => {
                crate::actions::Action::PaneFocus(crate::actions::PaneTarget { pane_id })
            }
        };
        self.push_endpoint_method(method, outcome);
        self.overlay = None;
        outcome.repaint = true;
    }

    pub(super) fn workspace_action_id(&self) -> Option<String> {
        self.navigate_workspace_id
            .as_ref()
            .filter(|target| self.navigation_target_valid(target))
            .map(|target| target.workspace_id.clone())
            .or_else(|| {
                self.endpoint
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.focused_workspace_id.clone())
            })
    }

    pub(super) fn open_rename_workspace_overlay(&mut self) {
        if let Some(workspace) = self
            .endpoint
            .snapshot
            .as_ref()
            .and_then(|s| s.workspace(&self.workspace_action_id()?))
        {
            self.overlay = Some(ClientShellOverlay::rename_workspace(workspace));
        }
    }

    pub(super) fn open_rename_tab_overlay(&mut self) {
        if let Some(tab) = self
            .endpoint
            .snapshot
            .as_ref()
            .and_then(|s| s.tab(s.focused_tab_id.as_deref()?))
        {
            self.overlay = Some(ClientShellOverlay::rename_tab(tab));
        }
    }

    pub(super) fn open_rename_pane_overlay(&mut self) {
        if let Some(pane) = self
            .endpoint
            .snapshot
            .as_ref()
            .and_then(|s| s.pane(s.focused_pane_id.as_deref()?))
        {
            self.overlay = Some(ClientShellOverlay::rename_pane(
                pane.pane_id.clone(),
                pane.label.as_deref(),
            ));
        }
    }

    pub(super) fn insert_overlay_text(&mut self, text: &str) -> bool {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::Rename(rename)) => {
                rename.input.insert(text);
                true
            }
            Some(ClientShellOverlay::Help(help)) if help.search_focused => {
                if help.query.insert(text) {
                    help.scroll = 0;
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn route_overlay_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        use crate::config::terminal_key_matches_combo;
        use crossterm::event::KeyModifiers;
        use ClientShellOverlay::*;
        use KeyCode::*;

        let Some(overlay) = self.overlay.as_mut() else {
            return;
        };
        let (code, mods) = crate::config::normalize_key_combo((key.code, key.modifiers));
        match overlay {
            GlobalMenu(menu) => match key.code {
                Esc => self.overlay = None,
                Up | Char('k') => self.move_global_menu_selection(-1),
                Down | Char('j') => self.move_global_menu_selection(1),
                Enter => {
                    let index = menu.highlighted;
                    self.activate_global_menu_item(index, outcome);
                    return;
                }
                _ => return,
            },
            ContextMenu(menu) => match key.code {
                Esc => self.overlay = None,
                Up => self.move_context_menu_selection(-1),
                Down => self.move_context_menu_selection(1),
                Enter => {
                    let index = menu.highlighted;
                    self.activate_context_menu_item(index, outcome);
                    return;
                }
                _ => return,
            },
            Navigator(nav) => match code {
                Esc => self.overlay = None,
                Enter => {
                    self.accept_navigator_selection(outcome);
                    return;
                }
                Left | Right if mods.is_empty() => self.move_navigator_workspace(code == Right),
                Home if mods.is_empty() => {
                    nav.selected = None;
                    nav.scroll = 0;
                }
                End | Char('G') if mods.is_empty() => {
                    let rows = super::navigator::navigator_rows(&self.endpoint);
                    nav.selected = rows
                        .iter()
                        .rfind(|row| row.is_pane())
                        .or_else(|| rows.last())
                        .map(|row| row.target.clone());
                }
                Down | Char('j') if mods.is_empty() => self.move_navigator_selection(1),
                Up | Char('k') if mods.is_empty() => self.move_navigator_selection(-1),
                _ if terminal_key_matches_combo(key, (Char('j'), KeyModifiers::SHIFT)) => {
                    self.move_navigator_workspace(true)
                }
                _ if terminal_key_matches_combo(key, (Char('k'), KeyModifiers::SHIFT)) => {
                    self.move_navigator_workspace(false)
                }
                _ => return,
            },
            Help(help) => {
                let editing = help.search_focused;
                if editing {
                    if let Some(changed) = help.query.handle_key(key) {
                        if changed {
                            help.scroll = 0;
                        }
                        outcome.repaint = true;
                        return;
                    }
                }
                let max = self.hits.help_max_scroll;
                match code {
                    Esc if editing => help.reset_search(),
                    Enter | Esc => self.overlay = None,
                    Home if !editing => help.scroll = 0,
                    End if !editing => help.scroll = max,
                    Up => help.scroll_by(-1, max),
                    Down => help.scroll_by(1, max),
                    PageUp => help.scroll_by(-8, max),
                    PageDown => help.scroll_by(8, max),
                    Char('j') if !editing => help.scroll_by(1, max),
                    Char('k') if !editing => help.scroll_by(-1, max),
                    Char('n') if editing && mods == KeyModifiers::CONTROL => help.scroll_by(1, max),
                    Char('p') if editing && mods == KeyModifiers::CONTROL => {
                        help.scroll_by(-1, max)
                    }
                    _ if !editing && key.text_char() == Some('/') => {
                        help.search_focused = true;
                        help.scroll = 0;
                    }
                    _ if !editing && key.text_char() == Some('?') => self.overlay = None,
                    _ => {}
                }
            }
            Rename(rename) => match key.code {
                Enter => {
                    self.save_rename_overlay(outcome);
                    return;
                }
                Esc => self.overlay = None,
                _ if key.generated_text.as_deref().is_none_or(str::is_empty)
                    && ((key.code == Char('c') && key.modifiers == KeyModifiers::CONTROL)
                        || (key.code == Backspace
                            && key.modifiers.contains(KeyModifiers::SUPER))) =>
                {
                    rename.input.clear();
                }
                _ => {
                    outcome.repaint |= rename.input.handle_key(key).is_some();
                    return;
                }
            },
        }
        outcome.repaint = true;
    }

    pub(super) fn save_rename_overlay(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::Rename(rename)) = self.overlay.take() else {
            return;
        };
        let trimmed = rename.input.trim();
        let method = match rename.target {
            ClientRenameTarget::Workspace { workspace_id } => (!trimmed.is_empty()).then(|| {
                crate::actions::Action::WorkspaceRename(crate::actions::WorkspaceRenameParams {
                    workspace_id,
                    label: trimmed.to_owned(),
                })
            }),
            ClientRenameTarget::Tab {
                tab_id,
                auto_name,
                original_name,
            } => (!(trimmed.is_empty() || auto_name && trimmed == original_name)).then(|| {
                crate::actions::Action::TabRename(crate::actions::TabRenameParams {
                    tab_id,
                    label: trimmed.to_owned(),
                })
            }),
            ClientRenameTarget::Pane { pane_id } => Some(crate::actions::Action::PaneRename(
                crate::actions::PaneRenameParams {
                    pane_id,
                    label: Some(trimmed.to_owned()),
                },
            )),
        };
        if let Some(method) = method {
            self.push_endpoint_method(method, outcome);
        }
        outcome.repaint = true;
    }

    pub(super) fn request_workspace_close(
        &mut self,
        workspace_id: String,
        outcome: &mut ClientShellInput,
    ) {
        self.push_endpoint_method(
            crate::actions::Action::WorkspaceClose(crate::actions::WorkspaceCloseParams {
                workspace_id,
            }),
            outcome,
        );
    }

    pub(super) fn request_pane_close(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        self.push_endpoint_method(
            crate::actions::Action::PaneClose(crate::actions::PaneTarget { pane_id }),
            outcome,
        );
    }
}
