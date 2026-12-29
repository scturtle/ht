//! Text and selection reads borrow the live grid without a render snapshot.
use super::{CellWide, Error, Terminal};
use qwertty_term_vt::{
    formatter::{Content, Format, FormatOpt, Options, TerminalExtra},
    grid_ref::GridRef,
    point::{Point, Tag},
    screen::selection::Selection,
};

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenTextCell {
    pub wide: CellWide,
    pub graphemes: Vec<u32>,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenTextRow {
    pub cells: Vec<ScreenTextCell>,
    pub soft_wrapped: bool,
    pub wrap_continuation: bool,
}

/// One physical row, valid only while the underlying terminal is borrowed.
#[derive(Clone, Copy)]
pub struct ScreenRow<'a>(GridRef<'a>);

impl ScreenRow<'_> {
    pub fn soft_wrapped(self) -> bool {
        self.0.row().wrap()
    }

    pub fn wrap_continuation(self) -> bool {
        self.0.row().wrap_continuation()
    }

    pub fn for_each_cell(
        self,
        scratch: &mut Vec<u32>,
        mut visit: impl FnMut(u16, CellWide, &[u32]),
    ) {
        for (col, at) in (0u16..).zip(self.0.row_cells()) {
            let cell = at.cell();
            if !cell.has_text() {
                visit(col, cell.wide(), &[]);
            } else if !cell.has_grapheme() {
                visit(col, cell.wide(), &[cell.codepoint()]);
            } else {
                scratch.clear();
                scratch.push(cell.codepoint());
                scratch.extend_from_slice(at.extra_codepoints());
                visit(col, cell.wide(), scratch);
            }
        }
    }

    pub fn is_blank(self) -> bool {
        self.0.row_cells().all(|at| {
            let cell = at.cell();
            !cell.has_text()
                || cell.codepoint() == super::KITTY_UNICODE_PLACEHOLDER
                || (char::from_u32(cell.codepoint()).is_some_and(char::is_whitespace)
                    && at
                        .extra_codepoints()
                        .iter()
                        .all(|&cp| char::from_u32(cp).is_some_and(char::is_whitespace)))
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
fn graphemes(cell: GridRef<'_>) -> Vec<u32> {
    if !cell.cell().has_text() {
        return Vec::new();
    }
    let extra = cell.extra_codepoints();
    let mut out = Vec::with_capacity(1 + extra.len());
    out.push(cell.cell().codepoint());
    out.extend_from_slice(extra);
    out
}

impl<R> super::TerminalState<R> {
    pub(super) fn grid_ref(&self, point: Point) -> Result<GridRef<'_>, Error> {
        // When reading near the live cursor, start from the last page, not
        // the start of history. Screen coordinates include scrollback.
        let point = if point.tag == Tag::Screen {
            let history = self.scrollback_rows();
            match (point.coord.y as usize).checked_sub(history) {
                Some(y) => Point::active(point.coord.x, y as u32),
                None => point,
            }
        } else {
            point
        };
        self.engine()
            .grid_ref(point)
            .ok_or(Error("point outside grid"))
    }
    pub(super) fn selection(
        &self,
        start: Point,
        end: Point,
        rectangle: bool,
    ) -> Result<Selection, Error> {
        Ok(Selection::init(
            self.grid_ref(start)?.pin(),
            self.grid_ref(end)?.pin(),
            rectangle,
        ))
    }
}

impl Terminal {
    pub fn viewport_hyperlink_uri(&self, x: u16, y: u32) -> Result<Option<String>, Error> {
        Ok(self
            .grid_ref(Point::viewport(x, y))?
            .hyperlink_uri()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    pub fn screen_cell_width(&self, x: u16, y: u32) -> Result<CellWide, Error> {
        Ok(self.grid_ref(Point::screen(x, y))?.cell().wide())
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn screen_cell(&self, x: u16, y: u32) -> Result<(CellWide, Vec<u32>), Error> {
        let cell = self.grid_ref(Point::screen(x, y))?;
        Ok((cell.cell().wide(), graphemes(cell)))
    }
    /// Locate only the first row, then walk across page boundaries without
    /// resolving absolute history coordinates again.
    pub fn screen_rows(
        &self,
        range: std::ops::Range<usize>,
    ) -> Result<impl Iterator<Item = ScreenRow<'_>>, Error> {
        let first = self.first_row(&range, range.start)?;
        Ok(std::iter::successors(first, |at| at.next_row())
            .take(range.len())
            .map(ScreenRow))
    }

    pub fn screen_rows_rev(
        &self,
        range: std::ops::Range<usize>,
    ) -> Result<impl Iterator<Item = ScreenRow<'_>>, Error> {
        let last = self.first_row(&range, range.end.saturating_sub(1))?;
        Ok(std::iter::successors(last, |at| at.previous_row())
            .take(range.len())
            .map(ScreenRow))
    }

    fn first_row(
        &self,
        range: &std::ops::Range<usize>,
        y: usize,
    ) -> Result<Option<GridRef<'_>>, Error> {
        if range.is_empty() {
            return Ok(None);
        }
        if range.end > self.total_rows() {
            return Err(Error("row outside grid"));
        }
        let y = u32::try_from(y).map_err(|_| Error("row out of range"))?;
        Ok(Some(self.grid_ref(Point::screen(0, y))?))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_each_screen_row_cell(
        &self,
        y: u32,
        mut visit: impl FnMut(CellWide, &[u32]),
    ) -> Result<(), Error> {
        if (y as usize) < self.total_rows() {
            ScreenRow(self.grid_ref(Point::screen(0, y))?)
                .for_each_cell(&mut Vec::new(), |_, wide, cps| visit(wide, cps));
        }
        Ok(())
    }

    // Independent point-by-point reference for migration and differential tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn screen_text_rows(&self) -> Result<Vec<ScreenTextRow>, Error> {
        let mut rows = Vec::with_capacity(self.total_rows());
        for y in 0..self.total_rows() {
            let y = u32::try_from(y).map_err(|_| Error("row out of range"))?;
            let flags = self.grid_ref(Point::screen(0, y))?.row();
            let mut cells = Vec::with_capacity(usize::from(self.engine().cols()));
            for x in 0..self.engine().cols() {
                let (wide, graphemes) = self.screen_cell(x, y)?;
                cells.push(ScreenTextCell { wide, graphemes });
            }
            rows.push(ScreenTextRow {
                cells,
                soft_wrapped: flags.wrap(),
                wrap_continuation: flags.wrap_continuation(),
            });
        }
        Ok(rows)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn read_text_viewport(
        &self,
        start: (u16, u32),
        end: (u16, u32),
        rectangle: bool,
    ) -> Result<String, Error> {
        self.read_formatted_selection(
            Point::viewport(start.0, start.1),
            Point::viewport(end.0, end.1),
            rectangle,
            Format::Plain,
            true,
            true,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn read_ansi_viewport(
        &self,
        start: (u16, u32),
        end: (u16, u32),
        rectangle: bool,
    ) -> Result<String, Error> {
        self.read_formatted_selection(
            Point::viewport(start.0, start.1),
            Point::viewport(end.0, end.1),
            rectangle,
            Format::Vt,
            false,
            true,
        )
    }

    pub fn read_text_screen(
        &self,
        start: (u16, u32),
        end: (u16, u32),
        rectangle: bool,
    ) -> Result<String, Error> {
        self.read_formatted_selection(
            Point::screen(start.0, start.1),
            Point::screen(end.0, end.1),
            rectangle,
            Format::Plain,
            true,
            true,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn read_ansi_screen(
        &self,
        start: (u16, u32),
        end: (u16, u32),
        rectangle: bool,
        unwrap: bool,
    ) -> Result<String, Error> {
        self.read_formatted_selection(
            Point::screen(start.0, start.1),
            Point::screen(end.0, end.1),
            rectangle,
            Format::Vt,
            unwrap,
            true,
        )
    }

    fn read_formatted_selection(
        &self,
        start: Point,
        end: Point,
        rectangle: bool,
        format: Format,
        unwrap: bool,
        trim: bool,
    ) -> Result<String, Error> {
        let selection = self.selection(start, end, rectangle)?;
        Ok(self.format_selection(selection, format, unwrap, trim))
    }

    pub(super) fn format_selection(
        &self,
        selection: Selection,
        format: Format,
        unwrap: bool,
        trim: bool,
    ) -> String {
        let opts = Options {
            emit: FormatOpt(format),
            unwrap,
            trim,
            ..Default::default()
        };
        self.engine().format_content(
            &opts,
            &TerminalExtra::styles(),
            Content::Selection(selection),
        )
    }
}
