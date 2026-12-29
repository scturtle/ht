//! Test-only reference for bounded token selection across soft wraps.
//! Live hover and activation use the client frame’s OSC 8 hyperlinks.
use super::{Error, Terminal};
use qwertty_term_vt::{
    formatter::Format,
    grid_ref::GridRef,
    page::Wide,
    point::{Point, Tag},
    screen::selection::Selection,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LinkTarget {
    Uri(String),
    Text { text: String, clicked_byte: usize },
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
    pub(super) fn viewport_link_target(&self, x: u16, y: u32) -> Result<Option<LinkTarget>, Error> {
        let mut clicked = self.grid_ref(Point::viewport(x, y))?;
        if clicked.cell().wide() == Wide::SpacerTail {
            clicked = self.grid_ref(Point::viewport(x.saturating_sub(1), y))?;
        }
        if let Some(uri) = clicked.hyperlink_uri() {
            return Ok(Some(LinkTarget::Uri(
                String::from_utf8_lossy(&uri).into_owned(),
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
        Ok(Some(LinkTarget::Text { text, clicked_byte }))
    }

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
