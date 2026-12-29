//! Core checkpointing at a PTY input boundary.
use super::{CoreTerminal, core::CONTINUATION_MAX_BYTES};
use qwertty_term_vt::{saved_state::State, stream::Boundaries};

impl CoreTerminal {
    pub fn continuation(&self) -> Option<Vec<u8>> {
        self.stream.0.continuation().ok()
    }

    pub fn write_until_ground(&mut self, bytes: &[u8]) -> Option<usize> {
        let stop = self.stream.0.feed_until(bytes, Boundaries::GROUND);
        self.stream.0.handler.discard_pending();
        stop.map(|s| s.consumed)
    }

    pub fn snapshot(&self) -> Option<Vec<u8>> {
        // Legacy GHOSTSNP v1 has no image records. Do not even clone the
        // pixel buffers when checkpointing or painting a hidden primary.
        let continuation = self.continuation()?;
        let mut state = State::capture_with_graphics(self.engine(), false);
        state.continuation = continuation;
        state.encode().ok()
    }

    pub fn restore(bytes: &[u8], scrollback_bytes: usize) -> Option<Self> {
        let mut stream = State::decode(bytes)
            .ok()?
            .resume(CONTINUATION_MAX_BYTES)
            .ok()?;
        stream
            .terminal_mut()
            .set_scrollback_max_bytes(Some(scrollback_bytes));
        Some(Self::wrap(stream))
    }
}
