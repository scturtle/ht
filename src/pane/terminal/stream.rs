//! Process the ordered presentation stream. Core owns titles, cwd and agent
//! state; the local parser supplies terminal replies and presentation effects.

use bytes::Bytes;
use tracing::error;

use super::{PaneTerminal, ProcessBytesResult};
use crate::layout::PaneId;

impl PaneTerminal {
    pub fn process_pty_bytes(&self, pane_id: PaneId, bytes: &[u8]) -> ProcessBytesResult {
        let Ok(mut core) = self.core.lock() else {
            error!(pane = pane_id.raw(), "pane core lock poisoned in reader");
            return ProcessBytesResult::default();
        };

        // Discard effects from history replay before handling live output.
        core.terminal.take_bell_count();
        core.terminal.take_clipboard_writes();

        core.terminal.write(bytes);
        let terminal_responses = core
            .terminal
            .take_responses()
            .into_iter()
            .map(Bytes::from)
            .collect();

        let synchronized_output = core.terminal.mode_get(crate::vt::Mode::SynchronizedOutput);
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
