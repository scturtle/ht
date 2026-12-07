//! Live terminal effects, separate from presentation invalidation and human input.
use super::CoreEvent;

pub(super) fn append(bells: u16, clipboard_writes: Vec<Vec<u8>>, messages: &mut Vec<CoreEvent>) {
    if bells > 0 {
        messages.push(CoreEvent::TerminalBell { count: bells });
    }
    for bytes in clipboard_writes {
        messages.push(CoreEvent::Clipboard { bytes });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{client::core::view::View, layout::PaneId};
    #[test]
    fn live_effects_and_query_replies_do_not_depend_on_presentation_visibility() {
        let mut view = View::new(80, 24, 1).unwrap();
        view.visible = false;
        let result = view.process_output(
            PaneId::from_raw(1),
            b"\x1b[?2026h\x07\x1b]52;c;Y2xpcGJvYXJk\x07\x1b[6n",
        );
        assert!(!result.request_render);
        assert_eq!(result.terminal_bells, 1);
        assert_eq!(result.clipboard_writes, vec![b"clipboard".to_vec()]);
        assert!(!result.terminal_responses.is_empty());
        let mut messages = vec![];
        append(
            result.terminal_bells,
            result.clipboard_writes,
            &mut messages,
        );
        assert!(matches!(messages[0], CoreEvent::TerminalBell { count: 1 }));
        assert!(matches!(&messages[1],CoreEvent::Clipboard { bytes } if bytes == b"clipboard"));
        view.visible = true;
        let done = view.process_output(PaneId::from_raw(1), b"\x1b[?2026l");
        assert!(done.request_render);
        assert_eq!(done.terminal_bells, 0);
        assert!(done.clipboard_writes.is_empty());
    }
}
