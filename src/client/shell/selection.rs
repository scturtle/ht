use super::*;
use std::time::Instant;

#[derive(Clone, Debug)]
pub(super) struct ClientPaneClick {
    pub(super) pane_id: String,
    pub(super) viewport_row: u16,
    pub(super) col: u16,
    pub(super) at: std::time::Instant,
}

impl ClientPaneClick {
    pub(super) fn is_double_click_for(&self, next: &Self) -> bool {
        self.pane_id == next.pane_id
            && next.at.duration_since(self.at) <= std::time::Duration::from_millis(350)
            && self.viewport_row.abs_diff(next.viewport_row) <= 1
            && self.col.abs_diff(next.col) <= 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientSelectionAutoscrollDirection {
    Up,
    Down,
}

#[derive(Clone, Debug)]
pub(super) struct ClientSelectionAutoscroll {
    pub(super) pane_id: String,
    pub(super) direction: ClientSelectionAutoscrollDirection,
    pub(super) last_mouse_column: u16,
    pub(super) last_mouse_row: u16,
    pub(super) inner_rect: Rect,
    pub(super) offset_from_bottom: usize,
    pub(super) max_offset_from_bottom: usize,
}

#[derive(Default)]
pub(super) struct SelectionSession {
    pub(super) range: Option<crate::selection::Selection<String>>,
    pub(super) last_click: Option<ClientPaneClick>,
    pub(super) word_gesture: Option<ClientWordSelection>,
    pub(super) word_generation: u64,
    pub(super) autoscroll: Option<ClientSelectionAutoscroll>,
    pub(super) autoscroll_deadline: Option<Instant>,
    pub(super) repaint_deadline: Option<Instant>,
    pub(super) highlight_clear_deadline: Option<Instant>,
}

impl SelectionSession {
    pub(super) fn reset_for_new_boot(&mut self) {
        // A late word-read reply must not match a new gesture.
        *self = Self {
            word_generation: self.word_generation,
            ..Self::default()
        };
    }

    pub(super) fn stop_autoscroll(&mut self) {
        self.autoscroll = None;
        self.autoscroll_deadline = None;
    }

    pub(super) fn discard_range(&mut self) {
        self.range = None;
        self.stop_autoscroll();
        self.highlight_clear_deadline = None;
    }

    /// Typing cancels pending word reads, but a copy-mode range belongs to
    /// the copy cursor and survives ordinary input.
    pub(super) fn interrupt_for_input(&mut self, keep_range: bool) -> bool {
        self.word_gesture = None;
        if keep_range || self.range.is_none() {
            return false;
        }
        self.discard_range();
        true
    }

    pub(super) fn observe_focus(&mut self, snapshot: &ClientShellSnapshot) {
        let selection_focus_lost = if let Some(gesture) = self.word_gesture.as_mut() {
            let focused_pane = snapshot.focused_pane_id.as_deref();
            // Remember confirmed focus across intermediate snapshots with no
            // focused pane, without rejecting the gesture's in-flight focus request.
            gesture.focus_confirmed |= focused_pane == Some(gesture.pane_id.as_str());
            snapshot.pane(&gesture.pane_id).is_none()
                || (gesture.focus_confirmed
                    && focused_pane.is_some_and(|pane_id| pane_id != gesture.pane_id))
        } else {
            self.range.as_ref().is_some_and(|selection| {
                snapshot.focused_pane_id.as_deref() != Some(selection.pane_id.as_str())
                    || snapshot.pane(&selection.pane_id).is_none()
            })
        };
        if selection_focus_lost {
            self.discard_range();
            self.word_gesture = None;
            self.last_click = None;
        }
    }

    pub(super) fn observe_surface(
        &mut self,
        previous: Option<&PaneSurfaceFrame>,
        surface: &PaneSurfaceFrame,
    ) {
        let selection_pane = match &self.word_gesture {
            Some(gesture) => Some(&gesture.pane_id),
            None => self.range.as_ref().map(|selection| &selection.pane_id),
        };
        let selection_invalidated = selection_pane.is_some_and(|pane_id| {
            let Some(previous_surface) = previous else {
                return false;
            };
            let previous = previous_surface
                .panes
                .iter()
                .find(|pane| &pane.pane_id == pane_id);
            let next = surface.panes.iter().find(|pane| &pane.pane_id == pane_id);
            let (Some(previous), Some(next)) = (previous, next) else {
                return false;
            };
            previous.inner_rect.width != next.inner_rect.width
                || previous.inner_rect.height != next.inner_rect.height
                || previous.alternate_screen_active != next.alternate_screen_active
                // Ordinary selections are live buffer ranges. Only word gestures
                // cache content-dependent boundaries that output can invalidate.
                || (self.word_gesture.is_some()
                    && previous.content_revision != next.content_revision)
        });
        if selection_invalidated {
            self.discard_range();
            self.word_gesture = None;
        }
    }

    pub(super) fn expire_highlight(&mut self, now: Instant) -> bool {
        if self
            .highlight_clear_deadline
            .is_none_or(|deadline| now < deadline)
        {
            return false;
        }
        self.range = None;
        self.highlight_clear_deadline = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_change_clears_selection_timers_without_reusing_word_generations() {
        let now = Instant::now();
        let mut session = SelectionSession {
            range: Some(crate::selection::Selection::absolute_range(
                "pane".into(),
                (0, 0),
                (0, 1),
            )),
            autoscroll_deadline: Some(now),
            highlight_clear_deadline: Some(now),
            repaint_deadline: Some(now),
            word_generation: 7,
            ..SelectionSession::default()
        };
        session.reset_for_new_boot();
        assert!(session.range.is_none());
        assert!(session.autoscroll_deadline.is_none());
        assert!(session.highlight_clear_deadline.is_none());
        assert!(session.repaint_deadline.is_none());
        assert_eq!(session.word_generation, 7);
    }
}
