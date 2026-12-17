//! Copy session lifecycle, viewport motion, selection and search.
use super::*;
use crate::actions::{PaneTextPoint, ScrollTarget};
use crate::selection::Selection;
use crossterm::event::{KeyCode, KeyModifiers};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Absolute buffer coordinates, independent of layout hit-testing and PTY reads.
pub(super) struct CopyViewport {
    pub cursor: PaneTextPoint,
    pub width: u16,
    pub height: u16,
    pub top: u32,
    pub history_rows: u32,
}

#[derive(Clone, Copy)]
enum Motion {
    Row(i32),
    Page { direction: i32, half: bool },
    Scroll(i32),
    Wheel(i32),
    FirstColumn,
    High,
    Middle,
    Low,
    Center,
    Top,
    Bottom,
    Target(PaneTextPoint),
    Match(PaneTextPoint),
}

impl Motion {
    fn extends_selection(self) -> bool {
        !matches!(self, Self::Wheel(_) | Self::Center)
    }
}

impl CopyViewport {
    pub fn new(width: u16, height: u16, history: u64, offset: u64, (row, col): (u16, u16)) -> Self {
        let mut view = Self {
            width,
            height,
            top: 0,
            history_rows: 0,
            cursor: PaneTextPoint {
                row: u32::from(row),
                col,
            },
        };
        view.observe(history, offset, false);
        view
    }

    pub fn offset(&self) -> u32 {
        self.history_rows - self.top
    }

    fn last(&self) -> u32 {
        u32::from(self.height.saturating_sub(1))
    }

    fn end(&self) -> u32 {
        self.history_rows.saturating_add(self.last())
    }

    pub fn screen_row(&self) -> Option<u16> {
        let row = self.cursor.row.checked_sub(self.top)?;
        (row < u32::from(self.height)).then_some(row as u16)
    }

    /// The user has already projected their own movements. A free cursor
    /// follows the screen, but a selected endpoint stays on the same text.
    pub fn observe(&mut self, history: u64, offset: u64, selecting: bool) {
        let row = self.cursor.row.saturating_sub(self.top);
        self.history_rows = u32::try_from(history).unwrap_or(u32::MAX);
        self.top = u32::try_from(history.saturating_sub(offset)).unwrap_or(u32::MAX);
        if !selecting {
            self.cursor.row = self.top.saturating_add(row.min(self.last()));
            self.cursor.col = self.cursor.col.min(self.width.saturating_sub(1));
        }
    }

    pub fn clamp_cursor(&mut self) {
        self.cursor.row = self
            .cursor
            .row
            .clamp(self.top, self.top.saturating_add(self.last()));
    }

    fn reveal(&mut self, last: u32) {
        self.top = self
            .top
            .clamp(self.cursor.row.saturating_sub(last), self.cursor.row)
            .min(self.history_rows);
    }

    fn scroll_lines(&mut self, rows: i32, last: u32, clamp_cursor: bool) {
        let top = self.top.saturating_add_signed(rows).min(self.history_rows);
        if top != self.top && clamp_cursor {
            self.cursor.row = self.cursor.row.clamp(top, top.saturating_add(last));
        }
        self.top = top;
    }

    /// `last` excludes any row covered by a mode bar for motions that need it.
    fn apply(&mut self, motion: Motion, last: u32, selecting: bool) -> Option<ScrollTarget> {
        use Motion::*;
        let old_top = self.top;
        match motion {
            Row(delta) => {
                let visible = self.screen_row().is_some();
                self.cursor.row = self.cursor.row.saturating_add_signed(delta).min(self.end());
                // A live selection can be outside the viewport. One key must
                // not drag the viewport back through all intervening output.
                if visible {
                    self.reveal(last);
                }
            }
            Page { direction, half } => {
                let rows =
                    crate::copy_mode::copy_mode_page_lines(self.height, half) as i32 * direction;
                self.cursor.row = self.cursor.row.saturating_add_signed(rows).min(self.end());
                self.top = self.top.saturating_add_signed(rows).min(self.history_rows);
            }
            Scroll(rows) => self.scroll_lines(rows, last, true),
            // The wheel pans past a keyboard selection without moving either endpoint.
            Wheel(rows) => self.scroll_lines(rows, last, !selecting),
            FirstColumn => self.cursor.col = 0,
            High | Middle | Low => {
                let row = match motion {
                    High => 0,
                    Middle => last / 2,
                    _ => last,
                };
                self.cursor = PaneTextPoint {
                    row: self.top.saturating_add(row),
                    col: 0,
                };
            }
            Center => {
                self.top = self
                    .cursor
                    .row
                    .saturating_sub(last / 2)
                    .min(self.history_rows)
            }
            Top => {
                self.cursor.row = 0;
                self.top = 0;
                return Some(ScrollTarget::Top);
            }
            Bottom => {
                self.cursor.row = self.end();
                self.top = self.history_rows;
                return Some(ScrollTarget::Bottom);
            }
            Target(point) | Match(point) => {
                self.cursor = point;
                self.reveal(last);
            }
        }
        (self.top != old_top).then_some(ScrollTarget::Delta(self.top as isize - old_top as isize))
    }
}

#[derive(Default, PartialEq, Eq)]
enum CopyWait {
    #[default]
    Ready,
    Viewport,
    Endpoint,
}

#[derive(Default)]
pub(super) struct CopyPipeline {
    // Reject old motion/search replies before they affect notices or release queued keys.
    pub(super) generation: u64,
    wait: CopyWait,
    pub(super) input: VecDeque<crate::input::TerminalKey>,
}

impl CopyPipeline {
    pub(super) fn reset(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.wait = CopyWait::Ready;
        self.input.clear();
    }

    pub(super) fn awaiting_viewport(&self) -> bool {
        self.wait == CopyWait::Viewport
    }

    pub(super) fn busy(&self) -> bool {
        self.wait != CopyWait::Ready
    }
}

impl ShellState {
    pub(super) fn enter_copy_mode(&mut self, outcome: &mut InputOutcome) -> bool {
        let pane_id = match self.focused_pane_id() {
            Some(pane_id) => pane_id,
            None => return false,
        };
        if self
            .copy_mode
            .as_ref()
            .is_some_and(|copy_mode| copy_mode.pane_id == pane_id)
        {
            self.mode = ShellMode::Copy;
            return true;
        }
        if self.copy_mode.is_some() {
            self.exit_copy_mode(false, outcome);
        }
        let Some(mode) = self.copy_state_from_surface(&pane_id) else {
            return false;
        };
        self.selection.discard_range();
        self.copy_pipeline.reset();
        if self.pane_scroll.has_target(&pane_id) {
            self.copy_pipeline.wait = CopyWait::Viewport;
        }
        self.push_endpoint_method(
            crate::actions::Action::PaneCopyEnter(crate::actions::PaneTarget { pane_id }),
            outcome,
        );
        self.copy_mode = Some(mode);
        self.mode = ShellMode::Copy;
        true
    }

    fn copy_state_from_surface(&self, pane_id: &str) -> Option<CopyModeState> {
        let surface = self.surface.as_ref()?;
        if surface.projection_revision != self.endpoint.snapshot.as_ref()?.revision {
            return None;
        }
        let pane = surface.panes.iter().find(|pane| pane.pane_id == pane_id)?;
        let metrics = pane.scroll?;
        let inner = pane.inner_rect;
        let (row, col) = surface
            .frame
            .cursor
            .as_ref()
            .filter(|c| c.visible)
            .and_then(|c| {
                let row = c.y.checked_sub(inner.y)?;
                let col = c.x.checked_sub(inner.x)?;
                (row < inner.height && col < inner.width).then_some((row, col))
            })
            .unwrap_or((inner.height.saturating_sub(1), 0));
        Some(CopyModeState {
            pane_id: pane_id.to_owned(),
            content_revision: pane.content_revision,
            viewport: CopyViewport::new(
                inner.width,
                inner.height,
                metrics.max_offset_from_bottom,
                metrics.offset_from_bottom,
                (row, col),
            ),
            alternate_screen_active: pane.alternate_screen_active,
            selection: None,
            search_prompt: None,
            search_query: String::new(),
            search_direction: None,
            search_matches: Vec::new(),
            search_total: 0,
            search_current: None,
            search_current_global: None,
            search_generation: 0,
        })
    }

    /// A rapid re-entry can see a frame from before exit restored the row
    /// limit. Rebuild the fresh session first: its search and selection keys
    /// are still queued and must run against the committed coordinates.
    pub(in crate::client) fn resume_copy_after_paint(&mut self) -> Option<InputOutcome> {
        if !self.copy_pipeline.awaiting_viewport() || self.mode != ShellMode::Copy {
            return None;
        }
        let id = &self.copy_mode.as_ref()?.pane_id;
        if self.pane_scroll.has_target(id) {
            return None;
        }
        self.copy_mode = Some(self.copy_state_from_surface(id)?);
        let mut outcome = InputOutcome {
            repaint: true,
            ..Default::default()
        };
        self.complete_copy_operation(true, &mut outcome);
        Some(outcome)
    }

    pub(super) fn route_copy_mode_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut InputOutcome,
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
                        copy_mode.viewport.clamp_cursor();
                        copy_mode.search_query.clear();
                        copy_mode.search_direction = None;
                        copy_mode.invalidate_search_results();
                    }
                    self.selection.range = None;
                } else {
                    self.exit_copy_mode(false, outcome);
                }
                outcome.repaint = true;
                return;
            }
            KeyCode::Enter => return self.exit_copy_mode(true, outcome),
            KeyCode::Left => return self.request_copy_motion(PaneCopyMotion::Left, outcome),
            KeyCode::Right => return self.request_copy_motion(PaneCopyMotion::Right, outcome),
            KeyCode::Down => return self.move_copy(Motion::Row(1), outcome),
            KeyCode::Up => return self.move_copy(Motion::Row(-1), outcome),
            KeyCode::PageUp | KeyCode::PageDown => {
                let direction = if key.code == KeyCode::PageUp { -1 } else { 1 };
                return self.move_copy(
                    Motion::Page {
                        direction,
                        half: false,
                    },
                    outcome,
                );
            }
            KeyCode::Home => return self.move_copy(Motion::FirstColumn, outcome),
            KeyCode::End => return self.request_copy_motion(PaneCopyMotion::LineEnd, outcome),
            KeyCode::Char(c @ ('b' | 'f' | 'u' | 'd'))
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                let direction = if matches!(c, 'b' | 'u') { -1 } else { 1 };
                return self.move_copy(
                    Motion::Page {
                        direction,
                        half: matches!(c, 'u' | 'd'),
                    },
                    outcome,
                );
            }
            KeyCode::Char(c @ ('e' | 'y')) if key.modifiers == KeyModifiers::CONTROL => {
                return self.move_copy(Motion::Scroll(if c == 'e' { 1 } else { -1 }), outcome);
            }
            _ => {}
        }

        let Some(command) = crate::copy_mode::copy_mode_command_char(key) else {
            return;
        };
        match command {
            'q' => self.exit_copy_mode(false, outcome),
            'y' => self.exit_copy_mode(true, outcome),
            'v' | ' ' => self.begin_copy_selection(false),
            'V' => self.begin_copy_selection(true),
            'h' => self.request_copy_motion(PaneCopyMotion::Left, outcome),
            'j' => self.move_copy(Motion::Row(1), outcome),
            'k' => self.move_copy(Motion::Row(-1), outcome),
            'l' => self.request_copy_motion(PaneCopyMotion::Right, outcome),
            'J' => self.move_copy(Motion::Scroll(1), outcome),
            'K' => self.move_copy(Motion::Scroll(-1), outcome),
            'H' => self.move_copy(Motion::High, outcome),
            'M' => self.move_copy(Motion::Middle, outcome),
            'L' => self.move_copy(Motion::Low, outcome),
            'z' => self.move_copy(Motion::Center, outcome),
            'g' => self.move_copy(Motion::Top, outcome),
            'G' => self.move_copy(Motion::Bottom, outcome),
            '0' => self.move_copy(Motion::FirstColumn, outcome),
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

    pub(super) fn complete_copy_operation(
        &mut self,
        continue_queue: bool,
        outcome: &mut InputOutcome,
    ) {
        self.copy_pipeline.wait = CopyWait::Ready;
        if !continue_queue || self.copy_mode.is_none() {
            self.copy_pipeline.input.clear();
            return;
        }
        while !self.copy_pipeline.busy() {
            let Some(key) = self.copy_pipeline.input.pop_front() else {
                break;
            };
            self.handle_key(key, outcome);
        }
    }

    fn copy_viewport_last_row_offset(
        &self,
        copy_mode: &CopyModeState,
        pane_bottom: Option<u16>,
    ) -> u32 {
        // With a top tab bar or mobile header the mode bar can cover the pane's last row.
        let bar_covers_last_row = self.last_composed_size.is_some_and(|(cols, rows)| {
            let layout = self.layout(cols, rows);
            if self.tab_bar_mode_hint(layout, Some(copy_mode)).is_some() {
                return false;
            }
            let area = self.footer_mode_bar_area(layout);
            !area.is_empty()
                && pane_bottom.or_else(|| {
                    self.hits
                        .panes
                        .iter()
                        .find(|hit| hit.pane_id == copy_mode.pane_id)
                        .map(|hit| hit.inner_rect.bottom())
                }) == Some(area.bottom())
        });
        u32::from(
            copy_mode
                .viewport
                .height
                .saturating_sub(1 + u16::from(bar_covers_last_row)),
        )
    }

    pub(super) fn scroll_copy_wheel(
        &mut self,
        lines: i32,
        pane_bottom: u16,
        outcome: &mut InputOutcome,
    ) {
        self.apply_copy_motion(Motion::Wheel(lines), Some(pane_bottom), outcome);
    }

    fn move_copy(&mut self, motion: Motion, outcome: &mut InputOutcome) {
        self.apply_copy_motion(motion, None, outcome);
    }

    fn apply_copy_motion(
        &mut self,
        motion: Motion,
        pane_bottom: Option<u16>,
        outcome: &mut InputOutcome,
    ) {
        let Some(mode) = self.copy_mode.as_ref() else {
            return;
        };
        let last = match motion {
            Motion::High
            | Motion::Middle
            | Motion::Low
            | Motion::Center
            | Motion::Scroll(_)
            | Motion::Wheel(_)
            | Motion::Match(_) => self.copy_viewport_last_row_offset(mode, pane_bottom),
            _ => mode.viewport.last(),
        };
        let Some(mode) = self.copy_mode.as_mut() else {
            return;
        };
        let target = mode.viewport.apply(motion, last, mode.selection.is_some());
        let extend = motion.extends_selection() && mode.selection.is_some();
        if extend {
            if let Some(CopySelection::Character { extended, .. }) = &mut mode.selection {
                *extended = true;
            }
        }
        if let Some(target) = target {
            let id = mode.pane_id.clone();
            self.push_pane_scroll(id, target, outcome);
        }
        // Even a motion clamped to its origin can activate a character anchor.
        if extend {
            self.sync_copy_selection();
        }
        outcome.repaint = true;
    }

    fn request_copy_motion(
        &mut self,
        motion: crate::actions::PaneCopyMotion,
        outcome: &mut InputOutcome,
    ) {
        let Some(copy_mode) = self.copy_mode.as_ref() else {
            return;
        };
        let pane_id = copy_mode.pane_id.clone();
        let origin = copy_mode.viewport.cursor;
        let method = crate::actions::Action::PaneCopyMotion(crate::actions::PaneCopyMotionParams {
            pane_id: pane_id.clone(),
            cursor: origin,
            motion,
            content_revision: Some(copy_mode.content_revision),
        });
        let kind = RequestKind::CopyMotion {
            pane_id,
            origin,
            session_generation: self.copy_pipeline.generation,
        };
        if self.push_endpoint_method_with_kind(method, kind, outcome) {
            self.copy_pipeline.wait = CopyWait::Endpoint;
        }
    }

    pub(super) fn apply_copy_motion_target(
        &mut self,
        pane_id: &str,
        origin: crate::actions::PaneTextPoint,
        cursor: crate::actions::PaneTextPoint,
        content_revision: u64,
        outcome: &mut InputOutcome,
    ) -> bool {
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return false;
        };
        if copy_mode.pane_id != pane_id
            || copy_mode.viewport.cursor != origin
            || copy_mode.content_revision != content_revision
        {
            return false;
        }
        self.move_copy(Motion::Target(cursor), outcome);
        true
    }

    pub(super) fn exit_copy_mode(&mut self, copy: bool, outcome: &mut InputOutcome) {
        let Some(mode) = self.copy_mode.take() else {
            return;
        };
        self.copy_pipeline.reset();
        if copy {
            self.copy_selected_text(&mode, outcome);
        }
        self.selection.discard_range();
        // Selection reads and restoring the limit share the ordered request lane.
        self.push_copy_exit(mode.pane_id, outcome);
        self.mode = ShellMode::Terminal;
        outcome.repaint = true;
    }
}

// Project keyboard anchors into the shared selection for highlighting and copying.
impl ShellState {
    fn begin_copy_selection(&mut self, linewise: bool) {
        let Some(mode) = self.copy_mode.as_mut() else {
            return;
        };
        let anchor = mode.viewport.cursor;
        mode.selection = Some(if linewise {
            CopySelection::Linewise {
                anchor_row: anchor.row,
            }
        } else {
            CopySelection::Character {
                anchor,
                extended: false,
            }
        });
        self.sync_copy_selection();
    }

    pub(super) fn sync_copy_selection(&mut self) {
        let Some(mode) = &self.copy_mode else { return };
        let Some(selection) = mode.selection else {
            return;
        };
        let id = mode.pane_id.clone();
        let cursor = mode.viewport.cursor;
        self.selection.range = Some(match selection {
            CopySelection::Character {
                anchor,
                extended: false,
            } => Selection::absolute_anchor(id, (anchor.row, anchor.col)),
            CopySelection::Character {
                anchor,
                extended: true,
            } => Selection::absolute_range(id, (anchor.row, anchor.col), (cursor.row, cursor.col)),
            CopySelection::Linewise { anchor_row } => Selection::line_range(
                id,
                anchor_row,
                cursor.row,
                mode.viewport.width.saturating_sub(1),
            ),
        });
    }

    fn copy_selected_text(&mut self, mode: &CopyModeState, outcome: &mut InputOutcome) {
        let live = self
            .selection
            .range
            .as_ref()
            .is_some_and(|range| range.pane_id == mode.pane_id && range.is_visible());
        if !live {
            let Some(found) = mode.search_current.and_then(|i| mode.search_matches.get(i)) else {
                return;
            };
            self.selection.range = Some(Selection::absolute_range(
                mode.pane_id.clone(),
                (found.start.row, found.start.col),
                (found.end.row, found.end.col),
            ));
        }
        // Only search results depend on the content revision that established them.
        self.request_selection_copy(outcome, live);
    }
}

// Search prompt, repeat and revision-guarded results.
impl CopyModeState {
    pub(super) fn invalidate_search_results(&mut self) {
        self.search_matches.clear();
        self.search_total = 0;
        self.search_current = None;
        self.search_current_global = None;
        self.search_generation = self.search_generation.saturating_add(1);
    }
}

impl ShellState {
    fn route_copy_search_prompt_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut InputOutcome,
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
        if self.mode != ShellMode::Copy || self.overlay.is_some() {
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
        copy_mode.search_prompt = Some(CopySearchPrompt {
            direction,
            query: TextEditor::default(),
        });
    }

    fn repeat_copy_search(&mut self, reverse: bool, outcome: &mut InputOutcome) {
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

    fn request_copy_search(
        &mut self,
        query: String,
        direction: crate::actions::PaneCopySearchDirection,
        repeat: bool,
        outcome: &mut InputOutcome,
    ) {
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return;
        };
        if query.is_empty() {
            return;
        }
        copy_mode.search_generation = copy_mode.search_generation.saturating_add(1);
        let previous = copy_mode
            .search_current
            .and_then(|index| copy_mode.search_matches.get(index).copied())
            .filter(|text_match| repeat && text_match.start == copy_mode.viewport.cursor);
        let pane_id = copy_mode.pane_id.clone();
        let origin = copy_mode.viewport.cursor;
        let method = crate::actions::Action::PaneCopySearch(crate::actions::PaneCopySearchParams {
            pane_id: pane_id.clone(),
            query: query.clone(),
            direction,
            cursor: origin,
            content_revision: copy_mode.content_revision,
            previous,
        });
        let kind = RequestKind::CopySearch {
            pane_id,
            origin,
            query,
            direction,
            repeat,
            generation: copy_mode.search_generation,
            session_generation: self.copy_pipeline.generation,
        };
        if self.push_endpoint_method_with_kind(method, kind, outcome) {
            self.copy_pipeline.wait = CopyWait::Endpoint;
        }
    }

    pub(super) fn apply_copy_search_result(
        &mut self,
        pane_id: &str,
        origin: crate::actions::PaneTextPoint,
        query: String,
        direction: crate::actions::PaneCopySearchDirection,
        repeat: bool,
        generation: u64,
        result: CopySearchResult,
        outcome: &mut InputOutcome,
    ) -> bool {
        let Some(copy_mode) = self.copy_mode.as_mut() else {
            return false;
        };
        if copy_mode.pane_id != pane_id
            || copy_mode.viewport.cursor != origin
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
        if let Some(target) = target {
            self.move_copy(Motion::Match(target.start), outcome);
        }
        outcome.repaint = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Motion::*;

    #[test]
    fn live_then_pinned_output_and_one_hundred_steps() {
        let mut v = CopyViewport::new(80, 24, 50, 0, (23, 1));
        v.observe(10_050, 0, false);
        assert_eq!((v.top, v.cursor.row), (10_050, 10_073));
        assert_eq!(
            v.apply(
                Page {
                    direction: -1,
                    half: false
                },
                23,
                false
            ),
            Some(ScrollTarget::Delta(-22))
        );
        v.observe(20_050, 10_022, false);
        assert_eq!(v.top, 10_028);
        for step in 1..=100 {
            assert_eq!(v.apply(Row(1), 23, false), Some(ScrollTarget::Delta(1)));
            assert_eq!(v.top, 10_028 + step);
            assert_eq!(v.screen_row(), Some(23));
        }
        assert_eq!(v.apply(Bottom, 23, false), Some(ScrollTarget::Bottom));
        v.observe(22_000, 0, false);
        assert_eq!(v.top, 22_000);
    }

    #[test]
    fn alternating_steps_preserve_coordinates_and_clamp_at_both_edges() {
        let mut v = CopyViewport::new(80, 10, 100, 10, (4, 5));
        let start = v;
        for _ in 0..100 {
            v.apply(Row(-1), 9, false);
            v.apply(Row(1), 9, false);
        }
        assert_eq!(v, start);
        assert_eq!(v.apply(Top, 9, false), Some(ScrollTarget::Top));
        assert_eq!(v.apply(Row(-1), 9, false), None);
        v.apply(Bottom, 9, false);
        assert_eq!(v.apply(Row(1), 9, false), None);
        assert_eq!(v.cursor.row, 109);
    }

    #[test]
    fn offscreen_selection_moves_only_its_absolute_endpoint() {
        let mut v = CopyViewport::new(80, 10, 100, 0, (8, 5));
        v.observe(200, 0, true);
        assert_eq!(v.screen_row(), None);
        assert_eq!(v.apply(Row(1), 9, true), None);
        assert_eq!(v.cursor.row, 109);
        v.apply(Wheel(-3), 9, true);
        assert_eq!((v.top, v.cursor.row), (197, 109));
    }
}
