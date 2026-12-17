use super::*;
use crate::actions::{Action, ActionResult, PaneCopyExitParams, PaneScrollParams, ScrollTarget};
use crate::protocol::SurfacePane;

// An absolute jump supersedes older queued steps. A later delta must still
// run *after* that jump, even if the terminal grows before execution.
#[derive(Default)]
struct PendingScroll {
    jump: Option<ScrollTarget>,
    rows: isize,
}

impl PendingScroll {
    fn push(&mut self, target: ScrollTarget) {
        match target {
            ScrollTarget::Delta(rows) => self.rows = self.rows.saturating_add(rows),
            jump => {
                self.jump = Some(jump);
                self.rows = 0;
            }
        }
    }

    fn pop(&mut self) -> Option<ScrollTarget> {
        self.jump.take().or_else(|| {
            let rows = std::mem::take(&mut self.rows);
            (rows != 0).then_some(ScrollTarget::Delta(rows))
        })
    }
}

// A reply frees the request lane. Only a matching paint frees the projected
// viewport. Either may arrive first, and intermediate paints may be skipped.
#[derive(PartialEq, Eq)]
enum Awaiting {
    Both,
    Reply,
    Paint,
}

struct PaneScrollState {
    serial: u64,
    awaiting: Awaiting,
    queued: PendingScroll,
}

#[derive(Default)]
pub(super) struct PaneScrollTracker {
    next_serial: u64,
    by_pane: HashMap<String, PaneScrollState>,
}

impl PaneScrollTracker {
    pub(super) fn clear(&mut self) {
        self.by_pane.clear();
    }

    pub(super) fn retain_snapshot(&mut self, snapshot: &Snapshot) {
        self.by_pane.retain(|id, _| snapshot.pane(id).is_some());
    }

    pub(super) fn has_target(&self, id: &str) -> bool {
        self.by_pane.get(id).is_some_and(|state| {
            state.awaiting != Awaiting::Reply
                || state.queued.jump.is_some()
                || state.queued.rows != 0
        })
    }

    pub(super) fn observe_surface(&mut self, pane: &SurfacePane) {
        let Some(state) = self.by_pane.get_mut(&pane.pane_id) else {
            return;
        };
        if pane.scroll_serial < state.serial {
            return;
        }
        if state.awaiting == Awaiting::Paint {
            self.by_pane.remove(&pane.pane_id);
        } else {
            state.awaiting = Awaiting::Reply;
        }
    }
}

impl ShellState {
    pub(super) fn push_pane_scroll_offset(
        &mut self,
        pane_id: String,
        offset_from_bottom: usize,
        outcome: &mut InputOutcome,
    ) {
        self.push_pane_scroll(
            pane_id,
            ScrollTarget::FromBottom(offset_from_bottom),
            outcome,
        );
    }

    pub(super) fn push_pane_scroll(
        &mut self,
        pane_id: String,
        target: ScrollTarget,
        outcome: &mut InputOutcome,
    ) {
        if let Some(state) = self.pane_scroll.by_pane.get_mut(&pane_id) {
            if state.awaiting != Awaiting::Paint {
                state.queued.push(target);
                return;
            }
        }
        self.send_scroll(pane_id, target, PendingScroll::default(), outcome);
    }

    fn send_scroll(
        &mut self,
        pane_id: String,
        target: ScrollTarget,
        queued: PendingScroll,
        outcome: &mut InputOutcome,
    ) {
        self.send_viewport_action(pane_id, queued, outcome, |pane_id, serial| {
            Action::PaneScroll(PaneScrollParams {
                pane_id,
                target,
                serial,
            })
        });
    }

    pub(super) fn push_copy_exit(&mut self, pane_id: String, outcome: &mut InputOutcome) {
        // Exit supersedes queued steps. A late reply for an older serial is ignored.
        self.send_viewport_action(
            pane_id,
            PendingScroll::default(),
            outcome,
            |pane_id, serial| Action::PaneCopyExit(PaneCopyExitParams { pane_id, serial }),
        );
    }

    fn send_viewport_action(
        &mut self,
        pane_id: String,
        queued: PendingScroll,
        outcome: &mut InputOutcome,
        action: impl FnOnce(String, u64) -> Action,
    ) {
        let serial = self.pane_scroll.next_serial.saturating_add(1);
        self.pane_scroll.next_serial = serial;
        if self.push_endpoint_method_with_kind(
            action(pane_id.clone(), serial),
            RequestKind::PaneScroll {
                pane_id: pane_id.clone(),
                serial,
            },
            outcome,
        ) {
            self.pane_scroll.by_pane.insert(
                pane_id,
                PaneScrollState {
                    serial,
                    awaiting: Awaiting::Both,
                    queued,
                },
            );
        }
    }

    pub(super) fn complete_pane_scroll(
        &mut self,
        pane_id: String,
        serial: u64,
        result: Result<ActionResult, CoreActionError>,
        outcome: &mut InputOutcome,
    ) -> bool {
        let Some(state) = self.pane_scroll.by_pane.get_mut(&pane_id) else {
            return false;
        };
        if state.serial != serial {
            return false;
        }
        match result {
            Ok(ActionResult::PaneScrolled { pane_id: id }) if id == pane_id => {
                if let Some(target) = state.queued.pop() {
                    let queued = std::mem::take(&mut state.queued);
                    self.send_scroll(pane_id, target, queued, outcome);
                } else if state.awaiting == Awaiting::Reply {
                    self.pane_scroll.by_pane.remove(&pane_id);
                } else {
                    state.awaiting = Awaiting::Paint;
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

#[cfg(test)]
mod tests {
    use super::{PendingScroll, ScrollTarget::*};

    #[test]
    fn jumps_replace_older_steps_and_keep_later_deltas_in_order() {
        let mut pending = PendingScroll::default();
        for target in [Delta(4), Bottom, Delta(-3), Top, Delta(3), Delta(-1)] {
            pending.push(target);
        }
        assert_eq!(pending.pop(), Some(Top));
        assert_eq!(pending.pop(), Some(Delta(2)));
        pending.push(Delta(1));
        pending.push(Delta(-1));
        assert_eq!(pending.pop(), None);
    }
}
