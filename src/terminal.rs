//! Shared terminal color data and escape-sequence codecs.
//! Host I/O belongs to client::host_terminal; pane state belongs to pane::terminal.

/// qwertty and the ANSI writer must agree on the two cells occupied by this pair.
pub(crate) fn is_halfwidth_katakana_voiced_grapheme(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    matches!(chars.next(), Some('\u{ff66}'..='\u{ff9d}'))
        && matches!(chars.next(), Some('\u{ff9e}' | '\u{ff9f}'))
        && chars.next().is_none()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalTheme {
    pub foreground: Option<RgbColor>,
    pub background: Option<RgbColor>,
    pub palette: [Option<RgbColor>; 256],
}

impl Default for TerminalTheme {
    fn default() -> Self {
        Self {
            foreground: None,
            background: None,
            palette: [None; 256],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultColorKind {
    Foreground,
    Background,
}

impl TerminalTheme {
    pub fn with_palette_color(mut self, index: u8, color: RgbColor) -> Self {
        self.palette[usize::from(index)] = Some(color);
        self
    }
}

pub const HOST_COLOR_QUERY_SEQUENCE: &str = "\x1b]10;?\x1b\\\x1b]11;?\x1b\\";
pub fn parse_default_color_response(sequence: &str) -> Option<(DefaultColorKind, RgbColor)> {
    let body = sequence.strip_prefix("\x1b]")?;
    let body = body
        .strip_suffix("\x1b\\")
        .or_else(|| body.strip_suffix('\u{7}'))?;
    let (command, value) = body.split_once(';')?;
    let kind = match command {
        "10" => DefaultColorKind::Foreground,
        "11" => DefaultColorKind::Background,
        _ => return None,
    };
    Some((kind, parse_rgb_color(value)?))
}

pub fn parse_palette_color_response(sequence: &str) -> Option<(u8, RgbColor)> {
    let body = sequence.strip_prefix("\x1b]4;")?;
    let body = body
        .strip_suffix("\x1b\\")
        .or_else(|| body.strip_suffix('\u{7}'))?;
    let (index, value) = body.split_once(';')?;
    Some((index.parse().ok()?, parse_rgb_color(value)?))
}

fn parse_rgb_color(value: &str) -> Option<RgbColor> {
    if let Some(rgb) = value.strip_prefix("rgb:") {
        let mut parts = rgb.split('/');
        let color = RgbColor {
            r: parse_hex_component(parts.next()?)?,
            g: parse_hex_component(parts.next()?)?,
            b: parse_hex_component(parts.next()?)?,
        };
        return parts.next().is_none().then_some(color);
    }

    if let Some(hex) = value.strip_prefix('#') {
        let digits = hex.len() / 3;
        if !hex.is_ascii() || !matches!(digits, 1..=4) || hex.len() != digits * 3 {
            return None;
        }
        return Some(RgbColor {
            r: parse_hex_component(&hex[..digits])?,
            g: parse_hex_component(&hex[digits..digits * 2])?,
            b: parse_hex_component(&hex[digits * 2..])?,
        });
    }

    None
}

fn parse_hex_component(component: &str) -> Option<u8> {
    if component.is_empty()
        || component.len() > 4
        || !component.bytes().all(|ch| ch.is_ascii_hexdigit())
    {
        return None;
    }
    let value = u32::from_str_radix(component, 16).ok()?;
    let max = (1u32 << (component.len() * 4)) - 1;
    Some(((value * 255 + (max / 2)) / max) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_responses_accept_supported_precisions_and_terminators() {
        for value in [
            "rgb:8/4/2",
            "#842",
            "rgb:88/44/22",
            "#884422",
            "rgb:888/444/222",
            "#888444222",
            "rgb:8888/4444/2222",
            "#888844442222",
        ] {
            let color = RgbColor {
                r: 136,
                g: 68,
                b: 34,
            };
            for end in ["\x07", "\x1b\\"] {
                assert_eq!(
                    parse_default_color_response(&format!("\x1b]11;{value}{end}")),
                    Some((DefaultColorKind::Background, color)),
                );
                assert_eq!(
                    parse_palette_color_response(&format!("\x1b]4;255;{value}{end}")),
                    Some((255, color)),
                );
            }
        }
    }

    #[test]
    fn color_responses_reject_malformed_values_and_out_of_range_indices() {
        for value in [
            "rgb:/0/0",
            "rgb:0/0",
            "rgb:0/0/0/0",
            "rgb:00000/0/0",
            "rgb:g/0/0",
            "#12",
            "#1234",
            "#１２３",
        ] {
            assert_eq!(
                parse_default_color_response(&format!("\x1b]10;{value}\x07")),
                None
            );
            assert_eq!(
                parse_palette_color_response(&format!("\x1b]4;0;{value}\x07")),
                None
            );
        }
        assert_eq!(parse_default_color_response("\x1b]12;rgb:0/0/0\x07"), None);
        assert_eq!(parse_default_color_response("\x1b]10;rgb:0/0/0"), None);
        assert_eq!(
            parse_palette_color_response("\x1b]4;256;rgb:0/0/0\x07"),
            None
        );
        assert_eq!(
            parse_palette_color_response("\x1b]4;-1;rgb:0/0/0\x07"),
            None
        );
    }
}
