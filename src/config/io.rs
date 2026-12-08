use std::path::{Path, PathBuf};

use tracing::warn;

use super::{model::LoadedConfig, Config, CONFIG_PATH_ENV_VAR};

const KNOWN_TOP_LEVEL_CONFIG_KEYS: &[&str] = &["advanced", "keys", "terminal", "theme", "ui"];

pub fn app_dir_name() -> &'static str {
    if cfg!(debug_assertions) {
        "herdr-dev"
    } else {
        "herdr"
    }
}

pub fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    platform_config_dir()
}

pub fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_STATE_HOME") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    platform_state_dir()
}

fn platform_config_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(format!(".config/{}", app_dir_name()))
    } else {
        std::env::temp_dir().join(app_dir_name())
    }
}

fn platform_state_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(format!(".local/state/{}", app_dir_name()))
    } else {
        std::env::temp_dir().join(format!("{}-state", app_dir_name()))
    }
}

/// Normalize UTF-8 byte-order marks in config text.
///
/// TOML tolerates a single BOM at the very start of the document, but a BOM at
/// the start of a later line makes the parser reject the whole file. A
/// line-oriented edit can displace a leading BOM into the middle of the file,
/// so drop line-start BOMs that the TOML parser actually rejects. A U+FEFF that
/// is valid string data is kept, because its parse error would not point at it.
fn normalize_utf8_bom(content: &str) -> String {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    if !content.contains('\u{feff}') {
        return content.to_owned();
    }

    let mut normalized = content.to_owned();
    while let Err(error) = normalized.parse::<toml::Value>() {
        let Some(span) = error.span() else {
            break;
        };
        if normalized.get(span.clone()) != Some("\u{feff}") {
            break;
        }
        normalized.replace_range(span, "");
    }
    normalized
}

pub(super) fn read_optional_config(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(Some(normalize_utf8_bom(&content))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

impl Config {
    pub fn load() -> LoadedConfig {
        let path = config_path();
        let content = match read_optional_config(&path) {
            Ok(Some(content)) => content,
            Ok(None) => {
                return LoadedConfig {
                    config: Self::default(),
                    diagnostics: Vec::new(),
                    invalid_sections: Vec::new(),
                };
            }
            Err(err) => {
                warn!(err = %err, "config read error, using defaults");
                return LoadedConfig {
                    config: Self::default(),
                    diagnostics: vec![format!("config read error: {err}; using defaults")],
                    invalid_sections: Vec::new(),
                };
            }
        };

        match deserialize_with_ignored::<Config, _>(toml::Deserializer::new(&content)) {
            Ok((config, ignored_keys)) => {
                let (unknown_sections, mut diagnostics) =
                    unknown_top_level_sections_from_str(&content);
                diagnostics.extend(unknown_config_key_diagnostics(
                    ignored_keys
                        .into_iter()
                        .filter(|path| {
                            !matches!(path.as_slice(), [ConfigKeyPathSegment::Key(key)] if unknown_sections.contains(key))
                        })
                        .collect(),
                    None,
                ));
                diagnostics.extend(config.collect_diagnostics());
                LoadedConfig {
                    config,
                    diagnostics,
                    invalid_sections: Vec::new(),
                }
            }
            Err(err) => {
                warn!(err = %err, "config parse error, using defaults");
                LoadedConfig {
                    config: Self::default(),
                    diagnostics: vec![format!("config parse error: {err}; using defaults")],
                    invalid_sections: Vec::new(),
                }
            }
        }
    }
}

pub(super) fn resolve_config_relative_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }

    config_path()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(path)
}

pub fn config_path() -> PathBuf {
    if let Ok(path) = std::env::var(CONFIG_PATH_ENV_VAR) {
        return PathBuf::from(path);
    }
    config_dir().join("config.toml")
}

pub fn config_diagnostic_summary(diagnostics: &[String]) -> Option<String> {
    if diagnostics.is_empty() {
        return None;
    }

    let target = config_path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml")
        .to_string();
    let read_error = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.starts_with("config read error:"));
    let impact = if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.contains("using defaults"))
    {
        if read_error {
            " unreadable; using defaults"
        } else {
            " invalid; using defaults"
        }
    } else if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.contains("keeping current config"))
    {
        if read_error {
            " unreadable; keeping current config"
        } else {
            " invalid; keeping current config"
        }
    } else if diagnostics
        .iter()
        .all(|diagnostic| diagnostic.starts_with("unknown config key "))
    {
        " has unknown keys"
    } else {
        ""
    };

    Some(format!("{target}{impact}; ht config check"))
}

pub fn load_live_config() -> Result<LoadedConfig, Vec<String>> {
    let path = config_path();
    let content = match read_optional_config(&path) {
        Ok(Some(content)) => content,
        Ok(None) => {
            return Ok(LoadedConfig {
                config: Config::default(),
                diagnostics: Vec::new(),
                invalid_sections: Vec::new(),
            });
        }
        Err(err) => {
            return Err(vec![format!(
                "config read error: {err}; keeping current config"
            )]);
        }
    };
    load_live_config_from_str(&content)
}

fn load_live_config_from_str(content: &str) -> Result<LoadedConfig, Vec<String>> {
    let value = content
        .parse::<toml::Value>()
        .map_err(|err| vec![format!("config parse error: {err}; keeping current config")])?;
    let table = value.as_table().ok_or_else(|| {
        vec![
            "config parse error: top-level config must be a table; keeping current config"
                .to_string(),
        ]
    })?;

    let mut config = Config::default();
    let mut diagnostics = unknown_top_level_section_diagnostics(table);
    diagnostics.extend(unknown_top_level_config_key_diagnostics(table));
    let mut invalid_sections = Vec::new();

    load_live_section(
        table,
        "theme",
        "theme config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.theme = section,
    );
    load_live_section(
        table,
        "keys",
        "keybinding config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.keys = section,
    );
    load_live_section(
        table,
        "terminal",
        "terminal config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.terminal = section,
    );
    load_live_section(
        table,
        "ui",
        "ui config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.ui = section,
    );
    load_live_section(
        table,
        "advanced",
        "advanced config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.advanced = section,
    );
    Ok(LoadedConfig {
        config,
        diagnostics,
        invalid_sections,
    })
}

fn unknown_top_level_sections_from_str(content: &str) -> (Vec<String>, Vec<String>) {
    let Ok(value) = content.parse::<toml::Value>() else {
        return (Vec::new(), Vec::new());
    };
    let Some(table) = value.as_table() else {
        return (Vec::new(), Vec::new());
    };

    let mut keys = Vec::new();
    let mut diagnostics = Vec::new();
    for (key, value) in table {
        if let Some(diagnostic) = unknown_top_level_section_diagnostic(key, value) {
            keys.push(key.clone());
            diagnostics.push(diagnostic);
        }
    }
    (keys, diagnostics)
}

fn unknown_top_level_section_diagnostics(
    table: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    table
        .iter()
        .filter_map(|(key, value)| unknown_top_level_section_diagnostic(key, value))
        .collect()
}

fn unknown_top_level_section_diagnostic(key: &str, value: &toml::Value) -> Option<String> {
    if KNOWN_TOP_LEVEL_CONFIG_KEYS.contains(&key) {
        return None;
    }

    let header = if value.is_table() {
        format!("[{key}]")
    } else if value
        .as_array()
        .is_some_and(|items| !items.is_empty() && items.iter().all(toml::Value::is_table))
    {
        format!("[[{key}]]")
    } else {
        return None;
    };

    Some(format!("unknown config section {header}; ignoring section"))
}

fn unknown_top_level_config_key_diagnostics(
    table: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    let paths = table
        .iter()
        .filter(|(key, value)| {
            !KNOWN_TOP_LEVEL_CONFIG_KEYS.contains(&key.as_str())
                && unknown_top_level_section_diagnostic(key, value).is_none()
        })
        .map(|(key, _)| vec![ConfigKeyPathSegment::Key(key.clone())])
        .collect();
    unknown_config_key_diagnostics(paths, None)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ConfigKeyPathSegment {
    Key(String),
    Index(usize),
}

fn config_key_path(path: &serde_ignored::Path<'_>) -> Vec<ConfigKeyPathSegment> {
    fn visit(path: &serde_ignored::Path<'_>, segments: &mut Vec<ConfigKeyPathSegment>) {
        match path {
            serde_ignored::Path::Root => {}
            serde_ignored::Path::Seq { parent, index } => {
                visit(parent, segments);
                segments.push(ConfigKeyPathSegment::Index(*index));
            }
            serde_ignored::Path::Map { parent, key } => {
                visit(parent, segments);
                segments.push(ConfigKeyPathSegment::Key(key.clone()));
            }
            serde_ignored::Path::Some { parent }
            | serde_ignored::Path::NewtypeStruct { parent }
            | serde_ignored::Path::NewtypeVariant { parent } => visit(parent, segments),
        }
    }

    let mut segments = Vec::new();
    visit(path, &mut segments);
    segments
}

fn format_config_key_path(path: &[ConfigKeyPathSegment]) -> String {
    path.iter()
        .map(|segment| match segment {
            ConfigKeyPathSegment::Key(key)
                if !key.is_empty()
                    && key.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
                    }) =>
            {
                key.clone()
            }
            ConfigKeyPathSegment::Key(key) => toml::Value::String(key.clone()).to_string(),
            ConfigKeyPathSegment::Index(index) => index.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn unknown_config_key_diagnostics(
    paths: Vec<Vec<ConfigKeyPathSegment>>,
    section: Option<&str>,
) -> Vec<String> {
    let mut paths: Vec<Vec<ConfigKeyPathSegment>> = paths
        .into_iter()
        .map(|mut path| {
            if let Some(section) = section {
                path.insert(0, ConfigKeyPathSegment::Key(section.to_string()));
            }
            path
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .map(|path| {
            format!(
                "unknown config key {}; ignoring key",
                format_config_key_path(&path)
            )
        })
        .collect()
}

fn deserialize_with_ignored<'de, T, D>(
    deserializer: D,
) -> Result<(T, Vec<Vec<ConfigKeyPathSegment>>), D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    let mut ignored = Vec::new();
    let value = serde_ignored::deserialize(deserializer, |path| {
        ignored.push(config_key_path(&path));
    })?;
    Ok((value, ignored))
}

fn load_live_section<T>(
    table: &toml::map::Map<String, toml::Value>,
    section: &'static str,
    label: &str,
    diagnostics: &mut Vec<String>,
    invalid_sections: &mut Vec<String>,
    apply: impl FnOnce(T),
) where
    T: serde::de::DeserializeOwned,
{
    let Some(value) = table.get(section) else {
        return;
    };

    match deserialize_with_ignored(value.clone()) {
        Ok((section_config, ignored_keys)) => {
            diagnostics.extend(unknown_config_key_diagnostics(ignored_keys, Some(section)));
            apply(section_config);
        }
        Err(err) => {
            diagnostics.push(format!(
                "invalid {label}: {err}; keeping current {section} settings"
            ));
            invalid_sections.push(section.to_string());
        }
    }
}

/// Write a key = value pair in a TOML section (creates section if missing).
pub fn remove_keybinding_config_sections(content: &str) -> (String, bool) {
    let mut result = Vec::new();
    let mut removed = false;
    let mut skipping_key_section = false;
    let mut in_table = false;

    for line in content.lines() {
        let trimmed = line.trim();

        if let Some(table_name) = toml_table_header_name(trimmed) {
            in_table = true;
            skipping_key_section = is_keys_table_name(table_name);
            if skipping_key_section {
                removed = true;
                continue;
            }
        } else if skipping_key_section || (!in_table && is_top_level_keys_assignment(trimmed)) {
            removed = true;
            continue;
        }

        result.push(line.to_string());
    }

    let mut updated = result.join("\n");
    if content.ends_with('\n') || !updated.is_empty() {
        updated.push('\n');
    }
    (updated, removed)
}

fn toml_table_header_name(trimmed: &str) -> Option<&str> {
    if let Some(name) = trimmed
        .strip_prefix("[[")
        .and_then(|value| value.strip_suffix("]]"))
    {
        return Some(name.trim());
    }
    trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .map(str::trim)
}

fn is_keys_table_name(name: &str) -> bool {
    name == "keys" || name.starts_with("keys.")
}

fn is_top_level_keys_assignment(trimmed: &str) -> bool {
    trimmed.starts_with("keys ") || trimmed.starts_with("keys=") || trimmed.starts_with("keys.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_diagnostic_summary_uses_compact_actionable_banner() {
        let diagnostics = vec![
            "one".to_string(),
            "two".to_string(),
            "three".to_string(),
            "four".to_string(),
            "five".to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml; ht config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_unknown_keys_compactly() {
        let diagnostics = vec![
            "unknown config key ui.redraw_on_focus_gain; ignoring key".to_string(),
            "unknown config key keys.new_tabb; ignoring key".to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml has unknown keys; ht config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_keeps_mixed_diagnostics_generic() {
        let diagnostics = vec![
            "invalid ui config: invalid type: string; keeping current ui settings".to_string(),
            "unknown config key keys.new_tabb; ignoring key".to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml; ht config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_default_fallback() {
        let diagnostics = vec![
            "config parse error: TOML parse error at line 33, column 8\n   |\n33 | type = \"popup\"\n   |        ^^^^^^^\nunknown variant `popup`; using defaults"
                .to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml invalid; using defaults; ht config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_unreadable_config_impact() {
        let startup = vec!["config read error: permission denied; using defaults".to_string()];
        assert_eq!(
            config_diagnostic_summary(&startup).as_deref(),
            Some("config.toml unreadable; using defaults; ht config check")
        );

        let reload =
            vec!["config read error: permission denied; keeping current config".to_string()];
        assert_eq!(
            config_diagnostic_summary(&reload).as_deref(),
            Some("config.toml unreadable; keeping current config; ht config check")
        );
    }

    #[test]
    fn config_diagnostic_summary_reports_retained_live_config() {
        let diagnostics = vec![
            "config parse error: TOML parse error at line 7, column 4; keeping current config"
                .to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("config.toml invalid; keeping current config; ht config check")
        );
    }

    #[test]
    fn config_loaders_report_unreadable_path() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path =
            std::env::temp_dir().join(format!("herdr-config-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let startup = Config::load();
        assert!(startup
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("config read error")
                && diagnostic.contains("using defaults")));

        let reload = load_live_config().unwrap_err();
        assert!(reload.iter().any(|diagnostic| {
            diagnostic.contains("config read error")
                && diagnostic.contains("keeping current config")
        }));

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn retired_runtime_settings_are_ignored_without_losing_active_config_or_rewriting() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "ht-retired-runtime-config-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        // Even obsolete values of the wrong type must be ignored, not invalidate
        // neighboring active settings. Both startup and live parsing are covered.
        let content = r#"
onboarding = "unused"
[remote]
manage_ssh_config = "unused"
[server]
headless_cols = 0
headless_rows = "unused"
[session]
resume_agents_on_restore = "unused"
startup_per_agent_delay_ms = -1
[update]
channel = "unused"
[terminal]
default_shell = "fish"
shell_mode = ["unused"]
new_cwd = false
[experimental]
kitty_graphics = true
pane_history = "unused"
reveal_hidden_cursor_for_cjk_ime = "unused"
cjk_ime_agents = false
cjk_ime_cursor_shape = -1
[advanced]
scrollback_limit_lines = 5000
[ui]
mobile_width_threshold = 32
redraw_on_focus_gained = false
[ui.toast]
clipboard_enabled = false
enabled = true
delivery = "terminal"
delay_seconds = -1
[ui.toast.herdr]
position = "top-right"
[keys]
open_notification_target = "prefix+o"
detach = "prefix+o"
extra_prefixes = "ctrl+plus"
[keys.indexed]
tabs = "ctrl"
"#;
        std::fs::write(&path, content).unwrap();
        let previous = std::env::var_os(CONFIG_PATH_ENV_VAR);
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);
        let startup = Config::load();
        let live = load_live_config();
        match previous {
            Some(value) => std::env::set_var(CONFIG_PATH_ENV_VAR, value),
            None => std::env::remove_var(CONFIG_PATH_ENV_VAR),
        }
        let unchanged = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(unchanged, content);

        let mut expected = ["experimental", "remote", "server", "session", "update"]
            .map(|section| format!("unknown config section [{section}]; ignoring section"))
            .to_vec();
        expected.extend(
            [
                "onboarding",
                "keys.extra_prefixes",
                "keys.indexed",
                "keys.open_notification_target",
                "terminal.shell_mode",
                "terminal.new_cwd",
                "ui.toast.enabled",
                "ui.toast.delivery",
                "ui.toast.delay_seconds",
                "ui.toast.herdr",
            ]
            .map(|key| format!("unknown config key {key}; ignoring key")),
        );
        expected.sort();
        for loaded in [startup, live.unwrap()] {
            let mut diagnostics = loaded.diagnostics;
            diagnostics.sort();
            assert_eq!(diagnostics, expected);
            assert!(loaded.invalid_sections.is_empty());
            assert_eq!(loaded.config.terminal.default_shell, "fish");
            assert_eq!(loaded.config.advanced.scrollback_limit_lines, 5000);
            assert_eq!(loaded.config.ui.mobile_width_threshold, 32);
            assert!(!loaded.config.ui.redraw_on_focus_gained);
            assert!(!loaded.config.ui.toast.clipboard_enabled);
            assert_eq!(loaded.config.prefix_keys(), Config::default().prefix_keys());
            let bindings = loaded.config.keybinds();
            assert_eq!(bindings.detach.labels(), ["prefix+o"]);
            assert_eq!(bindings.switch_tab.len(), 9);
            assert_eq!(bindings.switch_tab[0].label, "prefix+1");
        }
    }

    #[test]
    fn retired_clipboard_toast_table_is_reported_as_unknown() {
        let loaded = load_live_config_from_str(
            "[ui.toast.clipboard]\nenabled = false\nposition = 'top-left'",
        )
        .unwrap();
        assert_eq!(
            loaded.diagnostics,
            ["unknown config key ui.toast.clipboard; ignoring key"]
        );
        assert!(loaded.config.ui.toast.clipboard_enabled);
        assert_eq!(
            loaded.config.ui.toast.position,
            crate::config::ToastPosition::BottomCenter
        );
    }

    #[test]
    fn load_live_config_warns_about_unknown_top_level_sections() {
        let loaded = load_live_config_from_str(
            r#"
[toast]
enabled = false

[ui.toast]
clipboard_enabled = false
"#,
        )
        .unwrap();

        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config section [toast]; ignoring section"]
        );
        assert!(loaded.invalid_sections.is_empty());
        assert!(!loaded.config.ui.toast.clipboard_enabled);
    }

    #[test]
    fn retired_custom_commands_do_not_displace_local_keybindings() {
        for retired in [
            "command = false",
            "command = 42",
            "command = [{ key = 'prefix+n', command = 'echo ignored' }]",
            "command = [{ key = 'prefix+1', command = 'echo ignored' }]",
        ] {
            let content = format!("[keys]\nprefix = 'ctrl+x'\nnew_tab = 'prefix+c'\n{retired}\n[ui]\nredraw_on_focus_gained = false\n");
            let loaded = load_live_config_from_str(&content).unwrap();
            assert_eq!(
                loaded.diagnostics,
                ["unknown config key keys.command; ignoring key"]
            );
            assert!(loaded.invalid_sections.is_empty());
            assert!(!loaded.config.ui.redraw_on_focus_gained);
            assert_eq!(
                loaded.config.prefix_keys(),
                vec![(
                    crossterm::event::KeyCode::Char('x'),
                    crossterm::event::KeyModifiers::CONTROL
                )]
            );
            let keybinds = loaded.config.keybinds();
            assert_eq!(keybinds.new_tab.labels(), ["prefix+c"]);
            assert!(keybinds
                .next_tab
                .labels()
                .iter()
                .any(|label| label == "prefix+n"));
            assert_eq!(keybinds.switch_tab.len(), 9);
        }
    }

    #[test]
    fn removed_presentation_and_byte_budget_options_are_unknown_keys() {
        for (section, keys) in [
            (
                "ui",
                &[
                    "mouse_capture",
                    "copy_on_select",
                    "host_cursor",
                    "confirm_close",
                    "prompt_new_tab_name",
                    "prompt_new_workspace_name",
                    "pane_borders",
                    "pane_outer_borders",
                    "pane_scrollbars",
                    "pane_gaps",
                    "right_click_passthrough_modifier",
                    "show_agent_labels_on_pane_borders",
                    "hide_tab_bar_when_single_tab",
                    "window_title",
                    "tab_bar_right",
                    "tab_bar_right_separator",
                    "agent_panel_scope",
                ][..],
            ),
            (
                "advanced",
                &["scrollback_limit_bytes", "scrollback_lines"][..],
            ),
        ] {
            for key in keys {
                let loaded =
                    load_live_config_from_str(&format!("[{section}]\n{key} = 'ignored'\n"))
                        .unwrap();
                assert!(loaded.invalid_sections.is_empty(), "{section}.{key}");
                assert_eq!(
                    loaded.diagnostics,
                    [format!("unknown config key {section}.{key}; ignoring key")]
                );
                assert_eq!(
                    loaded.config.advanced.scrollback_limit_lines,
                    super::super::DEFAULT_SCROLLBACK_LIMIT_LINES
                );
            }
        }
    }

    #[test]
    fn retired_navigation_and_pane_bindings_are_ignored_without_claiming_keys() {
        let loaded = load_live_config_from_str(
            r#"
[keys]
previous_workspace = "f3"
next_workspace = "f3"
previous_agent = "f3"
next_agent = "f3"
focus_agent = "f3"
switch_workspace = "f3"
cycle_pane_next = "f3"
cycle_pane_previous = "f3"
clear_pane = "f3"
last_pane = "prefix+tab"
new_tab = "f3"

[keys.indexed]
workspaces = "ctrl"
agents = "alt"
"#,
        )
        .unwrap();

        assert!(loaded.invalid_sections.is_empty());
        let keys = loaded.config.keybinds();
        assert_eq!(keys.new_tab.labels(), ["f3"]);
        assert_eq!(keys.last_pane.labels(), ["prefix+tab"]);
        assert_eq!(keys.switch_tab.len(), 9);
        assert_eq!(loaded.diagnostics.len(), 10);
        for key in [
            "previous_workspace",
            "next_workspace",
            "previous_agent",
            "next_agent",
            "focus_agent",
            "switch_workspace",
            "cycle_pane_next",
            "cycle_pane_previous",
            "clear_pane",
            "indexed",
        ] {
            assert!(loaded
                .diagnostics
                .contains(&format!("unknown config key keys.{key}; ignoring key")));
        }
    }

    #[test]
    fn load_live_config_warns_about_unknown_keys_and_applies_known_siblings() {
        let loaded = load_live_config_from_str(
            r##"
plugin = []

[theme.custom]
accentt = "#ffffff"

[keys]
fullscreen = "f3"
navigate_workspace_up = "k"
navigate_workspace_down = "j"
new_tab = "f3"
new_tabb = "prefix+t"
remote_image_paste = "f3"
split_vertical = "f3"

[[keys.command]]
key = "prefix+g"
command = "git status"
descrption = "status"

[ui]
redraw_on_focus_gained = false
redraw_on_focus_gain = true
"foo.bar" = true
"foo.?.bar" = false

[ui.toast]
clipboard_enabled = false
clipboard_enabld = true

[ui.sidebar.agents.rows_by_agent]
claude = [["terminal_title"]]
"##,
        )
        .unwrap();

        assert_eq!(
            loaded.diagnostics,
            vec![
                "unknown config key plugin; ignoring key",
                "unknown config key theme.custom.accentt; ignoring key",
                "unknown config key keys.command; ignoring key",
                "unknown config key keys.fullscreen; ignoring key",
                "unknown config key keys.navigate_workspace_down; ignoring key",
                "unknown config key keys.navigate_workspace_up; ignoring key",
                "unknown config key keys.new_tabb; ignoring key",
                "unknown config key keys.remote_image_paste; ignoring key",
                "unknown config key keys.split_vertical; ignoring key",
                "unknown config key ui.\"foo.?.bar\"; ignoring key",
                "unknown config key ui.\"foo.bar\"; ignoring key",
                "unknown config key ui.redraw_on_focus_gain; ignoring key",
                "unknown config key ui.sidebar; ignoring key",
                "unknown config key ui.toast.clipboard_enabld; ignoring key",
            ]
        );
        assert!(loaded.invalid_sections.is_empty());
        assert!(!loaded.config.ui.redraw_on_focus_gained);
        assert!(!loaded.config.ui.toast.clipboard_enabled);
        assert_eq!(loaded.config.keybinds().new_tab.labels(), ["f3"]);
    }

    #[test]
    fn retired_theme_sound_and_settings_keep_the_single_override_and_live_siblings() {
        let content = r##"
[theme]
name = { ignored = true }
auto_switch = []
light_name = false
dark_name = 42
[theme.custom]
accent = "#12ab34"
light = false
dark = 42
[ui]
sound = { enabled = "invalid", path = 42 }
accent = false
status_indicators = "symbols"
[keys]
settings = { ignored = true }
new_tab = "f7"
"##;
        let loaded = load_live_config_from_str(content).expect("retired fields are ignored");
        assert!(
            loaded.invalid_sections.is_empty(),
            "{:?}",
            loaded.diagnostics
        );
        let startup: Config = toml::from_str(content).expect("startup accepts retired values");
        for config in [&loaded.config, &startup] {
            assert_eq!(
                config.theme.custom.as_ref().unwrap().accent.as_deref(),
                Some("#12ab34")
            );
            assert_eq!(
                config.ui.status_indicators,
                super::super::StatusIndicatorStyle::Symbols
            );
            assert_eq!(
                config.keys.new_tab.clone(),
                super::super::BindingConfig::one("f7")
            );
        }
        for retired in [
            "theme.name",
            "theme.auto_switch",
            "theme.light_name",
            "theme.dark_name",
            "theme.custom.light",
            "theme.custom.dark",
            "ui.sound",
            "ui.accent",
            "keys.settings",
        ] {
            assert!(
                loaded
                    .diagnostics
                    .iter()
                    .any(|d| d.contains(retired) && d.contains("ignoring")),
                "missing retired diagnostic {retired}: {:?}",
                loaded.diagnostics
            );
        }
    }

    #[test]
    fn retired_sidebar_settings_warn_without_invalidating_live_siblings() {
        let loaded = load_live_config_from_str(
            r##"
[keys]
toggle_sidebar = 42
new_tab = "prefix+t"
[ui]
sidebar_width = "retired"
sidebar_min_width = -5
sidebar_max_width = []
sidebar_start_collapsed = "retired"
sidebar_collapsed_mode = 17
agent_panel_sort = "priority"
redraw_on_focus_gained = false
mobile_width_threshold = 72
[ui.sidebar.agents]
rows = "retired"
[theme.custom]
sidebar_bg = 17
accent = "#123456"
"##,
        )
        .expect("retired values must be ignored, not invalidate keys/ui/theme");
        assert!(loaded.invalid_sections.is_empty());
        assert!(!loaded.config.ui.redraw_on_focus_gained);
        assert_eq!(loaded.config.ui.mobile_width_threshold, 72);
        assert_eq!(loaded.config.keybinds().new_tab.labels(), ["prefix+t"]);
        assert_eq!(
            loaded
                .config
                .theme
                .custom
                .as_ref()
                .and_then(|c| c.accent.as_deref()),
            Some("#123456")
        );
        for key in [
            "keys.toggle_sidebar",
            "ui.sidebar_width",
            "ui.sidebar_min_width",
            "ui.sidebar_max_width",
            "ui.sidebar_start_collapsed",
            "ui.sidebar_collapsed_mode",
            "ui.agent_panel_sort",
            "ui.sidebar",
            "theme.custom.sidebar_bg",
        ] {
            assert!(
                loaded
                    .diagnostics
                    .iter()
                    .any(|d| d == &format!("unknown config key {key}; ignoring key")),
                "{key}: {:?}",
                loaded.diagnostics
            );
        }
    }

    #[test]
    fn retired_worktree_settings_load_with_ignored_key_and_section_diagnostics() {
        let loaded = load_live_config_from_str(
            r#"
[keys]
new_workspace = "prefix+shift+n"
new_worktree = "prefix+shift+g"
open_worktree = "prefix+g"
remove_worktree = "prefix+shift+d"

[worktrees]
directory = "~/Projects/herdr-worktrees"

[ui]
mobile_width_threshold = 32
"#,
        )
        .unwrap();

        assert!(loaded.invalid_sections.is_empty());
        for diagnostic in [
            "unknown config key keys.new_worktree; ignoring key",
            "unknown config key keys.open_worktree; ignoring key",
            "unknown config key keys.remove_worktree; ignoring key",
            "unknown config section [worktrees]; ignoring section",
        ] {
            assert!(
                loaded.diagnostics.iter().any(|found| found == diagnostic),
                "{diagnostic} missing from {:?}",
                loaded.diagnostics
            );
        }
        assert!(
            loaded
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.starts_with("unknown config")),
            "retired worktree settings must only be reported as ignored: {:?}",
            loaded.diagnostics
        );
        // Live settings beside the retired keys keep applying.
        assert_eq!(loaded.config.ui.mobile_width_threshold, 32);
        let keys = loaded.config.keybinds();
        assert!(keys
            .new_workspace
            .bindings
            .iter()
            .any(|binding| binding.label == "prefix+shift+n"));
        assert!(keys.close_workspace.bindings.is_empty());
    }

    #[test]
    fn retired_ascii_input_source_setting_loads_with_ignored_key_diagnostic() {
        let loaded = load_live_config_from_str(
            r#"
[ui]
switch_ascii_input_source_in_prefix = true
mobile_width_threshold = 32

[keys]
new_workspace = "prefix+shift+n"
"#,
        )
        .unwrap();

        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config key ui.switch_ascii_input_source_in_prefix; ignoring key"],
            "the retired key must only be reported as ignored"
        );
        // The retired key must not stop the sibling keys in the same section from
        // parsing, nor the other live sections from applying.
        assert_eq!(loaded.config.ui.mobile_width_threshold, 32);
        assert!(loaded
            .config
            .keybinds()
            .new_workspace
            .bindings
            .iter()
            .any(|binding| binding.label == "prefix+shift+n"));
    }

    #[test]
    fn invalid_section_is_reported_without_discarding_valid_sections() {
        let loaded = load_live_config_from_str(
            r#"
[ui]
redraw_on_focus_gained = "yes"

[advanced]
scrollback_limit_lines = 5000
"#,
        )
        .unwrap();

        // `invalid_sections` is the signal live reload consumers use to keep their
        // previous values for that section; this load verifies the signal and that
        // the rejected section is not applied, not that a running client kept a
        // pre-existing non-default value.
        assert_eq!(loaded.invalid_sections, vec!["ui"]);
        assert_eq!(loaded.diagnostics.len(), 1);
        assert!(
            loaded.diagnostics[0].contains("invalid ui config")
                && loaded.diagnostics[0].contains("keeping current ui settings"),
            "unexpected diagnostic: {:?}",
            loaded.diagnostics
        );
        assert!(
            loaded.config.ui.redraw_on_focus_gained,
            "the rejected section's values are not applied"
        );
        assert_eq!(loaded.config.advanced.scrollback_limit_lines, 5000);
    }

    #[test]
    fn load_live_config_discards_ignored_keys_from_an_invalid_section() {
        let loaded = load_live_config_from_str(
            r#"
[ui]
redraw_on_focus_gained = "yes"
redraw_on_focus_gain = true
"#,
        )
        .unwrap();

        assert_eq!(loaded.diagnostics.len(), 1);
        assert!(loaded.diagnostics[0].contains("invalid ui config"));
        assert!(!loaded.diagnostics[0].starts_with("unknown config key"));
        assert_eq!(loaded.invalid_sections, vec!["ui"]);
    }

    #[test]
    fn startup_config_load_warns_about_unknown_top_level_sections() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "herdr-config-unknown-section-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"
[[plugin]]
id = "example"

[ui.toast]
clipboard_enabled = false
"#,
        )
        .unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let loaded = Config::load();

        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config section [[plugin]]; ignoring section"]
        );
        assert!(!loaded.config.ui.toast.clipboard_enabled);

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn remove_keybinding_config_sections_removes_keys_tables_only() {
        let content = r#"onboarding = false

[theme]
name = "catppuccin"

[keys]
prefix = "ctrl+a"
new_tab = "c"

[[keys.command]]
key = "g"
command = "lazygit"

[keys.indexed]
tabs = "ctrl"

[ui]
redraw_on_focus_gained = false
"#;

        let (updated, removed) = remove_keybinding_config_sections(content);

        assert!(removed);
        assert!(updated.contains("onboarding = false"));
        assert!(updated.contains("[theme]\nname = \"catppuccin\""));
        assert!(updated.contains("[ui]\nredraw_on_focus_gained = false"));
        assert!(!updated.contains("[keys]"));
        assert!(!updated.contains("[[keys.command]]"));
        assert!(!updated.contains("[keys.indexed]"));
        assert!(toml::from_str::<toml::Value>(&updated).is_ok());
    }

    #[test]
    fn remove_keybinding_config_sections_reports_noop_without_keys() {
        let content = "[ui]\nredraw_on_focus_gained = true\n";
        let (updated, removed) = remove_keybinding_config_sections(content);
        assert!(!removed);
        assert_eq!(updated, content);
    }

    #[test]
    fn normalize_utf8_bom_removes_a_leading_bom() {
        let content = "\u{feff}onboarding = false\n[terminal]\n";
        assert_eq!(
            normalize_utf8_bom(content),
            "onboarding = false\n[terminal]\n"
        );
    }

    #[test]
    fn normalize_utf8_bom_recovers_from_a_displaced_mid_file_bom() {
        let content = "onboarding = false\n\u{feff}[terminal]\ndefault_shell = \"pwsh.exe\"\n";
        let normalized = normalize_utf8_bom(content);
        assert_eq!(
            normalized,
            "onboarding = false\n[terminal]\ndefault_shell = \"pwsh.exe\"\n"
        );
        assert!(normalized.parse::<toml::Value>().is_ok());
    }

    #[test]
    fn normalize_utf8_bom_preserves_boms_in_multiline_basic_strings() {
        let content = "[theme]\nname = \"\"\"\nfirst\n\u{feff}second\n\"\"\"\n";
        assert!(content.parse::<toml::Value>().is_ok());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn normalize_utf8_bom_preserves_boms_in_multiline_literal_strings() {
        let content = "[theme]\nname = '''\nfirst\n\u{feff}second\n'''\n";
        assert!(content.parse::<toml::Value>().is_ok());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn normalize_utf8_bom_preserves_string_boms_despite_other_errors() {
        let content = "[theme]\nname = \"\"\"\nfirst\n\u{feff}second\n\"\"\"\nbroken = \n";
        assert!(content.parse::<toml::Value>().is_err());
        assert_eq!(normalize_utf8_bom(content), content);
    }

    #[test]
    fn config_load_recovers_from_a_mid_file_bom() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "herdr-config-mid-file-bom-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            b"[ui]\nredraw_on_focus_gained = false\n\xEF\xBB\xBF[terminal]\ndefault_shell = \"pwsh.exe\"\n",
        )
        .unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let loaded = Config::load();

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);

        assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
        assert_eq!(loaded.config.terminal.default_shell, "pwsh.exe");
    }
}
