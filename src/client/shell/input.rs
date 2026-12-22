use super::*;
use crate::protocol::PaneInput;
use crate::raw_input::InputEvent;
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

/// True for Ctrl+[, the terminal-level equivalent of Esc.
///
/// A legacy terminal sends Ctrl+[ as 0x1b, the same byte as Esc, so it already
/// arrives as `KeyCode::Esc`. Under the kitty keyboard protocol the modified key
/// is reported on its own and reaches navigate mode as `Char('[')` with CONTROL.
/// Ctrl+Shift+[ stays distinct because it carries SHIFT.
///
/// Navigate mode checks this only after keybinding dispatch, so a configured
/// Ctrl+[ binding keeps working and this stays a fallback cancel.
fn is_ctrl_bracket_key(key: &crate::input::TerminalKey) -> bool {
    key.code == KeyCode::Char('[') && key.modifiers == KeyModifiers::CONTROL
}

impl ShellState {
    pub(crate) fn set_host_reports_key_releases(&mut self, reports: bool) {
        self.host_reports_key_releases = reports;
    }

    /// With Kitty report-all, typed keys arrive as reports; bare text (IME,
    /// compose) is a commit, not a physical key. If the keyboard probe was
    /// inconclusive, treat only bare non-ASCII text as a commit.
    /// Only text bound for the focused pane is a commit. In prefix, navigate
    /// and other Herdr-owned input, plain text is still a key that may run a
    /// binding (#5255).
    fn classify_key(&self, mut key: crate::input::TerminalKey) -> InputEvent {
        if key.plain_text
            && key.kind == KeyEventKind::Press
            && self.mode == ShellMode::Terminal
            && self.overlay.is_none()
        {
            if let Some(text) = key
                .generated_text
                .take_if(|text| self.host_reports_key_releases || !text.is_ascii())
            {
                return InputEvent::Text(text);
            }
        }
        InputEvent::Key(key)
    }

    #[cfg(test)]
    pub(crate) fn handle_input_bytes(&mut self, data: &[u8]) -> InputOutcome {
        self.handle_input(crate::raw_input::parse_framed_input(data))
    }

    fn route_text(
        &mut self,
        text: String,
        event: fn(String) -> PaneInput,
        outcome: &mut InputOutcome,
    ) {
        if !(self.mode == ShellMode::Navigate && self.workspace_preview_action_blocked())
            && self.insert_copy_search_text(&text)
        {
            outcome.repaint = true;
            return;
        }
        let keep_range = self.copy_or_terminal_mode() == ShellMode::Copy;
        outcome.repaint |= self.selection.interrupt_for_input(keep_range);
        if self.insert_overlay_text(&text) {
            outcome.repaint = true;
        } else if self.overlay.is_none() && self.mode == ShellMode::Terminal {
            self.push_focused_pane_event(event(text), outcome);
        }
    }

    pub(crate) fn handle_input(
        &mut self,
        events: impl IntoIterator<Item = InputEvent>,
    ) -> InputOutcome {
        let mut outcome = InputOutcome::default();
        for event in events {
            let event = match event {
                InputEvent::Key(key) => self.classify_key(key),
                other => other,
            };
            match event {
                InputEvent::Key(key) => self.handle_key(key, &mut outcome),
                InputEvent::Text(text) => {
                    self.route_text(text, PaneInput::TextCommit, &mut outcome)
                }
                InputEvent::Paste(text) => self.route_text(text, PaneInput::Paste, &mut outcome),
                InputEvent::Mouse(mouse) => self.handle_mouse(mouse, None, &mut outcome),
                InputEvent::PixelMouse(mouse, pixels) => {
                    self.handle_mouse(mouse, Some(pixels), &mut outcome)
                }
                InputEvent::OuterFocusGained => {
                    self.outer_focused = Some(true);
                    outcome.repaint |= self.config.redraw_on_focus_gained;
                    if let Some(surface) = self.surface.clone() {
                        outcome.repaint |= self.acknowledge_active_surface_agents(&surface);
                    }
                    outcome.push_core(CoreCommand::Focus { focused: true });
                }
                InputEvent::OuterFocusLost => {
                    outcome.repaint |= self.clear_link_hover();
                    self.outer_focused = Some(false);
                    self.release_input_leases(&mut outcome);
                    outcome.push_core(CoreCommand::Focus { focused: false });
                }
                InputEvent::HostDefaultColor { kind, color } => {
                    outcome.push_core(CoreCommand::HostTheme {
                        update: crate::protocol::HostThemeUpdate::DefaultColor { kind, color },
                    });
                    if kind == crate::terminal::DefaultColorKind::Background
                        && self.host_background != Some(color)
                    {
                        self.host_background = Some(color);
                        outcome.repaint = true;
                    }
                }
                InputEvent::HostPaletteColors { colors } => {
                    use crate::protocol::HostThemeUpdate::PaletteColors;
                    if let Some(CoreCommand::HostTheme {
                        update: PaletteColors(pending),
                    }) = outcome.last_core_mut()
                    {
                        if pending.len() + colors.len() <= 256 {
                            pending.extend(colors);
                            continue;
                        }
                    }
                    outcome.push_core(CoreCommand::HostTheme {
                        update: PaletteColors(colors),
                    });
                }
                InputEvent::HostCellSizeReport { .. } | InputEvent::Unsupported => {}
            }
        }
        outcome.repaint |= self.resume_mobile_switcher_if_ready();
        outcome
    }

    pub(super) fn handle_key(
        &mut self,
        key: crate::input::TerminalKey,
        outcome: &mut InputOutcome,
    ) {
        outcome.repaint |= self.clear_link_hover();
        // Preserve key order across asynchronous copy motions and searches.
        if self.mode == ShellMode::Copy && self.copy_pipeline.busy() {
            self.copy_pipeline.input.push_back(key);
            return;
        }
        match key.kind {
            KeyEventKind::Press => {
                self.input_leases.begin_press(&key);
                let initial_context = self.input_context();
                let target = self.route_key_press(&key, outcome);
                if let Some(target) = target.as_ref() {
                    Self::push_pane_key(target.clone(), key.clone(), outcome);
                }
                let resulting_context = self.input_context();
                self.input_leases.complete_press(
                    key,
                    self.host_reports_key_releases,
                    initial_context,
                    resulting_context,
                    target,
                );
            }
            KeyEventKind::Repeat => {
                let context = self.input_context();
                let target = match self.input_leases.plan_repeat(key.identity(), &context) {
                    crate::input::RepeatPlan::Forwarded(target) => Some(target),
                    crate::input::RepeatPlan::Reprocess => self.route_key_press(&key, outcome),
                    crate::input::RepeatPlan::Ignore => None,
                };
                if let Some(target) = target {
                    Self::push_pane_key(target, key, outcome);
                }
            }
            KeyEventKind::Release => {
                let Some(lease) = self.take_release_lease(&key) else {
                    return;
                };
                let crate::input::InputLease::Forwarded(lease) = lease else {
                    // Herdr consumed the press; its release stays with Herdr.
                    return;
                };
                // A VT release already names its key and shifted character exactly,
                // except around a non-Latin Ctrl chord: Ctrl alone resolves to
                // the physical key, so a modifier let go before the key flips
                // between the layout character and that key. It is released as
                // the key the pane saw pressed.
                let layout_chord =
                    key.code != lease.key.code && key.identity() == lease.key.identity();
                let release = if layout_chord {
                    lease
                        .key
                        .with_modifiers(key.modifiers)
                        .with_kind(KeyEventKind::Release)
                } else {
                    key
                };
                Self::push_pane_key(lease.target, release, outcome);
            }
        }
    }

    fn release_input_leases(&mut self, outcome: &mut InputOutcome) {
        for lease in self.input_leases.drain_forwarded() {
            // A press that arrived as plain text (IME commits, and printable keys
            // the host sends as text) reached the pane as text, not as a key
            // event. IME commits never get a host release, so inventing one per
            // character is noise. Key reports, with or without text, still get
            // their release.
            if lease.key.plain_text {
                continue;
            }
            Self::push_pane_key(
                lease.target,
                lease.key.with_kind(KeyEventKind::Release),
                outcome,
            );
        }
        if let Some(gesture) = self.pane_mouse_gesture.take() {
            self.send_pane_mouse(
                &gesture.hit,
                crossterm::event::MouseEventKind::Up(gesture.button),
                gesture.last_position,
                gesture.last_modifiers,
                outcome,
            );
        }
        self.copy_pipeline.input.clear();
    }

    fn binding_available(&self, action: &UiAction) -> bool {
        *action != UiAction::WorkspacePicker || self.mobile_layout_active()
    }

    fn route_key_press(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut InputOutcome,
    ) -> Option<String> {
        if self.overlay.is_some() {
            self.route_overlay_key(key, outcome);
            return None;
        }
        if matches!(key.code, KeyCode::Modifier(_)) {
            return None;
        }
        let keep_range =
            self.mode == ShellMode::Copy || self.copy_or_terminal_mode() == ShellMode::Copy;
        outcome.repaint |= self.selection.interrupt_for_input(keep_range);

        match self.mode {
            ShellMode::Terminal => {
                if let Some(action) = self
                    .resolve_binding(key, ShellMode::Terminal)
                    .filter(|action| self.binding_available(action))
                {
                    self.handle_action(action, outcome);
                    return None;
                }
                if self.config.keybinds.matches_prefix(key) {
                    self.mode = ShellMode::Prefix;
                    outcome.repaint = true;
                    return None;
                }
                self.focused_pane_id()
            }
            ShellMode::Prefix => {
                self.mode = self.copy_or_terminal_mode();
                outcome.repaint = true;
                if self.config.keybinds.matches_prefix(key) {
                    return self.focused_pane_id();
                }
                if key.code != KeyCode::Esc {
                    if let Some(action) = self
                        .resolve_binding(key, ShellMode::Prefix)
                        .filter(|action| self.binding_available(action))
                    {
                        self.handle_action(action, outcome);
                    }
                }
                None
            }
            ShellMode::Navigate => {
                self.route_navigate_key(key, outcome);
                None
            }
            ShellMode::Copy => {
                if self
                    .copy_mode
                    .as_ref()
                    .is_none_or(|copy_mode| copy_mode.search_prompt.is_none())
                    && self.config.keybinds.matches_prefix(key)
                {
                    self.mode = ShellMode::Prefix;
                    outcome.repaint = true;
                } else {
                    self.route_copy_mode_key(key, outcome);
                }
                None
            }
        }
    }

    pub(super) fn copy_or_terminal_mode(&self) -> ShellMode {
        if self.copy_mode.as_ref().is_some_and(|copy_mode| {
            self.focused_pane_id().as_deref() == Some(copy_mode.pane_id.as_str())
        }) {
            ShellMode::Copy
        } else {
            ShellMode::Terminal
        }
    }

    fn route_navigate_key(&mut self, key: &crate::input::TerminalKey, outcome: &mut InputOutcome) {
        self.pending_workspace_highlight = None;
        if key.code == KeyCode::Esc || self.config.keybinds.matches_prefix(key) {
            self.cancel_navigate(outcome);
            return;
        }

        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if modifiers.is_empty() {
            match code {
                KeyCode::Up | KeyCode::Down => {
                    self.move_navigate_workspace(if code == KeyCode::Up { -1 } else { 1 });
                    outcome.repaint = true;
                    return;
                }
                KeyCode::Enter => {
                    self.accept_navigate_workspace(outcome);
                    return;
                }
                _ => {}
            }
        }
        if self.workspace_preview_action_blocked() {
            // Bindings cannot run against a foreign preview, so Ctrl+[ has
            // nothing to lose to and cancels here the same way Esc does.
            if is_ctrl_bracket_key(key) {
                self.cancel_navigate(outcome);
                return;
            }
            self.push_notice(
                NoticeKind::Rejected,
                "navigate_endpoint_inactive",
                "Confirm workspace first",
                "Select an available workspace and press Enter before using workspace or pane actions",
            );
            outcome.repaint = true;
            return;
        }

        if let Some(index) = ('1'..='9').position(|digit| {
            crate::config::terminal_key_matches_combo(
                key,
                (KeyCode::Char(digit), KeyModifiers::empty()),
            )
        }) {
            if let Some(workspace_id) = self
                .endpoint
                .snapshot
                .as_deref()
                .and_then(|snapshot| Some(snapshot.workspaces.get(index)?.workspace_id.clone()))
            {
                self.mode = ShellMode::Terminal;
                self.navigate_workspace_id = None;
                self.push_endpoint_method(
                    crate::actions::Action::WorkspaceFocus(crate::actions::WorkspaceTarget {
                        workspace_id,
                    }),
                    outcome,
                );
                outcome.repaint = true;
            }
            return;
        }

        if modifiers.is_empty() && matches!(code, KeyCode::Tab | KeyCode::BackTab) {
            self.cycle_pane(code == KeyCode::BackTab, outcome);
            self.cancel_navigate(outcome);
            return;
        }

        if let Some(action) = self.resolve_binding(key, ShellMode::Navigate) {
            self.handle_navigate_action(action, outcome);
        } else if is_ctrl_bracket_key(key) {
            self.cancel_navigate(outcome);
        }
    }

    fn cancel_navigate(&mut self, outcome: &mut InputOutcome) {
        self.mode = self.copy_or_terminal_mode();
        self.navigate_workspace_id = None;
        outcome.repaint = true;
    }

    fn handle_navigate_action(&mut self, action: UiAction, outcome: &mut InputOutcome) {
        if !self.indexed_navigation_target_exists(&action) {
            return;
        }
        self.mode = ShellMode::Terminal;
        self.handle_action(action, outcome);
        if self.mode == ShellMode::Navigate {
            self.mode = self.copy_or_terminal_mode();
        }
        self.navigate_workspace_id = None;
        outcome.repaint = true;
    }

    fn indexed_navigation_target_exists(&self, action: &UiAction) -> bool {
        match action {
            UiAction::SwitchTab(index) => self
                .endpoint
                .snapshot
                .as_deref()
                .and_then(|snapshot| {
                    let workspace_id = snapshot.focused_workspace_id.as_deref()?;
                    snapshot
                        .tabs
                        .iter()
                        .filter(|tab| tab.workspace_id == workspace_id)
                        .nth(*index)
                })
                .is_some(),
            _ => true,
        }
    }

    fn cycle_pane(&mut self, reverse: bool, outcome: &mut InputOutcome) {
        let Some(snapshot) = self.endpoint.snapshot.as_deref() else {
            return;
        };
        let Some(tab_id) = snapshot.focused_tab_id.as_deref() else {
            return;
        };
        // The retained surface contains only the revealed pane; the snapshot
        // lists all panes in the current tab, including hidden siblings.
        let panes: Vec<_> = snapshot
            .panes
            .iter()
            .filter(|pane| pane.tab_id == tab_id)
            .collect();
        if panes.is_empty() {
            return;
        }
        let current = panes
            .iter()
            .position(|pane| Some(pane.pane_id.as_str()) == snapshot.focused_pane_id.as_deref())
            .unwrap_or(0);
        let next = if reverse {
            (current + panes.len() - 1) % panes.len()
        } else {
            (current + 1) % panes.len()
        };
        let pane_id = panes[next].pane_id.clone();
        self.push_endpoint_method(
            crate::actions::Action::PaneFocus(crate::actions::PaneTarget { pane_id }),
            outcome,
        );
    }

    fn input_context(&self) -> InputContext {
        InputContext {
            mode: self.mode,
            overlay: self.overlay.as_ref().map(Overlay::kind),
            // `v` starts selecting before the first motion makes the range visible.
            // Showing the highlight must not cancel that motion's key repeats.
            retained_selection: self
                .copy_mode
                .as_ref()
                .is_some_and(|mode| mode.selection.is_some())
                || self
                    .selection
                    .range
                    .as_ref()
                    .is_some_and(crate::selection::Selection::is_visible),
        }
    }

    pub(super) fn focused_pane_id(&self) -> Option<String> {
        self.endpoint
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_pane_id.clone())
    }

    /// The tracked press for a release. A press that arrived as text ("A") is
    /// reported released as its key ("a", shifted alternate "A"), possibly after
    /// Shift was let go, so the shifted alternate and the letter's other case
    /// also match.
    fn take_release_lease(
        &mut self,
        key: &crate::input::TerminalKey,
    ) -> Option<crate::input::InputLease<InputContext, String>> {
        if let Some(lease) = self.input_leases.remove(key.identity()) {
            return Some(lease);
        }
        let KeyCode::Char(c) = key.identity() else {
            return None;
        };
        fn single(mut chars: impl Iterator<Item = char>) -> Option<char> {
            match (chars.next(), chars.next()) {
                (Some(only), None) => Some(only),
                _ => None,
            }
        }
        let other_case = if c.is_lowercase() {
            single(c.to_uppercase())
        } else {
            single(c.to_lowercase())
        }
        .filter(|other| *other != c);
        key.shifted_codepoint
            .and_then(char::from_u32)
            .into_iter()
            .chain(other_case)
            .find_map(|candidate| self.input_leases.remove(KeyCode::Char(candidate)))
            // Shifted punctuation ("?") released after Shift: the report names
            // only the unshifted key ("/"), which depends on the layout.
            .or_else(|| self.input_leases.remove_sole_text_press())
    }

    fn push_pane_key(pane_id: String, key: crate::input::TerminalKey, outcome: &mut InputOutcome) {
        if let Some(event) = PaneInput::from_terminal_key(key) {
            super::push_pane_event(pane_id, event, outcome);
        }
    }

    fn push_focused_pane_event(&self, event: PaneInput, outcome: &mut InputOutcome) {
        if let Some(pane_id) = self.focused_pane_id() {
            super::push_pane_event(pane_id, event, outcome);
        }
    }
}
