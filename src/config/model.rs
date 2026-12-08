use std::{
    collections::BTreeSet,
    num::{NonZeroU16, NonZeroUsize},
};

use serde::{Deserialize, Deserializer, Serialize};

use super::key_fields::key_fields;
use super::keybinds::{format_key_combo, DEFAULT_PREFIX};
use super::{
    BindingConfig, ThemeConfig, DEFAULT_MOBILE_WIDTH_THRESHOLD, DEFAULT_MOUSE_SCROLL_LINES,
    DEFAULT_SCROLLBACK_LIMIT_LINES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ToastPosition {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    #[default]
    BottomCenter,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StatusIndicatorStyle {
    #[default]
    Dots,
    Symbols,
}

impl StatusIndicatorStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dots => "dots",
            Self::Symbols => "symbols",
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct ToastConfig {
    pub position: ToastPosition,
    pub duration_seconds: NonZeroU16,
    pub clipboard_enabled: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    /// Executable used for new interactive panes. Empty means SHELL, then /bin/sh.
    pub default_shell: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigReloadStatus {
    Applied,
    Partial,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ConfigReloadReport {
    pub status: ConfigReloadStatus,
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: ThemeConfig,
    pub terminal: TerminalConfig,
    pub keys: KeysConfig,
    pub ui: UiConfig,
    pub advanced: AdvancedConfig,
}

#[derive(Debug)]
pub struct LoadedConfig {
    pub config: Config,
    pub diagnostics: Vec<String>,
    pub invalid_sections: Vec<String>,
}

macro_rules! define_keys_config {
    ((); $( $section:ident {
        $( $(#[$attr:meta])* $field:ident: $ty:ty = $default:expr => $kind:ident; )*
    } )*) => {
        #[derive(Debug, Clone, Serialize)]
        pub struct KeysConfig {
            /// Prefix key(s) to enter prefix mode (e.g. "ctrl+a", "f12", "esc", or an
            /// array to accept several).
            pub prefix: BindingConfig,
            $($( $(#[$attr])* pub $field: $ty, )*)*
            #[serde(skip_serializing)]
            pub(crate) user_fields: BTreeSet<&'static str>,
        }

        impl Default for KeysConfig {
            fn default() -> Self {
                Self {
                    prefix: BindingConfig::one(format_key_combo(DEFAULT_PREFIX)),
                    $($( $field: $default, )*)*
                    user_fields: BTreeSet::new(),
                }
            }
        }

        #[derive(Debug, Default, Deserialize)]
        #[serde(default)]
        struct KeysConfigOverlay {
            prefix: Option<BindingConfig>,
            $($( $(#[$attr])* $field: Option<$ty>, )*)*
        }

        impl KeysConfigOverlay {
            fn apply_fields(self, keys: &mut KeysConfig) {
                $($(
                    if let Some(value) = self.$field {
                        keys.$field = value;
                        keys.user_fields.insert(stringify!($field));
                    }
                )*)*
                if let Some(prefix) = self.prefix {
                    keys.prefix = prefix;
                    keys.user_fields.insert("prefix");
                }
            }
        }
    };
}

key_fields!(define_keys_config);

impl<'de> Deserialize<'de> for KeysConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let input = KeysConfigOverlay::deserialize(deserializer)?;
        let mut keys = KeysConfig::default();
        input.apply_fields(&mut keys);
        Ok(keys)
    }
}

impl KeysConfig {
    pub(crate) fn key_field_is_user_configured(&self, field: &str) -> bool {
        self.user_fields.contains(field)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TabBarPositionConfig {
    Top,
    #[default]
    Bottom,
}

/// Configurable presentation preferences. Mouse capture, automatic selection copy,
/// native cursors, direct creation/closing, and inner-only pane dividers are fixed policy.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Terminal width at or below which Herdr uses the mobile single-column layout. Default: 64.
    pub mobile_width_threshold: u16,
    /// Modifier that lets right-click gestures pass through to pane apps. Empty disables it.
    /// Force a full host-terminal redraw when the outer terminal regains focus. Default: true.
    pub redraw_on_focus_gained: bool,
    /// Lines to scroll per mouse wheel notch. Default: 3.
    pub mouse_scroll_lines: Option<NonZeroUsize>,
    /// Desktop tab row placement. Default: bottom.
    pub tab_bar_position: TabBarPositionConfig,
    /// Agent status indicator style. Saved values are "dots" or "symbols". Default: "dots".
    pub status_indicators: StatusIndicatorStyle,
    /// Presentation of transient client notices.
    pub toast: ToastConfig,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct AdvancedConfig {
    /// Physical history rows retained per client pane, approximately (whole-page pruning).
    /// Default: 1000. Zero disables history. Applied when the client starts.
    pub scrollback_limit_lines: u32,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            mobile_width_threshold: DEFAULT_MOBILE_WIDTH_THRESHOLD,
            redraw_on_focus_gained: true,
            mouse_scroll_lines: None,
            tab_bar_position: TabBarPositionConfig::default(),
            status_indicators: StatusIndicatorStyle::Dots,
            toast: ToastConfig::default(),
        }
    }
}

impl UiConfig {
    pub fn mouse_scroll_lines(&self) -> usize {
        self.mouse_scroll_lines
            .map(NonZeroUsize::get)
            .unwrap_or(DEFAULT_MOUSE_SCROLL_LINES)
    }
}

impl ToastConfig {
    pub fn duration(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.duration_seconds.get().into())
    }
}

impl Default for ToastConfig {
    fn default() -> Self {
        Self {
            position: ToastPosition::default(),
            duration_seconds: NonZeroU16::new(3).expect("three is nonzero"),
            clipboard_enabled: true,
        }
    }
}

impl Default for AdvancedConfig {
    fn default() -> Self {
        Self {
            scrollback_limit_lines: DEFAULT_SCROLLBACK_LIMIT_LINES,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_scroll_lines_rejects_zero() {
        let toml = r#"
[ui]
mouse_scroll_lines = 0
"#;
        assert!(toml::from_str::<Config>(toml).is_err());
    }

    #[test]
    fn kitty_graphics_setting_is_ignored() {
        let config: Config = toml::from_str(
            r#"
[terminal]
kitty_graphics = false
"#,
        )
        .unwrap();
        assert_eq!(config.terminal.default_shell, "");
    }

    #[test]
    fn scrollback_line_limit_accepts_zero_but_rejects_negative_or_overflowing_counts() {
        let config: Config = toml::from_str("[advanced]\nscrollback_limit_lines = 0").unwrap();
        assert_eq!(config.advanced.scrollback_limit_lines, 0);
        for count in ["-1", "4294967296", "\"1000\""] {
            assert!(toml::from_str::<Config>(&format!(
                "[advanced]\nscrollback_limit_lines = {count}"
            ))
            .is_err());
        }
    }
}
