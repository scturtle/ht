//! Host and pane mouse coordinates, independent of terminal I/O.

/// Every event retains a zero-based cell for fallback, including releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Position {
    pub column: u16,
    pub row: u16,
    pub pixels: Option<Pixels>,
}

impl Position {
    pub fn cell(column: u16, row: u16) -> Self {
        Self {
            column,
            row,
            pixels: None,
        }
    }
}

/// One-based SGR coordinates and the grid geometry they were reported against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pixels {
    pub x: u32,
    pub y: u32,
    pub cols: u16,
    pub rows: u16,
    pub width_px: u32,
    pub height_px: u32,
}

impl Pixels {
    pub fn matches(self, cols: u16, rows: u16, width: u32, height: u32) -> bool {
        (self.cols, self.rows) == (cols, rows)
            && (self.width_px, self.height_px) == (width, height)
            && (1..=width).contains(&self.x)
            && (1..=height).contains(&self.y)
    }
}
