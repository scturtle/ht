//! Bounded, soft-wrap-aware token selection for Ctrl+click and hover.
use super::{Error, Terminal};
use qwertty_term_vt::{
    formatter::Format,
    grid_ref::GridRef,
    page::Wide,
    point::{Point, Tag},
    screen::selection::Selection,
};

#[derive(Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Uri(String),
    Text { text: String, clicked_byte: usize },
}

/// Inclusive display-cell columns on the current viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkRegion {
    pub row: u16,
    pub start_col: u16,
    pub end_col: u16,
}

fn cell_len(at: GridRef<'_>) -> usize {
    let cell = at.cell();
    if !cell.has_text() || matches!(cell.wide(), Wide::SpacerHead | Wide::SpacerTail) {
        return 0;
    }
    std::iter::once(cell.codepoint())
        .chain(at.extra_codepoints().iter().copied())
        .filter_map(char::from_u32)
        .map(char::len_utf8)
        .sum()
}

impl Terminal {
    pub fn viewport_hyperlink_uri(&self, x: u16, y: u32) -> Result<Option<String>, Error> {
        Ok(self
            .grid_ref(Point::viewport(x, y))?
            .hyperlink_uri()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }
    pub fn viewport_link_target(&self, x: u16, y: u32) -> Result<Option<LinkTarget>, Error> {
        Ok(self
            .viewport_link_selection(x, y)?
            .map(|(target, _)| target))
    }

    fn viewport_link_selection(
        &self,
        x: u16,
        y: u32,
    ) -> Result<Option<(LinkTarget, Option<Selection>)>, Error> {
        let mut clicked = self.grid_ref(Point::viewport(x, y))?;
        if clicked.cell().wide() == Wide::SpacerTail {
            clicked = self.grid_ref(Point::viewport(x.saturating_sub(1), y))?;
        }
        if let Some(uri) = clicked.hyperlink_uri() {
            return Ok(Some((
                LinkTarget::Uri(String::from_utf8_lossy(&uri).into_owned()),
                None,
            )));
        }
        if !clicked.cell().has_text()
            || char::from_u32(clicked.cell().codepoint()).is_none_or(char::is_whitespace)
        {
            return Ok(None);
        }
        let Some(selection) = self.link_word(clicked, 8192)? else {
            return Ok(None);
        };
        let text = self.format_selection(selection, Format::Plain, true, false);
        let prefix = self.format_selection(
            Selection::init(selection.start(), clicked.pin(), false),
            Format::Plain,
            true,
            false,
        );
        let clicked_byte = prefix.len().saturating_sub(cell_len(clicked));
        Ok(Some((
            LinkTarget::Text { text, clicked_byte },
            Some(selection),
        )))
    }
    /// Resolve only the bounded plain-text token. OSC 8 regions are resolved by
    /// clients from frame hyperlink IDs; their full URI activation path is unchanged.
    pub fn viewport_link_regions(
        &self,
        x: u16,
        y: u32,
        resolve: fn(&str, usize) -> Option<std::ops::Range<usize>>,
    ) -> Result<Vec<LinkRegion>, Error> {
        let cols = self.cols();
        let rows = self.rows();
        if x >= cols || y >= u32::from(rows) {
            return Ok(Vec::new());
        }
        let Some((LinkTarget::Text { text, clicked_byte }, Some(selection))) =
            self.viewport_link_selection(x, y)?
        else {
            return Ok(Vec::new());
        };
        let Some(range) = resolve(&text, clicked_byte) else {
            return Ok(Vec::new());
        };
        let point = |pin, clipped| {
            self.engine()
                .screen()
                .pages()
                .point_from_pin(Tag::Viewport, pin)
                .filter(|p| p.coord.y < u32::from(rows))
                .map(|p| (p.coord.x, p.coord.y))
                .unwrap_or(clipped)
        };
        let (start_col, start_row) = point(selection.start(), (0, 0));
        let (end_col, end_row) = point(selection.end(), (cols - 1, u32::from(rows - 1)));
        let first = self.grid_ref(Point::viewport(start_col, start_row))?;
        let prefix = self.format_selection(
            Selection::init(selection.start(), first.pin(), false),
            Format::Plain,
            true,
            false,
        );
        let mut byte = prefix.len().saturating_sub(cell_len(first));
        let mut regions: Vec<LinkRegion> = Vec::new();
        for row in start_row..=end_row {
            let left = if row == start_row { start_col } else { 0 };
            let right = if row == end_row { end_col } else { cols - 1 };
            for col in left..=right {
                let cell = self.grid_ref(Point::viewport(col, row))?;
                let wide = cell.cell().wide();
                if matches!(wide, Wide::SpacerHead | Wide::SpacerTail) {
                    continue;
                }
                let len = cell_len(cell);
                if byte < range.end && byte + len > range.start {
                    let end = if wide == Wide::Wide {
                        (col + 1).min(cols - 1)
                    } else {
                        col
                    };
                    if let Some(last) = regions
                        .last_mut()
                        .filter(|last| u32::from(last.row) == row && last.end_col + 1 == col)
                    {
                        last.end_col = end;
                    } else {
                        regions.push(LinkRegion {
                            row: row as u16,
                            start_col: col,
                            end_col: end,
                        });
                    }
                }
                byte += len;
            }
        }
        Ok(regions)
    }
}
impl Terminal {
    /// `clicked` is the already inspected, nonblank cell. Charge it once and
    /// share the remaining budget between both directions, including spacers.
    pub(super) fn link_word(
        &self,
        clicked: GridRef<'_>,
        budget: usize,
    ) -> Result<Option<Selection>, Error> {
        let Some(mut remaining) = budget.checked_sub(1) else {
            return Ok(None);
        };
        let cols = self.cols();
        let origin = clicked
            .point(Tag::Screen)
            .ok_or(Error("invalid link origin"))?;
        let mut start = clicked.pin();
        let mut finish = start;
        for (backward, end) in [(true, &mut start), (false, &mut finish)] {
            let mut x = origin.x;
            let mut cell = clicked;
            let mut y = origin.y;
            loop {
                if backward && x == 0 {
                    if y == 0 || !cell.row().wrap_continuation() {
                        break;
                    }
                    y -= 1;
                    x = cols - 1;
                } else if !backward && x == cols - 1 {
                    if !cell.row().wrap() || y as usize + 1 >= self.total_rows() {
                        break;
                    }
                    y += 1;
                    x = 0;
                } else if backward {
                    x -= 1;
                } else {
                    x += 1;
                }
                if remaining == 0 {
                    return Ok(None);
                }
                remaining -= 1;
                cell = self.grid_ref(Point::screen(x, y))?;
                let content = cell.cell();
                if matches!(content.wide(), Wide::SpacerHead | Wide::SpacerTail) {
                    continue;
                }
                let cp = content.codepoint();
                if !content.has_text() || char::from_u32(cp).is_none_or(char::is_whitespace) {
                    break;
                }
                *end = cell.pin();
            }
        }
        Ok(Some(Selection::init(start, finish, false)))
    }
}
