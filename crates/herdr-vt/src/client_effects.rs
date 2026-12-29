//! Synchronous host effects. The stream owns the handler and its queues.
use super::Terminal;
use qwertty_term_vt::{
    clipboard::{ClipboardWrite, Location, WriteReply},
    stream::{EffectKind, Effects, Size, TerminalHandler},
};
use std::mem;

// Match the 8 MiB OSC capture ceiling: base64 expands three bytes to four.
// OSC 52's selector, separator and trailing NUL also occupy that capture, so
// its actual decoded maximum is a few bytes below this ceiling. Keep this
// callback bound in sync with the engine policy; it also handles OSC 5522.
pub(super) const MAX_CLIPBOARD_BYTES: usize = 6 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Host {
    responses: Vec<Vec<u8>>,
    bell_count: u16,
    clipboard_writes: Vec<Vec<u8>>,
    pub(super) size: Option<Size>,
}

impl Effects for Host {
    fn supports(&self, kind: EffectKind) -> bool {
        matches!(
            kind,
            EffectKind::WritePty
                | EffectKind::Bell
                | EffectKind::ClipboardWrite
                | EffectKind::Size
                | EffectKind::Xtversion
        )
    }
    fn write_pty(&mut self, _: &mut TerminalHandler, bytes: &[u8]) {
        self.responses.push(bytes.to_vec());
    }
    fn bell(&mut self, _: &mut TerminalHandler) {
        self.bell_count = self.bell_count.saturating_add(1);
    }
    fn size(&mut self, _: &mut TerminalHandler) -> Option<Size> {
        self.size
    }
    fn clipboard_write(
        &mut self,
        _: &mut TerminalHandler,
        write: &ClipboardWrite<'_>,
    ) -> Option<WriteReply> {
        Some(self.capture(write))
    }
}

impl Host {
    pub(super) fn capture(&mut self, write: &ClipboardWrite<'_>) -> WriteReply {
        let success = WriteReply::Success { remember: false };
        if write.location != Location::Standard {
            return WriteReply::Unsupported;
        }
        let content = match write.contents {
            [] => return success,
            [content] => content,
            _ => return WriteReply::Unsupported,
        };
        let is_text = std::str::from_utf8(content.mime)
            .ok()
            .and_then(|mime| mime.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/plain"));
        if !is_text || content.data.is_empty() {
            return WriteReply::Unsupported;
        }
        if content.data.len() > MAX_CLIPBOARD_BYTES {
            return WriteReply::InvalidData;
        }
        self.clipboard_writes.push(content.data.to_vec());
        success
    }
}

impl Terminal {
    pub(super) fn host(&mut self) -> &mut Host {
        self.stream
            .0
            .handler
            .effect_handler_mut::<Host>()
            .expect("Terminal installs one permanent Host")
    }

    /// Keep reply boundaries so the pane can replace individual query answers.
    pub fn take_responses(&mut self) -> Vec<Vec<u8>> {
        mem::take(&mut self.host().responses)
    }

    pub fn take_bell_count(&mut self) -> u16 {
        mem::take(&mut self.host().bell_count)
    }

    pub fn take_clipboard_writes(&mut self) -> Vec<Vec<u8>> {
        mem::take(&mut self.host().clipboard_writes)
    }
}
