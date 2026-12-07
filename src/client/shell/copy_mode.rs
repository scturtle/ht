use std::collections::VecDeque;

use super::*;
use crossterm::event::{KeyCode, KeyModifiers};

enum CopyViewportLine {
    Top,
    Middle,
    Bottom,
}

impl CopyViewportLine {
    fn row_offset(self, last_row: u32) -> u32 {
        match self {
            Self::Top => 0,
            Self::Middle => last_row / 2,
            Self::Bottom => last_row,
        }
    }
}

impl ClientCopyModeState {
    pub(super) fn invalidate_search_results(&mut self) {
        self.search_matches.clear();
        self.search_total = 0;
        self.search_current = None;
        self.search_current_global = None;
        self.search_generation = self.search_generation.saturating_add(1);
        self.copy_after_search = false;
    }

    fn last_row(&self, height: u16) -> u32 {
        u32::try_from(
            self.max_offset_from_bottom
                .saturating_add(usize::from(height))
                .saturating_sub(1),
        )
        .unwrap_or(u32::MAX)
    }

    pub(super) fn viewport_top(&self) -> u32 {
        self.viewport_top_at(self.offset_from_bottom)
    }

    fn viewport_top_at(&self, offset_from_bottom: usize) -> u32 {
        let top = self
            .max_offset_from_bottom
            .saturating_sub(offset_from_bottom);
        u32::try_from(top).unwrap_or(u32::MAX)
    }
}

#[derive(Default)]
pub(super) struct CopyPipeline {
    generation: u64,
    pub(super) in_flight: bool,
    operations: VecDeque<ClientCopyOperation>,
    pub(super) input: VecDeque<crate::input::TerminalKey>,
}

impl CopyPipeline {
    pub(super) fn reset(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.in_flight = false;
        self.clear_queues();
    }

    fn clear_queues(&mut self) {
        self.operations.clear();
        self.input.clear();
    }

    fn has_queued_search(&self) -> bool {
        self.operations
            .iter()
            .any(|op| matches!(op, ClientCopyOperation::Search { .. }))
    }
}

impl ClientShellState {
    pub(super) fn enter_copy_mode(&mut self, outcome: &mut ClientShellInput) -> bool {
        let pane_id = match self.focused_pane_id() {
            Some(pane_id) => pane_id,
            None => return false,
        };
        if self
            .copy_mode
            .as_ref()
            .is_some_and(|copy_mode| copy_mode.pane_id == pane_id)
        {
            self.mode = ClientShellMode::Copy;
            return true;
        }
        if self.copy_mode.is_some() {
            self.exit_copy_mode(false, outcome);
        }
        let Some(hit) = self
            .hits
            .panes
            .iter()
            .find(|hit| hit.pane_id == pane_id)
            .cloned()
        else {
            return false;
        };
        let Some(metrics) = hit.scroll else {
            return false;
        };
        let viewport_top = metrics
            .max_offset_from_bottom
            .saturating_sub(metrics.offset_from_bottom)
            .min(u32::MAX as usize) as u32;
        let cursor = self
            .pane_surface
            .as_ref()
            .and_then(|surface| {
                let pane = surface.panes.iter().find(|pane| pane.pane_id == pane_id)?;
                let cursor = surface
                    .frame
                    .cursor
                    .as_ref()
                    .filter(|cursor| cursor.visible)?;
                let inner = pane.inner_rect;
                (cursor.x >= inner.x
                    && cursor.x < inner.x.saturating_add(inner.width)
                    && cursor.y >= inner.y
                    && cursor.y < inner.y.saturating_add(inner.height))
                .then_some(crate::actions::PaneTextPoint {
                    row: viewport_top.saturating_add(u32::from(cursor.y - inner.y)),
                    col: cursor.x - inner.x,
                })
            })
            .unwrap_or(crate::actions::PaneTextPoint {
                row: viewport_top
                    .saturating_add(u32::from(hit.inner_rect.height.saturating_sub(1))),
                col: 0,
            });
        self.selection = None;
        self.stop_selection_autoscroll();
        self.selection_highlight_clear_deadline = None;
        self.copy_pipeline.reset();
        let (content_revision, alternate_screen_active) = self
            .pane_surface
            .as_ref()
            .and_then(|surface| surface.panes.iter().find(|pane| pane.pane_id == pane_id))
            .map_or((0, false), |pane| {
                (pane.content_revision, pane.alternate_screen_active)
            });
        self.copy_mode = Some(ClientCopyModeState {
            pane_id,
            content_revision,
            geometry: (hit.inner_rect.width, hit.inner_rect.height),
            alternate_screen_active,
            cursor,
            offset_from_bottom: metrics.offset_from_bottom,
            max_offset_from_bottom: metrics.max_offset_from_bottom,
            selection: None,
            search_prompt: None,
            search_query: String::new(),
            search_direction: None,
            search_matches: Vec::new(),
            search_total: 0,
            search_current: None,
            search_current_global: None,
            search_generation: 0,
            copy_after_search: false,
        });
        self.mode = ClientShellMode::Copy;
        true
    }

    pub(super) fn route_copy_mode_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        use crate::actions::PaneCopyMotion;

        if self.route_copy_search_prompt_key(key, outcome) {
            return;
        }
        match key.code {
            KeyCode::Esc => {
                let should_clear = self.copy_mode.as_ref().is_some_and(|copy_mode| {
                    copy_mode.selection.is_some()
                        || !copy_mode.search_query.is_empty()
                        || !copy_mode.search_matches.is_empty()
                        || copy_mode.search_direction.is_some()
                });
                if should_clear {
                    if let Some(copy_mode) = self.copy_mode.as_mut() {
                        copy_mode.selection = None;
                        copy_mode.search_query.clear();
                        copy_mode.search_direction = None;
                        copy_mode.invalidate_search_results();
                    }
                    self.selection = None;
                } else {
                    self.exit_copy_mode(false, outcome);
                }
                outcome.repaint = true;
                return;
            }
            KeyCode::Enter => {
                if !self.defer_copy_until_search_result() {
                    self.exit_copy_mode(true, outcome);
                }
                return;
            }
            KeyCode::Left => return self.request_copy_motion(PaneCopyMotion::Left, outcome),
            KeyCode::Right => return self.request_copy_motion(PaneCopyMotion::Right, outcome),
            KeyCode::Down => return self.move_copy_cursor_row(1, outcome),
            KeyCode::Up => return self.move_copy_cursor_row(-1, outcome),
            KeyCode::PageUp => return self.move_copy_page(-1, false, outcome),
            KeyCode::PageDown => return self.move_copy_page(1, false, outcome),
            KeyCode::Home => {
                self.set_copy_cursor_col(0);
                self.sync_copy_selection();
                outcome.repaint = true;
                return;
            }
            KeyCode::End => return self.request_copy_motion(PaneCopyMotion::LineEnd, outcome),
            KeyCode::Char(c @ ('b' | 'f' | 'u' | 'd'))
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                let direction = if matches!(c, 'b' | 'u') { -1 } else { 1 };
                return self.move_copy_page(direction, matches!(c, 'u' | 'd'), outcome);
            }
            KeyCode::Char(c @ ('e' | 'y')) if key.modifiers == KeyModifiers::CONTROL => {
                return self.scroll_copy_line(if c == 'e' { 1 } else { -1 }, outcome);
            }
            _ => {}
        }

        let Some(command) = crate::copy_mode::copy_mode_command_char(key.clone()) else {
            return;
        };
        match command {
            'q' => self.exit_copy_mode(false, outcome),
            'y' => {
                if !self.defer_copy_until_search_result() {
                    self.exit_copy_mode(true, outcome);
                }
            }
            'v' | ' ' => self.begin_copy_selection(false),
            'V' => self.begin_copy_selection(true),
            'h' => self.request_copy_motion(PaneCopyMotion::Left, outcome),
            'j' => self.move_copy_cursor_row(1, outcome),
            'k' => self.move_copy_cursor_row(-1, outcome),
            'l' => self.request_copy_motion(PaneCopyMotion::Right, outcome),
            'J' => self.scroll_copy_line(1, outcome),
            'K' => self.scroll_copy_line(-1, outcome),
            'H' => self.move_copy_to_viewport_line(CopyViewportLine::Top),
            'M' => self.move_copy_to_viewport_line(CopyViewportLine::Middle),
            'L' => self.move_copy_to_viewport_line(CopyViewportLine::Bottom),
            'z' => self.center_copy_cursor(outcome),
            'g' => self.move_copy_history(true, outcome),
            'G' => self.move_copy_history(false, outcome),
            '0' => {
                self.set_copy_cursor_col(0);
                self.sync_copy_selection();
                outcome.repaint = true;
            }
            '$' => self.request_copy_motion(PaneCopyMotion::LineEnd, outcome),
            '^' => self.request_copy_motion(PaneCopyMotion::FirstNonBlank, outcome),
            '/' => self.open_copy_search(crate::actions::PaneCopySearchDirection::Forward),
            '?' => self.open_copy_search(crate::actions::PaneCopySearchDirection::Backward),
            'n' => self.repeat_copy_search(false, outcome),
            'N' => self.repeat_copy_search(true, outcome),
            'w' => self.request_copy_motion(PaneCopyMotion::NextWordStart, outcome),
            'b' => self.request_copy_motion(PaneCopyMotion::PreviousWordStart, outcome),
            'e' => self.request_copy_motion(PaneCopyMotion::NextWordEnd, outcome),
            'W' => self.request_copy_motion(PaneCopyMotion::NextBigWordStart, outcome),
            'B' => self.request_copy_motion(PaneCopyMotion::PreviousBigWordStart, outcome),
            'E' => self.request_copy_motion(PaneCopyMotion::NextBigWordEnd, outcome),
            '{' => self.request_copy_motion(PaneCopyMotion::PreviousParagraph, outcome),
            '}' => self.request_copy_motion(PaneCopyMotion::NextParagraph, outcome),
            _ => return,
        }
        outcome.repaint = true;
    }

    fn route_copy_search_prompt_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return false;
        };
        let Some(prompt) = copy_mode.search_prompt.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => copy_mode.search_prompt = None,
            KeyCode::Enter => {
                let query = prompt.query.to_string();
                let direction = prompt.direction;
                copy_mode.search_prompt = None;
                self.request_copy_search(query, direction, false, outcome);
            }
            _ => {
                prompt.query.handle_key(key);
            }
        }
        outcome.repaint = true;
        true
    }

    pub(super) fn insert_copy_search_text(&mut self, text: &str) -> bool {
        if self.mode != ClientShellMode::Copy || self.overlay.is_some() {
            return false;
        }
        let Some(prompt) = self
            .copy_mode
            .as_mut()
            .and_then(|copy_mode| copy_mode.search_prompt.as_mut())
        else {
            return false;
        };
        prompt.query.insert(text);
        true
    }

    fn open_copy_search(&mut self, direction: crate::actions::PaneCopySearchDirection) {
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return;
        };
        copy_mode.search_prompt = Some(ClientCopySearchPrompt {
            direction,
            query: TextEditor::default(),
        });
    }

    fn repeat_copy_search(&mut self, reverse: bool, outcome: &mut ClientShellInput) {
        let Some(copy_mode) = self.copy_mode.as_ref() else {
            return;
        };
        if copy_mode.search_query.is_empty() {
            return;
        }
        let Some(direction) = copy_mode.search_direction else {
            return;
        };
        let direction = if reverse {
            match direction {
                crate::actions::PaneCopySearchDirection::Forward => {
                    crate::actions::PaneCopySearchDirection::Backward
                }
                crate::actions::PaneCopySearchDirection::Backward => {
                    crate::actions::PaneCopySearchDirection::Forward
                }
            }
        } else {
            direction
        };
        self.request_copy_search(copy_mode.search_query.clone(), direction, true, outcome);
    }

    fn defer_copy_until_search_result(&mut self) -> bool {
        let Some(copy_mode) = self.copy_mode.as_ref() else {
            return false;
        };
        let pane_id = copy_mode.pane_id.clone();
        let generation = copy_mode.search_generation;
        let pending = self.pending_requests.values().any(|pending| {
            matches!(
                &pending.kind,
                PendingEndpointKind::CopySearch {
                    pane_id: pending_pane,
                    generation: pending_generation,
                    ..
                } if pending_pane == &pane_id && *pending_generation == generation
            )
        }) || self.copy_pipeline.has_queued_search();
        if pending {
            if let Some(copy_mode) = self.copy_mode.as_mut() {
                copy_mode.copy_after_search = true;
            }
        }
        pending
    }

    fn request_copy_search(
        &mut self,
        query: String,
        direction: crate::actions::PaneCopySearchDirection,
        repeat: bool,
        outcome: &mut ClientShellInput,
    ) {
        if query.is_empty() || self.copy_mode.is_none() {
            return;
        }
        self.copy_pipeline
            .operations
            .push_back(ClientCopyOperation::Search {
                query,
                direction,
                repeat,
            });
        self.dispatch_next_copy_operation(outcome);
    }

    pub(super) fn apply_copy_search_result(
        &mut self,
        pane_id: &str,
        origin: crate::actions::PaneTextPoint,
        query: String,
        direction: crate::actions::PaneCopySearchDirection,
        repeat: bool,
        generation: u64,
        result: ClientCopySearchResult,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let search_queued = self.copy_pipeline.has_queued_search();
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return false;
        };
        if copy_mode.pane_id != pane_id
            || copy_mode.cursor != origin
            || copy_mode.content_revision != result.content_revision
            || copy_mode.search_generation != generation
        {
            return false;
        }
        let current = result.current.filter(|index| *index < result.matches.len());
        copy_mode.search_query = query;
        if !repeat {
            copy_mode.search_direction = Some(direction);
        }
        copy_mode.search_matches = result.matches;
        copy_mode.search_total = result.total;
        copy_mode.search_current = current;
        copy_mode.search_current_global = result.current_global;
        let target = current.and_then(|index| copy_mode.search_matches.get(index).copied());
        let copy_after_search = if search_queued {
            false
        } else {
            std::mem::take(&mut copy_mode.copy_after_search)
        };
        if let Some(target) = target {
            copy_mode.cursor = target.start;
            self.reveal_copy_cursor(outcome, true);
            self.sync_copy_selection();
        }
        if copy_after_search {
            self.exit_copy_mode(true, outcome);
        }
        outcome.repaint = true;
        true
    }

    pub(super) fn complete_copy_operation(
        &mut self,
        session_generation: u64,
        continue_queue: bool,
        outcome: &mut ClientShellInput,
    ) {
        if self.copy_pipeline.generation != session_generation {
            return;
        }
        self.copy_pipeline.in_flight = false;
        if continue_queue && self.copy_mode.is_some() {
            self.dispatch_next_copy_operation(outcome);
            self.dispatch_queued_copy_input(outcome);
        } else {
            self.copy_pipeline.clear_queues();
        }
    }

    fn dispatch_queued_copy_input(&mut self, outcome: &mut ClientShellInput) {
        while !self.copy_pipeline.in_flight {
            let Some(key) = self.copy_pipeline.input.pop_front() else {
                return;
            };
            self.handle_key(key, outcome);
        }
    }

    pub(super) fn cancel_deferred_copy_after_search(&mut self, generation: u64) {
        if let Some(copy_mode) = self
            .copy_mode
            .as_mut()
            .filter(|copy_mode| copy_mode.search_generation == generation)
        {
            copy_mode.copy_after_search = false;
        }
    }

    fn copy_hit(&self) -> Option<&PaneHit> {
        let id = &self.copy_mode.as_ref()?.pane_id;
        self.hits.panes.iter().find(|hit| &hit.pane_id == id)
    }

    fn move_copy_cursor_row(&mut self, row_delta: i16, outcome: &mut ClientShellInput) {
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return;
        };
        let next = copy_mode
            .cursor
            .row
            .saturating_add_signed(i32::from(row_delta));
        copy_mode.cursor.row = if row_delta > 0 {
            next.min(copy_mode.last_row(copy_mode.geometry.1))
        } else {
            next
        };
        self.reveal_copy_cursor(outcome, false);
        self.sync_copy_selection();
        outcome.repaint = true;
    }

    fn copy_viewport_last_row_offset(&self) -> u32 {
        let Some(copy_mode) = self.copy_mode.as_ref() else {
            return 0;
        };
        // With a top tab bar or mobile header the mode bar can cover the pane's last row.
        let bar_covers_last_row = self.last_composed_size.is_some_and(|(cols, rows)| {
            let layout = self.layout(cols, rows);
            if self.tab_bar_mode_hint(layout, Some(copy_mode)).is_some() {
                return false;
            }
            let area = self.footer_mode_bar_area(layout);
            !area.is_empty()
                && self.hits.panes.iter().any(|hit| {
                    hit.pane_id == copy_mode.pane_id && hit.inner_rect.bottom() == area.bottom()
                })
        });
        u32::from(
            copy_mode
                .geometry
                .1
                .saturating_sub(1 + u16::from(bar_covers_last_row)),
        )
    }

    fn scroll_copy_line(&mut self, direction: i8, outcome: &mut ClientShellInput) {
        let last_row = self.copy_viewport_last_row_offset();
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return;
        };
        let offset = if direction < 0 {
            copy_mode
                .offset_from_bottom
                .saturating_add(1)
                .min(copy_mode.max_offset_from_bottom)
        } else {
            copy_mode.offset_from_bottom.saturating_sub(1)
        };
        if offset == copy_mode.offset_from_bottom {
            return;
        }
        // Keep the same content row whenever it is still visible in the new viewport.
        let top = copy_mode.viewport_top_at(offset);
        copy_mode.cursor.row = copy_mode
            .cursor
            .row
            .clamp(top, top.saturating_add(last_row));
        self.set_copy_viewport_offset(offset, outcome);
        self.sync_copy_selection();
        outcome.repaint = true;
    }

    fn move_copy_to_viewport_line(&mut self, line: CopyViewportLine) {
        let row_offset = line.row_offset(self.copy_viewport_last_row_offset());
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return;
        };
        let top = copy_mode.viewport_top();
        copy_mode.cursor.row = top.saturating_add(row_offset);
        copy_mode.cursor.col = 0;
        self.sync_copy_selection();
    }

    fn center_copy_cursor(&mut self, outcome: &mut ClientShellInput) {
        let middle = CopyViewportLine::Middle.row_offset(self.copy_viewport_last_row_offset());
        let Some(copy_mode) = self.copy_mode.as_ref() else {
            return;
        };
        let top = copy_mode.cursor.row.saturating_sub(middle) as usize;
        let offset = copy_mode.max_offset_from_bottom.saturating_sub(top);
        self.set_copy_viewport_offset(offset, outcome);
    }

    fn set_copy_viewport_offset(&mut self, offset: usize, outcome: &mut ClientShellInput) {
        if let Some(copy_mode) = self
            .copy_mode
            .as_mut()
            .filter(|mode| mode.offset_from_bottom != offset)
        {
            copy_mode.offset_from_bottom = offset;
            let pane_id = copy_mode.pane_id.clone();
            self.push_pane_scroll_offset(pane_id, offset, outcome);
        }
    }

    fn move_copy_page(&mut self, direction: i8, half_page: bool, outcome: &mut ClientShellInput) {
        let Some(height) = self.copy_hit().map(|h| h.inner_rect.height) else {
            return;
        };
        let lines = crate::copy_mode::copy_mode_page_lines(height, half_page);
        let Some(mode) = self.copy_mode.as_mut() else {
            return;
        };
        if direction < 0 {
            mode.cursor.row = mode.cursor.row.saturating_sub(lines as u32);
            mode.offset_from_bottom = mode
                .offset_from_bottom
                .saturating_add(lines)
                .min(mode.max_offset_from_bottom);
        } else {
            mode.cursor.row = mode
                .cursor
                .row
                .saturating_add(lines as u32)
                .min(mode.last_row(height));
            mode.offset_from_bottom = mode.offset_from_bottom.saturating_sub(lines);
        }
        self.scroll_to_copy_position(outcome);
    }

    fn move_copy_history(&mut self, top: bool, outcome: &mut ClientShellInput) {
        let Some(height) = self.copy_hit().map(|h| h.inner_rect.height) else {
            return;
        };
        let Some(mode) = self.copy_mode.as_mut() else {
            return;
        };
        (mode.cursor.row, mode.offset_from_bottom) = if top {
            (0, mode.max_offset_from_bottom)
        } else {
            (mode.last_row(height), 0)
        };
        self.scroll_to_copy_position(outcome);
    }

    fn scroll_to_copy_position(&mut self, outcome: &mut ClientShellInput) {
        if let Some(mode) = self.copy_mode.as_ref() {
            self.push_pane_scroll_offset(mode.pane_id.clone(), mode.offset_from_bottom, outcome);
            self.sync_copy_selection();
            outcome.repaint = true;
        }
    }

    fn set_copy_cursor_col(&mut self, col: u16) {
        if let Some(copy_mode) = self.copy_mode.as_mut() {
            copy_mode.cursor.col = col;
        }
    }

    fn reveal_copy_cursor(&mut self, outcome: &mut ClientShellInput, avoid_mode_bar: bool) {
        let Some(mode) = self.copy_mode.as_ref() else {
            return;
        };
        let last = if avoid_mode_bar {
            self.copy_viewport_last_row_offset()
        } else {
            u32::from(mode.geometry.1.saturating_sub(1))
        };
        let top = mode
            .viewport_top()
            .clamp(mode.cursor.row.saturating_sub(last), mode.cursor.row);
        self.set_copy_viewport_offset(
            mode.max_offset_from_bottom.saturating_sub(top as usize),
            outcome,
        );
    }

    fn begin_copy_selection(&mut self, linewise: bool) {
        let width = self.copy_hit().map(|hit| hit.inner_rect.width);
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return;
        };
        let end_col = width.unwrap_or(copy_mode.geometry.0).saturating_sub(1);
        if linewise {
            copy_mode.selection = Some(ClientCopySelection::Linewise {
                anchor_row: copy_mode.cursor.row,
            });
            self.selection = Some(crate::selection::Selection::line_range(
                copy_mode.pane_id.clone(),
                copy_mode.cursor.row,
                copy_mode.cursor.row,
                end_col,
            ));
        } else {
            copy_mode.selection = Some(ClientCopySelection::Character {
                anchor: copy_mode.cursor,
            });
            self.selection = Some(crate::selection::Selection::absolute_anchor(
                copy_mode.pane_id.clone(),
                (copy_mode.cursor.row, copy_mode.cursor.col),
            ));
        }
    }

    pub(super) fn sync_copy_selection(&mut self) {
        let Some(copy_mode) = self.copy_mode.as_ref() else {
            return;
        };
        let Some(selection) = copy_mode.selection else {
            return;
        };
        self.selection = Some(match selection {
            ClientCopySelection::Character { anchor } => {
                crate::selection::Selection::absolute_range(
                    copy_mode.pane_id.clone(),
                    (anchor.row, anchor.col),
                    (copy_mode.cursor.row, copy_mode.cursor.col),
                )
            }
            ClientCopySelection::Linewise { anchor_row } => {
                crate::selection::Selection::line_range(
                    copy_mode.pane_id.clone(),
                    anchor_row,
                    copy_mode.cursor.row,
                    self.copy_hit()
                        .map_or(copy_mode.geometry.0, |hit| hit.inner_rect.width)
                        .saturating_sub(1),
                )
            }
        });
    }

    fn request_copy_motion(
        &mut self,
        motion: crate::actions::PaneCopyMotion,
        outcome: &mut ClientShellInput,
    ) {
        if self.copy_mode.is_none() {
            return;
        }
        self.copy_pipeline
            .operations
            .push_back(ClientCopyOperation::Motion(motion));
        self.dispatch_next_copy_operation(outcome);
    }

    pub(super) fn dispatch_next_copy_operation(&mut self, outcome: &mut ClientShellInput) {
        if self.copy_pipeline.in_flight {
            return;
        }
        while let Some(operation) = self.copy_pipeline.operations.pop_front() {
            let Some(copy_mode) = self.copy_mode.as_mut() else {
                self.copy_pipeline.clear_queues();
                return;
            };
            let session_generation = self.copy_pipeline.generation;
            let pane_id = copy_mode.pane_id.clone();
            let origin = copy_mode.cursor;
            let (method, kind) = match operation {
                ClientCopyOperation::Motion(motion) => (
                    crate::actions::Action::PaneCopyMotion(crate::actions::PaneCopyMotionParams {
                        pane_id: pane_id.clone(),
                        cursor: origin,
                        motion,
                        content_revision: Some(copy_mode.content_revision),
                    }),
                    PendingEndpointKind::CopyMotion {
                        pane_id,
                        origin,
                        session_generation,
                    },
                ),
                ClientCopyOperation::Search {
                    query,
                    direction,
                    repeat,
                } => {
                    if query.is_empty() {
                        continue;
                    }
                    copy_mode.search_generation = copy_mode.search_generation.saturating_add(1);
                    let generation = copy_mode.search_generation;
                    let previous = repeat
                        .then(|| {
                            copy_mode
                                .search_current
                                .and_then(|index| copy_mode.search_matches.get(index).copied())
                                .filter(|text_match| text_match.start == copy_mode.cursor)
                        })
                        .flatten();
                    (
                        crate::actions::Action::PaneCopySearch(
                            crate::actions::PaneCopySearchParams {
                                pane_id: pane_id.clone(),
                                query: query.clone(),
                                direction,
                                cursor: origin,
                                content_revision: copy_mode.content_revision,
                                previous,
                            },
                        ),
                        PendingEndpointKind::CopySearch {
                            pane_id,
                            origin,
                            query,
                            direction,
                            repeat,
                            generation,
                            session_generation,
                        },
                    )
                }
            };
            self.copy_pipeline.in_flight = true;
            if !self.push_endpoint_method_with_kind(method, kind, outcome) {
                self.copy_pipeline.in_flight = false;
            }
            return;
        }
    }

    pub(super) fn apply_copy_motion_target(
        &mut self,
        pane_id: &str,
        origin: crate::actions::PaneTextPoint,
        cursor: crate::actions::PaneTextPoint,
        content_revision: u64,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return false;
        };
        if copy_mode.pane_id != pane_id
            || copy_mode.cursor != origin
            || copy_mode.content_revision != content_revision
        {
            return false;
        }
        copy_mode.cursor = cursor;
        self.reveal_copy_cursor(outcome, false);
        self.sync_copy_selection();
        outcome.repaint = true;
        true
    }

    pub(super) fn exit_copy_mode(&mut self, copy: bool, outcome: &mut ClientShellInput) {
        let live_selection = self
            .selection
            .as_ref()
            .is_some_and(crate::selection::Selection::is_visible);
        if copy && !live_selection {
            if let Some((pane_id, text_match)) = self.copy_mode.as_ref().and_then(|copy_mode| {
                copy_mode
                    .search_current
                    .and_then(|index| copy_mode.search_matches.get(index).copied())
                    .map(|text_match| (copy_mode.pane_id.clone(), text_match))
            }) {
                self.selection = Some(crate::selection::Selection::absolute_range(
                    pane_id,
                    (text_match.start.row, text_match.start.col),
                    (text_match.end.row, text_match.end.col),
                ));
            }
        }
        let Some(copy_mode) = self.copy_mode.take() else {
            return;
        };
        self.copy_pipeline.reset();
        if copy
            && self
                .selection
                .as_ref()
                .is_some_and(crate::selection::Selection::is_visible)
        {
            // A visible explicit selection is live. If the fallback above supplied
            // a search match, retain the revision that established its boundaries.
            self.request_selection_copy(outcome, live_selection);
        }
        self.selection = None;
        self.selection_highlight_clear_deadline = None;
        self.push_pane_scroll_offset(copy_mode.pane_id, 0, outcome);
        self.mode = ClientShellMode::Terminal;
        outcome.repaint = true;
    }
}
