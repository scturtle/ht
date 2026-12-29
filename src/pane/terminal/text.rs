//! Pure retained-text algorithms for search and copy-mode motion.
//!
//! Operates on captured screen rows, without terminal locks, PTY writes or rendering.
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TerminalTextPoint {
    pub row: u32,
    pub col: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TerminalTextMatch {
    pub start: TerminalTextPoint,
    pub end: TerminalTextPoint,
    pub source_fingerprint: u64,
    pub scan_cols: u16,
    pub scan_screen: crate::vt::ActiveScreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalSearchDirection {
    Forward,
    Backward,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TerminalSearchWindow {
    pub matches: Vec<TerminalTextMatch>,
    pub current: Option<usize>,
    pub current_global: Option<usize>,
    pub total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalWordMotion {
    NextStart,
    PreviousStart,
    NextEnd,
    NextBigStart,
    PreviousBigStart,
    NextBigEnd,
}

const COPY_MODE_WORD_SEPARATORS: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^`{|}~";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextClass {
    Whitespace,
    Separator,
    Word,
}

#[derive(Debug)]
struct TextAtom {
    point: Option<TerminalTextPoint>,
    end_col: u16,
    class: TextClass,
}

/// Adjacent graphemes on one physical row with the same UTF-8 length and
/// display width. ASCII logs and unbroken CJK text each need just one run.
#[derive(Debug)]
struct TextSpan {
    byte_start: usize,
    byte_end: usize,
    start: TerminalTextPoint,
    end_col: u16,
    cell_bytes: usize,
    cell_cols: u16,
}

impl TextSpan {
    // Both search endpoints are byte boundaries; the terminal end is inclusive.
    fn point(&self, byte: usize, end: bool) -> Option<TerminalTextPoint> {
        let offset = byte.checked_sub(self.byte_start)?;
        if !offset.is_multiple_of(self.cell_bytes) {
            return None;
        }
        let columns = (offset / self.cell_bytes) * usize::from(self.cell_cols);
        let col = usize::from(self.start.col) + columns - usize::from(end);
        Some(TerminalTextPoint {
            row: self.start.row,
            col: col.try_into().ok()?,
        })
    }
}

#[derive(Debug, Default)]
struct SearchText {
    // One allocation chain per buffer, not per physical line or cell.
    text: String,
    spans: Vec<TextSpan>,
    line_ends: Vec<(usize, usize)>,
}

impl SearchText {
    fn push(&mut self, start: TerminalTextPoint, end_col: u16, first: char, extra: &[u32]) {
        let byte_start = self.text.len();
        self.text.push(first);
        for &cp in extra {
            self.text
                .push(char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        let cell_bytes = self.text.len() - byte_start;
        let cell_cols = end_col - start.col + 1;
        if let Some(last) = self.spans.last_mut().filter(|s| {
            s.start.row == start.row
                && s.end_col.checked_add(1) == Some(start.col)
                && s.cell_bytes == cell_bytes
                && s.cell_cols == cell_cols
        }) {
            last.byte_end = self.text.len();
            last.end_col = end_col;
            return;
        }
        self.spans.push(TextSpan {
            byte_start,
            byte_end: self.text.len(),
            start,
            end_col,
            cell_bytes,
            cell_cols,
        });
    }

    fn end_line(&mut self, trim: bool) {
        let start = self.line_ends.last().map_or(0, |&(end, _)| end);
        if trim {
            self.text
                .truncate(start + self.text[start..].trim_end().len());
        }
        // Spans use absolute byte offsets but are searched only within their
        // own line. Trimmed cells cannot match and need no per-cell cleanup.
        self.line_ends.push((self.text.len(), self.spans.len()));
    }

    fn lines(&self) -> impl Iterator<Item = (usize, &str, &[TextSpan])> {
        let (mut text_start, mut span_start) = (0, 0);
        self.line_ends.iter().map(move |&(text_end, span_end)| {
            let line = (
                text_start,
                &self.text[text_start..text_end],
                &self.spans[span_start..span_end],
            );
            (text_start, span_start) = (text_end, span_end);
            line
        })
    }
}

struct TextMatchCandidate<'a> {
    start: TerminalTextPoint,
    end: TerminalTextPoint,
    text: &'a str,
}

#[derive(Debug)]
pub(super) struct RetainedTextBuffer {
    cols: u16,
    search: SearchText,
    atoms: Vec<TextAtom>,
}

pub(super) struct TextBuilder {
    buffer: RetainedTextBuffer,
    build_lines: bool,
    build_atoms: bool,
}

impl TextBuilder {
    pub(super) fn search(cols: u16) -> Self {
        Self::new(cols, true, false)
    }

    pub(super) fn words(cols: u16) -> Self {
        Self::new(cols, false, true)
    }

    fn new(cols: u16, build_lines: bool, build_atoms: bool) -> Self {
        Self {
            buffer: RetainedTextBuffer {
                cols,
                search: SearchText::default(),
                atoms: Vec::new(),
            },
            build_lines,
            build_atoms,
        }
    }

    pub(super) fn cell(
        &mut self,
        start: TerminalTextPoint,
        wide: crate::vt::CellWide,
        graphemes: &[u32],
    ) {
        use crate::vt::CellWide;
        let atoms = &mut self.buffer.atoms;
        if wide == CellWide::SpacerTail {
            return;
        }
        if wide == CellWide::SpacerHead {
            if self.build_atoms {
                atoms.push(TextAtom {
                    point: Some(start),
                    end_col: start.col,
                    class: atoms
                        .last()
                        .map_or(TextClass::Whitespace, |atom| atom.class),
                });
            }
            return;
        }
        let end_col = start.col.saturating_add(u16::from(wide == CellWide::Wide));
        let (first, extra) = match graphemes.split_first() {
            Some((&cp, rest)) if cp != crate::vt::KITTY_UNICODE_PLACEHOLDER => (
                char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER),
                rest,
            ),
            _ => (' ', &[][..]),
        };
        if self.build_lines {
            self.buffer.search.push(start, end_col, first, extra);
        }
        if self.build_atoms {
            atoms.push(TextAtom {
                point: Some(start),
                end_col,
                class: text_class(first),
            });
        }
    }

    pub(super) fn end_row(&mut self, soft_wrapped: bool) {
        if soft_wrapped {
            return;
        }
        if self.build_lines {
            self.buffer.search.end_line(true);
        }
        if self.build_atoms {
            self.buffer.atoms.push(TextAtom {
                point: None,
                end_col: 0,
                class: TextClass::Whitespace,
            });
        }
    }

    pub(super) fn finish(mut self) -> RetainedTextBuffer {
        let search = &mut self.buffer.search;
        if search.line_ends.last().map_or(0, |&(_, end)| end) < search.spans.len() {
            search.end_line(false);
        }
        self.buffer
    }

    #[cfg(test)]
    fn build_rows(
        mut self,
        rows: Vec<crate::vt::ScreenTextRow>,
        offset: u32,
    ) -> RetainedTextBuffer {
        for (y, row) in rows.into_iter().enumerate() {
            for (col, cell) in row.cells.into_iter().enumerate() {
                self.cell(
                    TerminalTextPoint {
                        row: offset + y as u32,
                        col: col as u16,
                    },
                    cell.wide,
                    &cell.graphemes,
                );
            }
            self.end_row(row.soft_wrapped);
        }
        self.finish()
    }
}

impl RetainedTextBuffer {
    #[cfg(test)]
    pub(super) fn new(cols: u16, rows: Vec<crate::vt::ScreenTextRow>) -> Self {
        TextBuilder::new(cols, true, true).build_rows(rows, 0)
    }

    #[cfg(test)]
    pub(super) fn new_search(
        cols: u16,
        rows: Vec<crate::vt::ScreenTextRow>,
        row_offset: u32,
    ) -> Self {
        TextBuilder::search(cols).build_rows(rows, row_offset)
    }

    #[cfg(test)]
    pub(super) fn new_words(
        cols: u16,
        rows: Vec<crate::vt::ScreenTextRow>,
        row_offset: u32,
    ) -> Self {
        TextBuilder::words(cols).build_rows(rows, row_offset)
    }

    pub(super) fn search_window(
        &self,
        query: &str,
        case_sensitive: bool,
        active_screen: crate::vt::ActiveScreen,
        direction: TerminalSearchDirection,
        cursor: TerminalTextPoint,
        previous: Option<(TerminalTextPoint, TerminalTextPoint)>,
        limit: usize,
    ) -> TerminalSearchWindow {
        if query.is_empty() || limit == 0 {
            return TerminalSearchWindow::default();
        }
        let Ok(regex) = regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(!case_sensitive)
            .build()
        else {
            return TerminalSearchWindow::default();
        };

        let origin = match direction {
            TerminalSearchDirection::Forward => previous.map_or(cursor, |(_, end)| end),
            TerminalSearchDirection::Backward => previous.map_or(cursor, |(start, _)| start),
        };
        let mut total = 0usize;
        let mut target = None;
        for found in self.search_matches(&regex) {
            match direction {
                TerminalSearchDirection::Forward if target.is_none() && found.start > origin => {
                    target = Some(total);
                }
                TerminalSearchDirection::Backward if found.end < origin => {
                    target = Some(total);
                }
                _ => {}
            }
            total = total.saturating_add(1);
        }
        if total == 0 {
            return TerminalSearchWindow::default();
        }
        let target = target.unwrap_or(match direction {
            TerminalSearchDirection::Forward => 0,
            TerminalSearchDirection::Backward => total - 1,
        });
        let retained = limit.min(total);
        let start = target
            .saturating_sub(retained / 2)
            .min(total.saturating_sub(retained));

        // Keep two scans rather than retaining every match. Only the bounded
        // output window needs fingerprints and complete match records.
        let mut matches = Vec::with_capacity(retained);
        matches.extend(
            self.search_matches(&regex)
                .skip(start)
                .take(retained)
                .map(|found| TerminalTextMatch {
                    start: found.start,
                    end: found.end,
                    source_fingerprint: text_fingerprint(found.text),
                    scan_cols: self.cols,
                    scan_screen: active_screen,
                }),
        );
        TerminalSearchWindow {
            matches,
            current: Some(target - start),
            current_global: Some(target),
            total,
        }
    }

    fn search_matches<'a>(
        &'a self,
        regex: &'a regex::Regex,
    ) -> impl Iterator<Item = TextMatchCandidate<'a>> + 'a {
        self.search.lines().flat_map(move |(offset, text, spans)| {
            regex.find_iter(text).filter_map(move |found| {
                let start = offset + found.start();
                let end = offset + found.end();
                let first = spans.partition_point(|span| span.byte_end <= start);
                let last = spans.partition_point(|span| span.byte_end < end);
                Some(TextMatchCandidate {
                    start: spans.get(first)?.point(start, false)?,
                    end: spans.get(last)?.point(end, true)?,
                    text: found.as_str(),
                })
            })
        })
    }

    pub(super) fn word_motion(
        &self,
        row: u32,
        col: u16,
        motion: TerminalWordMotion,
    ) -> Option<TerminalTextPoint> {
        let current = self.atoms.iter().position(|atom| {
            atom.point
                .is_some_and(|point| point.row == row && col >= point.col && col <= atom.end_col)
        })?;
        use TerminalWordMotion::*;
        use TextClass::Whitespace;
        // WORD motions treat punctuation as part of the surrounding word.
        let big = matches!(motion, NextBigStart | PreviousBigStart | NextBigEnd);
        let class = |i: usize| match self.atoms[i].class {
            TextClass::Separator if big => TextClass::Word,
            other => other,
        };

        let mut index = current;
        let len = self.atoms.len();
        match motion {
            NextStart | NextBigStart => {
                let initial = class(current);
                while index < len && class(index) == initial {
                    index += 1;
                }
                while index < len && class(index) == Whitespace {
                    index += 1;
                }
                return self.atoms[index..].iter().find_map(|atom| atom.point);
            }
            PreviousStart | PreviousBigStart => {
                index = (0..current).rev().find(|&i| class(i) != Whitespace)?;
                let target = class(index);
                while index > 0 && class(index - 1) == target {
                    index -= 1;
                }
            }
            NextEnd | NextBigEnd => {
                index = (current + 1..len).find(|&i| class(i) != Whitespace)?;
                let target = class(index);
                while index + 1 < len && class(index + 1) == target {
                    index += 1;
                }
            }
        }
        self.atoms[..=index]
            .iter()
            .rev()
            .find_map(|atom| atom.point)
    }

    pub(super) fn point_is_final_atom(&self, point: TerminalTextPoint) -> bool {
        // Word motion targets are atom start points, so compare against the
        // final atom's start point. Comparing against `end_col` would never
        // match a wide glyph, whose end column is one past its start.
        self.atoms
            .iter()
            .rev()
            .find(|atom| atom.point.is_some())
            .is_some_and(|atom| atom.point == Some(point))
    }
}

fn text_class(ch: char) -> TextClass {
    if ch.is_whitespace() {
        TextClass::Whitespace
    } else if ch.is_ascii() && COPY_MODE_WORD_SEPARATORS.contains(ch) {
        TextClass::Separator
    } else {
        TextClass::Word
    }
}

fn text_fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}
