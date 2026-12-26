//! Process the ordered presentation stream. Core owns titles, cwd and agent
//! state; the local parser supplies terminal replies and presentation effects.

use tracing::{debug, error};

use super::{GhosttyPaneTerminal, ProcessBytesResult};
use crate::layout::PaneId;

impl GhosttyPaneTerminal {
    pub fn process_pty_bytes(&self, pane_id: PaneId, bytes: &[u8]) -> ProcessBytesResult {
        crate::render_prof::counter("pty.bytes", bytes.len() as u64);
        let Ok(mut core) = self.core.lock() else {
            error!(pane = pane_id.raw(), "ghostty core lock poisoned in reader");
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

        let mut terminal_responses = Vec::new();
        core.default_color_event_tracker.observe(bytes);
        core.c1_xtgettcap_tracker.observe(bytes);
        let c1_xtgettcap_responses = core.c1_xtgettcap_tracker.drain_pending();
        core.decscusr_tracker.observe(bytes);
        let in_progress_default_color_event = core.default_color_event_tracker.in_progress_event();
        let default_color_events = core.default_color_event_tracker.drain_pending();
        let write_started = crate::render_prof::timer();
        self.write_pty_bytes_with_ordered_responses(
            &mut core,
            bytes,
            default_color_events,
            in_progress_default_color_event,
            c1_xtgettcap_responses,
            &mut terminal_responses,
        );
        crate::render_prof::duration_since("pty.ghostty_write", write_started);

        let synchronized_output = core
            .terminal
            .mode_get(crate::ghostty::MODE_SYNCHRONIZED_OUTPUT)
            .unwrap_or(false);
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
            error!("ghostty core lock poisoned while expiring synchronized output");
            return;
        };
        if core
            .terminal
            .mode_get(crate::ghostty::MODE_SYNCHRONIZED_OUTPUT)
            .unwrap_or(false)
        {
            if let Err(error) = core
                .terminal
                .mode_set(crate::ghostty::MODE_SYNCHRONIZED_OUTPUT, false)
            {
                tracing::warn!(%error, "could not expire synchronized output");
            }
        }
    }
}
