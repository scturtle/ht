//! Borrow the engine's retained rows directly. No cell snapshots or iterator handles.
use super::{CellWide, RgbColor, Terminal};
use qwertty_term_vt::{
    modes::Mode,
    page::{
        Cell, ContentTag,
        style::{Color, Style},
    },
    render::{self, Row},
};
pub use qwertty_term_vt::{render::Dirty, terminal::CursorStyle as CursorVisualStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellColor {
    Palette(u8),
    Rgb(RgbColor),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellStyle {
    pub fg_color: Option<CellColor>,
    pub bg_color: Option<CellColor>,
    pub underline_color: Option<CellColor>,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub blink: bool,
    pub inverse: bool,
    pub invisible: bool,
    pub strikethrough: bool,
    pub overline: bool,
    pub underline: u8,
    pub underlined: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellBasicData {
    pub wide: CellWide,
    pub has_hyperlink: bool,
    pub has_styling: bool,
    pub style: CellStyle,
}

fn color(value: Color) -> Option<CellColor> {
    match value {
        Color::None => None,
        Color::Rgb(rgb) => Some(CellColor::Rgb(rgb)),
        Color::Palette(index) => Some(CellColor::Palette(index)),
    }
}
impl From<Style> for CellStyle {
    fn from(style: Style) -> Self {
        let flags = style.flags;
        Self {
            fg_color: color(style.fg_color),
            bg_color: color(style.bg_color),
            underline_color: color(style.underline_color),
            bold: flags.bold,
            italic: flags.italic,
            faint: flags.faint,
            blink: flags.blink,
            inverse: flags.inverse,
            invisible: flags.invisible,
            strikethrough: flags.strikethrough,
            overline: flags.overline,
            underline: flags.underline as u8,
            underlined: flags.underline as u8 != 0,
        }
    }
}

#[derive(Default)]
pub struct RenderState {
    state: render::RenderState,
    reverse_colors: bool,
}
// SAFETY: qwertty 0.5.1 retains owned cells/styles and pin identities.
// Reading a snapshot never follows those pins; update borrows the live
// terminal exclusively and refreshes row pins before using them.
unsafe impl Send for RenderState {}

impl RenderState {
    pub fn update(&mut self, terminal: &mut Terminal) {
        let engine = terminal.engine_mut();
        // qwertty 0.5.1 doesn't invalidate unchanged rows on DECSCNM.
        let reverse = engine.modes.get(Mode::ReverseColors);
        engine.flags.dirty.reverse_colors |= self.reverse_colors != reverse;
        self.reverse_colors = reverse;
        self.state.update(engine);
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn cols(&self) -> u16 {
        self.state.cols
    }
    pub fn height(&self) -> u16 {
        self.state.rows
    }
    pub fn cursor(&self) -> &render::Cursor {
        &self.state.cursor
    }
    pub fn colors(&self) -> &render::Colors {
        &self.state.colors
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn dirty(&self) -> Dirty {
        self.state.dirty
    }

    // This adapter never requests overscan.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = RenderRow<'_>> {
        self.state.row_data[self.state.row_data_range()]
            .iter()
            .map(RenderRow)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn dirty_rows(&self) -> impl Iterator<Item = (u16, RenderRow<'_>)> {
        let full = self.dirty() == Dirty::Full;
        (0u16..)
            .zip(self.rows())
            .filter(move |(_, row)| full || row.dirty())
    }

    pub(super) fn clear_rows(&mut self, height: u16) {
        let range = self.state.row_data_range();
        for row in self.state.row_data[range]
            .iter_mut()
            .take(usize::from(height))
        {
            row.dirty = false;
        }
    }

    /// A clipped paint must leave rows below the clip dirty for a later paint.
    pub fn finish_paint(&mut self, height: u16) {
        if height >= self.height() {
            self.state.clean();
        } else {
            self.clear_rows(height);
            self.state.dirty = Dirty::False;
        }
    }
}

#[derive(Clone, Copy)]
pub struct RenderRow<'a>(&'a Row);
impl<'a> RenderRow<'a> {
    #[cfg(any(test, feature = "test-support"))]
    pub fn dirty(self) -> bool {
        self.0.dirty
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn selection(self) -> Option<[u16; 2]> {
        self.0.selection
    }
    #[inline]
    pub fn cells(self) -> impl ExactSizeIterator<Item = RenderCell<'a>> {
        self.0
            .cells()
            .iter()
            .copied()
            .enumerate()
            .map(move |(x, cell)| RenderCell {
                row: self.0,
                x,
                cell,
            })
    }
}

#[derive(Clone, Copy)]
pub struct RenderCell<'a> {
    row: &'a Row,
    x: usize,
    cell: Cell,
}
impl RenderCell<'_> {
    #[inline]
    pub fn is_default_blank(self) -> bool {
        self.cell.is_empty() && !self.cell.has_styling() && !self.cell.hyperlink()
    }
    pub fn basic_data(self) -> CellBasicData {
        let cell = self.cell;
        let mut style = CellStyle::from(self.row.style(self.x));
        // Erased cells can encode the background in their content, without
        // a style entry. Keep palette indices until the pane applies overrides.
        style.bg_color = match cell.content_tag() {
            ContentTag::BgColorPalette => Some(CellColor::Palette(cell.color_palette())),
            ContentTag::BgColorRgb => {
                let (r, g, b) = cell.color_rgb();
                Some(CellColor::Rgb(RgbColor { r, g, b }))
            }
            _ => style.bg_color,
        };
        CellBasicData {
            wide: cell.wide(),
            has_hyperlink: cell.hyperlink(),
            has_styling: cell.has_styling(),
            style,
        }
    }
    pub fn wide(self) -> CellWide {
        self.cell.wide()
    }
    pub fn has_hyperlink(self) -> bool {
        self.cell.hyperlink()
    }
    pub fn grapheme_text_into(self, text: &mut String) {
        text.clear();
        let cell = self.cell;
        if cell.has_text() {
            text.push(char::from_u32(cell.codepoint()).unwrap_or(char::REPLACEMENT_CHARACTER));
            if cell.has_grapheme() {
                text.extend(
                    self.row
                        .grapheme(self.x)
                        .iter()
                        .copied()
                        .filter_map(char::from_u32),
                );
            }
        }
    }
    #[cfg(test)]
    pub(super) fn grapheme_text(self) -> String {
        let mut text = String::new();
        self.grapheme_text_into(&mut text);
        text
    }
}
