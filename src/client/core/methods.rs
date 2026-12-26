//! Typed UI action support and dispatch for the Core adapter.
use super::{input, model::invalid, session::Session, transport::DATA, CoreCommand, CoreEvent};
use crate::{
    actions,
    client::events::{CoreActionError, CoreActionResponse},
    layout::PaneId,
};
use serde_json::{json, Value};
use std::io;

impl Session {
    pub(super) fn cwd_for_workspace(&self, workspace: &str) -> Option<String> {
        let id = self.model.workspace_layout(workspace)?.focused();
        let record = self.model.records.get(&id)?;
        super::metadata::current_cwd(&record.facts).map(str::to_owned)
    }
    pub(super) fn run_tab_program(
        &mut self,
        cwd: Option<String>,
        mut env: std::collections::HashMap<String, String>,
        editor_argv: Option<&[String]>,
    ) -> io::Result<Value> {
        env.entry("TERM".into())
            .or_insert_with(|| crate::pane::PANE_TERM.into());
        env.insert("COLORTERM".into(), "truecolor".into());
        // Shell tabs get Core recovery. An editor is a one-shot program and
        // must not restart as a shell with a missing scrollback file.
        let argv = editor_argv.unwrap_or(&self.shell);
        self.core.request(
            "terminal.run",
            json!({"argv":argv,"cwd":cwd,"env":env,"no_parent":true,"keep":editor_argv.is_none(),
            "size":{"cols":self.size.cols.max(4),"rows":self.size.rows.max(2)},"display":{}}),
        )
    }
    pub(super) fn target(&self, address: &str) -> io::Result<PaneId> {
        self.model
            .id(address)
            .ok_or_else(|| invalid("Core pane not found"))
    }
    fn target_view(&self, address: &str) -> io::Result<(PaneId, &super::view::View)> {
        let id = self.target(address)?;
        let view = self
            .views
            .get(&id)
            .ok_or_else(|| invalid("Core view missing"))?;
        Ok((id, view))
    }

    fn execute(&mut self, method: actions::Action) -> io::Result<actions::ActionResult> {
        use actions::{Action as M, ActionResult as R};
        match method {
            M::WorkspaceCreate(p) => self.create_app_workspace(p),
            M::WorkspaceFocus(p) => {
                self.model.focus_workspace(&p.workspace_id)?;
                Ok(R::Ok {})
            }
            M::WorkspaceRename(p) => self.rename_app_workspace(p),
            M::WorkspaceClose(p) => self.close_app_workspace(p),
            M::TabCreate(p) => self.create_app_tab(p),
            M::TabFocus(p) => {
                self.model.focus_tab(&p.tab_id)?;
                Ok(R::Ok {})
            }
            M::TabRename(p) => self.rename_app_tab(p),
            M::TabMove(p) => self.move_app_tab(p),
            M::PaneFocus(p) => {
                let id = self.target(&p.pane_id)?;
                self.model.focus(id)?;
                Ok(R::Ok {})
            }
            M::PaneFocusPrevious(()) => {
                self.model.focus_previous()?;
                Ok(R::Ok {})
            }
            M::PaneRename(p) => self.rename_pane(p),
            M::PaneEditScrollback(p) => self.create_app_scrollback_tab(p),
            M::PaneClose(p) => {
                let id = self.target(&p.pane_id)?;
                let current = super::app_layout::close_terminal(&mut self.core, &p.pane_id)?;
                self.model.remove(id);
                super::app_layout::cleanup(&mut self.core, current, &self.model.ended);
                Ok(R::Ok {})
            }
            M::PaneScroll(p) => {
                let id = self.target(&p.pane_id)?;
                self.model.require_pane_context(id)?;
                let view = self
                    .views
                    .get_mut(&id)
                    .ok_or_else(|| invalid("Core view missing"))?;
                use actions::ScrollTarget;
                match p.target {
                    ScrollTarget::Delta(rows) => view.terminal.scroll_by(rows),
                    ScrollTarget::Top => view.terminal.set_scroll_offset_from_bottom(usize::MAX),
                    ScrollTarget::Bottom => view.terminal.scroll_reset(),
                    ScrollTarget::FromBottom(offset) => {
                        view.terminal.set_scroll_offset_from_bottom(offset)
                    }
                }
                view.scroll_serial = p.serial;
                Ok(R::PaneScrolled { pane_id: p.pane_id })
            }
            M::PaneCopyEnter(p) => {
                let id = self.target(&p.pane_id)?;
                let view = self
                    .views
                    .get_mut(&id)
                    .ok_or_else(|| invalid("Core view missing"))?;
                view.set_copy_mode(true, &self.scrollback)?;
                Ok(R::Ok {})
            }
            M::PaneCopyExit(p) => {
                let id = self.target(&p.pane_id)?;
                let view = self
                    .views
                    .get_mut(&id)
                    .ok_or_else(|| invalid("Core view missing"))?;
                view.set_copy_mode(false, &self.scrollback)?;
                view.scroll_serial = p.serial;
                Ok(R::PaneScrolled { pane_id: p.pane_id })
            }
            M::PaneCopyMotion(p) => {
                let (id, view) = self.target_view(&p.pane_id)?;
                super::copy::motion(view, id, p)
            }
            M::PaneCopySearch(p) => {
                let (_, view) = self.target_view(&p.pane_id)?;
                super::copy::search(view, p)
            }
            M::PaneSelectionRead(p) => {
                let (id, view) = self.target_view(&p.pane_id)?;
                if p.content_revision.is_some_and(|r| r != view.revision) {
                    return Err(io::Error::other("stale_content"));
                }
                let selection = crate::selection::Selection::absolute_range(
                    id,
                    (p.anchor.row, p.anchor.col),
                    (p.cursor.row, p.cursor.col),
                );
                let text = view
                    .terminal
                    .extract_selection(&selection)
                    .ok_or_else(|| invalid("selection unavailable"))?;
                Ok(R::PaneSelection {
                    pane_id: p.pane_id,
                    text,
                })
            }
        }
    }

    pub fn command(&mut self, command: CoreCommand) -> io::Result<Vec<CoreEvent>> {
        let mut out = Vec::new();
        match command {
            CoreCommand::Resize {
                cell_width_px,
                cell_height_px,
                surface_size,
            } => {
                self.set_size(surface_size, cell_width_px, cell_height_px);
                self.sync_size()?;
            }
            CoreCommand::Focus { focused } => {
                self.focused = focused;
                self.focus()?;
            }
            CoreCommand::HostTheme { update } => {
                self.set_theme(update);
                self.sync_theme()?;
            }
            CoreCommand::PaneInput { pane_id, events } => {
                let result = (|| -> io::Result<()> {
                    if let Some((channel, data)) =
                        input::for_target(&self.model, &self.views, &pane_id, &events)?
                    {
                        // Encode once so even a multi-frame paste has just one
                        // bracket pair. Each synchronous write bounds in-flight
                        // bytes and finishes before any later command can run.
                        for chunk in data.chunks(64 * 1024) {
                            self.core.send(channel, DATA, chunk)?;
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    out.push(input::rejection(&events, &error.to_string()));
                }
                self.dirty = true;
            }
            CoreCommand::Action { boot_id, request } => {
                let request = *request;
                let focus_change = matches!(
                    &request.action,
                    actions::Action::PaneClose(_)
                        | actions::Action::PaneEditScrollback(_)
                        | actions::Action::PaneFocus(_)
                        | actions::Action::PaneFocusPrevious(())
                        | actions::Action::WorkspaceCreate(_)
                        | actions::Action::WorkspaceClose(_)
                        | actions::Action::WorkspaceFocus(_)
                        | actions::Action::WorkspaceRename(_)
                        | actions::Action::TabCreate(_)
                        | actions::Action::TabFocus(_)
                        | actions::Action::TabRename(_)
                        | actions::Action::TabMove(_)
                );
                let no_paint = matches!(
                    &request.action,
                    actions::Action::PaneCopyEnter(_)
                        | actions::Action::PaneSelectionRead(_)
                        | actions::Action::PaneCopyMotion(_)
                        | actions::Action::PaneCopySearch(_)
                );
                let metadata_only = matches!(&request.action, actions::Action::PaneRename(_));
                let before = self.model.revision;
                let mut result = if boot_id != self.model.boot {
                    Err(invalid("Core client generation changed"))
                } else {
                    self.execute(request.action)
                };
                if focus_change && self.model.revision != before {
                    self.snapshot_dirty = true;
                    if let Err(error) = self.sync_views().and_then(|()| self.save()) {
                        result = Err(io::Error::new(error.kind(), format!("layout/focus changed, but presentation synchronization failed: {error}")));
                    }
                }
                let response = match result {
                    Ok(result) => {
                        self.dirty |= !no_paint && !metadata_only;
                        Ok(result)
                    }
                    Err(error) => {
                        let message = error.to_string();
                        let code = match message.as_str() {
                            "stale_content" | "query_too_large" | "copy_motion_unavailable" => {
                                message.as_str()
                            }
                            _ if error.kind() == io::ErrorKind::Unsupported => "unsupported_method",
                            _ => "core_action_failed",
                        };
                        Err(CoreActionError {
                            code: Some(code.to_owned()),
                            message,
                        })
                    }
                };
                out.push(CoreEvent::Response(Box::new(CoreActionResponse {
                    boot_id,
                    request_id: request.id,
                    result: response,
                })));
            }
        }
        Ok(out)
    }
}
