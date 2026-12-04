use std::io;

use super::host_terminal::HostGeometry;
use crate::actions::{ActionRequest, ActionResult};
use crate::protocol::{
    ClientHostThemeUpdate, ClientPaneInputEvent, ClientShellSnapshot, ClientSurfaceSize,
    PaneSurfaceFrame,
};

/// The UI sends only operations implemented by its in-process Core adapter.
#[derive(Debug, PartialEq)]
#[cfg_attr(test, derive(Clone))]
pub(super) enum CoreCommand {
    Resize {
        cell_width_px: u32,
        cell_height_px: u32,
        surface_size: ClientSurfaceSize,
    },
    PaneInput {
        pane_id: String,
        events: Vec<ClientPaneInputEvent>,
    },
    Action {
        boot_id: String,
        request: Box<ActionRequest>,
    },
    HostTheme {
        update: ClientHostThemeUpdate,
    },
    Focus {
        focused: bool,
    },
}

impl CoreCommand {
    /// Approximate retained memory, not a serialized message size.
    pub(super) fn queue_cost(&self) -> usize {
        let payload = match self {
            Self::PaneInput { pane_id, events } => events.iter().fold(
                pane_id.capacity().saturating_add(
                    events
                        .capacity()
                        .saturating_mul(std::mem::size_of::<ClientPaneInputEvent>()),
                ),
                |size, event| {
                    size.saturating_add(match event {
                        ClientPaneInputEvent::Paste(text)
                        | ClientPaneInputEvent::TextCommit(text) => text.capacity(),
                        ClientPaneInputEvent::Key { generated_text, .. } => {
                            generated_text.as_ref().map_or(0, String::capacity)
                        }
                        ClientPaneInputEvent::Mouse { .. } => 0,
                    })
                },
            ),
            Self::Action { boot_id, request } => std::mem::size_of::<ActionRequest>()
                .saturating_add(boot_id.capacity())
                .saturating_add(request.id.capacity()),
            Self::HostTheme {
                update: ClientHostThemeUpdate::PaletteColors(colors),
            } => std::mem::size_of_val(colors.as_slice()),
            Self::HostTheme { .. } | Self::Resize { .. } | Self::Focus { .. } => 0,
        };
        std::mem::size_of::<Self>().saturating_add(payload)
    }
}

/// Internal events for the client event loop.
pub(super) enum ClientLoopEvent {
    StdinInput(Vec<u8>),
    PixelMouse(Vec<u8>, HostGeometry),
    Resize(u16, u16, u32, u32, bool),
    TerminalUnavailable(io::Error),
    Core(Box<CoreEvent>),
    CoreDetached,
    CoreFailed,
    Timer,
}

/// Typed in-process output from the Core adapter, not part of the Core wire protocol.
#[derive(Debug)]
pub(super) enum CoreEvent {
    Snapshot(Box<ClientShellSnapshot>),
    PaneSurface(PaneSurfaceFrame),
    Error {
        message: String,
    },
    Response(Box<CoreActionResponse>),
    Methods {
        methods: Vec<String>,
    },
    KeyboardReportAll {
        enabled: bool,
    },
    MouseCapture {
        enabled: bool,
        sgr_pixels: bool,
    },
    TerminalBell {
        count: u16,
    },
    Clipboard {
        /// Base64-encoded OSC 52 clipboard data forwarded from a pane.
        data: String,
    },
}

#[derive(Debug)]
pub(super) struct CoreActionError {
    pub(super) code: Option<String>,
    pub(super) message: String,
}

#[derive(Debug)]
pub(super) struct CoreActionResponse {
    pub(super) boot_id: String,
    pub(super) request_id: String,
    pub(super) result: Result<ActionResult, CoreActionError>,
}
