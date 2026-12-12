use super::*;
use crate::actions::{Action, ActionResult, PaneScrollParams};
use crate::protocol::PaneSurfacePane;

#[derive(Default)]
struct PaneScrollState {
    in_flight: Option<u64>,
    queued: Option<usize>,
    // Cleared by the surface, independently of the action reply.
    target: Option<usize>,
}

#[derive(Default)]
pub(super) struct PaneScrollTracker {
    next_serial: u64,
    by_pane: HashMap<String, PaneScrollState>,
}

impl PaneScrollTracker {
    pub(super) fn clear(&mut self) {
        // A late reply must not match a new request after reconnect.
        self.by_pane.clear();
    }

    pub(super) fn retain_snapshot(&mut self, snapshot: &ClientShellSnapshot) {
        self.by_pane.retain(|id, _| snapshot.pane(id).is_some());
    }

    pub(super) fn has_target(&self, id: &str) -> bool {
        self.by_pane
            .get(id)
            .is_some_and(|pane| pane.target.is_some())
    }

    pub(super) fn observe_surface(&mut self, pane: &PaneSurfacePane) {
        let Some(scroll) = pane.scroll else { return };
        let Some(state) = self.by_pane.get_mut(&pane.pane_id) else {
            return;
        };
        let Some(target) = state.target else { return };
        let max = usize::try_from(scroll.max_offset_from_bottom).unwrap_or(usize::MAX);
        if usize::try_from(scroll.offset_from_bottom).unwrap_or(usize::MAX) == target.min(max) {
            state.target = None;
            if state.in_flight.is_none() {
                self.by_pane.remove(&pane.pane_id);
            }
        }
    }
}

impl ClientShellState {
    pub(super) fn push_pane_scroll_offset(
        &mut self,
        pane_id: String,
        offset_from_bottom: usize,
        outcome: &mut ClientShellInput,
    ) {
        let tracker = &mut self.pane_scroll;
        let pane = tracker.by_pane.entry(pane_id.clone()).or_default();
        pane.target = Some(offset_from_bottom);
        if pane.in_flight.is_some() {
            pane.queued = Some(offset_from_bottom);
            return;
        }
        if self.endpoint.snapshot.is_none() {
            return;
        }
        tracker.next_serial = tracker.next_serial.saturating_add(1);
        let serial = tracker.next_serial;
        pane.in_flight = Some(serial);
        if !self.push_endpoint_method_with_kind(
            Action::PaneScroll(PaneScrollParams {
                pane_id: pane_id.clone(),
                offset_from_bottom: offset_from_bottom as u64,
            }),
            PendingEndpointKind::PaneScroll {
                pane_id: pane_id.clone(),
                serial,
            },
            outcome,
        ) {
            self.pane_scroll.by_pane.remove(&pane_id);
        }
    }

    pub(super) fn complete_pane_scroll(
        &mut self,
        pane_id: String,
        serial: u64,
        result: Result<ActionResult, CoreActionError>,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(state) = self.pane_scroll.by_pane.get_mut(&pane_id) else {
            return false;
        };
        if state.in_flight != Some(serial) {
            return false;
        }
        match result {
            Ok(ActionResult::PaneScrolled {
                pane_id: id,
                offset_from_bottom,
            }) if id == pane_id => {
                state.in_flight = None;
                if let (Some(target), Some(offset)) = (&mut state.target, offset_from_bottom) {
                    *target = offset;
                }
                if let Some(offset) = state.queued.take() {
                    self.push_pane_scroll_offset(pane_id, offset, outcome);
                } else if state.target.is_none() {
                    self.pane_scroll.by_pane.remove(&pane_id);
                }
                false
            }
            other => {
                self.pane_scroll.by_pane.remove(&pane_id);
                if other.is_ok() {
                    self.push_notice(
                        NoticeKind::Rejected,
                        "pane_scroll:unexpected_result",
                        "Scroll failed",
                        "Unexpected response from Core.",
                    );
                }
                true
            }
        }
    }
}
