//! Pure shell action matching for direct, prefix and indexed bindings.

use crossterm::event::{KeyCode, KeyModifiers};

use super::{ShellMode, ShellState, UiAction};
use crate::config::Keybinds;
use crate::input::TerminalKey;

impl ShellState {
    pub(super) fn resolve_binding(&self, key: &TerminalKey, mode: ShellMode) -> Option<UiAction> {
        let bindings = &self.config.keybinds.keybinds;
        match mode {
            ShellMode::Terminal => resolve_key(bindings, key, false),
            ShellMode::Navigate => resolve_key(bindings, key, true),
            ShellMode::Prefix => resolve_key(bindings, key, true)
                .or_else(|| resolve_key(bindings, &generated_character_key(key)?, true)),
            ShellMode::Copy => None,
        }
    }
}

fn resolve_key(keybinds: &Keybinds, key: &TerminalKey, prefix: bool) -> Option<UiAction> {
    use UiAction::*;

    for (bindings, action) in [
        (&keybinds.help, Help),
        (&keybinds.workspace_picker, WorkspacePicker),
        (&keybinds.new_workspace, NewWorkspace),
        (&keybinds.rename_workspace, RenameWorkspace),
        (&keybinds.close_workspace, CloseWorkspace),
        (&keybinds.new_tab, NewTab),
        (&keybinds.rename_tab, RenameTab),
        (&keybinds.previous_tab, PreviousPaneInBar),
        (&keybinds.next_tab, NextPaneInBar),
        (&keybinds.move_tab_previous, MoveTabPrevious),
        (&keybinds.move_tab_next, MoveTabNext),
        (&keybinds.rename_pane, RenamePane),
        (&keybinds.edit_scrollback, EditScrollback),
        (&keybinds.copy_mode, CopyMode),
        (&keybinds.last_pane, LastPane),
        (&keybinds.close_pane, ClosePane),
        (&keybinds.reload_config, ReloadConfig),
        (&keybinds.detach, Detach),
        (&keybinds.goto, OpenNavigator),
    ] {
        let matched = if prefix {
            bindings.matches_prefix_key(key)
        } else {
            bindings.matches_direct_key(key)
        };
        if matched {
            return Some(action);
        }
    }
    resolve_switch_tab(keybinds, key, prefix)
}

fn resolve_switch_tab(keybinds: &Keybinds, key: &TerminalKey, prefix: bool) -> Option<UiAction> {
    let mut fallback = None;
    for binding in &keybinds.switch_tab {
        if binding.trigger.is_prefix() != prefix {
            continue;
        }
        let Some(index) = binding.matched_index(key) else {
            continue;
        };
        let action = UiAction::SwitchTab(index);
        if binding.trigger.combo().1 == key.modifiers {
            return Some(action);
        }
        // Keep the first shifted-symbol match unless an exact chord wins.
        fallback.get_or_insert(action);
    }
    fallback
}

fn generated_character_key(key: &TerminalKey) -> Option<TerminalKey> {
    let mut characters = key.generated_text.as_deref()?.chars();
    let character = characters.next()?;
    if character.is_control() || characters.next().is_some() {
        return None;
    }
    Some(TerminalKey::new(
        KeyCode::Char(character),
        KeyModifiers::empty(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::shell::ShellConfig;
    use crate::config::Config;

    fn shell(keys: &str) -> ShellState {
        let config: Config = toml::from_str(&format!("[keys]\n{keys}")).unwrap();
        assert!(config.collect_diagnostics().is_empty());
        ShellState::new(ShellConfig::from_config(&config))
    }

    #[test]
    fn only_prefix_mode_retries_with_the_generated_character() {
        let state = shell("");
        let key = TerminalKey::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
            .with_generated_text(Some("?".to_owned()));

        assert_eq!(
            state.resolve_binding(&key, ShellMode::Prefix),
            Some(UiAction::Help)
        );
        assert!(state.resolve_binding(&key, ShellMode::Navigate).is_none());
        let help = TerminalKey::new(KeyCode::Char('?'), KeyModifiers::empty());
        assert_eq!(
            state.resolve_binding(&help, ShellMode::Navigate),
            Some(UiAction::Help)
        );
    }

    #[test]
    fn switch_tab_prefers_exact_modifiers_over_an_earlier_shifted_match() {
        let key = TerminalKey::new(KeyCode::Char('1'), KeyModifiers::SHIFT)
            .with_shifted_codepoint('2' as u32);
        let fallback = shell(r#"switch_tab = "prefix+2""#);
        assert_eq!(
            fallback.resolve_binding(&key, ShellMode::Prefix),
            Some(UiAction::SwitchTab(1))
        );

        let state = shell(r#"switch_tab = ["prefix+2", "prefix+shift+1"]"#);
        assert_eq!(
            state.resolve_binding(&key, ShellMode::Prefix),
            Some(UiAction::SwitchTab(0))
        );
    }
}
