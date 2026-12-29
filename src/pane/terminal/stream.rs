//! Process the ordered presentation stream. Core owns titles, cwd and agent
//! state; the local parser supplies terminal replies and presentation effects.

use tracing::{debug, error};

use super::{PaneTerminal, ProcessBytesResult};
use crate::layout::PaneId;

impl PaneTerminal {
    pub fn process_pty_bytes(&self, pane_id: PaneId, bytes: &[u8]) -> ProcessBytesResult {
        crate::render_prof::counter("pty.bytes", bytes.len() as u64);
        let Ok(mut core) = self.core.lock() else {
            error!(pane = pane_id.raw(), "pane core lock poisoned in reader");
            return ProcessBytesResult::default();
        };

        // Discard callbacks from history replay before handling live output.
        core.terminal.take_bell_count();
        core.terminal.take_clipboard_writes();

        core.osc_debug_tracker.observe(bytes);
        for event in core.osc_debug_tracker.drain_pending() {
            debug!(
                pane = pane_id.raw(),
                osc_command = %event.command,
                osc_payload = ?event.payload,
                "agent OSC evidence observed"
            );
        }
        if tracing::enabled!(tracing::Level::DEBUG) && bytes.windows(3).any(|w| w == b"\x1b_G") {
            debug!(pane = pane_id.raw(), "received kitty graphics sequence");
        }

        let terminal_responses = core.write_with_replies(bytes);

        let synchronized_output = core.terminal.mode_get(crate::vt::Mode::SynchronizedOutput);
        crate::render_prof::event(if synchronized_output {
            "pty.synchronized_output_suppressed"
        } else {
            "pty.request_render"
        });
        ProcessBytesResult {
            request_render: !synchronized_output,
            synchronized_output,
            terminal_bells: core.terminal.take_bell_count(),
            clipboard_writes: core.terminal.take_clipboard_writes(),
            terminal_responses,
        }
    }

    /// Runtime timeout, never a drawing side effect. Release just this local
    /// parser's paint hold; no PTY input, reply, keyboard or mouse mode changes.
    pub(crate) fn end_synchronized_output(&self) {
        let Ok(mut core) = self.core.lock() else {
            error!("pane core lock poisoned while expiring synchronized output");
            return;
        };
        core.terminal
            .mode_set(crate::vt::Mode::SynchronizedOutput, false);
    }
}
