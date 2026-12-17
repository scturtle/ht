use super::local_scroll::LocalScrollTarget;
use super::*;

pub(super) const MIN_TAB_WIDTH: u16 = 8;
pub(super) const NEW_TAB_WIDTH: u16 = 3;

pub(crate) struct ShellConfig {
    pub(super) mobile_width_threshold: u16,
    pub(super) tab_bar_position: TabBarPositionConfig,
    pub(super) status_indicators: crate::config::StatusIndicatorStyle,
    pub(super) toast: crate::config::ToastConfig,
    pub(super) palette: Palette,
    pub(super) keybinds: LiveKeybindConfig,
    pub(super) mouse_scroll_lines: usize,
    pub(super) redraw_on_focus_gained: bool,
    pub(super) startup_config_diagnostic: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ShellLayout {
    pub tab_bar: Rect,
    pub mobile_header: Rect,
    pub surface: Rect,
}

impl ShellLayout {
    pub(super) fn mode_bar_area(self) -> Rect {
        if !self.tab_bar.is_empty() && self.tab_bar.y >= self.surface.bottom() {
            self.tab_bar
        } else {
            self.surface
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MobileTarget {
    NewWorkspace,
    Workspace { workspace_id: String },
    NewTab,
    Tab { tab_id: String },
}

#[derive(Default)]
pub(super) struct ShellHitMap {
    // One rectangle per visible tab group for whole-tab drag/reorder.
    pub(super) tabs: Vec<(Rect, String)>,
    pub(super) tab_panes: Vec<(Rect, String)>,
    pub(super) panes: Vec<PaneHit>,
    pub(super) new_tab: Rect,
    pub(super) tab_scroll_left: Rect,
    pub(super) tab_scroll_right: Rect,
    pub(super) mobile_switch: Rect,
    pub(super) mobile_close: Rect,
    pub(super) mobile_targets: Vec<(Rect, MobileTarget)>,
    pub(super) mobile_max_scroll: usize,
    pub(super) global_launcher: Rect,
    pub(super) notification_toast: Rect,
    pub(super) global_menu_rows: Vec<(Rect, usize)>,
    pub(super) context_menu_rows: Vec<(Rect, usize)>,
    pub(super) overlay_primary: Rect,
    pub(super) overlay_clear: Rect,
    pub(super) overlay_cancel: Rect,
    pub(super) navigator_popup: Rect,
    pub(super) navigator_rows: Vec<(Rect, NavigatorTarget)>,
    pub(super) navigator_scrollbar: Rect,
    pub(super) navigator_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) help_popup: Rect,
    pub(super) help_scrollbar: Rect,
    pub(super) help_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) help_max_scroll: usize,
}

#[derive(Clone)]
pub(super) struct PaneHit {
    pub(super) rect: Rect,
    pub(super) inner_rect: Rect,
    pub(super) scrollbar_rect: Option<Rect>,
    pub(super) scroll: Option<crate::pane::ScrollMetrics>,
    pub(super) pane_id: String,
    pub(super) mouse_reporting: bool,
    pub(super) sgr_pixel_mouse: bool,
    pub(super) pixel_width: u32,
    pub(super) pixel_height: u32,
}

pub(super) struct PaneMouseGesture {
    pub(super) hit: PaneHit,
    pub(super) button: crossterm::event::MouseButton,
    pub(super) last_modifiers: crossterm::event::KeyModifiers,
    pub(super) last_position: crate::protocol::MousePosition,
}

pub(super) struct TabPress {
    pub(super) tab_id: String,
    pub(super) pane_id: Option<String>,
    pub(super) workspace_id: String,
    pub(super) start_column: u16,
}

pub(super) enum ChromeDrag {
    LocalScrollbar {
        target: LocalScrollTarget,
        grab_row_offset: u16,
    },
    Tab {
        tab_id: String,
        workspace_id: String,
        insert_index: Option<usize>,
    },
    PaneScrollbar {
        hit: PaneHit,
        grab_row_offset: u16,
        last_sent_offset: Option<usize>,
        last_sent_at: Option<std::time::Instant>,
    },
}

#[derive(Debug)]
pub(crate) enum ShellAction {
    Core(CoreCommand),
    Endpoint(Box<EndpointRequest>),
    ClipboardWrite(Vec<u8>),
    OpenSafeWebUrl(String),
}

impl ShellAction {
    pub(in crate::client) fn is_core(&self) -> bool {
        matches!(self, Self::Core(_))
    }
}

#[derive(Default)]
pub(crate) struct InputOutcome {
    pub detach: bool,
    pub repaint: bool,
    pub resize: bool,
    pub refresh_host_colors: bool,
    pub actions: Vec<ShellAction>,
}

impl InputOutcome {
    // Local and queued actions run before direct Core commands, so they
    // don't interrupt pane input or palette batches.
    pub(super) fn last_core_mut(&mut self) -> Option<&mut CoreCommand> {
        self.actions
            .iter_mut()
            .rev()
            .find_map(|action| match action {
                ShellAction::Core(command) => Some(command),
                _ => None,
            })
    }

    pub(super) fn push_core(&mut self, command: CoreCommand) {
        self.actions.push(ShellAction::Core(command));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShellMode {
    Terminal,
    Prefix,
    Navigate,
    Copy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OverlayKind {
    Rename,
    Help,
    Navigator,
    ContextMenu,
    GlobalMenu,
}

#[derive(Debug)]
pub(super) enum RenameTarget {
    Workspace {
        workspace_id: String,
    },
    Tab {
        tab_id: String,
        auto_name: bool,
        original_name: String,
    },
    Pane {
        pane_id: String,
    },
}

#[derive(Debug)]
pub(super) struct RenameOverlay {
    pub(super) title: &'static str,
    pub(super) input: TextEditor,
    pub(super) target: RenameTarget,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum NavigatorTarget {
    Workspace { workspace_id: String },
    Pane { pane_id: String },
}

#[derive(Clone, Debug)]
pub(super) struct NavigatorRow {
    pub(super) depth: u8,
    pub(super) label: String,
    pub(super) meta: String,
    pub(super) detail: String,
    pub(super) agent: Option<String>,
    pub(super) status: Option<crate::actions::AgentStatus>,
    pub(super) current: bool,
    pub(super) active_tab: bool,
    pub(super) target: NavigatorTarget,
}

#[derive(Debug, Default)]
pub(super) struct NavigatorOverlay {
    pub(super) selected: Option<NavigatorTarget>,
    pub(super) scroll: usize,
}

#[derive(Debug)]
pub(super) struct HelpOverlay {
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) scroll: usize,
}

#[derive(Debug)]
pub(super) struct GlobalMenuOverlay {
    pub(super) highlighted: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContextMenuAction {
    Rename,
    Close,
    NewTab,
    RenamePane,
    ClearPaneName,
    ClosePane,
    RenameTab,
}

#[derive(Debug)]
pub(super) enum ContextMenuTarget {
    Workspace {
        workspace_id: String,
    },
    Tab {
        tab_id: String,
        workspace_id: String,
        close_pane_id: Option<String>,
    },
    Pane {
        pane_id: String,
        tab_id: String,
        has_manual_label: bool,
    },
}

#[derive(Debug)]
pub(super) struct ContextMenuOverlay {
    pub(super) target: ContextMenuTarget,
    pub(super) x: u16,
    pub(super) y: u16,
    pub(super) highlighted: usize,
}

pub(super) struct ContextMenuItem {
    pub(super) label: &'static str,
    pub(super) action: ContextMenuAction,
}

#[derive(Debug)]
pub(super) enum Overlay {
    Rename(RenameOverlay),
    Help(HelpOverlay),
    Navigator(NavigatorOverlay),
    ContextMenu(ContextMenuOverlay),
    GlobalMenu(GlobalMenuOverlay),
}

impl Overlay {
    pub(super) fn kind(&self) -> OverlayKind {
        match self {
            Self::Rename(_) => OverlayKind::Rename,
            Self::Help(_) => OverlayKind::Help,
            Self::Navigator(_) => OverlayKind::Navigator,
            Self::ContextMenu(_) => OverlayKind::ContextMenu,
            Self::GlobalMenu(_) => OverlayKind::GlobalMenu,
        }
    }
}

#[derive(Debug)]
pub(crate) struct EndpointRequest {
    pub(in crate::client) action: crate::actions::Action,
    pub(in crate::client) context: RequestContext,
}

/// Travels with the request until completion, cancellation or timeout.
#[derive(Debug)]
pub(in crate::client) struct RequestContext {
    pub(in crate::client) boot_id: String,
    pub(in crate::client) request_id: String,
    pub(in crate::client) method_name: &'static str,
    pub(in crate::client) kind: RequestKind,
}

#[derive(Debug)]
pub(in crate::client) enum RequestKind {
    Generic,
    SelectionCopy,
    PaneScroll {
        pane_id: String,
        serial: u64,
    },
    WordSelection {
        pane_id: String,
        absolute_row: u32,
        generation: u64,
    },
    CopyMotion {
        pane_id: String,
        origin: crate::actions::PaneTextPoint,
        session_generation: u64,
    },
    CopySearch {
        pane_id: String,
        origin: crate::actions::PaneTextPoint,
        query: String,
        direction: crate::actions::PaneCopySearchDirection,
        repeat: bool,
        generation: u64,
        session_generation: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InputContext {
    pub(super) mode: ShellMode,
    pub(super) overlay: Option<OverlayKind>,
    pub(super) retained_selection: bool,
}

type InputLeases = crate::input::InputLeaseTable<InputContext, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CopySelection {
    Character {
        anchor: crate::actions::PaneTextPoint,
        extended: bool,
    },
    Linewise {
        anchor_row: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CopySearchPrompt {
    pub(super) direction: crate::actions::PaneCopySearchDirection,
    pub(super) query: TextEditor,
}

pub(super) struct CopySearchResult {
    pub(super) content_revision: u64,
    pub(super) matches: Vec<crate::actions::PaneTextRange>,
    pub(super) total: u64,
    pub(super) current: Option<usize>,
    pub(super) current_global: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CopyModeState {
    pub(super) pane_id: String,
    pub(super) content_revision: u64,
    pub(super) viewport: copy_mode::CopyViewport,
    pub(super) alternate_screen_active: bool,
    pub(super) selection: Option<CopySelection>,
    pub(super) search_prompt: Option<CopySearchPrompt>,
    pub(super) search_query: String,
    pub(super) search_direction: Option<crate::actions::PaneCopySearchDirection>,
    pub(super) search_matches: Vec<crate::actions::PaneTextRange>,
    pub(super) search_total: u64,
    pub(super) search_current: Option<usize>,
    pub(super) search_current_global: Option<u64>,
    pub(super) search_generation: u64,
}

pub(super) struct TabBarState {
    pub(super) scroll: usize,
    pub(super) reveal_focused: bool,
    last_width: Option<u16>,
}

impl Default for TabBarState {
    fn default() -> Self {
        Self {
            scroll: 0,
            reveal_focused: true,
            last_width: None,
        }
    }
}

impl TabBarState {
    pub(super) fn observe_width(&mut self, width: u16) {
        if self.last_width != Some(width) {
            self.last_width = Some(width);
            self.reveal_focused = true;
        }
    }
}

pub(crate) struct ShellState {
    pub(super) config: ShellConfig,
    pub(super) surface: Option<Surface>,
    pub(super) graphics: crate::kitty_graphics::surface::ClientState,
    pub(super) graphics_cell_size: crate::kitty_graphics::HostCellSize,
    pub(super) chrome_drag: Option<ChromeDrag>,
    pub(super) tab_press: Option<TabPress>,
    pub(super) tab_bar: TabBarState,
    pub(super) mobile_switcher_scroll: usize,
    pub(super) reveal_mobile_workspace: bool,
    pub(super) mobile_switcher_suspended: bool,
    pub(super) last_composed_size: Option<(u16, u16)>,
    pub(super) last_composed_at: Option<std::time::Instant>,
    pub(super) hits: ShellHitMap,
    pub(super) endpoint: ShellEndpoint,
    pub(super) mode: ShellMode,
    pub(super) navigate_workspace_id: Option<WorkspaceNavigationTarget>,
    pub(super) pending_workspace_highlight: Option<PendingWorkspaceHighlight>,
    pub(super) overlay: Option<Overlay>,
    pub(super) pane_mouse_gesture: Option<PaneMouseGesture>,
    pub(super) link_hover: Option<super::link_hover::LinkHover>,
    pub(super) url_click_consumes_until_up: bool,
    /// The host terminal reports key releases (Kitty event types), so text
    /// presses can be tracked until their release arrives.
    pub(super) host_reports_key_releases: bool,
    pub(super) selection: selection::SelectionSession,
    pub(super) copy_mode: Option<CopyModeState>,
    pub(super) copy_pipeline: copy_mode::CopyPipeline,
    pub(super) pane_scroll: pane_scroll::PaneScrollTracker,
    pub(super) input_leases: InputLeases,
    pub(super) next_request_id: u64,
    pub(super) seen_notices: HashSet<NoticeKey>,
    pub(super) visible_notice: Option<VisibleNotice>,
    pub(super) outer_focused: Option<bool>,
    pub(super) host_background: Option<crate::terminal::RgbColor>,
    pub(super) config_diagnostic: Option<String>,
}

impl ShellState {
    pub(crate) fn new(mut config: ShellConfig) -> Self {
        let config_diagnostic = config.startup_config_diagnostic.take();
        Self {
            config,
            surface: None,
            graphics: crate::kitty_graphics::surface::ClientState::new(),
            graphics_cell_size: crate::kitty_graphics::HostCellSize {
                width_px: 1,
                height_px: 1,
            },
            chrome_drag: None,
            tab_press: None,
            tab_bar: TabBarState::default(),
            mobile_switcher_scroll: 0,
            reveal_mobile_workspace: false,
            mobile_switcher_suspended: false,
            last_composed_size: None,
            last_composed_at: None,
            hits: ShellHitMap::default(),
            endpoint: ShellEndpoint::default(),
            mode: ShellMode::Terminal,
            navigate_workspace_id: None,
            pending_workspace_highlight: None,
            overlay: None,
            pane_mouse_gesture: None,
            link_hover: None,
            url_click_consumes_until_up: false,
            host_reports_key_releases: false,
            selection: Default::default(),
            copy_mode: None,
            copy_pipeline: Default::default(),
            pane_scroll: Default::default(),
            input_leases: InputLeases::default(),
            next_request_id: 1,
            seen_notices: HashSet::new(),
            visible_notice: None,
            outer_focused: None,
            host_background: None,
            config_diagnostic,
        }
    }

    pub(super) fn resume_mobile_switcher_if_ready(&mut self) -> bool {
        if !self.mobile_switcher_suspended || self.overlay.is_some() {
            return false;
        }
        self.mobile_switcher_suspended = false;
        if self
            .endpoint
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_workspace_id.as_ref())
            .is_some()
        {
            self.mode = self.copy_or_terminal_mode();
            self.navigate_workspace_id = None;
        } else {
            self.mode = ShellMode::Navigate;
        }
        true
    }

    pub(super) fn mobile_layout_active(&self) -> bool {
        self.last_composed_size
            .is_some_and(|(cols, rows)| !self.layout(cols, rows).mobile_header.is_empty())
    }

    pub(super) fn layout(&self, cols: u16, rows: u16) -> ShellLayout {
        self.config.layout(cols, rows)
    }

    pub(crate) fn surface_size(&self, cols: u16, rows: u16) -> SurfaceSize {
        let surface = self.layout(cols, rows).surface;
        SurfaceSize {
            cols: surface.width.max(1),
            rows: surface.height.max(1),
        }
    }

    pub(super) fn reset_endpoint_projection(&mut self) {
        self.hits = ShellHitMap::default();
        self.surface = None;
        self.input_leases = InputLeases::default();
        self.chrome_drag = None;
        self.tab_press = None;
        self.tab_bar = TabBarState::default();
        self.mobile_switcher_scroll = 0;
        self.reveal_mobile_workspace = false;
        self.mobile_switcher_suspended = false;
        self.last_composed_size = None;
        self.last_composed_at = None;
        self.pane_scroll.clear();
        self.seen_notices.clear();
        self.visible_notice = None;
        // Keep an open preview bound to its original boot, never to a reused workspace ID.
        if self.mode != ShellMode::Navigate {
            self.navigate_workspace_id = None;
        }
        self.pending_workspace_highlight = None;
        self.overlay = None;
        self.pane_mouse_gesture = None;
        self.link_hover = None;
        self.url_click_consumes_until_up = false;
        self.selection.reset_for_new_boot();
        self.copy_mode = None;
        if self.mode == ShellMode::Copy {
            self.mode = ShellMode::Terminal;
        }
        self.copy_pipeline.reset();
    }

    pub(super) fn apply_snapshot(&mut self, snapshot: Box<Snapshot>) {
        if self
            .surface
            .as_ref()
            .is_none_or(|surface| surface.projection_revision != snapshot.revision)
        {
            self.hits = ShellHitMap::default();
        }
        self.tab_bar.reveal_focused |= self.endpoint.snapshot.as_ref().is_none_or(|old| {
            old.focused_tab_id != snapshot.focused_tab_id
                || old.focused_pane_id != snapshot.focused_pane_id
                || old.tabs.len() != snapshot.tabs.len()
                || old.panes.len() != snapshot.panes.len()
                || old.tabs.iter().zip(&snapshot.tabs).any(|(a, b)| {
                    a.tab_id != b.tab_id || a.workspace_id != b.workspace_id || a.label != b.label
                })
                || old.panes.iter().zip(&snapshot.panes).any(|(a, b)| {
                    a.pane_id != b.pane_id || a.tab_id != b.tab_id || a.label != b.label
                })
        });
        self.selection.observe_focus(&snapshot);
        if let Some(copy_pane_id) = self
            .copy_mode
            .as_ref()
            .map(|copy_mode| copy_mode.pane_id.clone())
        {
            let pane_exists = snapshot.pane(&copy_pane_id).is_some();
            let pane_focused = snapshot.focused_pane_id.as_deref() == Some(copy_pane_id.as_str());
            if pane_exists && pane_focused {
                if self.mode == ShellMode::Terminal {
                    self.mode = ShellMode::Copy;
                }
                if self.selection.range.is_none() {
                    self.sync_copy_selection();
                }
            } else {
                if self.copy_pipeline.busy() {
                    self.copy_pipeline.input.clear();
                }
                if !pane_exists {
                    self.copy_mode = None;
                    self.copy_pipeline.reset();
                }
                if self
                    .selection
                    .range
                    .as_ref()
                    .is_some_and(|selection| selection.pane_id == copy_pane_id)
                {
                    self.selection.discard_range();
                }
                if self.mode == ShellMode::Copy {
                    self.mode = ShellMode::Terminal;
                }
            }
        }
        let initialize_navigation =
            self.mode == ShellMode::Navigate && self.navigate_workspace_id.is_none();
        self.pane_scroll.retain_snapshot(&snapshot);

        self.endpoint.snapshot = Some(snapshot);
        if initialize_navigation {
            self.navigate_workspace_id = self.focused_navigation_target();
            self.reveal_mobile_workspace = true;
        }
        self.reconcile_pending_workspace_highlight();
        self.resume_mobile_switcher_if_ready();
    }

    pub(crate) fn set_surface(&mut self, mut surface: Surface) {
        let Some(snapshot) = self.endpoint.snapshot.as_ref() else {
            tracing::warn!("dropping pane surface before first snapshot");
            return;
        };
        if surface.boot_id != snapshot.boot_id {
            return;
        }
        if surface.projection_revision != snapshot.revision {
            if surface.projection_revision > snapshot.revision {
                tracing::warn!(
                    projection_revision = surface.projection_revision,
                    snapshot_revision = snapshot.revision,
                    "dropping pane surface ahead of its snapshot"
                );
            }
            return;
        }
        if self.surface.as_ref().is_some_and(|current| {
            current.projection_revision == surface.projection_revision
                && current.surface_revision > surface.surface_revision
        }) {
            return;
        }
        self.acknowledge_active_surface_agents(&surface);
        self.selection
            .observe_surface(self.surface.as_ref(), &surface);
        for pane in &surface.panes {
            self.pane_scroll.observe_surface(pane);
        }
        let mut invalidated_copy_pane = None;
        if let Some(copy_mode) = self.copy_mode.as_mut() {
            if let Some(pane) = surface
                .panes
                .iter()
                .find(|pane| pane.pane_id == copy_mode.pane_id)
            {
                let geometry = (pane.inner_rect.width, pane.inner_rect.height);
                let coordinates_changed = (copy_mode.viewport.width, copy_mode.viewport.height)
                    != geometry
                    || copy_mode.alternate_screen_active != pane.alternate_screen_active
                    || pane.scroll.is_some_and(|s| {
                        s.max_offset_from_bottom < u64::from(copy_mode.viewport.history_rows)
                    });
                if copy_mode.content_revision != pane.content_revision || coordinates_changed {
                    copy_mode.content_revision = pane.content_revision;
                    (copy_mode.viewport.width, copy_mode.viewport.height) = geometry;
                    copy_mode.alternate_screen_active = pane.alternate_screen_active;
                    if coordinates_changed {
                        copy_mode.selection = None;
                        invalidated_copy_pane = Some(copy_mode.pane_id.clone());
                    }
                    copy_mode.invalidate_search_results();
                }
                // Don't mix a projected offset with an older paint's history size.
                if let Some(scroll) = pane
                    .scroll
                    .filter(|_| !self.pane_scroll.has_target(&pane.pane_id))
                {
                    copy_mode.viewport.observe(
                        scroll.max_offset_from_bottom,
                        scroll.offset_from_bottom,
                        copy_mode.selection.is_some(),
                    );
                }
            }
        }
        if invalidated_copy_pane.as_ref().is_some_and(|pane_id| {
            self.selection
                .range
                .as_ref()
                .is_some_and(|selection| &selection.pane_id == pane_id)
        }) {
            self.selection.discard_range();
        }
        self.graphics
            .set_scene(std::mem::take(&mut surface.graphics));
        self.surface = Some(surface);
        self.invalidate_link_hover();
        self.resume_mobile_switcher_if_ready();
    }

    /// How long until this shell needs another tick, or `None` when nothing is
    /// scheduled. `None` lets the client block on input instead of waking ten
    /// times a second for a repaint that would draw nothing.
    pub(crate) fn timer_delay(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        let cap = std::time::Duration::from_millis(100);
        self.selection
            .autoscroll_deadline
            .into_iter()
            .chain(self.selection.repaint_deadline)
            .min()
            .map(|deadline| deadline.saturating_duration_since(now).min(cap))
    }

    pub(crate) fn invalidate_surface(&mut self) {
        self.surface = None;
        self.hits = ShellHitMap::default();
    }
}
