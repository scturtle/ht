//! Paint and presentation conversion for the existing shell renderer.
//! Preserve the locked render's early exits and reuse scratch storage per frame.

use ratatui::style::{Color, Modifier, Style};
use ratatui::{buffer::Buffer, layout::Rect};
use unicode_width::UnicodeWidthStr;

use super::read::vt_cell_symbol;
use super::viewport::cursor_state_from_render_state;
use super::{PaneCore, PaneTerminal, TerminalCursorState};

impl PaneTerminal {
    #[cfg(test)]
    pub fn visible_hyperlinks(&self, area: Rect) -> Vec<((u16, u16), String, String)> {
        self.core
            .lock()
            .ok()
            .and_then(|mut core| vt_visible_hyperlinks(&mut core, area).ok())
            .unwrap_or_default()
    }

    pub fn kitty_image_placements_with_data_filter<F>(
        &self,
        needs_data: F,
    ) -> Vec<crate::vt::KittyImagePlacement>
    where
        F: FnMut(crate::vt::KittyImageDescriptor) -> bool,
    {
        self.core
            .lock()
            .ok()
            .and_then(|core| {
                core.terminal
                    .kitty_image_placements_with_data_filter(needs_data)
                    .ok()
            })
            .unwrap_or_default()
    }

    pub(crate) fn kitty_image_fingerprints(&self, image_ids: &[u32]) -> Vec<Option<u64>> {
        self.core
            .lock()
            .ok()
            .map(|core| core.terminal.kitty_image_fingerprints(image_ids))
            .unwrap_or_else(|| vec![None; image_ids.len()])
    }

    /// Capture cells, cursor and OSC 8 targets from one render-state update.
    pub(crate) fn paint(
        &self,
        buf: &mut Buffer,
    ) -> (Option<TerminalCursorState>, VisibleHyperlinks) {
        self.render_cells::<true>(buf, buf.area)
    }

    pub(super) fn render_cells<const FAST_BLANKS: bool>(
        &self,
        buf: &mut Buffer,
        area: Rect,
    ) -> (Option<TerminalCursorState>, VisibleHyperlinks) {
        let Ok(mut core) = self.core.lock() else {
            return Default::default();
        };
        if core.terminal.mode_get(crate::vt::Mode::SynchronizedOutput) {
            return Default::default();
        }
        let host_theme = core.theme.host;
        let initial_default_foreground = core.theme.initial_foreground;
        let initial_default_background = core.theme.initial_background;
        let PaneCore {
            terminal,
            render_state,
            decscusr_tracker,
            ..
        } = &mut *core;
        render_state.update(terminal);
        let colors = render_state.colors();
        let default_bg = vt_default_bg(colors.background, host_theme, initial_default_background);
        let default_fg = vt_default_fg(colors.foreground, host_theme, initial_default_foreground);
        let resolved_fg = Some(vt_color(colors.foreground));
        let resolved_bg = Some(vt_color(colors.background));
        let palette_overrides = PaletteOverrides::new(&colors.palette, terminal.default_palette());
        let mut links = Vec::new();
        let mut blank = ratatui::buffer::Cell::EMPTY;
        blank
            .set_symbol(" ")
            .set_style(vt_default_style(default_fg, default_bg));
        {
            let mut symbol_scratch = String::new();
            let mut y = 0u16;
            for row in render_state.rows().take(usize::from(area.height)) {
                // Probe the tail before checking for blank cells across a whole row.
                let fast_blank_row = FAST_BLANKS
                    && area.width > 0
                    && row
                        .cells()
                        .nth(usize::from(area.width - 1))
                        .is_some_and(|cell| cell.is_default_blank());
                let mut x = 0u16;
                for cell in row.cells().take(usize::from(area.width)) {
                    // Never-written cells need neither style nor grapheme lookup.
                    if fast_blank_row && cell.is_default_blank() {
                        buf[(area.x + x, area.y + y)] = blank.clone();
                        x += 1;
                        continue;
                    }
                    let basic = cell.basic_data();
                    // is_default_blank excludes linked cells. Preserve the raw
                    // grapheme for the post-paint check against substitutions.
                    if basic.has_hyperlink {
                        if let Ok(Some(uri)) = terminal.viewport_hyperlink_uri(x, y.into()) {
                            links.push(((area.x + x, area.y + y), vt_cell_symbol(cell), uri));
                        }
                    }
                    let style = vt_cell_style(
                        &basic,
                        default_fg,
                        default_bg,
                        resolved_fg,
                        resolved_bg,
                        palette_overrides.as_ref(),
                    );
                    let symbol = vt_buffer_symbol_into(cell, basic.wide, &mut symbol_scratch);
                    let cell = &mut buf[(area.x + x, area.y + y)];
                    cell.reset();
                    cell.set_symbol(symbol);
                    cell.set_style(style);
                    x += 1;
                }
                while x < area.width {
                    buf[(area.x + x, area.y + y)] = blank.clone();
                    x += 1;
                }
                y += 1;
            }
            while y < area.height {
                for x in 0..area.width {
                    buf[(area.x + x, area.y + y)] = blank.clone();
                }
                y += 1;
            }
        }

        render_state.finish_paint(area.height);

        (
            cursor_state_from_render_state(render_state, decscusr_tracker),
            links,
        )
    }

    #[cfg(test)]
    pub(super) fn render(&self, frame: &mut ratatui::Frame, area: Rect, show_cursor: bool) {
        let (cursor, _) = self.render_cells::<true>(frame.buffer_mut(), area);
        if let Some(c) =
            cursor.filter(|c| show_cursor && c.visible && c.x < area.width && c.y < area.height)
        {
            frame.set_cursor_position((area.x + c.x, area.y + c.y));
        }
    }
}

type VisibleHyperlinks = Vec<((u16, u16), String, String)>;

// Independent full scan for the single-pass paint and migration tests.
#[cfg(test)]
fn vt_visible_hyperlinks(
    core: &mut PaneCore,
    area: Rect,
) -> Result<VisibleHyperlinks, crate::vt::Error> {
    let PaneCore {
        terminal,
        render_state,
        ..
    } = core;
    render_state.update(terminal);
    let mut links = Vec::new();
    for (y, row) in (0u16..area.height).zip(render_state.rows()) {
        for (x, cell) in (0u16..area.width).zip(row.cells()) {
            if cell.has_hyperlink() {
                if let Some(uri) = terminal.viewport_hyperlink_uri(x, y.into())? {
                    links.push(((area.x + x, area.y + y), vt_cell_symbol(cell), uri));
                }
            }
        }
    }
    Ok(links)
}

pub(super) fn vt_blank_symbol_for_width(wide: crate::vt::CellWide) -> &'static str {
    match wide {
        crate::vt::CellWide::Wide => "  ",
        crate::vt::CellWide::SpacerTail => "",
        crate::vt::CellWide::Narrow | crate::vt::CellWide::SpacerHead => " ",
    }
}

pub(super) use crate::terminal::is_halfwidth_katakana_voiced_grapheme;

pub(super) fn vt_buffer_symbol_into<'a>(
    cell: crate::vt::RenderCell<'_>,
    wide: crate::vt::CellWide,
    symbol_scratch: &'a mut String,
) -> &'a str {
    symbol_scratch.clear();
    match wide {
        crate::vt::CellWide::SpacerTail => {}
        crate::vt::CellWide::SpacerHead => symbol_scratch.push(' '),
        crate::vt::CellWide::Narrow | crate::vt::CellWide::Wide => {
            cell.grapheme_text_into(symbol_scratch);
            let hidden_kitty_placeholder = symbol_scratch.chars().next().map(u32::from)
                == Some(crate::vt::KITTY_UNICODE_PLACEHOLDER);
            if hidden_kitty_placeholder || symbol_scratch.is_empty() {
                symbol_scratch.clear();
                symbol_scratch.push(' ');
            }
        }
    }

    let expected_width = match wide {
        crate::vt::CellWide::Wide => 2,
        crate::vt::CellWide::Narrow | crate::vt::CellWide::SpacerHead => 1,
        crate::vt::CellWide::SpacerTail => 0,
    };
    let actual_width = symbol_scratch.width();
    if actual_width != expected_width
        && !(wide == crate::vt::CellWide::Narrow && actual_width == 2)
        && !(wide == crate::vt::CellWide::Wide
            && is_halfwidth_katakana_voiced_grapheme(symbol_scratch))
    {
        symbol_scratch.clear();
        symbol_scratch.push_str(vt_blank_symbol_for_width(wide));
    }

    symbol_scratch.as_str()
}

pub(super) fn vt_default_style(default_fg: Option<Color>, default_bg: Option<Color>) -> Style {
    let mut style = Style::default();
    if let Some(fg) = default_fg {
        style = style.fg(fg);
    }
    if let Some(bg) = default_bg {
        style = style.bg(bg);
    }
    style
}

pub(super) fn vt_cell_style(
    basic: &crate::vt::CellBasicData,
    default_fg: Option<Color>,
    default_bg: Option<Color>,
    resolved_fg: Option<Color>,
    resolved_bg: Option<Color>,
    palette_overrides: Option<&PaletteOverrides>,
) -> Style {
    let mut fg = basic
        .style
        .fg_color
        .map(|color| vt_cell_color(color, palette_overrides))
        .or(default_fg);
    let mut bg = basic
        .style
        .bg_color
        .map(|color| vt_cell_color(color, palette_overrides))
        .or(default_bg);
    if basic.style.invisible {
        fg = bg.or(default_bg);
    }
    if basic.style.inverse {
        // When the background is transparent (None), resolve it to the
        // actual terminal background color before swapping.  Otherwise
        // the swapped fg becomes None (Color::Reset) which the host
        // terminal renders as its default foreground — the same hue as
        // the new bg, making inverse text invisible.
        if bg.is_none() {
            bg = resolved_bg;
        }
        if fg.is_none() {
            fg = resolved_fg;
        }
        std::mem::swap(&mut fg, &mut bg);
    }

    let mut style = vt_default_style(fg, bg);
    if let Some(underline_color) = basic
        .style
        .underline_color
        .map(|color| vt_cell_color(color, palette_overrides))
    {
        style = style.underline_color(underline_color);
    }
    let mut modifiers = Modifier::empty();
    if basic.style.bold {
        modifiers |= Modifier::BOLD;
    }
    if basic.style.italic {
        modifiers |= Modifier::ITALIC;
    }
    if basic.style.faint {
        modifiers |= Modifier::DIM;
    }
    if basic.style.blink {
        modifiers |= Modifier::SLOW_BLINK;
    }
    if basic.style.underlined {
        modifiers |= Modifier::UNDERLINED;
    }
    if basic.style.strikethrough {
        modifiers |= Modifier::CROSSED_OUT;
    }
    modifiers = crate::protocol::modifier_with_underline_style(modifiers, basic.style.underline);
    style.add_modifier(modifiers)
}

pub(super) fn vt_default_fg(
    color: crate::vt::RgbColor,
    host_theme: crate::terminal::TerminalTheme,
    initial_default_foreground: Option<crate::vt::RgbColor>,
) -> Option<Color> {
    if let Some(host_foreground) = host_theme.foreground {
        if host_foreground == terminal_theme_color(color) {
            None
        } else {
            Some(vt_color(color))
        }
    } else if initial_default_foreground.is_some_and(|initial| initial != color) {
        Some(vt_color(color))
    } else {
        None
    }
}

pub(super) fn vt_default_bg(
    color: crate::vt::RgbColor,
    host_theme: crate::terminal::TerminalTheme,
    initial_default_background: Option<crate::vt::RgbColor>,
) -> Option<Color> {
    if let Some(host_background) = host_theme.background {
        if host_background == terminal_theme_color(color) {
            None
        } else {
            Some(vt_color(color))
        }
    } else if initial_default_background.is_some_and(|initial| initial != color) {
        Some(vt_color(color))
    } else {
        None
    }
}

fn terminal_theme_color(color: crate::vt::RgbColor) -> crate::terminal::RgbColor {
    crate::terminal::RgbColor {
        r: color.r,
        g: color.g,
        b: color.b,
    }
}

// Palette entries the program redefined with OSC 4. Forwarding a palette index to the
// host makes it resolve against the host's own palette, discarding the redefinition.
// Only overridden entries become RGB; the rest stay indexed and keep following the
// host theme. None when nothing was redefined, which is the common case.
pub(super) struct PaletteOverrides([Option<crate::vt::RgbColor>; 256]);

impl PaletteOverrides {
    pub(super) fn new(
        active: &[crate::vt::RgbColor; 256],
        default: &[crate::vt::RgbColor; 256],
    ) -> Option<Self> {
        let mut overrides = [None; 256];
        let mut any = false;
        for (index, (active, default)) in active.iter().zip(default.iter()).enumerate() {
            if active != default {
                overrides[index] = Some(*active);
                any = true;
            }
        }
        any.then_some(Self(overrides))
    }

    fn get(&self, index: u8) -> Option<crate::vt::RgbColor> {
        self.0[usize::from(index)]
    }
}

pub(super) fn vt_cell_color(
    color: crate::vt::CellColor,
    palette_overrides: Option<&PaletteOverrides>,
) -> Color {
    match color {
        crate::vt::CellColor::Palette(index) => {
            match palette_overrides.and_then(|overrides| overrides.get(index)) {
                Some(color) => vt_color(color),
                None => Color::Indexed(index),
            }
        }
        crate::vt::CellColor::Rgb(color) => vt_color(color),
    }
}

pub(super) fn vt_color(color: crate::vt::RgbColor) -> Color {
    Color::Rgb(color.r, color.g, color.b)
}
