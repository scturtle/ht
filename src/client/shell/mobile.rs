use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Widget},
};

use super::render::{display_width, put_text};
use super::*;

const MOBILE_BUTTON_WIDTH: u16 = 10;

struct MobileItem {
    line: Line<'static>,
    background: Color,
    target: Option<ClientMobileTarget>,
}

impl MobileItem {
    fn section(label: &str, palette: &Palette) -> Self {
        Self {
            line: Line::from(Span::styled(
                format!(" {label} "),
                Style::default()
                    .fg(palette.overlay1)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )),
            background: palette.panel_bg,
            target: None,
        }
    }

    fn action(label: &'static str, target: ClientMobileTarget, palette: &Palette) -> Self {
        Self {
            line: Line::from(Span::styled(
                label,
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD),
            )),
            background: palette.panel_bg,
            target: Some(target),
        }
    }
}

pub(super) fn render_mobile_header(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    if area.is_empty() {
        return;
    }
    let palette = &config.palette;
    buffer.set_style(area, Style::default().bg(palette.panel_bg));
    let button_width = MOBILE_BUTTON_WIDTH.min(area.width);
    let button = Rect::new(
        area.right().saturating_sub(button_width),
        area.y,
        button_width,
        area.height,
    );
    hits.mobile_switch = button;
    let alert = snapshot
        .agents
        .iter()
        .any(|agent| agent.agent_status == crate::actions::AgentStatus::Blocked)
        .then(|| {
            status_icon(
                crate::actions::AgentStatus::Blocked,
                config.status_indicators,
            )
        });
    render_header_button(buffer, button, "switch", palette.text, alert, palette);
}

fn render_header_button(
    buffer: &mut Buffer,
    area: Rect,
    label: &str,
    label_color: Color,
    alert: Option<&str>,
    palette: &Palette,
) {
    if area.is_empty() {
        return;
    }
    buffer.set_style(area, Style::default().bg(palette.surface0));
    put_text(
        buffer,
        area.x,
        area.y,
        1,
        "│",
        Style::default()
            .fg(palette.surface_dim)
            .bg(palette.surface0),
    );
    let alert = alert.filter(|_| area.width > 1);
    let label_width = area.width.saturating_sub(1 + u16::from(alert.is_some()));
    let label_x = area
        .x
        .saturating_add(1)
        .saturating_add(label_width.saturating_sub(display_width(label)) / 2);
    put_text(
        buffer,
        label_x,
        area.y,
        label_width,
        label,
        Style::default()
            .fg(label_color)
            .bg(palette.surface0)
            .add_modifier(Modifier::BOLD),
    );
    if let Some(alert) = alert {
        put_text(
            buffer,
            area.right().saturating_sub(1),
            area.y,
            1,
            alert,
            Style::default().fg(palette.red).bg(palette.surface0),
        );
    }
}

pub(super) fn render_mobile_switcher(
    buffer: &mut Buffer,
    area: Rect,
    endpoint: &ClientShellEndpoint,
    config: &ClientShellConfig,
    selected_workspace_id: Option<&WorkspaceNavigationTarget>,
    scroll: &mut usize,
    reveal_workspace: &mut bool,
    hits: &mut ShellHitMap,
) {
    if area.is_empty() {
        return;
    }
    let palette = &config.palette;
    Clear.render(area, buffer);
    buffer.set_style(area, Style::default().bg(palette.panel_bg));
    hits.mobile_switch = Rect::default();
    let close_width = MOBILE_BUTTON_WIDTH.min(area.width);
    let close = Rect::new(
        area.right().saturating_sub(close_width),
        area.y,
        close_width,
        1,
    );
    hits.mobile_close = close;
    put_text(
        buffer,
        area.x,
        area.y,
        close.x.saturating_sub(area.x),
        " switch",
        Style::default()
            .fg(palette.text)
            .bg(palette.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    render_header_button(buffer, close, "close", palette.overlay1, None, palette);
    if area.height == 1 {
        *scroll = 0;
        return;
    }
    let rule_y = close.bottom();
    put_text(
        buffer,
        area.x,
        rule_y,
        area.width,
        &"─".repeat(usize::from(area.width)),
        Style::default()
            .fg(palette.surface_dim)
            .bg(palette.panel_bg),
    );
    let viewport = Rect::new(
        area.x,
        rule_y.saturating_add(1),
        area.width,
        area.height - 2,
    );
    if viewport.is_empty() {
        *scroll = 0;
        return;
    }

    let items = mobile_items(
        endpoint,
        config,
        selected_workspace_id,
        viewport.width.saturating_sub(1),
    );
    let total_rows = items.len();
    let viewport_rows = usize::from(viewport.height);
    let max_scroll = total_rows.saturating_sub(viewport_rows);
    *scroll = (*scroll).min(max_scroll);
    if *reveal_workspace {
        if let Some(index) = selected_workspace_id.and_then(|selected| {
            items.iter().position(|item| {
                matches!(
                    item.target.as_ref(),
                    Some(ClientMobileTarget::Workspace { workspace_id })
                        if selected.matches(workspace_id)
                )
            })
        }) {
            *scroll = (*scroll).clamp(index.saturating_sub(viewport_rows - 1), index);
        }
        *reveal_workspace = false;
    }
    hits.mobile_max_scroll = max_scroll;
    let content = if viewport.width > 1 {
        Rect::new(
            viewport.x + 1,
            viewport.y,
            viewport.width - 1,
            viewport.height,
        )
    } else {
        Rect::default()
    };
    if max_scroll > 0 {
        render_left_scrollbar(buffer, viewport, total_rows, *scroll, palette);
    }
    if content.is_empty() {
        return;
    }

    for (offset, item) in items
        .into_iter()
        .skip(*scroll)
        .take(viewport_rows)
        .enumerate()
    {
        let y = viewport.y + offset as u16;
        let rect = Rect::new(content.x, y, content.width, 1);
        buffer.set_style(rect, Style::default().bg(item.background));
        Paragraph::new(item.line).render(rect, buffer);
        if let Some(target) = item.target {
            hits.mobile_targets.push((rect, target));
        }
    }
}

fn mobile_items(
    endpoint: &ClientShellEndpoint,
    config: &ClientShellConfig,
    selected_workspace_id: Option<&WorkspaceNavigationTarget>,
    content_width: u16,
) -> Vec<MobileItem> {
    let palette = &config.palette;
    let mut items = Vec::new();
    let Some(snapshot) = endpoint.snapshot.as_deref() else {
        return items;
    };
    let stale = endpoint.status != ClientEndpointStatus::Online;
    items.push(MobileItem::section("spaces", palette));
    items.push(MobileItem::action(
        "  + new workspace",
        ClientMobileTarget::NewWorkspace,
        palette,
    ));
    for entry in super::navigation_rows::workspace_entries(snapshot) {
        let Some(workspace) = snapshot.workspaces.get(entry.index) else {
            continue;
        };
        let selected =
            selected_workspace_id.is_some_and(|target| target.matches(&workspace.workspace_id));
        let background = if selected {
            if palette.surface0 == ratatui::style::Color::Reset {
                palette.active_row_bg
            } else {
                palette.surface0
            }
        } else if workspace.focused {
            if selected_workspace_id.is_some() && palette.surface0 == ratatui::style::Color::Reset {
                palette.panel_bg
            } else {
                palette.surface_dim
            }
        } else {
            palette.panel_bg
        };
        let connector = if entry.indented {
            if entry.last_child {
                "└─ "
            } else {
                "├─ "
            }
        } else {
            ""
        };
        let name = if entry.indented && !workspace.custom_label {
            workspace
                .branch
                .as_deref()
                .and_then(|branch| branch.strip_prefix("worktree/").or(Some(branch)))
                .unwrap_or(&workspace.label)
        } else {
            &workspace.label
        };
        let dim = if stale {
            Modifier::DIM
        } else {
            Modifier::empty()
        };
        let foreground = if stale {
            palette.overlay0
        } else {
            palette.text
        };
        let status = if stale {
            palette.overlay0
        } else {
            status_color(workspace.agent_status, palette)
        };
        items.push(MobileItem {
            line: Line::from(vec![
                Span::styled(
                    format!("  {connector}"),
                    Style::default()
                        .fg(palette.overlay0)
                        .bg(background)
                        .add_modifier(dim),
                ),
                Span::styled(
                    status_icon(workspace.agent_status, config.status_indicators),
                    Style::default().fg(status).bg(background).add_modifier(dim),
                ),
                Span::styled(" ", Style::default().bg(background)),
                Span::styled(
                    crate::ui::truncate_end(
                        name,
                        usize::from(content_width.saturating_sub(if entry.indented {
                            8
                        } else {
                            5
                        })),
                    ),
                    Style::default()
                        .fg(foreground)
                        .bg(background)
                        .add_modifier(Modifier::BOLD | dim),
                ),
            ]),
            background,
            target: Some(ClientMobileTarget::Workspace {
                workspace_id: workspace.workspace_id.clone(),
            }),
        });
    }

    if let Some(workspace_id) = snapshot.focused_workspace_id.as_deref() {
        items.push(MobileItem::section("tabs", palette));
        items.push(MobileItem::action(
            "  + new tab",
            ClientMobileTarget::NewTab,
            palette,
        ));
        for (index, tab) in snapshot
            .tabs
            .iter()
            .filter(|tab| tab.workspace_id == workspace_id)
            .enumerate()
        {
            let background = if tab.focused {
                palette.surface_dim
            } else {
                palette.panel_bg
            };
            let label = if tab.custom_label {
                format!("{} · {}", index + 1, tab.label)
            } else {
                format!("tab {}", tab.label)
            };
            let label = format!(
                "  {}",
                crate::ui::truncate_end(&label, usize::from(content_width.saturating_sub(3)),)
            );
            items.push(MobileItem {
                line: Line::from(Span::styled(
                    label,
                    Style::default()
                        .fg(palette.text)
                        .bg(background)
                        .add_modifier(Modifier::BOLD),
                )),
                background,
                target: Some(ClientMobileTarget::Tab {
                    tab_id: tab.tab_id.clone(),
                }),
            });
        }
    }

    items
}

impl ClientShellState {
    pub(super) fn handle_mobile_mouse(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.overlay.is_some() {
            return false;
        }
        use crossterm::event::{MouseButton, MouseEventKind};
        let point = (mouse.column, mouse.row);
        if self.mode != ClientShellMode::Navigate {
            if self.mode == ClientShellMode::Terminal
                && mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && super::contains(self.hits.mobile_switch, point)
            {
                self.mobile_switcher_scroll = 0;
                self.reveal_mobile_workspace = false;
                self.pending_workspace_highlight = None;
                self.mode = ClientShellMode::Navigate;
                self.navigate_workspace_id = self.focused_navigation_target();
                outcome.repaint = true;
                return true;
            }
            return false;
        }

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.mobile_switcher_scroll = self.mobile_switcher_scroll.saturating_sub(2);
                outcome.repaint = true;
                return true;
            }
            MouseEventKind::ScrollDown => {
                self.mobile_switcher_scroll = self
                    .mobile_switcher_scroll
                    .saturating_add(2)
                    .min(self.hits.mobile_max_scroll);
                outcome.repaint = true;
                return true;
            }
            MouseEventKind::Down(MouseButton::Left | MouseButton::Right) => {}
            _ => return true,
        }

        if super::contains(self.hits.mobile_close, point) {
            self.mode = ClientShellMode::Terminal;
            self.navigate_workspace_id = None;
            outcome.repaint = true;
            return true;
        }
        let target = self
            .hits
            .mobile_targets
            .iter()
            .find(|(rect, _)| super::contains(*rect, point))
            .map(|(_, target)| target.clone());
        if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
            match target {
                Some(ClientMobileTarget::Workspace { workspace_id }) => {
                    self.open_workspace_context_menu(workspace_id, mouse.column, mouse.row)
                }
                Some(ClientMobileTarget::Tab { tab_id }) => {
                    self.open_tab_context_menu(tab_id, mouse.column, mouse.row)
                }
                _ => return true,
            }
            outcome.repaint = true;
            return true;
        }
        let method = match target {
            Some(ClientMobileTarget::NewWorkspace) => {
                self.mobile_switcher_suspended = true;
                self.record_binding(
                    keybindings::KeybindMatch::Action(keybindings::KeybindAction::NewWorkspace),
                    outcome,
                );
                None
            }
            Some(ClientMobileTarget::Workspace { workspace_id }) => {
                Some(crate::actions::Action::WorkspaceFocus(
                    crate::actions::WorkspaceTarget { workspace_id },
                ))
            }
            Some(ClientMobileTarget::Tab { tab_id }) => Some(crate::actions::Action::TabFocus(
                crate::actions::TabTarget { tab_id },
            )),
            Some(ClientMobileTarget::NewTab) => {
                self.mobile_switcher_suspended = true;
                self.record_binding(
                    keybindings::KeybindMatch::Action(keybindings::KeybindAction::NewTab),
                    outcome,
                );
                None
            }
            None => None,
        };
        if let Some(method) = method {
            // As with the navigator overlay, only offline status keeps the
            // chooser open; capability refusals never create a request.
            let online = self.endpoint_is_online();
            self.push_endpoint_method(method, outcome);
            if online {
                self.mode = ClientShellMode::Terminal;
                self.navigate_workspace_id = None;
            }
        }
        outcome.repaint = true;
        true
    }
}

fn render_left_scrollbar(
    buffer: &mut Buffer,
    viewport: Rect,
    total_rows: usize,
    scroll: usize,
    palette: &Palette,
) {
    if viewport.is_empty() {
        return;
    }
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: total_rows
            .saturating_sub(usize::from(viewport.height))
            .saturating_sub(scroll),
        max_offset_from_bottom: total_rows.saturating_sub(usize::from(viewport.height)),
        viewport_rows: usize::from(viewport.height),
    };
    let track = Rect::new(viewport.x, viewport.y, 1, viewport.height);
    for y in track.y..track.bottom() {
        put_text(
            buffer,
            track.x,
            y,
            1,
            "│",
            Style::default()
                .fg(palette.surface_dim)
                .bg(palette.panel_bg),
        );
    }
    if let Some(thumb) = crate::ui::scrollbar_thumb(metrics, track) {
        for y in thumb.top..thumb.top.saturating_add(thumb.len) {
            put_text(
                buffer,
                track.x,
                y,
                1,
                "▌",
                Style::default().fg(palette.accent).bg(palette.panel_bg),
            );
        }
    }
}
