#[cfg(test)]
use crossterm::event::KeyEvent;
use crossterm::event::{KeyCode, KeyModifiers};
use serde::{Deserialize, Serialize};
use tracing::warn;

use super::{key_fields::key_fields, Config};
use crate::input::TerminalKey;

pub type KeyCombo = (KeyCode, KeyModifiers);

/// Built-in prefix used when `keys.prefix` is unset or invalid.
pub(crate) const DEFAULT_PREFIX: KeyCombo = (KeyCode::Char('a'), KeyModifiers::CONTROL);

#[derive(Debug, Clone)]
pub struct LiveKeybindConfig {
    /// Every configured prefix key. The first entry is the primary prefix used
    /// for compact display; all entries enter prefix mode.
    pub prefix: Vec<KeyCombo>,
    pub keybinds: Keybinds,
}

impl LiveKeybindConfig {
    /// Whether `key` is one of the configured prefix keys.
    pub fn matches_prefix(&self, key: &TerminalKey) -> bool {
        self.prefix
            .iter()
            .any(|combo| terminal_key_matches_combo(key, *combo))
    }

    /// Primary prefix combo, used for the compact status bar.
    pub fn primary_prefix(&self) -> Option<KeyCombo> {
        self.prefix.first().copied()
    }

    /// Primary prefix rendered for the compact status bar.
    pub fn primary_prefix_label(&self) -> String {
        self.primary_prefix()
            .map(format_key_combo)
            .unwrap_or_else(|| format_key_combo(DEFAULT_PREFIX))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum BindingConfig {
    One(String),
    Many(Vec<String>),
}

impl Default for BindingConfig {
    fn default() -> Self {
        Self::One(String::new())
    }
}

impl BindingConfig {
    pub fn one(value: impl Into<String>) -> Self {
        Self::One(value.into())
    }

    pub fn empty() -> Self {
        Self::One(String::new())
    }

    fn values(&self) -> &[String] {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Many(values) => values,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingTrigger {
    Direct(KeyCombo),
    Prefix(KeyCombo),
}

impl BindingTrigger {
    pub fn combo(self) -> KeyCombo {
        match self {
            Self::Direct(combo) | Self::Prefix(combo) => combo,
        }
    }

    pub fn is_direct(self) -> bool {
        matches!(self, Self::Direct(_))
    }

    pub fn is_prefix(self) -> bool {
        matches!(self, Self::Prefix(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBinding {
    pub trigger: BindingTrigger,
    pub label: String,
}

impl ResolvedBinding {
    #[cfg(test)]
    fn matches_key_event(&self, key: &KeyEvent) -> bool {
        key_event_matches_combo(key, self.trigger.combo())
    }

    fn matches_terminal_key(&self, key: &TerminalKey) -> bool {
        terminal_key_matches_combo(key, self.trigger.combo())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionKeybinds {
    pub bindings: Vec<ResolvedBinding>,
}

impl ActionKeybinds {
    #[cfg(test)]
    pub fn prefix(label: &str) -> Self {
        let raw = if label.starts_with("prefix+") {
            label.to_string()
        } else {
            format!("prefix+{label}")
        };
        let trigger = parse_binding_string(&raw)
            .and_then(|parsed| match parsed {
                ParsedBinding::Single(binding) => Some(binding),
                ParsedBinding::Range(_) => None,
            })
            .expect("prefix binding should parse");
        Self {
            bindings: vec![trigger],
        }
    }

    #[cfg(test)]
    pub fn direct(label: &str) -> Self {
        let trigger = parse_binding_string(label)
            .and_then(|parsed| match parsed {
                ParsedBinding::Single(binding) => Some(binding),
                ParsedBinding::Range(_) => None,
            })
            .expect("direct binding should parse");
        Self {
            bindings: vec![trigger],
        }
    }

    #[cfg(test)]
    pub fn matches_prefix(&self, key: &KeyEvent) -> bool {
        self.bindings
            .iter()
            .any(|binding| binding.trigger.is_prefix() && binding.matches_key_event(key))
    }

    pub fn matches_prefix_key(&self, key: &TerminalKey) -> bool {
        self.bindings
            .iter()
            .any(|binding| binding.trigger.is_prefix() && binding.matches_terminal_key(key))
    }

    pub fn matches_direct_key(&self, key: &TerminalKey) -> bool {
        self.bindings
            .iter()
            .any(|binding| binding.trigger.is_direct() && binding.matches_terminal_key(key))
    }

    pub fn labels(&self) -> Vec<String> {
        self.bindings
            .iter()
            .map(|binding| binding.label.clone())
            .collect()
    }

    pub fn label(&self) -> Option<String> {
        let labels = self.labels();
        if labels.is_empty() {
            None
        } else {
            Some(labels.join(" / "))
        }
    }

    pub fn prefix_rhs_label(&self) -> Option<String> {
        let labels: Vec<String> = self
            .bindings
            .iter()
            .filter(|binding| binding.trigger.is_prefix())
            .map(|binding| {
                binding
                    .label
                    .strip_prefix("prefix+")
                    .unwrap_or(&binding.label)
                    .to_string()
            })
            .collect();
        if labels.is_empty() {
            None
        } else {
            Some(labels.join(" / "))
        }
    }
}

pub type IndexedKeybind = ResolvedBinding;

impl ResolvedBinding {
    pub fn matched_index(&self, key: &TerminalKey) -> Option<usize> {
        let combo = self.trigger.combo();
        let (expected_code, _) = normalize_key_combo(combo);
        let KeyCode::Char(key_number @ '1'..='9') = expected_code else {
            return None;
        };
        let legacy_shifted_number = matches!(key.code, KeyCode::Char(c)
            if shifted_number_symbol(c) == Some(key_number)
                && indexed_shifted_number_matches(key, combo, key_number));
        if terminal_key_matches_combo(key, combo) || legacy_shifted_number {
            Some((key_number as usize) - ('1' as usize))
        } else {
            None
        }
    }
}

// Drive storage and conflict precedence from the same list as the TOML fields.
macro_rules! binding_type {
    (action) => { ActionKeybinds };
    (indexed) => { Vec<IndexedKeybind> };
}

macro_rules! define_keybinds {
    ((); $( $section:ident {
        $( $(#[$attr:meta])* $field:ident: $ty:ty = $default:expr => $kind:ident; )*
    } )*) => {
        #[derive(Debug, Clone)]
        pub struct Keybinds {
            $($(pub $field: binding_type!($kind),)*)*
        }

        impl Keybinds {
            fn resolve(config: &Config, registry: &mut BindingRegistry) -> Self {
                let mut keys = Self { $($($field: Default::default(),)*)* };
                // Explicit bindings override defaults, even those earlier in the list.
                for source in [BindingSource::User, BindingSource::Default] {
                    $($(
                        if config.binding_source(stringify!($field)) == source {
                            keys.$field = registry.parse(
                                concat!("keys.", stringify!($field)),
                                &config.keys.$field,
                                source,
                            );
                        }
                    )*)*
                }
                keys
            }
        }
    };
}

key_fields!(define_keybinds);

impl Default for Keybinds {
    fn default() -> Self {
        Config::default().keybinds()
    }
}

#[derive(Clone)]
enum ParsedBinding {
    Single(ResolvedBinding),
    Range(Vec<ResolvedBinding>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindingSource {
    Default,
    User,
}

#[derive(Default)]
struct BindingRegistry {
    taken: std::collections::HashMap<BindingTrigger, (&'static str, BindingSource)>,
    diagnostics: Vec<String>,
}

impl Config {
    fn binding_source(&self, name: &str) -> BindingSource {
        if self.keys.key_field_is_user_configured(name) {
            BindingSource::User
        } else {
            BindingSource::Default
        }
    }

    pub(super) fn validated_keybinds(
        &self,
    ) -> (Option<String>, Vec<KeyCombo>, Vec<String>, Keybinds) {
        let (prefix, prefix_diag, diagnostics) = parse_prefix_keys(&self.keys.prefix);
        let mut registry = BindingRegistry {
            diagnostics,
            ..Default::default()
        };
        // The prefix starts prefix mode; pressing it twice sends a literal prefix.
        let source = self.binding_source("prefix");
        for combo in prefix.iter().copied().map(normalize_key_combo) {
            for trigger in [BindingTrigger::Direct(combo), BindingTrigger::Prefix(combo)] {
                registry.taken.insert(trigger, ("keys.prefix", source));
            }
        }
        let keys = Keybinds::resolve(self, &mut registry);
        for diag in prefix_diag.iter().chain(&registry.diagnostics) {
            warn!(message = %diag, "config diagnostic");
        }
        (prefix_diag, prefix, registry.diagnostics, keys)
    }
}

trait BindingList: Default {
    const INDEXED: bool;
    fn push_binding(&mut self, binding: ResolvedBinding);
}

impl BindingList for ActionKeybinds {
    const INDEXED: bool = false;
    fn push_binding(&mut self, binding: ResolvedBinding) {
        self.bindings.push(binding);
    }
}

impl BindingList for Vec<IndexedKeybind> {
    const INDEXED: bool = true;
    fn push_binding(&mut self, binding: ResolvedBinding) {
        self.push(binding);
    }
}

impl BindingRegistry {
    fn parse<T: BindingList>(
        &mut self,
        field: &'static str,
        config: &BindingConfig,
        source: BindingSource,
    ) -> T {
        let mut bindings = T::default();
        for raw in config
            .values()
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            match parse_binding_string(raw) {
                Some(ParsedBinding::Single(binding)) => self.register(field, source, binding, &mut bindings),
                Some(ParsedBinding::Range(range)) if T::INDEXED => {
                    for binding in range {
                        self.register(field, source, binding, &mut bindings);
                    }
                }
                Some(ParsedBinding::Range(_)) => self.diagnostics.push(format!("range keybinding is only valid for indexed actions: {field} = {raw:?}; disabling binding")),
                None => self.diagnostics.push(format!("invalid keybinding: {field} = {raw:?}; disabling binding")),
            }
        }
        bindings
    }

    fn register<T: BindingList>(
        &mut self,
        field: &'static str,
        source: BindingSource,
        binding: ResolvedBinding,
        bindings: &mut T,
    ) {
        let combo = binding.trigger.combo();
        let label = &binding.label;
        let trigger = match binding.trigger {
            BindingTrigger::Direct(_) => BindingTrigger::Direct(normalize_key_combo(combo)),
            BindingTrigger::Prefix(_) => BindingTrigger::Prefix(normalize_key_combo(combo)),
        };
        let diagnostic = if T::INDEXED && !matches!(combo.0, KeyCode::Char('1'..='9')) {
            format!("indexed keybinding must use 1..9: {field} = {label:?}; disabling binding")
        } else if let Some(&(first, owner)) = self.taken.get(&trigger) {
            if source == BindingSource::Default && owner == BindingSource::User {
                return;
            }
            if first == "keys.prefix" && trigger.is_prefix() {
                format!("reserved keybinding: {field} = {label:?} uses keys.prefix as the prefix-mode key; pressing the prefix twice sends a literal prefix key, so this binding is disabled")
            } else {
                format!("{label}: kept {first}, disabled {field}")
            }
        } else if trigger.is_direct() && is_unmodified_printable(combo) {
            let suggestion = format!("prefix+{label}");
            format!("unsafe direct keybinding: {field} = {label:?} would intercept typing; use {suggestion:?} to require the prefix; disabling binding")
        } else {
            self.taken.insert(trigger, (field, source));
            bindings.push_binding(binding);
            return;
        };
        self.diagnostics.push(diagnostic);
    }
}

fn parse_binding_string(raw: &str) -> Option<ParsedBinding> {
    let trimmed = raw.trim();
    let prefix = trimmed.strip_prefix("prefix+");
    let body = prefix.unwrap_or(trimmed);
    let resolve = |combo| {
        let label = format_key_combo(combo);
        if prefix.is_some() {
            ResolvedBinding {
                trigger: BindingTrigger::Prefix(combo),
                label: format!("prefix+{label}"),
            }
        } else {
            ResolvedBinding {
                trigger: BindingTrigger::Direct(combo),
                label,
            }
        }
    };
    if let Some(modifiers) = parse_range_modifiers(body) {
        let range = ('1'..='9')
            .map(|ch| resolve((KeyCode::Char(ch), modifiers)))
            .collect();
        Some(ParsedBinding::Range(range))
    } else {
        Some(ParsedBinding::Single(resolve(parse_key_combo(body)?)))
    }
}

pub fn format_key_combo(binding: KeyCombo) -> String {
    let (code, modifiers) = binding;
    let mut parts = Vec::new();
    if modifiers.contains(KeyModifiers::CONTROL) {
        parts.push("ctrl".to_string());
    }
    if modifiers.contains(KeyModifiers::ALT) {
        parts.push("alt".to_string());
    }
    if modifiers.contains(KeyModifiers::SHIFT) && !matches!(code, KeyCode::BackTab) {
        parts.push("shift".to_string());
    }
    if modifiers.contains(KeyModifiers::SUPER) {
        parts.push("super".to_string());
    }
    if modifiers.contains(KeyModifiers::HYPER) {
        parts.push("hyper".to_string());
    }
    if modifiers.contains(KeyModifiers::META) {
        parts.push("meta".to_string());
    }

    let key = match code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "enter".to_string(),
        KeyCode::Esc => "esc".to_string(),
        KeyCode::Tab => "tab".to_string(),
        KeyCode::BackTab => "shift+tab".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Left => "left".to_string(),
        KeyCode::Right => "right".to_string(),
        KeyCode::Up => "up".to_string(),
        KeyCode::Down => "down".to_string(),
        KeyCode::F(n) => format!("f{n}"),
        _ => format!("{:?}", code).to_lowercase(),
    };

    if matches!(code, KeyCode::BackTab) {
        return if parts.is_empty() {
            key
        } else {
            format!("{}+{key}", parts.join("+"))
        };
    }

    parts.push(key);
    parts.join("+")
}

fn parse_modifier_token(token: &str) -> Option<KeyModifiers> {
    match token.to_lowercase().as_str() {
        "ctrl" | "control" => Some(KeyModifiers::CONTROL),
        "shift" => Some(KeyModifiers::SHIFT),
        "alt" | "option" | "meta" => Some(KeyModifiers::ALT),
        "cmd" | "command" | "super" => Some(KeyModifiers::SUPER),
        "hyper" => Some(KeyModifiers::HYPER),
        _ => None,
    }
}

fn parse_range_modifiers(s: &str) -> Option<KeyModifiers> {
    let mut modifiers = KeyModifiers::empty();
    let mut saw_range = false;
    for part in s.split('+') {
        let trimmed = part.trim();
        if trimmed == "1..9" {
            if saw_range {
                return None;
            }
            saw_range = true;
        } else {
            modifiers |= parse_modifier_token(trimmed)?;
        }
    }
    saw_range.then_some(modifiers)
}

fn parse_modifier_combo(s: &str) -> Option<KeyModifiers> {
    let mut modifiers = KeyModifiers::empty();
    let parts: Vec<&str> = s.split('+').collect();
    if parts.is_empty() {
        return None;
    }

    for part in &parts {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            return None;
        }
        modifiers |= parse_modifier_token(trimmed)?;
    }

    if modifiers.is_empty() {
        None
    } else {
        Some(modifiers)
    }
}

fn parse_key_combo(s: &str) -> Option<KeyCombo> {
    let s = s.trim();
    // Labels must round-trip through the local binding parser. A literal
    // plus is the key after the final separator, not an empty key token.
    if s == "+" {
        return Some((KeyCode::Char('+'), KeyModifiers::empty()));
    }
    if let Some(modifiers) = s.strip_suffix("++") {
        return Some((KeyCode::Char('+'), parse_modifier_combo(modifiers)?));
    }
    let parts: Vec<&str> = s.split('+').collect();
    let mut modifiers = KeyModifiers::empty();
    let mut key_str: Option<&str> = None;

    for part in &parts {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(modifier) = parse_modifier_token(trimmed) {
            modifiers |= modifier;
        } else if key_str.is_some() {
            return None;
        } else {
            key_str = Some(trimmed);
        }
    }

    let key_str = key_str?;
    let single_char = single_key_char(key_str);
    let lower = key_str.to_lowercase();
    let code = match lower.as_str() {
        "space" | " " => KeyCode::Char(' '),
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" if modifiers.contains(KeyModifiers::SHIFT) => {
            modifiers.remove(KeyModifiers::SHIFT);
            KeyCode::BackTab
        }
        "tab" => KeyCode::Tab,
        "backspace" | "bs" => KeyCode::Backspace,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "minus" => KeyCode::Char('-'),
        "comma" => KeyCode::Char(','),
        "period" => KeyCode::Char('.'),
        "slash" => KeyCode::Char('/'),
        "backslash" => KeyCode::Char('\\'),
        "quote" => KeyCode::Char('\''),
        "double_quote" | "double-quote" => KeyCode::Char('"'),
        "semicolon" => KeyCode::Char(';'),
        "colon" => KeyCode::Char(':'),
        "percent" => KeyCode::Char('%'),
        "ampersand" => KeyCode::Char('&'),
        "backtick" => KeyCode::Char('`'),
        "plus" => KeyCode::Char('+'),
        _ if single_char.is_some() => {
            let ch = single_char?;
            if ch.is_ascii_uppercase() {
                modifiers |= KeyModifiers::SHIFT;
                KeyCode::Char(ch.to_ascii_lowercase())
            } else {
                KeyCode::Char(ch)
            }
        }
        s if s.starts_with('f') => s[1..].parse::<u8>().ok().map(KeyCode::F)?,
        _ => return None,
    };

    Some(normalize_key_combo((code, modifiers)))
}

fn single_key_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    if chars.next().is_none() {
        Some(ch)
    } else {
        None
    }
}

/// Parse the configured prefix keys. Returns the effective list, an optional
/// rejection diagnostic (used when nothing valid remains, so the caller keeps
/// the previous keybinds), and per-entry diagnostics.
fn parse_prefix_keys(config: &BindingConfig) -> (Vec<KeyCombo>, Option<String>, Vec<String>) {
    let mut combos: Vec<KeyCombo> = Vec::new();
    let mut diagnostics = Vec::new();

    for raw in config.values() {
        let raw = raw.trim();
        match parse_key_combo(raw) {
            Some(combo) if !combos.contains(&combo) => combos.push(combo),
            Some(_) => {}
            None => diagnostics.push(format!(
                "invalid keybinding: keys.prefix = {raw:?}; ignoring prefix"
            )),
        }
    }

    if combos.is_empty() {
        let reject = Some(format!(
            "invalid keybinding: keys.prefix; using fallback {}",
            format_key_combo(DEFAULT_PREFIX)
        ));
        return (vec![DEFAULT_PREFIX], reject, diagnostics);
    }

    (combos, None, diagnostics)
}

/// Render all configured prefix keys for the help panel.
pub fn format_prefix_combos(prefixes: &[KeyCombo]) -> String {
    if prefixes.is_empty() {
        return format_key_combo(DEFAULT_PREFIX);
    }
    prefixes
        .iter()
        .map(|combo| format_key_combo(*combo))
        .collect::<Vec<_>>()
        .join(" / ")
}

pub fn normalize_key_combo((mut code, mut modifiers): KeyCombo) -> KeyCombo {
    if matches!(code, KeyCode::Tab) && modifiers.contains(KeyModifiers::SHIFT) {
        code = KeyCode::BackTab;
        modifiers.remove(KeyModifiers::SHIFT);
    } else if matches!(code, KeyCode::BackTab) {
        modifiers.remove(KeyModifiers::SHIFT);
    }
    (code, modifiers)
}

#[cfg(test)]
pub fn key_event_matches_combo(key: &KeyEvent, combo: KeyCombo) -> bool {
    key_parts_match_combo(key.code, key.modifiers, None, combo)
}

pub fn terminal_key_matches_combo(key: &TerminalKey, combo: KeyCombo) -> bool {
    key_parts_match_combo(key.code, key.modifiers, key.shifted_codepoint, combo)
}

fn key_parts_match_combo(
    actual_code: KeyCode,
    actual_modifiers: KeyModifiers,
    shifted_codepoint: Option<u32>,
    combo: KeyCombo,
) -> bool {
    let (actual_code, actual_modifiers) = normalize_key_combo((actual_code, actual_modifiers));
    let (expected_code, expected_modifiers) = normalize_key_combo(combo);

    if actual_modifiers == expected_modifiers
        && key_codes_match(
            actual_code,
            actual_modifiers,
            expected_code,
            expected_modifiers,
            shifted_codepoint,
        )
    {
        return true;
    }

    let actual_without_shift = actual_modifiers.difference(KeyModifiers::SHIFT);
    actual_modifiers.contains(KeyModifiers::SHIFT)
        && actual_without_shift == expected_modifiers
        && shifted_char_matches_expected(actual_code, shifted_codepoint, expected_code)
        || legacy_shifted_ascii_letter_matches(
            actual_code,
            actual_modifiers,
            expected_code,
            expected_modifiers,
        )
}

fn key_codes_match(
    actual: KeyCode,
    actual_modifiers: KeyModifiers,
    expected: KeyCode,
    expected_modifiers: KeyModifiers,
    shifted_codepoint: Option<u32>,
) -> bool {
    match (actual, expected) {
        (KeyCode::Char(actual), KeyCode::Char(expected))
            if actual.is_ascii_alphabetic() && expected.is_ascii_alphabetic() =>
        {
            actual == expected
                || actual_modifiers.contains(KeyModifiers::SHIFT)
                    && expected_modifiers.contains(KeyModifiers::SHIFT)
                    && actual.eq_ignore_ascii_case(&expected)
        }
        (KeyCode::Char(actual), KeyCode::Char(expected)) => {
            actual == expected
                || shifted_char_matches_expected(
                    KeyCode::Char(actual),
                    shifted_codepoint,
                    KeyCode::Char(expected),
                )
        }
        (actual, expected) => actual == expected,
    }
}

fn legacy_shifted_ascii_letter_matches(
    actual_code: KeyCode,
    actual_modifiers: KeyModifiers,
    expected_code: KeyCode,
    expected_modifiers: KeyModifiers,
) -> bool {
    if actual_modifiers.contains(KeyModifiers::SHIFT) {
        return false;
    }
    let (KeyCode::Char(actual), KeyCode::Char(expected)) = (actual_code, expected_code) else {
        return false;
    };
    actual.is_ascii_uppercase()
        && expected.is_ascii_lowercase()
        && actual.to_ascii_lowercase() == expected
        && actual_modifiers | KeyModifiers::SHIFT == expected_modifiers
}

const SHIFTED_NUMBER_SYMBOLS: [(char, char); 9] = [
    ('1', '!'),
    ('2', '@'),
    ('3', '#'),
    ('4', '$'),
    ('5', '%'),
    ('6', '^'),
    ('7', '&'),
    ('8', '*'),
    ('9', '('),
];

fn shifted_number_symbol(ch: char) -> Option<char> {
    SHIFTED_NUMBER_SYMBOLS
        .iter()
        .find_map(|(number, symbol)| (*symbol == ch).then_some(*number))
}

fn indexed_shifted_number_matches(key: &TerminalKey, combo: KeyCombo, number: char) -> bool {
    let (expected_code, expected_modifiers) = normalize_key_combo(combo);
    matches!(expected_code, KeyCode::Char(expected) if expected == number)
        && expected_modifiers.contains(KeyModifiers::SHIFT)
        && key.modifiers == expected_modifiers.difference(KeyModifiers::SHIFT)
}

fn shifted_char_matches_expected(
    actual_code: KeyCode,
    shifted_codepoint: Option<u32>,
    expected_code: KeyCode,
) -> bool {
    let KeyCode::Char(expected) = expected_code else {
        return false;
    };
    if let Some(shifted) = shifted_codepoint.and_then(char::from_u32) {
        return shifted == expected;
    }
    matches!(actual_code, KeyCode::Char(actual) if actual == expected && is_shifted_punctuation(expected))
}

fn is_shifted_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '!' | '@'
            | '#'
            | '$'
            | '%'
            | '^'
            | '&'
            | '*'
            | '('
            | ')'
            | '_'
            | '+'
            | '{'
            | '}'
            | '|'
            | ':'
            | '"'
            | '<'
            | '>'
            | '?'
            | '~'
    )
}

fn is_unmodified_printable(combo: KeyCombo) -> bool {
    matches!(combo.0, KeyCode::Char(ch) if !ch.is_control())
        && combo.1.difference(KeyModifiers::SHIFT).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, input::TerminalKey};

    fn binding_triggers(bindings: &ActionKeybinds) -> Vec<BindingTrigger> {
        bindings
            .bindings
            .iter()
            .map(|binding| binding.trigger)
            .collect()
    }

    #[test]
    fn unicode_prefix_config_is_valid() {
        let config: Config = toml::from_str(
            r#"
[keys]
prefix = "ö"
"#,
        )
        .unwrap();
        assert_eq!(
            config.prefix_keys(),
            vec![(KeyCode::Char('ö'), KeyModifiers::empty())]
        );
        assert!(config.collect_diagnostics().is_empty());
    }

    #[test]
    fn key_fields_keep_conflict_precedence_and_diagnostic_order() {
        let config: Config = toml::from_str(
            r#"
[keys]
help = "alt+"
new_workspace = "prefix+4"
switch_tab = "prefix+4"
new_tab = "prefix+5"
rename_tab = "prefix+5"
"#,
        )
        .unwrap();
        let (live, diagnostics) = config.live_keybinds_with_diagnostics().unwrap();
        assert_eq!(
            diagnostics,
            [
                "invalid keybinding: keys.help = \"alt+\"; disabling binding",
                "prefix+5: kept keys.new_tab, disabled keys.rename_tab",
                "prefix+4: kept keys.new_workspace, disabled keys.switch_tab",
            ]
        );
        assert_eq!(live.keybinds.new_workspace.labels(), ["prefix+4"]);
        assert!(live.keybinds.switch_tab.is_empty());
        assert!(live.keybinds.rename_tab.bindings.is_empty());
    }

    #[test]
    fn array_bindings_allow_prefix_and_modified_direct() {
        let config: Config = toml::from_str(
            r#"
[keys]
next_tab = ["prefix+n", "ctrl+alt+]"]
"#,
        )
        .unwrap();
        let kb = config.keybinds();
        assert_eq!(
            binding_triggers(&kb.next_tab),
            vec![
                BindingTrigger::Prefix((KeyCode::Char('n'), KeyModifiers::empty())),
                BindingTrigger::Direct((
                    KeyCode::Char(']'),
                    KeyModifiers::CONTROL | KeyModifiers::ALT
                )),
            ]
        );
        assert_eq!(kb.next_tab.prefix_rhs_label().as_deref(), Some("n"));
    }

    #[test]
    fn unsafe_direct_printable_binding_is_disabled_with_diagnostic() {
        let config: Config = toml::from_str(
            r#"
[keys]
new_tab = "c"
rename_tab = "X"
"#,
        )
        .unwrap();
        let diagnostics = config.collect_diagnostics();
        let keybinds = config.keybinds();
        assert!(keybinds.new_tab.bindings.is_empty());
        assert!(keybinds.rename_tab.bindings.is_empty());
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.contains("unsafe direct keybinding")
                    && diag.contains("keys.new_tab"))
        );
        assert!(diagnostics
            .iter()
            .any(|diag| diag.contains("unsafe direct keybinding")
                && diag.contains("keys.rename_tab")));
    }

    #[test]
    fn unicode_prefix_bindings_match_non_us_keys() {
        for ch in ['ğ', 'ç', 'ş', 'ı', 'é', 'ø'] {
            let bindings = ActionKeybinds::prefix(&ch.to_string());
            assert!(bindings
                .matches_prefix_key(&TerminalKey::new(KeyCode::Char(ch), KeyModifiers::empty(),)));
        }
    }

    #[test]
    fn shifted_unicode_prefix_bindings_match_layout_aware_input() {
        for (base, shifted) in [('ğ', 'Ğ'), ('ç', 'Ç'), ('ş', 'Ş'), ('ı', 'I'), ('ø', 'Ø')]
        {
            let bindings = ActionKeybinds::prefix(&format!("shift+{base}"));
            assert!(bindings.matches_prefix_key(
                &TerminalKey::new(KeyCode::Char(base), KeyModifiers::SHIFT)
                    .with_shifted_codepoint(shifted as u32)
            ));
        }
    }

    #[test]
    fn shifted_letter_binding_matches_uppercase_key_event() {
        let bindings = ActionKeybinds::prefix("shift+n");
        assert!(bindings.matches_prefix(&KeyEvent::new(KeyCode::Char('N'), KeyModifiers::SHIFT)));
    }

    #[test]
    fn shifted_letter_binding_matches_legacy_uppercase_key_event() {
        let bindings = ActionKeybinds::prefix("shift+n");
        assert!(bindings
            .matches_prefix_key(&TerminalKey::new(KeyCode::Char('N'), KeyModifiers::empty(),)));
    }

    #[test]
    fn shifted_letter_direct_binding_matches_legacy_uppercase_key_event() {
        let bindings = ActionKeybinds::direct("shift+n");
        assert!(bindings
            .matches_direct_key(&TerminalKey::new(KeyCode::Char('N'), KeyModifiers::empty(),)));
    }

    #[test]
    fn shifted_letter_binding_matches_modern_modified_key_event() {
        let bindings = ActionKeybinds::direct("cmd+shift+j");
        assert!(bindings.matches_direct_key(&TerminalKey::new(
            KeyCode::Char('J'),
            KeyModifiers::SUPER | KeyModifiers::SHIFT,
        )));
    }

    #[test]
    fn legacy_uppercase_key_event_does_not_match_unshifted_letter_binding() {
        let bindings = ActionKeybinds::prefix("n");
        assert!(!bindings
            .matches_prefix_key(&TerminalKey::new(KeyCode::Char('N'), KeyModifiers::empty(),)));
    }

    #[test]
    fn legacy_uppercase_shift_fallback_is_limited_to_ascii_letters() {
        let shifted_number = ActionKeybinds::prefix("shift+1");
        assert!(!shifted_number
            .matches_prefix_key(&TerminalKey::new(KeyCode::Char('!'), KeyModifiers::empty(),)));

        let shifted_non_ascii = ActionKeybinds::prefix("shift+ö");
        assert!(!shifted_non_ascii
            .matches_prefix_key(&TerminalKey::new(KeyCode::Char('Ö'), KeyModifiers::empty(),)));
    }

    #[test]
    fn shifted_tab_inputs_match_backtab_canonical_binding() {
        let bindings = ActionKeybinds::prefix("shift+tab");
        assert!(
            bindings.matches_prefix_key(&TerminalKey::new(KeyCode::BackTab, KeyModifiers::empty()))
        );
        assert!(
            bindings.matches_prefix_key(&TerminalKey::new(KeyCode::BackTab, KeyModifiers::SHIFT))
        );
        assert!(bindings.matches_prefix_key(&TerminalKey::new(KeyCode::Tab, KeyModifiers::SHIFT)));
        assert!(!ActionKeybinds::prefix("tab")
            .matches_prefix_key(&TerminalKey::new(KeyCode::Tab, KeyModifiers::SHIFT)));
        assert_eq!(
            normalize_key_combo((KeyCode::Tab, KeyModifiers::CONTROL | KeyModifiers::SHIFT)),
            (KeyCode::BackTab, KeyModifiers::CONTROL)
        );
    }

    #[test]
    fn supported_key_labels_round_trip_through_the_combo_parser() {
        let keys = [
            "a",
            "A",
            "ğ",
            "Ğ",
            "space",
            "enter",
            "escape",
            "tab",
            "backspace",
            "left",
            "right",
            "up",
            "down",
            "f1",
            "f12",
            "minus",
            "comma",
            "period",
            "slash",
            "backslash",
            "quote",
            "double_quote",
            "semicolon",
            "colon",
            "percent",
            "ampersand",
            "backtick",
            "plus",
            "(",
            ")",
            "{",
            "}",
            "?",
        ];
        let modifiers = ["ctrl", "alt", "shift", "super", "hyper"];
        for mask in 0..(1 << modifiers.len()) {
            for key in keys {
                let mut parts: Vec<_> = modifiers
                    .iter()
                    .enumerate()
                    .filter_map(|(index, modifier)| (mask & (1 << index) != 0).then_some(*modifier))
                    .collect();
                parts.push(key);
                let input = parts.join("+");
                let combo = parse_key_combo(&input).expect("supported key combo");
                let label = format_key_combo(combo);
                assert_eq!(parse_key_combo(&label), Some(combo), "{input} -> {label}");
            }
        }
    }

    #[test]
    fn literal_plus_does_not_accept_missing_or_extra_key_tokens() {
        for invalid in ["", "ctrl+", "++", "ctrl+++", "ctrl++x", "x++", "unknown++"] {
            assert_eq!(parse_key_combo(invalid), None, "{invalid}");
        }
        assert!(parse_binding_string("prefix+++").is_none());
        assert_eq!(parse_key_combo(" + "), parse_key_combo("plus"));
        assert_eq!(
            parse_key_combo("ctrl + alt ++"),
            parse_key_combo("ctrl+alt+plus")
        );
    }

    #[test]
    fn shifted_punctuation_matches_enhanced_input() {
        let help = ActionKeybinds::prefix("?");
        assert!(help.matches_prefix_key(&TerminalKey::new(KeyCode::Char('?'), KeyModifiers::SHIFT)));
        assert!(help.matches_prefix_key(
            &TerminalKey::new(KeyCode::Char('/'), KeyModifiers::SHIFT)
                .with_shifted_codepoint('?' as u32)
        ));

        let bang = ActionKeybinds::prefix("!");
        assert!(bang.matches_prefix_key(
            &TerminalKey::new(KeyCode::Char('1'), KeyModifiers::SHIFT)
                .with_shifted_codepoint('!' as u32)
        ));
    }

    #[test]
    fn prefix_rhs_equal_to_configured_prefix_is_rejected() {
        let config: Config = toml::from_str(
            r#"
[keys]
prefix = "ctrl+a"
help = "prefix+ctrl+a"
"#,
        )
        .unwrap();
        let diagnostics = config.collect_diagnostics();
        assert!(config.keybinds().help.bindings.is_empty());
        assert!(diagnostics.iter().any(|diag| {
            diag.contains("reserved keybinding")
                && diag.contains("keys.help")
                && diag.contains("keys.prefix")
        }));

        let config: Config = toml::from_str(
            r#"
[keys]
prefix = "ctrl+a"
help = "prefix+ctrl+b"
"#,
        )
        .unwrap();
        assert!(!config.keybinds().help.bindings.is_empty());
    }

    #[test]
    fn multiple_prefix_keys_parse_reserve_and_share_prefix_bindings() {
        let config: Config = toml::from_str(
            r#"
[keys]
prefix = ["ctrl+space", "ctrl+s"]
help = "prefix+?"
"#,
        )
        .unwrap();
        assert_eq!(
            config.prefix_keys(),
            vec![
                (KeyCode::Char(' '), KeyModifiers::CONTROL),
                (KeyCode::Char('s'), KeyModifiers::CONTROL),
            ]
        );
        assert!(config.collect_diagnostics().is_empty());

        // A prefix action works regardless of which prefix key started prefix mode.
        let help = &config.keybinds().help;
        assert!(
            help.matches_prefix_key(&TerminalKey::new(KeyCode::Char('?'), KeyModifiers::empty()))
        );

        // Every prefix key is reserved as a prefix-mode right-hand side.
        let reserved: Config = toml::from_str(
            r#"
[keys]
prefix = ["ctrl+space", "ctrl+s"]
help = "prefix+ctrl+s"
"#,
        )
        .unwrap();
        assert!(reserved.keybinds().help.bindings.is_empty());
        assert!(reserved
            .collect_diagnostics()
            .iter()
            .any(|diag| diag.contains("reserved keybinding")));
    }

    #[test]
    fn invalid_prefix_entries_are_dropped_while_valid_ones_survive() {
        let config: Config = toml::from_str(
            r#"
[keys]
prefix = ["ctrl+a", "wat"]
"#,
        )
        .unwrap();
        assert_eq!(
            config.prefix_keys(),
            vec![(KeyCode::Char('a'), KeyModifiers::CONTROL)]
        );
        assert!(config
            .collect_diagnostics()
            .iter()
            .any(|diag| diag.contains("keys.prefix") && diag.contains("ignoring prefix")));
    }

    #[test]
    fn empty_prefix_list_is_rejected_and_keeps_the_fallback() {
        let config: Config = toml::from_str(
            r#"
[keys]
prefix = []
"#,
        )
        .unwrap();
        assert_eq!(config.prefix_keys(), vec![DEFAULT_PREFIX]);
        assert!(config
            .collect_diagnostics()
            .iter()
            .any(|diag| diag.contains("keys.prefix")));
        // A reload treats the empty list as invalid and keeps the current keybinds.
        assert!(config.live_keybinds_with_diagnostics().is_err());
    }

    #[test]
    fn ctrl_keybind_matches_non_latin_layout_chord_with_base_key() {
        let config: Config = toml::from_str(
            r#"
[keys]
rename_pane = "ctrl+w"
"#,
        )
        .unwrap();
        let keybinds = config.keybinds();

        // Russian layout: "\u{0446}" on the physical `w` key, Ctrl held.
        let key = crate::input::parse_terminal_key_sequence("\x1b[1094::119;5u").unwrap();
        assert!(keybinds.rename_pane.matches_direct_key(&key));
        let without_base = crate::input::parse_terminal_key_sequence("\x1b[1094;5u").unwrap();
        assert!(!keybinds.rename_pane.matches_direct_key(&without_base));
    }

    #[test]
    fn latin_layout_ctrl_keybind_keeps_matching_layout_key() {
        let config: Config = toml::from_str(
            r#"
[keys]
rename_pane = "ctrl+\u00f6"
"#,
        )
        .unwrap();
        let keybinds = config.keybinds();

        // German layout: "\u{f6}" on the physical `;` key.
        let key = crate::input::parse_terminal_key_sequence("\x1b[246::59;5u").unwrap();
        assert!(keybinds.rename_pane.matches_direct_key(&key));
    }

    #[test]
    fn prefixed_indexed_bindings_support_modifiers() {
        let config: Config = toml::from_str(
            r#"
[keys]
switch_tab = "prefix+shift+1..9"
"#,
        )
        .unwrap();
        let kb = config.keybinds();
        assert_eq!(kb.switch_tab.len(), 9);
        assert_eq!(
            kb.switch_tab[0].trigger,
            BindingTrigger::Prefix((KeyCode::Char('1'), KeyModifiers::SHIFT))
        );
        assert_eq!(kb.switch_tab[0].label, "prefix+shift+1");
    }

    #[test]
    fn direct_indexed_bindings_replace_the_default_prefix_range() {
        let config: Config = toml::from_str(
            r#"
[keys]
switch_tab = "ctrl+1..9"
"#,
        )
        .unwrap();

        let diagnostics = config.collect_diagnostics();
        let kb = config.keybinds();

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(kb.switch_tab.len(), 9);
        assert_eq!(
            kb.switch_tab[0].trigger,
            BindingTrigger::Direct((KeyCode::Char('1'), KeyModifiers::CONTROL))
        );
        assert_eq!(kb.switch_tab[0].label, "ctrl+1");
    }

    #[test]
    fn invalid_indexed_binding_does_not_displace_default_binding() {
        let config: Config = toml::from_str(
            r#"
[keys]
switch_tab = "prefix+?"
"#,
        )
        .unwrap();

        let diagnostics = config.collect_diagnostics();
        let kb = config.keybinds();

        assert!(kb.switch_tab.is_empty());
        assert_eq!(
            binding_triggers(&kb.help),
            vec![BindingTrigger::Prefix((
                KeyCode::Char('?'),
                KeyModifiers::empty()
            ))]
        );
        assert!(diagnostics.iter().any(|diag| {
            diag.contains("indexed keybinding must use 1..9") && diag.contains("keys.switch_tab")
        }));
        assert!(!diagnostics.iter().any(|diag| {
            diag.contains("kept keys.switch_tab") && diag.contains("disabled keys.help")
        }));
    }

    #[test]
    fn duplicate_prefix_binding_disables_later_binding() {
        let config: Config = toml::from_str(
            r#"
[keys]
next_tab = "prefix+n"
new_workspace = "prefix+n"
"#,
        )
        .unwrap();
        let diagnostics = config.collect_diagnostics();
        let kb = config.keybinds();
        assert!(kb.next_tab.bindings.is_empty() || kb.new_workspace.bindings.is_empty());
        assert!(diagnostics.iter().any(|diag| {
            diag.contains("kept keys.new_workspace") && diag.contains("disabled keys.next_tab")
        }));
    }

    #[test]
    fn user_binding_silently_displaces_default_binding() {
        let config: Config = toml::from_str(
            r#"
[keys]
rename_pane = "prefix+shift+w"
"#,
        )
        .unwrap();

        let diagnostics = config.collect_diagnostics();
        let kb = config.keybinds();

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(
            binding_triggers(&kb.rename_pane),
            vec![BindingTrigger::Prefix((
                KeyCode::Char('w'),
                KeyModifiers::SHIFT
            ))]
        );
        assert!(kb.rename_workspace.bindings.is_empty());
    }

    #[test]
    fn user_prefix_silently_displaces_default_prefix_rhs_binding() {
        let config: Config = toml::from_str(
            r#"
[keys]
prefix = "n"
"#,
        )
        .unwrap();

        let diagnostics = config.collect_diagnostics();
        let kb = config.keybinds();

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert!(kb.next_tab.bindings.is_empty());
    }

    #[test]
    fn duplicate_user_binding_still_reports_conflict() {
        let config: Config = toml::from_str(
            r#"
[keys]
new_tab = "prefix+shift+l"
rename_tab = "prefix+shift+l"
"#,
        )
        .unwrap();

        let diagnostics = config.collect_diagnostics();
        let kb = config.keybinds();

        assert_eq!(
            binding_triggers(&kb.new_tab),
            vec![BindingTrigger::Prefix((
                KeyCode::Char('l'),
                KeyModifiers::SHIFT
            ))]
        );
        assert!(kb.rename_tab.bindings.is_empty());
        assert!(diagnostics.iter().any(|diag| {
            diag.contains("kept keys.new_tab") && diag.contains("disabled keys.rename_tab")
        }));
    }
}
