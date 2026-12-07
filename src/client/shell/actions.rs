use super::*;

// The snapshot lists IDs in UI order. One step wraps at either end.
fn adjacent<'a>(
    mut ids: impl DoubleEndedIterator<Item = &'a String> + Clone,
    current: &str,
    previous: bool,
) -> Option<String> {
    let mut before = ids.clone();
    let index = ids.position(|id| id == current)?;
    let target = if previous {
        if index == 0 {
            before.next_back()
        } else {
            before.nth(index - 1)
        }
    } else {
        ids.next().or_else(|| before.next())
    };
    target.cloned()
}

impl ClientShellState {
    pub(super) fn record_binding(
        &mut self,
        action: keybindings::KeybindAction,
        outcome: &mut ClientShellInput,
    ) {
        use keybindings::KeybindAction::*;
        match action {
            Detach => {
                outcome.detach = true;
                return;
            }
            RenameWorkspace | CloseWorkspace if self.workspace_preview_action_blocked() => {
                self.receive_endpoint_unavailable(
                    "Select an available workspace and press Enter before renaming or closing it"
                        .into(),
                );
            }
            OpenNavigator => self.open_navigator_overlay(),
            Help => {
                self.overlay = Some(ClientShellOverlay::Help(ClientHelpOverlay {
                    query: TextEditor::default(),
                    search_focused: false,
                    scroll: 0,
                }));
            }
            ReloadConfig => {
                self.reload_client_config();
                outcome.refresh_host_colors = true;
                self.invalidate_pane_surface();
                outcome.resize = true;
            }
            NewWorkspace => self.push_endpoint_method(
                crate::actions::Action::WorkspaceCreate(crate::actions::WorkspaceCreateParams {
                    source_workspace_id: self.workspace_action_id(),
                    cwd: None,
                    focus: true,
                    label: None,
                    env: Default::default(),
                }),
                outcome,
            ),
            RenameWorkspace => self.open_rename_workspace_overlay(),
            CloseWorkspace => {
                if let Some(id) = self.workspace_action_id() {
                    self.request_workspace_close(id, outcome);
                }
            }
            ClosePane => {
                if let Some(id) = self
                    .endpoint
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.focused_pane_id.clone())
                {
                    self.request_pane_close(id, outcome);
                }
                return;
            }
            RenameTab => self.open_rename_tab_overlay(),
            RenamePane => self.open_rename_pane_overlay(),
            WorkspacePicker => {
                self.pending_workspace_highlight = None;
                self.mobile_switcher_scroll = 0;
                self.reveal_mobile_workspace = false;
                self.mode = ClientShellMode::Navigate;
                self.navigate_workspace_id = self.focused_navigation_target();
            }
            CopyMode => {
                outcome.repaint |= self.enter_copy_mode(outcome);
                return;
            }
            _ => {
                if let Some(method) = self.endpoint_method_for_action(action) {
                    self.push_endpoint_method(method, outcome);
                } else {
                    outcome.actions.push(ClientShellAction::Keybind(action));
                }
                return;
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn request_selection_copy(&mut self, outcome: &mut ClientShellInput, live: bool) {
        let Some(selection) = self.selection.range.as_ref() else {
            return;
        };
        let pane_id = selection.pane_id.clone();
        let content_revision = self
            .pane_surface
            .as_ref()
            .and_then(|surface| surface.panes.iter().find(|pane| pane.pane_id == pane_id))
            .map(|pane| pane.content_revision)
            // Read an explicit selection atomically from the live terminal. Output
            // between the displayed frame and this request must not reject the copy.
            .filter(|_| !live);
        let (anchor, cursor) = selection.ordered_cells();
        self.push_endpoint_method_with_kind(
            crate::actions::Action::PaneSelectionRead(crate::actions::PaneSelectionReadParams {
                pane_id,
                anchor: crate::actions::PaneTextPoint {
                    row: anchor.0,
                    col: anchor.1,
                },
                cursor: crate::actions::PaneTextPoint {
                    row: cursor.0,
                    col: cursor.1,
                },
                content_revision,
            }),
            PendingEndpointKind::SelectionCopy,
            outcome,
        );
    }

    pub(super) fn focus_pane(&mut self, pane_id: String, outcome: &mut ClientShellInput) {
        self.push_endpoint_method(
            crate::actions::Action::PaneFocus(crate::actions::PaneTarget { pane_id }),
            outcome,
        );
    }

    pub(super) fn push_endpoint_method(
        &mut self,
        method: crate::actions::Action,
        outcome: &mut ClientShellInput,
    ) {
        self.push_endpoint_method_with_kind(method, PendingEndpointKind::Generic, outcome);
    }

    pub(super) fn push_endpoint_notice(
        &mut self,
        kind: ClientEndpointNoticeKind,
        code: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> bool {
        let key = ClientEndpointNoticeKey {
            boot_id: self
                .endpoint
                .snapshot
                .as_deref()
                .map(|snapshot| snapshot.boot_id.clone())
                .unwrap_or_else(|| "disconnected".to_owned()),
            kind,
            code: code.into(),
        };
        let body = body.into();
        if matches!(kind, ClientEndpointNoticeKind::Rejected) {
            if self
                .visible_endpoint_notice
                .as_ref()
                .is_some_and(|notice| notice.key == key && notice.body == body)
            {
                return false;
            }
        } else if !self.endpoint_notice_seen.insert(key.clone()) {
            return false;
        }
        let duration_seconds = if kind == ClientEndpointNoticeKind::Rejected {
            3
        } else {
            8
        };
        self.visible_endpoint_notice = Some(ClientVisibleEndpointNotice {
            key,
            title: title.into(),
            body,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(duration_seconds),
        });
        true
    }

    pub(super) fn push_endpoint_method_with_kind(
        &mut self,
        method: crate::actions::Action,
        kind: PendingEndpointKind,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let changes_focus = match &method {
            crate::actions::Action::WorkspaceFocus(_)
            | crate::actions::Action::TabFocus(_)
            | crate::actions::Action::PaneFocus(_)
            | crate::actions::Action::PaneFocusPrevious(()) => true,
            crate::actions::Action::WorkspaceCreate(params) => params.focus,
            crate::actions::Action::TabCreate(params) => params.focus,
            _ => false,
        };
        if changes_focus {
            outcome.repaint |= self.pending_workspace_highlight.take().is_some();
        }
        let Some(snapshot) = self.endpoint.snapshot.as_deref() else {
            outcome.repaint |= self.receive_endpoint_unavailable("Local is not ready".into());
            return false;
        };
        let method_name = method.name().to_owned();
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);
        let request_id = format!("client-shell:{request_id}");
        self.pending_requests.insert(
            request_id.clone(),
            PendingEndpointRequest {
                boot_id: snapshot.boot_id.clone(),
                method_name,
                kind,
            },
        );
        outcome.actions.push(ClientShellAction::Endpoint {
            boot_id: snapshot.boot_id.clone(),
            request: Box::new(crate::actions::ActionRequest {
                id: request_id,
                action: method,
            }),
        });
        true
    }

    pub(crate) fn receive_endpoint_error(&mut self, message: String) -> bool {
        let (code, title) = if message.starts_with("Paste rejected") {
            ("paste_rejected", "Paste rejected")
        } else {
            ("input_rejected", "Input rejected")
        };
        self.push_endpoint_notice(ClientEndpointNoticeKind::Rejected, code, title, message)
    }

    pub(crate) fn receive_endpoint_unavailable(&mut self, message: String) -> bool {
        self.push_endpoint_notice(
            ClientEndpointNoticeKind::Unavailable,
            message.clone(),
            "Endpoint unavailable",
            message,
        )
    }

    pub(crate) fn cancel_endpoint_request(&mut self, request_id: &str) -> bool {
        let Some(pending) = self.pending_requests.get(request_id) else {
            return false;
        };
        let boot_id = pending.boot_id.clone();
        let (repaint, actions) = self.handle_endpoint_result(
            &boot_id,
            request_id,
            Err(CoreActionError {
                code: Some("endpoint_cancelled".into()),
                message: "This server action was interrupted. Check its state before retrying."
                    .into(),
            }),
        );
        debug_assert!(
            actions.is_empty(),
            "cancellation must not start another action"
        );
        repaint
    }

    pub(crate) fn handle_endpoint_result(
        &mut self,
        boot_id: &str,
        request_id: &str,
        result: Result<crate::actions::ActionResult, CoreActionError>,
    ) -> (bool, Vec<ClientShellAction>) {
        let Some(pending) = self.pending_requests.remove(request_id) else {
            return (false, Vec::new());
        };
        if pending.boot_id != boot_id
            || self
                .endpoint
                .snapshot
                .as_deref()
                .is_none_or(|snapshot| snapshot.boot_id != boot_id)
        {
            return (false, Vec::new());
        }
        if result.is_ok() {
            let timeout_key = ClientEndpointNoticeKey {
                boot_id: boot_id.to_owned(),
                kind: ClientEndpointNoticeKind::Timeout,
                code: pending.method_name.clone(),
            };
            self.endpoint_notice_seen.remove(&timeout_key);
        }
        if let Err(error) = &result {
            if self
                .pending_workspace_highlight
                .as_ref()
                .is_some_and(|pending| pending.request_id == request_id)
            {
                self.pending_workspace_highlight = None;
            }
            let code = error.code.as_deref().unwrap_or("invalid_response");
            if !matches!(
                code,
                "confirmation_required" | "stale_content" | "stale_target"
            ) {
                let (kind, notice_code, title, body) = match code {
                    "endpoint_timeout" => (
                        ClientEndpointNoticeKind::Timeout,
                        pending.method_name.clone(),
                        "Server timed out",
                        format!("This server did not respond to {}.", pending.method_name),
                    ),
                    "endpoint_cancelled" => (
                        ClientEndpointNoticeKind::Unavailable,
                        "cancelled".to_owned(),
                        "Action interrupted",
                        error.message.clone(),
                    ),
                    "server_unavailable" => (
                        ClientEndpointNoticeKind::Unavailable,
                        "server".to_owned(),
                        "Server unavailable",
                        error.message.clone(),
                    ),
                    _ => (
                        ClientEndpointNoticeKind::Rejected,
                        format!("{}:{code}", pending.method_name),
                        "Action rejected",
                        error.message.clone(),
                    ),
                };
                self.push_endpoint_notice(kind, notice_code, title, body);
            }
        }
        match pending.kind {
            PendingEndpointKind::Generic => {}
            PendingEndpointKind::PaneScroll { pane_id, serial } => {
                let mut outcome = ClientShellInput::default();
                let repaint = self.complete_pane_scroll(pane_id, serial, result, &mut outcome);
                return (repaint, outcome.actions);
            }
            PendingEndpointKind::SelectionCopy => {
                return match result {
                    Ok(crate::actions::ActionResult::PaneSelection { text, .. })
                        if !text.is_empty() =>
                    {
                        (
                            false,
                            vec![ClientShellAction::ClipboardWrite(text.into_bytes())],
                        )
                    }
                    Ok(crate::actions::ActionResult::PaneSelection { .. }) => (false, Vec::new()),
                    Ok(_) => {
                        self.set_endpoint_error("endpoint returned an unexpected selection result");
                        (true, Vec::new())
                    }
                    Err(_) => (true, Vec::new()),
                };
            }
            PendingEndpointKind::WordSelection {
                pane_id,
                absolute_row,
                generation,
            } => {
                return self.complete_word_selection_row(pane_id, absolute_row, generation, result);
            }
            PendingEndpointKind::CopyMotion {
                pane_id,
                origin,
                session_generation,
            } => {
                let mut outcome = ClientShellInput::default();
                let (repaint, continue_queue) = match result {
                    Ok(crate::actions::ActionResult::PaneCopyMotion {
                        pane_id: returned_pane_id,
                        cursor,
                        content_revision,
                    }) if returned_pane_id == pane_id => (
                        self.apply_copy_motion_target(
                            &pane_id,
                            origin,
                            cursor,
                            content_revision,
                            &mut outcome,
                        ),
                        true,
                    ),
                    Ok(crate::actions::ActionResult::PaneCopyMotion { .. }) => (false, false),
                    Ok(_) => {
                        self.set_endpoint_error(
                            "endpoint returned an unexpected copy-motion result",
                        );
                        (true, false)
                    }
                    Err(_) => (true, false),
                };
                self.complete_copy_operation(session_generation, continue_queue, &mut outcome);
                return (repaint || outcome.repaint, outcome.actions);
            }
            PendingEndpointKind::CopySearch {
                pane_id,
                origin,
                query,
                direction,
                repeat,
                generation,
                session_generation,
            } => {
                let mut outcome = ClientShellInput::default();
                let (repaint, continue_queue) = match result {
                    Ok(crate::actions::ActionResult::PaneCopySearch {
                        pane_id: returned_pane_id,
                        content_revision,
                        matches,
                        total,
                        current,
                        current_global,
                    }) if returned_pane_id == pane_id => {
                        let repaint = self.apply_copy_search_result(
                            &pane_id,
                            origin,
                            query,
                            direction,
                            repeat,
                            generation,
                            ClientCopySearchResult {
                                content_revision,
                                matches,
                                total,
                                current: current.and_then(|index| usize::try_from(index).ok()),
                                current_global,
                            },
                            &mut outcome,
                        );
                        if !repaint {
                            self.cancel_deferred_copy_after_search(generation);
                        }
                        (repaint, repaint)
                    }
                    Ok(crate::actions::ActionResult::PaneCopySearch { .. }) => {
                        self.cancel_deferred_copy_after_search(generation);
                        (false, false)
                    }
                    Ok(_) => {
                        self.cancel_deferred_copy_after_search(generation);
                        self.set_endpoint_error(
                            "endpoint returned an unexpected copy-search result",
                        );
                        (true, false)
                    }
                    Err(_) => {
                        self.cancel_deferred_copy_after_search(generation);
                        (true, false)
                    }
                };
                self.complete_copy_operation(session_generation, continue_queue, &mut outcome);
                return (repaint || outcome.repaint, outcome.actions);
            }
        }
        let repaint = result.is_err();
        (repaint, Vec::new())
    }

    pub(super) fn endpoint_method_for_action(
        &mut self,
        action: keybindings::KeybindAction,
    ) -> Option<crate::actions::Action> {
        use crate::actions::{Action, PaneTarget, TabCreateParams, TabMoveParams, TabTarget};
        use keybindings::KeybindAction;

        let snapshot = self.endpoint.snapshot.as_deref()?;
        if action == KeybindAction::NewTab {
            return Some(Action::TabCreate(TabCreateParams {
                workspace_id: snapshot.focused_workspace_id.clone(),
                cwd: None,
                focus: true,
                label: None,
                env: Default::default(),
            }));
        }
        let workspace = snapshot.focused_workspace_id.as_deref()?;
        let mut tabs = snapshot
            .tabs
            .iter()
            .filter(|t| t.workspace_id == workspace)
            .map(|t| &t.tab_id);
        let panes = snapshot
            .panes
            .iter()
            .filter(|p| p.workspace_id == workspace)
            .map(|p| &p.pane_id);
        let focused_tab = snapshot.focused_tab_id.as_deref();
        match action {
            KeybindAction::SwitchTab(index) => Some(Action::TabFocus(TabTarget {
                tab_id: tabs.nth(index)?.clone(),
            })),
            KeybindAction::PreviousTab | KeybindAction::NextTab => {
                Some(Action::TabFocus(TabTarget {
                    tab_id: adjacent(tabs, focused_tab?, action == KeybindAction::PreviousTab)?,
                }))
            }
            KeybindAction::PreviousPaneInBar | KeybindAction::NextPaneInBar => {
                Some(Action::PaneFocus(PaneTarget {
                    pane_id: adjacent(
                        panes,
                        snapshot.focused_pane_id.as_deref()?,
                        action == KeybindAction::PreviousPaneInBar,
                    )?,
                }))
            }
            KeybindAction::MoveTabPrevious | KeybindAction::MoveTabNext => {
                let len = tabs.clone().count();
                if len <= 1 {
                    return None;
                }
                let focused_tab = focused_tab?;
                let source = tabs.position(|id| id == focused_tab)?;
                let insert_index = if action == KeybindAction::MoveTabNext {
                    if source + 1 >= len {
                        0
                    } else {
                        source + 2
                    }
                } else if source == 0 {
                    len
                } else {
                    source - 1
                };
                Some(Action::TabMove(TabMoveParams {
                    tab_id: focused_tab.to_owned(),
                    insert_index,
                }))
            }
            KeybindAction::EditScrollback => Some(Action::PaneEditScrollback(PaneTarget {
                pane_id: snapshot.focused_pane_id.clone()?,
            })),
            KeybindAction::LastPane => snapshot
                .focused_pane_id
                .as_ref()
                .map(|_| Action::PaneFocusPrevious(())),
            _ => None,
        }
    }
}
