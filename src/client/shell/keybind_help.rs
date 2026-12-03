//! Help-overlay content and filtering for configured shell bindings.

use std::borrow::Cow;

use crate::config::{ActionKeybinds, IndexedKeybind, Keybinds};

pub(super) type KeybindHelpEntry = (String, Cow<'static, str>);
pub(super) type KeybindHelpGroup = (&'static str, Vec<KeybindHelpEntry>);

fn entry(key: impl Into<String>, label: &'static str) -> KeybindHelpEntry {
    (key.into(), Cow::Borrowed(label))
}

fn binding_label(bindings: &ActionKeybinds) -> String {
    bindings.label().unwrap_or_else(|| "unset".to_owned())
}

fn indexed_label(bindings: &[IndexedKeybind]) -> String {
    if bindings.is_empty() {
        return "unset".to_owned();
    }
    let mut parts = Vec::new();
    let mut index = 0;
    while index < bindings.len() {
        if let Some(prefix) = indexed_range_prefix(&bindings[index..]) {
            parts.push(format!("{prefix}1..9"));
            index += 9;
        } else {
            parts.push(bindings[index].label.clone());
            index += 1;
        }
    }
    parts.join(" / ")
}

fn indexed_range_prefix(bindings: &[IndexedKeybind]) -> Option<&str> {
    let run = bindings.get(..9)?;
    let prefix = run[0].label.strip_suffix('1')?;
    for (offset, binding) in run.iter().enumerate() {
        let digit = char::from(b'1' + offset as u8);
        if binding.label.strip_suffix(digit) != Some(prefix) {
            return None;
        }
    }
    Some(prefix)
}

pub(super) fn keybind_help_groups(
    keybinds: &Keybinds,
    prefixes: &[crate::config::KeyCombo],
    mobile_layout: bool,
) -> Vec<KeybindHelpGroup> {
    let mut groups = vec![(
        "global",
        vec![
            entry(crate::config::format_prefix_combos(prefixes), "prefix mode"),
            entry(binding_label(&keybinds.help), "keybinds"),
            entry(binding_label(&keybinds.detach), "detach"),
            entry(binding_label(&keybinds.reload_config), "reload config"),
            entry(
                binding_label(&keybinds.open_notification_target),
                "open notification target",
            ),
        ],
    )];
    if mobile_layout {
        groups.push((
            "mobile switcher",
            vec![
                entry(
                    binding_label(&keybinds.workspace_picker),
                    "open workspace switcher",
                ),
                entry("esc", "back"),
                entry("up / down", "workspace list"),
                entry("tab / shift+tab", "cycle pane"),
                entry("enter", "open workspace"),
                entry("1..9", "switch workspace"),
            ],
        ));
    }
    groups.extend([
        (
            "workspaces / tabs",
            vec![
                entry(binding_label(&keybinds.goto), "workspace navigator"),
                entry(binding_label(&keybinds.new_workspace), "new workspace"),
                entry(
                    binding_label(&keybinds.rename_workspace),
                    "rename workspace",
                ),
                entry(binding_label(&keybinds.close_workspace), "close workspace"),
                entry(binding_label(&keybinds.new_tab), "new tab"),
                entry(binding_label(&keybinds.rename_tab), "rename tab"),
                entry(
                    binding_label(&keybinds.previous_tab),
                    "previous pane in tab bar",
                ),
                entry(binding_label(&keybinds.next_tab), "next pane in tab bar"),
                entry(binding_label(&keybinds.move_tab_previous), "move tab left"),
                entry(binding_label(&keybinds.move_tab_next), "move tab right"),
                entry(indexed_label(&keybinds.switch_tab), "switch tab 1-9"),
            ],
        ),
        (
            "panes",
            vec![
                entry(binding_label(&keybinds.close_pane), "close pane"),
                entry(binding_label(&keybinds.rename_pane), "rename pane"),
                entry(binding_label(&keybinds.edit_scrollback), "edit scrollback"),
                entry(binding_label(&keybinds.clear_pane), "clear pane"),
                entry(binding_label(&keybinds.copy_mode), "copy mode"),
                entry(binding_label(&keybinds.last_pane), "last pane"),
            ],
        ),
    ]);

    groups
}

pub(super) fn filter_keybind_help_groups(
    groups: Vec<KeybindHelpGroup>,
    query: &str,
) -> Vec<KeybindHelpGroup> {
    if query.is_empty() {
        return groups;
    }
    let query = query.to_lowercase();
    groups
        .into_iter()
        .filter_map(|(group, entries)| {
            let entries = entries
                .into_iter()
                .filter(|(key, label)| {
                    key.to_lowercase().contains(&query) || label.to_lowercase().contains(&query)
                })
                .collect::<Vec<_>>();
            (!entries.is_empty()).then_some((group, entries))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};

    fn groups() -> Vec<KeybindHelpGroup> {
        vec![
            (
                "workspaces / tabs",
                vec![entry("g", "workspace navigator"), entry("c", "new tab")],
            ),
            (
                "panes",
                vec![entry("v", "split vertical"), entry("x", "close pane")],
            ),
        ]
    }

    #[test]
    fn filter_matches_labels_and_shortcuts_case_insensitively() {
        let filtered = filter_keybind_help_groups(groups(), "WoRk");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].1[0].1, "workspace navigator");

        let filtered = filter_keybind_help_groups(groups(), "x");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].1[0].1, "close pane");
        assert!(filter_keybind_help_groups(groups(), "panes").is_empty());
    }

    #[test]
    fn help_only_lists_the_workspace_switcher_in_mobile_layout() {
        let keybinds = Keybinds::default();
        for mobile in [false, true] {
            let groups = keybind_help_groups(&keybinds, &[], mobile);
            let entries = groups.iter().flat_map(|(_, entries)| entries);
            assert_eq!(entries.clone().any(|(key, _)| key == "prefix+w"), mobile);
            assert!(entries
                .clone()
                .any(|(key, label)| { key == "prefix+g" && label == "workspace navigator" }));
        }
    }

    #[test]
    fn help_lists_every_configured_prefix() {
        let groups = keybind_help_groups(
            &Keybinds::default(),
            &[
                (KeyCode::Char(' '), KeyModifiers::CONTROL),
                (KeyCode::Char('s'), KeyModifiers::CONTROL),
            ],
            false,
        );
        let global = &groups[0].1;
        assert_eq!(global[0].0, "ctrl+space / ctrl+s");
        assert_eq!(global[0].1, "prefix mode");
    }
}
