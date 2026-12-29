//! Pane terminal facade, shared state and initialization.
//! Stream, input, viewport, reads and rendering live in focused child modules.

use std::sync::{Arc, Mutex};

use bytes::Bytes;
#[cfg(test)]
use {crate::layout::PaneId, ratatui::layout::Rect};

mod input;
mod read;
mod render;
mod responses;
mod stream;
mod text;
mod theme;
mod viewport;

use theme::ThemeState;

pub(crate) use text::{
    TerminalSearchDirection, TerminalSearchWindow, TerminalTextPoint, TerminalWordMotion,
};

#[cfg(test)]
mod history_profile;
#[cfg(test)]
mod migration_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::test_encode_key_for_app;

use super::cursor::DecscusrTracker;
use super::{
    osc::{DefaultColorEventTracker, OscDebugTracker},
    xtgettcap::C1XtgettcapQueryTracker,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollMetrics {
    pub offset_from_bottom: usize,
    pub max_offset_from_bottom: usize,
    pub viewport_rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCursorState {
    pub x: u16,
    pub y: u16,
    pub visible: bool,
    /// DECSCUSR parameter (0–6). 0 means terminal default.
    pub shape: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ProcessBytesResult {
    pub request_render: bool,
    /// Parser mode after this DATA chunk; presentation must also honor an open update.
    pub synchronized_output: bool,
    pub terminal_bells: u16,
    pub clipboard_writes: Vec<Vec<u8>>,
    pub terminal_responses: Vec<Bytes>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TerminalReadSnapshot {
    pub text: String,
    pub truncated: bool,
}

pub(crate) struct PaneTerminal {
    pub(super) core: Mutex<PaneCore>,
    #[cfg(test)]
    pub(super) scroll_metrics_reads: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(super) detection_text_reads: std::sync::atomic::AtomicUsize,
    pending_pty_responses: Arc<Mutex<Vec<Bytes>>>,
}

pub(crate) struct PaneCore {
    #[cfg(test)]
    pub dirty_collection_hook: Option<Box<dyn FnOnce() + Send>>,
    pub terminal: crate::vt::Terminal,
    pub render_state: crate::vt::RenderState,
    theme: ThemeState,
    pub default_color_event_tracker: DefaultColorEventTracker,
    c1_xtgettcap_tracker: C1XtgettcapQueryTracker,
    pub osc_debug_tracker: OscDebugTracker,
    decscusr_tracker: DecscusrTracker,
}

impl PaneTerminal {
    pub fn new(mut terminal: crate::vt::Terminal) -> Self {
        // The parser must store kitty images; without this it consumes the
        // sequences but retains no image.
        terminal.enable_kitty_graphics();
        let pending_pty_responses = Arc::new(Mutex::new(Vec::new()));
        let callback_responses = pending_pty_responses.clone();
        terminal.set_write_pty_callback(move |bytes| {
            if let Ok(mut responses) = callback_responses.lock() {
                responses.push(Bytes::copy_from_slice(bytes));
            }
        });

        let render_state = crate::vt::RenderState::default();
        // Callers pass a terminal with unset default colors, so an updated render
        // state would report the same baseline as an empty one. Updating here would
        // build a cell snapshot at the spawn size, which hidden panes keep alive.
        let initial_default_foreground = Some(render_state.colors().foreground);
        let initial_default_background = Some(render_state.colors().background);
        Self {
            #[cfg(test)]
            scroll_metrics_reads: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            detection_text_reads: std::sync::atomic::AtomicUsize::new(0),
            core: Mutex::new(PaneCore {
                #[cfg(test)]
                dirty_collection_hook: None,
                terminal,
                render_state,
                theme: ThemeState {
                    initial_foreground: initial_default_foreground,
                    initial_background: initial_default_background,
                    ..ThemeState::default()
                },
                default_color_event_tracker: DefaultColorEventTracker::default(),
                c1_xtgettcap_tracker: C1XtgettcapQueryTracker::default(),
                osc_debug_tracker: OscDebugTracker::default(),
                decscusr_tracker: DecscusrTracker::default(),
            }),
            pending_pty_responses,
        }
    }
}
