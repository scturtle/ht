use super::local_scroll::LocalScrollTarget;
use super::selection::{AutoscrollDirection, PaneClick, SelectionAutoscroll};
use super::*;
use crate::client::host_terminal::pane_pixels;
use crate::input::mouse::Pixels;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

const SELECTION_AUTOSCROLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(30);
const SELECTION_REPAINT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);

impl ShellState {
    fn pane_scrollbar_offset(
        hit: &PaneHit,
        row: u16,
        grab_row_offset: Option<u16>,
    ) -> Option<usize> {
        let track = hit.scrollbar_rect?;
        let metrics = hit.scroll?;
        (metrics.max_offset_from_bottom > 0).then(|| match grab_row_offset {
            Some(grab_row_offset) => {
                crate::ui::scrollbar_offset_from_drag_row(metrics, track, row, grab_row_offset)
            }
            None => crate::ui::scrollbar_offset_from_row(metrics, track, row),
        })
    }

    fn selection_edge_scroll_lines(distance: u16) -> usize {
        usize::from(distance).saturating_mul(3).clamp(3, 15)
    }

    fn selection_scroll_metrics(&self, hit: &PaneHit) -> Option<crate::pane::ScrollMetrics> {
        let metrics = hit.scroll?;
        Some(
            self.selection
                .autoscroll
                .as_ref()
                .filter(|autoscroll| autoscroll.pane_id == hit.pane_id)
                .map_or(metrics, |autoscroll| crate::pane::ScrollMetrics {
                    offset_from_bottom: autoscroll.offset_from_bottom,
                    max_offset_from_bottom: autoscroll.max_offset_from_bottom,
                    viewport_rows: metrics.viewport_rows,
                }),
        )
    }

    fn active_selection_pane(&self) -> Option<PaneHit> {
        let pane_id = if let Some(gesture) = self.selection.word_gesture.as_ref() {
            if gesture.released {
                return None;
            }
            &gesture.pane_id
        } else {
            &self
                .selection
                .range
                .as_ref()
                .filter(|selection| selection.is_in_progress())?
                .pane_id
        };
        self.hits
            .panes
            .iter()
            .find(|hit| &hit.pane_id == pane_id)
            .cloned()
    }

    fn update_selection_cursor_with_metrics(
        &mut self,
        hit: &PaneHit,
        column: u16,
        row: u16,
        metrics: Option<crate::pane::ScrollMetrics>,
        outcome: &mut InputOutcome,
    ) {
        if self.selection.word_gesture.is_some() {
            let viewport_row = row
                .saturating_sub(hit.inner_rect.y)
                .min(hit.inner_rect.height.saturating_sub(1));
            let col = column
                .saturating_sub(hit.inner_rect.x)
                .min(hit.inner_rect.width.saturating_sub(1));
            let absolute_row = crate::selection::absolute_row_for_viewport(viewport_row, metrics);
            self.drag_word_selection((absolute_row, col), outcome);
        } else if let Some(selection) = self.selection.range.as_mut() {
            selection.drag(column, row, hit.inner_rect, metrics);
        }
    }

    fn update_selection_drag(
        &mut self,
        hit: &PaneHit,
        column: u16,
        row: u16,
        outcome: &mut InputOutcome,
    ) {
        let metrics = self.selection_scroll_metrics(hit);
        let was_dragging = self
            .selection
            .range
            .as_ref()
            .is_some_and(crate::selection::Selection::is_dragging);
        let moved_from_anchor = self.selection.range.as_ref().is_some_and(|selection| {
            let (anchor_row, anchor_col) = selection.anchor_screen_pos(hit.inner_rect, metrics);
            anchor_row != row || anchor_col != column
        });
        self.update_selection_cursor_with_metrics(hit, column, row, metrics, outcome);
        let is_dragging = self
            .selection
            .word_gesture
            .as_ref()
            .map_or(was_dragging || moved_from_anchor, |gesture| gesture.dragged);
        if is_dragging {
            if let Some(selection) = self.selection.range.as_mut() {
                if selection.is_just_click() {
                    selection.force_dragging();
                }
            }
            self.selection.last_click = None;
        }
        if !is_dragging {
            self.selection.stop_autoscroll();
            return;
        }

        let Some(metrics) = metrics else {
            self.selection.stop_autoscroll();
            return;
        };
        let top = hit.inner_rect.y;
        let bottom = hit.inner_rect.y + hit.inner_rect.height.saturating_sub(1);
        let (direction, immediate_lines) = if row < top {
            (
                AutoscrollDirection::Up,
                Self::selection_edge_scroll_lines(top - row),
            )
        } else if row > bottom {
            (
                AutoscrollDirection::Down,
                Self::selection_edge_scroll_lines(row - bottom),
            )
        } else if row == top {
            (AutoscrollDirection::Up, 0)
        } else if row == bottom {
            (AutoscrollDirection::Down, 0)
        } else {
            self.selection.stop_autoscroll();
            return;
        };

        let offset_from_bottom = match direction {
            AutoscrollDirection::Up => metrics
                .offset_from_bottom
                .saturating_add(immediate_lines)
                .min(metrics.max_offset_from_bottom),
            AutoscrollDirection::Down => metrics.offset_from_bottom.saturating_sub(immediate_lines),
        };
        if offset_from_bottom != metrics.offset_from_bottom {
            let projected = crate::pane::ScrollMetrics {
                offset_from_bottom,
                ..metrics
            };
            self.update_selection_cursor_with_metrics(hit, column, row, Some(projected), outcome);
            self.push_pane_scroll_offset(hit.pane_id.clone(), offset_from_bottom, outcome);
        }
        self.selection.autoscroll = Some(SelectionAutoscroll {
            pane_id: hit.pane_id.clone(),
            direction,
            last_mouse_column: column,
            last_mouse_row: row,
            inner_rect: hit.inner_rect,
            offset_from_bottom,
            max_offset_from_bottom: metrics.max_offset_from_bottom,
        });
        self.selection.autoscroll_deadline =
            Some(std::time::Instant::now() + SELECTION_AUTOSCROLL_INTERVAL);
    }

    fn scroll_in_progress_selection(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut InputOutcome,
    ) -> bool {
        if !matches!(
            mouse.kind,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        ) {
            return false;
        }
        let Some(hit) = self.active_selection_pane() else {
            return false;
        };
        let Some(metrics) = self.selection_scroll_metrics(&hit) else {
            return false;
        };
        let offset_from_bottom = match mouse.kind {
            MouseEventKind::ScrollUp => metrics
                .offset_from_bottom
                .saturating_add(self.config.mouse_scroll_lines)
                .min(metrics.max_offset_from_bottom),
            MouseEventKind::ScrollDown => metrics
                .offset_from_bottom
                .saturating_sub(self.config.mouse_scroll_lines),
            _ => unreachable!(),
        };
        if offset_from_bottom != metrics.offset_from_bottom {
            let projected = crate::pane::ScrollMetrics {
                offset_from_bottom,
                ..metrics
            };
            self.update_selection_cursor_with_metrics(
                &hit,
                mouse.column,
                mouse.row,
                Some(projected),
                outcome,
            );
            self.push_pane_scroll_offset(hit.pane_id, offset_from_bottom, outcome);
            outcome.repaint = true;
        }
        true
    }

    pub(super) fn request_selection_drag_repaint(&mut self, now: std::time::Instant) -> bool {
        let deadline = self
            .last_composed_at
            .map(|last| last + SELECTION_REPAINT_INTERVAL);
        self.selection.repaint_deadline = deadline.filter(|deadline| now < *deadline);
        self.selection.repaint_deadline.is_none()
    }

    pub(crate) fn tick_selection(&mut self, now: std::time::Instant) -> InputOutcome {
        let mut outcome = InputOutcome {
            repaint: self.selection.expire_highlight(now),
            ..Default::default()
        };
        if self
            .selection
            .repaint_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.selection.repaint_deadline = None;
            outcome.repaint = true;
        }
        if self
            .selection
            .autoscroll_deadline
            .is_none_or(|deadline| now < deadline)
        {
            return outcome;
        }
        let Some(mut autoscroll) = self.selection.autoscroll.clone() else {
            self.selection.autoscroll_deadline = None;
            return outcome;
        };
        let dragging = self.selection.word_gesture.as_ref().map_or_else(
            || {
                self.selection.range.as_ref().is_some_and(|selection| {
                    selection.pane_id == autoscroll.pane_id && selection.is_dragging()
                })
            },
            |gesture| gesture.pane_id == autoscroll.pane_id && gesture.dragged && !gesture.released,
        );
        if !dragging {
            self.selection.stop_autoscroll();
            return outcome;
        }
        let Some(hit) = self
            .hits
            .panes
            .iter()
            .find(|hit| hit.pane_id == autoscroll.pane_id)
            .cloned()
        else {
            self.selection.stop_autoscroll();
            return outcome;
        };
        if hit.inner_rect != autoscroll.inner_rect {
            self.selection.stop_autoscroll();
            return outcome;
        }
        let next_offset = match autoscroll.direction {
            AutoscrollDirection::Up => autoscroll
                .offset_from_bottom
                .saturating_add(1)
                .min(autoscroll.max_offset_from_bottom),
            AutoscrollDirection::Down => autoscroll.offset_from_bottom.saturating_sub(1),
        };
        if next_offset == autoscroll.offset_from_bottom {
            self.selection.stop_autoscroll();
            return outcome;
        }
        autoscroll.offset_from_bottom = next_offset;
        let metrics = crate::pane::ScrollMetrics {
            offset_from_bottom: next_offset,
            max_offset_from_bottom: autoscroll.max_offset_from_bottom,
            viewport_rows: hit.scroll.map_or(0, |metrics| metrics.viewport_rows),
        };
        self.update_selection_cursor_with_metrics(
            &hit,
            autoscroll.last_mouse_column,
            autoscroll.last_mouse_row,
            Some(metrics),
            &mut outcome,
        );
        self.push_pane_scroll_offset(autoscroll.pane_id.clone(), next_offset, &mut outcome);
        self.selection.autoscroll = Some(autoscroll);
        self.selection.autoscroll_deadline = Some(now + SELECTION_AUTOSCROLL_INTERVAL);
        outcome.repaint = true;
        outcome
    }

    fn hit_at<T>(hits: &[(Rect, T)], point: (u16, u16)) -> Option<&T> {
        hits.iter()
            .find(|(rect, _)| contains(*rect, point))
            .map(|(_, target)| target)
    }

    fn tab_drop_index_at(&self, point: (u16, u16)) -> Option<usize> {
        let snapshot = self.endpoint.snapshot.as_deref()?;
        let workspace_id = snapshot.focused_workspace_id.as_deref()?;
        let tabs = snapshot
            .tabs
            .iter()
            .filter(|tab| tab.workspace_id == workspace_id)
            .collect::<Vec<_>>();
        let visible = self
            .hits
            .tabs
            .iter()
            .filter_map(|(rect, tab_id)| {
                tabs.iter()
                    .position(|tab| tab.tab_id == *tab_id)
                    .map(|index| (index, *rect))
            })
            .collect::<Vec<_>>();
        let (first_index, first_rect) = *visible.first()?;
        let (last_index, last_rect) = *visible.last()?;
        if point.1 < first_rect.y || point.1 >= first_rect.bottom() {
            return None;
        }
        if super::contains(self.hits.tab_scroll_left, point) {
            return Some(0);
        }
        if super::contains(self.hits.tab_scroll_right, point) {
            return Some(tabs.len());
        }
        let left_edge = if first_index == 0 {
            first_rect.x
        } else {
            self.hits.tab_scroll_left.right()
        };
        let right_edge = if last_index + 1 >= tabs.len() {
            last_rect.right()
        } else {
            self.hits.tab_scroll_right.x.saturating_sub(1)
        };
        if point.0 <= left_edge {
            return Some(first_index);
        }
        if point.0 >= right_edge {
            return Some(last_index + 1);
        }
        for (index, rect) in visible {
            let midpoint = rect.x + rect.width / 2;
            if point.0 < midpoint {
                return Some(index);
            }
            if point.0 < rect.right() {
                return Some(index + 1);
            }
        }
        Some(last_index + 1)
    }

    /// Routes mouse input through overlays, shell controls, and pane interactions.
    ///
    /// Hit-test order determines which overlapping control receives the event.
    pub(super) fn handle_mouse(
        &mut self,
        mouse: MouseEvent,
        pixels: Option<Pixels>,
        outcome: &mut InputOutcome,
    ) {
        self.update_link_hover(mouse, outcome);
        let point = (mouse.column, mouse.row);
        if self.url_click_consumes_until_up {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => return,
                MouseEventKind::Up(MouseButton::Left) => {
                    self.url_click_consumes_until_up = false;
                    return;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    self.url_click_consumes_until_up = false;
                }
                _ => {}
            }
        }
        if let Some(gesture) = self.pane_mouse_gesture.as_ref() {
            let gesture_event = matches!(
                mouse.kind,
                MouseEventKind::Drag(button) | MouseEventKind::Up(button)
                    if button == gesture.button
            );
            if gesture_event {
                let button = gesture.button;
                let hit = self
                    .hits
                    .panes
                    .iter()
                    .find(|hit| hit.pane_id == gesture.hit.pane_id)
                    .cloned()
                    .unwrap_or_else(|| gesture.hit.clone());
                let position = self.push_pane_mouse_event(&hit, mouse, pixels, outcome);
                if let Some(gesture) = self.pane_mouse_gesture.as_mut() {
                    gesture.last_modifiers = mouse.modifiers;
                    gesture.last_position = position;
                }
                if mouse.kind == MouseEventKind::Up(button) {
                    self.pane_mouse_gesture = None;
                }
                return;
            }
            if matches!(
                mouse.kind,
                MouseEventKind::Down(_) | MouseEventKind::Drag(_) | MouseEventKind::Up(_)
            ) {
                return;
            }
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && mouse
                .modifiers
                .contains(crossterm::event::KeyModifiers::CONTROL)
            && self.open_surface_link(mouse, outcome)
        {
            return;
        }
        if self.visible_notice.is_some()
            && mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && super::contains(self.hits.notification_toast, point)
        {
            self.visible_notice = None;
            outcome.repaint = true;
            return;
        }
        if self.handle_mobile_mouse(mouse, outcome) {
            return;
        }
        if mouse.kind == MouseEventKind::Drag(MouseButton::Left) {
            match self.chrome_drag.as_ref() {
                Some(ChromeDrag::LocalScrollbar {
                    target,
                    grab_row_offset,
                }) => {
                    let target = *target;
                    let grab_row_offset = *grab_row_offset;
                    self.drag_local_scrollbar(target, mouse.row, grab_row_offset, outcome);
                    return;
                }
                Some(ChromeDrag::PaneScrollbar {
                    hit,
                    grab_row_offset,
                    last_sent_offset,
                    last_sent_at,
                }) => {
                    let current_hit = self
                        .hits
                        .panes
                        .iter()
                        .find(|current| current.pane_id == hit.pane_id)
                        .cloned()
                        .unwrap_or_else(|| hit.clone());
                    let Some(offset) = Self::pane_scrollbar_offset(
                        &current_hit,
                        mouse.row,
                        Some(*grab_row_offset),
                    ) else {
                        self.chrome_drag = None;
                        return;
                    };
                    let now = std::time::Instant::now();
                    let should_send = *last_sent_offset != Some(offset)
                        && last_sent_at.is_none_or(|last| {
                            now.duration_since(last) >= std::time::Duration::from_millis(33)
                        });
                    if should_send {
                        if let Some(ChromeDrag::PaneScrollbar {
                            last_sent_offset,
                            last_sent_at,
                            ..
                        }) = self.chrome_drag.as_mut()
                        {
                            *last_sent_offset = Some(offset);
                            *last_sent_at = Some(now);
                        }
                        self.push_pane_scroll_offset(current_hit.pane_id, offset, outcome);
                    }
                    return;
                }
                Some(ChromeDrag::Tab { .. }) => {
                    let insert_index = self.tab_drop_index_at(point);
                    if let Some(ChromeDrag::Tab {
                        insert_index: current,
                        ..
                    }) = self.chrome_drag.as_mut()
                    {
                        *current = insert_index;
                    }
                    outcome.repaint = true;
                    return;
                }
                None => {}
            }
            if let Some(press) = self.tab_press.as_ref() {
                if mouse.column != press.start_column {
                    if let Some(insert_index) = self.tab_drop_index_at(point) {
                        self.chrome_drag = Some(ChromeDrag::Tab {
                            tab_id: press.tab_id.clone(),
                            workspace_id: press.workspace_id.clone(),
                            insert_index: Some(insert_index),
                        });
                        outcome.repaint = true;
                    }
                }
                return;
            }
        }
        if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
            if let Some(drag) = self.chrome_drag.take() {
                self.tab_press = None;
                match drag {
                    ChromeDrag::Tab {
                        tab_id,
                        workspace_id,
                        ..
                    } => {
                        let insert_index = self.tab_drop_index_at(point);
                        let valid_drop =
                            self.endpoint.snapshot.as_deref().is_some_and(|snapshot| {
                                snapshot.focused_workspace_id.as_deref()
                                    == Some(workspace_id.as_str())
                                    && snapshot.tabs.iter().any(|tab| {
                                        tab.tab_id == tab_id && tab.workspace_id == workspace_id
                                    })
                                    && insert_index.is_some_and(|index| {
                                        index
                                            <= snapshot
                                                .tabs
                                                .iter()
                                                .filter(|tab| tab.workspace_id == workspace_id)
                                                .count()
                                    })
                            });
                        if valid_drop {
                            self.push_endpoint_method(
                                crate::actions::Action::TabMove(crate::actions::TabMoveParams {
                                    tab_id,
                                    insert_index: insert_index.unwrap_or_default(),
                                }),
                                outcome,
                            );
                        }
                        outcome.repaint = true;
                    }
                    ChromeDrag::PaneScrollbar {
                        hit,
                        grab_row_offset,
                        last_sent_offset,
                        ..
                    } => {
                        let current_hit = self
                            .hits
                            .panes
                            .iter()
                            .find(|current| current.pane_id == hit.pane_id)
                            .cloned()
                            .unwrap_or(hit);
                        if let Some(offset) = Self::pane_scrollbar_offset(
                            &current_hit,
                            mouse.row,
                            Some(grab_row_offset),
                        ) {
                            if last_sent_offset != Some(offset) {
                                self.push_pane_scroll_offset(current_hit.pane_id, offset, outcome);
                            }
                        }
                    }
                    ChromeDrag::LocalScrollbar { .. } => {}
                }
                return;
            }
            if let Some(press) = self.tab_press.take() {
                use crate::actions::{Action, PaneTarget, TabTarget};
                let action = if let Some(pane_id) = press.pane_id {
                    // A concurrent edit can renumber or remove a pane between
                    // press and release. Never resolve a click by its ordinal.
                    if !self
                        .hits
                        .tab_panes
                        .iter()
                        .any(|(rect, id)| *id == pane_id && super::contains(*rect, point))
                    {
                        return;
                    }
                    Action::PaneFocus(PaneTarget { pane_id })
                } else {
                    Action::TabFocus(TabTarget {
                        tab_id: press.tab_id,
                    })
                };
                self.push_endpoint_method(action, outcome);
                return;
            }
        }
        let menu = match self.overlay.as_mut() {
            Some(Overlay::GlobalMenu(menu)) => {
                Some((&mut menu.highlighted, &self.hits.global_menu_rows, true))
            }
            Some(Overlay::ContextMenu(menu)) => {
                Some((&mut menu.highlighted, &self.hits.context_menu_rows, false))
            }
            _ => None,
        };
        if let Some((highlighted, rows, global)) = menu {
            let index = Self::hit_at(rows, point).copied();
            match (mouse.kind, index) {
                (MouseEventKind::Moved, Some(i)) => {
                    *highlighted = i;
                    outcome.repaint = true;
                }
                (MouseEventKind::Down(MouseButton::Left), Some(i)) if !global => {
                    self.activate_context_menu_item(i, outcome)
                }
                (MouseEventKind::Down(MouseButton::Left), Some(i))
                    if !contains(self.hits.global_launcher, point) =>
                {
                    self.activate_global_menu_item(i, outcome)
                }
                (MouseEventKind::Down(MouseButton::Left), _) => {
                    self.overlay = None;
                    outcome.repaint = true;
                }
                _ => {}
            }
            return;
        }
        if let Some(Overlay::Help(help)) = self.overlay.as_mut() {
            match mouse.kind {
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                    let next = if mouse.kind == MouseEventKind::ScrollUp {
                        help.scroll.saturating_sub(3)
                    } else {
                        help.scroll.saturating_add(3).min(self.hits.help_max_scroll)
                    };
                    outcome.repaint |= help.scroll != next;
                    help.scroll = next;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if contains(self.hits.help_scrollbar, point) {
                        self.press_local_scrollbar(LocalScrollTarget::Help, mouse.row, outcome);
                    } else if contains(self.hits.overlay_cancel, point) && help.search_focused {
                        help.reset_search();
                        outcome.repaint = true;
                    } else if contains(self.hits.overlay_cancel, point)
                        || !contains(self.hits.help_popup, point)
                    {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(Overlay::Navigator(navigator)) = self.overlay.as_mut() {
            let row_hit = Self::hit_at(&self.hits.navigator_rows, point).cloned();
            match mouse.kind {
                MouseEventKind::Moved => {
                    if let Some(target) = row_hit {
                        navigator.selected = Some(target);
                        outcome.repaint = true;
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if super::contains(self.hits.navigator_scrollbar, point) {
                        self.press_local_scrollbar(
                            LocalScrollTarget::Navigator,
                            mouse.row,
                            outcome,
                        );
                    } else if let Some(target) = row_hit {
                        navigator.selected = Some(target);
                        self.accept_navigator_selection(outcome);
                    } else if !super::contains(self.hits.navigator_popup, point) {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    if let Some(target) = row_hit {
                        match target {
                            NavigatorTarget::Workspace { workspace_id } => self
                                .open_workspace_context_menu(workspace_id, mouse.column, mouse.row),
                            NavigatorTarget::Pane { .. } => return,
                        }
                        outcome.repaint = true;
                    }
                }
                MouseEventKind::ScrollUp => {
                    self.move_navigator_selection(-3);
                    outcome.repaint = true;
                }
                MouseEventKind::ScrollDown => {
                    self.move_navigator_selection(3);
                    outcome.repaint = true;
                }
                _ => {}
            }
            return;
        }
        if self.overlay.is_some() {
            if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
                return;
            }
            if super::contains(self.hits.overlay_primary, point) {
                if matches!(self.overlay, Some(Overlay::Rename(_))) {
                    self.save_rename_overlay(outcome);
                }
            } else if super::contains(self.hits.overlay_clear, point) {
                if let Some(Overlay::Rename(rename)) = self.overlay.as_mut() {
                    rename.input.clear();
                    outcome.repaint = true;
                }
            } else {
                self.overlay = None;
                outcome.repaint = true;
            }
            return;
        }

        if self.mode == ShellMode::Copy {
            if matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            ) && self.copy_mode.as_ref().is_some_and(|mode| {
                self.hits
                    .panes
                    .iter()
                    .any(|hit| hit.pane_id == mode.pane_id && super::contains(hit.rect, point))
            }) {
                let lines = self.config.mouse_scroll_lines.min(u16::MAX as usize) as i32;
                if self.copy_pipeline.awaiting_viewport() {
                    return;
                }
                self.scroll_copy_wheel(
                    if mouse.kind == MouseEventKind::ScrollUp {
                        -lines
                    } else {
                        lines
                    },
                    outcome,
                );
                return;
            }
            // A keyboard range isn't a mouse drag, even if it uses the same highlight.
            if self
                .copy_mode
                .as_ref()
                .is_some_and(|mode| mode.selection.is_some())
                && matches!(
                    mouse.kind,
                    MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
                )
            {
                return;
            }
        }
        if mouse.kind == MouseEventKind::Drag(MouseButton::Left) {
            let selection_hit = self.active_selection_pane();
            if let Some(hit) = selection_hit {
                self.update_selection_drag(&hit, mouse.column, mouse.row, outcome);
                // Consume every motion, but do not rebuild a frame for every intermediate position.
                outcome.repaint |= outcome.actions.iter().any(|action| !action.is_core())
                    || self.request_selection_drag_repaint(std::time::Instant::now());
                return;
            }
        }
        if mouse.kind == MouseEventKind::Up(MouseButton::Left)
            && self.selection.word_gesture.is_some()
        {
            self.finish_word_selection(outcome);
            outcome.repaint = true;
            return;
        }
        if mouse.kind == MouseEventKind::Up(MouseButton::Left) && self.selection.range.is_some() {
            self.selection.stop_autoscroll();
            let copied = self
                .selection
                .range
                .as_mut()
                .is_some_and(crate::selection::Selection::finish);
            if copied {
                self.request_selection_copy(outcome, true);
                self.selection.range = None;
            } else if self
                .selection
                .range
                .as_ref()
                .is_some_and(crate::selection::Selection::is_just_click)
            {
                self.selection.range = None;
            }
            if copied {
                self.selection.last_click = None;
            }
            outcome.repaint = true;
            return;
        }
        if self.scroll_in_progress_selection(mouse, outcome) {
            return;
        }

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Right) => {
                if let Some(hit) = self
                    .hits
                    .panes
                    .iter()
                    .find(|hit| super::contains(hit.inner_rect, point))
                    .cloned()
                {
                    // Right-click has no local pane action. The Core adapter
                    // decides whether the current PTY mode reports buttons.
                    let id = hit.pane_id.clone();
                    self.forward_pane_press(hit, MouseButton::Right, mouse, pixels, outcome);
                    self.focus_pane(id, outcome);
                    return;
                }
                if let Some(pane_id) = Self::hit_at(&self.hits.tab_panes, point).cloned() {
                    self.open_tab_pane_context_menu(pane_id, mouse.column, mouse.row);
                    outcome.repaint = true;
                    return;
                }
                if let Some(tab_id) = Self::hit_at(&self.hits.tabs, point).cloned() {
                    self.open_tab_context_menu(tab_id, mouse.column, mouse.row);
                    outcome.repaint = true;
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                if self
                    .hits
                    .tabs
                    .iter()
                    .any(|(rect, _)| contains(*rect, point))
                    || [
                        self.hits.tab_scroll_left,
                        self.hits.tab_scroll_right,
                        self.hits.new_tab,
                    ]
                    .iter()
                    .any(|r| contains(*r, point)) =>
            {
                use UiAction::{NextTab, PreviousTab};
                self.handle_action(
                    if mouse.kind == MouseEventKind::ScrollUp {
                        PreviousTab
                    } else {
                        NextTab
                    },
                    outcome,
                );
            }
            MouseEventKind::Down(MouseButton::Left) => {
                outcome.repaint |= self.selection.range.is_some();
                self.selection.discard_range();
                self.selection.word_gesture = None;
                let previous_pane_click = self.selection.last_click.take();
                self.tab_press = None;
                self.chrome_drag = None;
                if super::contains(self.hits.global_launcher, point) {
                    self.toggle_global_menu();
                    outcome.repaint = true;
                    return;
                }
                if super::contains(self.hits.new_tab, point) {
                    self.handle_action(UiAction::NewTab, outcome);
                    return;
                }
                if super::contains(self.hits.tab_scroll_left, point) {
                    self.tab_bar.scroll = self.tab_bar.scroll.saturating_sub(1);
                    outcome.repaint = true;
                    return;
                }
                if super::contains(self.hits.tab_scroll_right, point) {
                    // Composition clamps to the last visible group entry.
                    self.tab_bar.scroll = self.tab_bar.scroll.saturating_add(1);
                    outcome.repaint = true;
                    return;
                }
                let tab_press = Self::hit_at(&self.hits.tabs, point).and_then(|tab_id| {
                    let tab = self.endpoint.snapshot.as_ref()?.tab(tab_id)?;
                    Some(TabPress {
                        tab_id: tab.tab_id.clone(),
                        pane_id: Self::hit_at(&self.hits.tab_panes, point).cloned(),
                        workspace_id: tab.workspace_id.clone(),
                        start_column: mouse.column,
                    })
                });
                if let Some(tab_press) = tab_press {
                    self.tab_press = Some(tab_press);
                    return;
                }
                let scrollbar_hit = self
                    .hits
                    .panes
                    .iter()
                    .find(|hit| {
                        hit.scrollbar_rect
                            .is_some_and(|rect| super::contains(rect, point))
                            && hit
                                .scroll
                                .is_some_and(|metrics| metrics.max_offset_from_bottom > 0)
                    })
                    .cloned();
                if let Some(hit) = scrollbar_hit {
                    self.mode = ShellMode::Terminal;
                    self.focus_pane(hit.pane_id.clone(), outcome);
                    let (Some(track), Some(metrics)) = (hit.scrollbar_rect, hit.scroll) else {
                        return;
                    };
                    if let Some(grab_row_offset) =
                        crate::ui::scrollbar_thumb_grab_offset(metrics, track, mouse.row)
                    {
                        self.chrome_drag = Some(ChromeDrag::PaneScrollbar {
                            hit,
                            grab_row_offset,
                            last_sent_offset: None,
                            last_sent_at: None,
                        });
                    } else if let Some(offset) = Self::pane_scrollbar_offset(&hit, mouse.row, None)
                    {
                        self.push_pane_scroll_offset(hit.pane_id, offset, outcome);
                    }
                    return;
                }
                let pane_hit = self
                    .hits
                    .panes
                    .iter()
                    .find(|hit| super::contains(hit.rect, point))
                    .cloned();
                if let Some(hit) = pane_hit {
                    if let Some(mode) = self
                        .copy_mode
                        .as_mut()
                        .filter(|mode| mode.pane_id == hit.pane_id)
                    {
                        mode.selection = None;
                        mode.viewport.clamp_cursor();
                    }
                    if hit.mouse_reporting && super::contains(hit.inner_rect, point) {
                        self.forward_pane_press(
                            hit.clone(),
                            MouseButton::Left,
                            mouse,
                            pixels,
                            outcome,
                        );
                    } else if super::contains(hit.inner_rect, point) {
                        let click = PaneClick {
                            pane_id: hit.pane_id.clone(),
                            viewport_row: mouse.row.saturating_sub(hit.inner_rect.y),
                            col: mouse.column.saturating_sub(hit.inner_rect.x),
                            at: std::time::Instant::now(),
                        };
                        if mouse.modifiers.is_empty()
                            && previous_pane_click
                                .as_ref()
                                .is_some_and(|previous| previous.is_double_click_for(&click))
                        {
                            self.request_word_selection(
                                &hit,
                                click.viewport_row,
                                click.col,
                                outcome,
                            );
                        } else {
                            if mouse.modifiers.is_empty() {
                                self.selection.last_click = Some(click);
                            }
                            self.selection.range = Some(crate::selection::Selection::anchor(
                                hit.pane_id.clone(),
                                mouse.row.saturating_sub(hit.inner_rect.y),
                                mouse.column.saturating_sub(hit.inner_rect.x),
                                hit.scroll,
                            ));
                        }
                    }
                    self.focus_pane(hit.pane_id, outcome);
                }
            }
            MouseEventKind::Down(MouseButton::Middle) => {
                if let Some(hit) = self
                    .hits
                    .panes
                    .iter()
                    .find(|hit| super::contains(hit.inner_rect, point) && hit.mouse_reporting)
                    .cloned()
                {
                    self.forward_pane_press(hit, MouseButton::Middle, mouse, pixels, outcome);
                }
            }
            MouseEventKind::Up(MouseButton::Left | MouseButton::Middle)
            | MouseEventKind::Drag(MouseButton::Left | MouseButton::Middle) => {}
            MouseEventKind::Moved => {
                if let Some(hit) = self
                    .hits
                    .panes
                    .iter()
                    .find(|hit| super::contains(hit.inner_rect, point) && hit.mouse_reporting)
                    .cloned()
                {
                    self.push_pane_mouse_event(&hit, mouse, pixels, outcome);
                }
            }
            MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {
                if let Some(hit) = self
                    .hits
                    .panes
                    .iter()
                    .find(|hit| super::contains(hit.inner_rect, point))
                    .cloned()
                {
                    if self.focused_pane_id().as_deref() != Some(hit.pane_id.as_str()) {
                        self.focus_pane(hit.pane_id.clone(), outcome);
                    }
                    self.push_pane_mouse_event(&hit, mouse, pixels, outcome);
                }
            }
            _ => {}
        }
    }

    fn forward_pane_press(
        &mut self,
        hit: PaneHit,
        button: MouseButton,
        mouse: MouseEvent,
        pixels: Option<Pixels>,
        outcome: &mut InputOutcome,
    ) {
        let position = self.push_pane_mouse_event(&hit, mouse, pixels, outcome);
        self.pane_mouse_gesture = Some(PaneMouseGesture {
            hit,
            button,
            last_position: position,
            last_modifiers: mouse.modifiers,
        });
    }

    fn push_pane_mouse_event(
        &self,
        hit: &PaneHit,
        mouse: MouseEvent,
        pixels: Option<Pixels>,
        outcome: &mut InputOutcome,
    ) -> MousePosition {
        let mut position = MousePosition::cell(
            mouse.column.saturating_sub(hit.inner_rect.x),
            mouse.row.saturating_sub(hit.inner_rect.y),
        );
        if hit.sgr_pixel_mouse {
            position.pixels = pixels.and_then(|pixels| {
                pane_pixels(
                    pixels,
                    (mouse.column, mouse.row),
                    hit.inner_rect,
                    hit.pixel_width,
                    hit.pixel_height,
                )
            });
        }
        self.send_pane_mouse(hit, mouse.kind, position, mouse.modifiers, outcome);
        position
    }

    pub(super) fn send_pane_mouse(
        &self,
        hit: &PaneHit,
        kind: MouseEventKind,
        position: MousePosition,
        modifiers: crossterm::event::KeyModifiers,
        outcome: &mut InputOutcome,
    ) {
        push_pane_event(
            hit.pane_id.clone(),
            PaneInput::Mouse {
                kind,
                position,
                modifiers,
                lines: self.config.mouse_scroll_lines.min(u16::MAX as usize) as u16,
            },
            outcome,
        );
    }
}
