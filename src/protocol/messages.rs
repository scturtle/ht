//! In-process client/Core adapter messages and shared presentation data.
//! Core's actual channel framing lives in client/core/transport.rs.

use compact_str::CompactString;
use std::collections::HashMap;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Protocol constants
// ---------------------------------------------------------------------------

/// Control/presentation reserve used when budgeting graphics publication.
pub const MAX_FRAME_SIZE: usize = 2 * 1024 * 1024;

/// Total surface publication budget including graphics; not a socket frame limit.
pub const MAX_GRAPHICS_FRAME_SIZE: usize = 32 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Client → Server messages
// ---------------------------------------------------------------------------

/// Size of the pane surface requested by a client-owned shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceSize {
    pub cols: u16,
    pub rows: u16,
}

#[cfg(test)]
pub use crossterm::event::{
    KeyCode as ClientKeyCode, KeyEventKind as ClientKeyKind, MouseButton as ClientMouseButton,
    MouseEventKind as ClientMouseKind,
};

pub(crate) use crate::input::mouse::Position as MousePosition;

/// Pane-domain input after the client has classified and consumed shell actions.
///
/// Keys are semantic rather than outer-terminal VT bytes so the target pane can
/// encode them for the child application's negotiated keyboard protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneInput {
    Key(crate::input::TerminalKey),
    TextCommit(String),
    Mouse {
        kind: crossterm::event::MouseEventKind,
        position: MousePosition,
        modifiers: crossterm::event::KeyModifiers,
        lines: u16,
    },
    Paste(String),
}

impl PaneInput {
    pub(crate) fn from_terminal_key(key: crate::input::TerminalKey) -> Option<Self> {
        use crossterm::event::KeyCode::*;
        // Only forward keys supported by the pane encoder.
        match key.code {
            Backspace | Enter | Left | Right | Up | Down | Home | End | PageUp | PageDown | Tab
            | BackTab | Delete | Insert | Esc | Char(_) | F(_) | Null => {}
            _ => return None,
        }
        Some(Self::Key(key))
    }
}

pub use crate::terminal::{
    DefaultColorKind as ClientHostDefaultColorKind, RgbColor as ClientHostColor,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostThemeUpdate {
    DefaultColor {
        kind: ClientHostDefaultColorKind,
        color: ClientHostColor,
    },
    PaletteColors(Vec<(u8, ClientHostColor)>),
}

// ---------------------------------------------------------------------------
// Server → Client messages
// ---------------------------------------------------------------------------

/// A single rendered cell in the client's frame representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellData {
    /// Like ratatui, store common graphemes inline, never truncate longer ones.
    pub symbol: CompactString,
    /// Foreground color as a packed u32 (0xAARRGGBB or ratatui Color index).
    pub fg: u32,
    /// Background color as a packed u32.
    pub bg: u32,
    /// Bitmask of style modifiers (bold, italic, etc.) plus Herdr extension bits.
    pub modifier: u16,
    /// Whether this cell should be skipped during diff-based rendering.
    pub skip: bool,
    /// Index into `FrameData::hyperlinks` for this cell's OSC 8 target, if any.
    pub hyperlink: Option<u32>,
}

impl CellData {
    pub(crate) fn from_ratatui_cell(cell: &ratatui::buffer::Cell) -> Self {
        Self {
            symbol: match cell.symbol() {
                " " => CompactString::const_new(" "),
                symbol => symbol.into(),
            },
            fg: color_to_u32(cell.fg),
            bg: color_to_u32(cell.bg),
            modifier: modifier_to_u16(cell.modifier),
            skip: cell.diff_option == ratatui::buffer::CellDiffOption::Skip,
            hyperlink: None,
        }
    }
}

/// Cursor shape encoded as a DECSCUSR parameter.
///
/// 0 = terminal default, 1 = blinking block, 2 = steady block,
/// 3 = blinking underline, 4 = steady underline, 5 = blinking bar,
/// 6 = steady bar.
pub type CursorShapeParam = u8;

/// Cursor position within a rendered frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorState {
    /// Column offset (0-based) of the cursor.
    pub x: u16,
    /// Row offset (0-based) of the cursor.
    pub y: u16,
    /// Whether the cursor is visible.
    pub visible: bool,
    /// Cursor shape as a DECSCUSR parameter.
    pub shape: CursorShapeParam,
}

/// A rendered frame to be displayed by the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameData {
    /// Cells in row-major order. Length must equal `width * height`.
    pub cells: Vec<CellData>,
    /// Frame width in columns.
    pub width: u16,
    /// Frame height in rows.
    pub height: u16,
    /// Cursor state for this frame, if applicable.
    pub cursor: Option<CursorState>,
    /// OSC 8 hyperlink URIs referenced by cells.
    pub hyperlinks: Vec<String>,
    /// Kitty graphics protocol bytes to apply after the text frame.
    pub graphics: Vec<u8>,
}

impl FrameData {
    pub fn from_ratatui_buffer(
        buffer: &ratatui::buffer::Buffer,
        cursor: Option<CursorState>,
    ) -> Self {
        Self {
            cells: buffer
                .content
                .iter()
                .map(CellData::from_ratatui_cell)
                .collect(),
            width: buffer.area.width,
            height: buffer.area.height,
            cursor,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        }
    }

    pub fn from_ratatui_buffer_with_hyperlinks(
        buffer: &ratatui::buffer::Buffer,
        cursor: Option<CursorState>,
        hyperlinks: &[((u16, u16), String, String)],
    ) -> Self {
        let mut frame = Self::from_ratatui_buffer(buffer, cursor);
        // Ghostty emits linked cells in row order. Index those positions only,
        // instead of hashing every screen cell even when there are no links.
        let mut indices = HashMap::new();
        for &((x, y), ref symbol, ref uri) in hyperlinks {
            if x >= frame.width || y >= frame.height {
                continue;
            }
            let cell = &mut frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)];
            if cell.symbol == symbol.as_str() {
                cell.hyperlink = Some(*indices.entry(uri.as_str()).or_insert_with(|| {
                    let index = frame.hyperlinks.len() as u32;
                    frame.hyperlinks.push(uri.clone());
                    index
                }));
            }
        }
        frame
    }

    /// Merge a shell overlay without rebuilding the link table. Styling a
    /// symbol keeps its target, replacing the symbol removes the target.
    pub(crate) fn apply_overlay(&mut self, buffer: &ratatui::buffer::Buffer) {
        debug_assert_eq!(self.cells.len(), buffer.content.len());
        for (cell, painted) in self.cells.iter_mut().zip(&buffer.content) {
            if cell.symbol != painted.symbol() {
                cell.symbol = painted.symbol().into();
                cell.hyperlink = None;
            }
            cell.fg = color_to_u32(painted.fg);
            cell.bg = color_to_u32(painted.bg);
            cell.modifier = modifier_to_u16(painted.modifier);
            cell.skip = painted.diff_option == ratatui::buffer::CellDiffOption::Skip;
        }
    }

    pub(crate) fn paint_into(&self, buffer: &mut ratatui::buffer::Buffer) {
        debug_assert_eq!(self.cells.len(), buffer.content.len());
        for (data, cell) in self.cells.iter().zip(&mut buffer.content) {
            if data.symbol != cell.symbol() {
                cell.set_symbol(&data.symbol);
            }
            cell.fg = u32_to_color(data.fg);
            cell.bg = u32_to_color(data.bg);
            cell.modifier = ratatui::style::Modifier::from_bits_retain(data.modifier);
            cell.set_diff_option(if data.skip {
                ratatui::buffer::CellDiffOption::Skip
            } else {
                ratatui::buffer::CellDiffOption::None
            });
        }
    }

    /// Reconstructs a ratatui `Buffer` from this frame data.
    ///
    /// Returns `None` if the cells vector length doesn't match `width * height`.
    #[cfg(test)]
    pub(crate) fn to_ratatui_buffer(&self) -> Option<ratatui::buffer::Buffer> {
        let expected = (self.width as usize) * (self.height as usize);
        if self.cells.len() != expected {
            return None;
        }

        let area = ratatui::layout::Rect::new(0, 0, self.width, self.height);
        let mut buffer = ratatui::buffer::Buffer::empty(area);
        self.paint_into(&mut buffer);
        Some(buffer)
    }
}

/// In-process projection used by the client-owned shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Changes whenever the adapter projection is rebuilt, including relay recovery.
    pub boot_id: String,
    /// Monotonic replacement revision within one endpoint boot.
    pub revision: u64,
    pub focused_workspace_id: Option<String>,
    pub focused_tab_id: Option<String>,
    pub focused_pane_id: Option<String>,
    pub workspaces: Vec<SnapshotWorkspace>,
    pub tabs: Vec<SnapshotTab>,
    pub panes: Vec<SnapshotPane>,
    pub agents: Vec<SnapshotAgent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotWorkspace {
    pub workspace_id: String,
    pub new_workspace_cwd: String,
    pub label: String,
    pub focused: bool,
    pub agent_status: crate::actions::AgentStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotTab {
    pub tab_id: String,
    pub workspace_id: String,
    pub label: String,
    pub custom_label: bool,
    pub focused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPane {
    pub pane_id: String,
    pub workspace_id: String,
    pub tab_id: String,
    pub label: Option<String>,
    pub cwd: Option<String>,
    pub foreground_cwd: Option<String>,
    pub focused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotAgent {
    pub pane_id: String,
    pub workspace_id: String,
    pub display_agent: Option<String>,
    pub title: Option<String>,
    pub terminal_title: Option<String>,
    pub agent_status: crate::actions::AgentStatus,
    pub state_change_seq: u64,
}

/// Origin-relative geometry for one pane in a rendered pane surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfacePane {
    pub pane_id: String,
    /// Last viewport operation committed with these cells (client-local).
    pub scroll_serial: u64,
    pub content_revision: u64,
    pub rect: SurfaceRect,
    pub inner_rect: SurfaceRect,
    pub scrollbar_rect: Option<SurfaceRect>,
    pub scroll: Option<SurfaceScrollMetrics>,
    pub focused: bool,
    pub mouse_reporting: bool,
    pub sgr_pixel_mouse: bool,
    pub alternate_screen_active: bool,
    pub pixel_width: u32,
    pub pixel_height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceScrollMetrics {
    pub offset_from_bottom: u64,
    pub max_offset_from_bottom: u64,
    pub viewport_rows: u64,
}

/// Rectangle relative to a pane surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl From<ratatui::layout::Rect> for SurfaceRect {
    fn from(rect: ratatui::layout::Rect) -> Self {
        Self {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
    }
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct GraphicsSource {
    pub pane_id: String,
    pub image_id: u32,
}

pub use crate::ghostty::KittyImageFormat as GraphicsFormat;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct GraphicsAssetKey {
    pub source: GraphicsSource,
    pub image_width: u32,
    pub image_height: u32,
    pub format: GraphicsFormat,
    pub data_len: u64,
    pub data_fingerprint: u64,
}

/// Image bytes newly needed by this connection's complete desired scene.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphicsAsset {
    pub key: GraphicsAssetKey,
    pub data: Vec<u8>,
}

/// One already-clipped desired placement relative to its target surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphicsPlacement {
    pub asset: GraphicsAssetKey,
    pub logical_placement_id: u32,
    /// Native-size images occupy cols/rows cells but need not fill them.
    pub native_size: bool,
    pub x: u16,
    pub y: u16,
    pub cols: u32,
    pub rows: u32,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub x_offset: u32,
    pub y_offset: u32,
    pub z: i32,
    pub scrollback_offset: u32,
}

/// Complete desired placements plus only the image bytes not already sent for
/// the current live scene on this connection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GraphicsScene {
    pub assets: Vec<GraphicsAsset>,
    pub placements: Vec<GraphicsPlacement>,
    /// Direct-uploaded assets that remain live for this client even while their
    /// pane is outside the selected scene.
    pub retained_assets: Vec<GraphicsAssetKey>,
}

/// One server-rendered active-tab surface without sidebar, tab bar, or overlays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surface {
    /// Endpoint process identity that produced this surface.
    pub boot_id: String,
    /// Projection revision whose focused IDs and topology produced this surface.
    pub projection_revision: u64,
    /// Monotonic surface revision on one connection.
    pub surface_revision: u64,
    /// Immutable across metadata-only publications. Shell overlays and ANSI
    /// output use a separate, client-owned frame.
    pub frame: Arc<FrameData>,
    pub panes: Vec<SurfacePane>,
    pub graphics: GraphicsScene,
}

// ---------------------------------------------------------------------------
// Color / Modifier conversion helpers
// ---------------------------------------------------------------------------

/// Converts a ratatui `Color` to the frame's packed color representation.
///
/// Encoding:
/// - Named colors (Reset, Black, …, White) → `0x00_00_00_XX` where XX is 0..=16
/// - Indexed palette → `0x01_00_00_XX` where XX is the palette index
/// - RGB → `0x02_RR_GG_BB` with components in the lower 3 bytes
pub(crate) fn color_to_u32(color: ratatui::style::Color) -> u32 {
    match color {
        ratatui::style::Color::Reset => 0x00_00_00_00,
        ratatui::style::Color::Black => 0x00_00_00_01,
        ratatui::style::Color::Red => 0x00_00_00_02,
        ratatui::style::Color::Green => 0x00_00_00_03,
        ratatui::style::Color::Yellow => 0x00_00_00_04,
        ratatui::style::Color::Blue => 0x00_00_00_05,
        ratatui::style::Color::Magenta => 0x00_00_00_06,
        ratatui::style::Color::Cyan => 0x00_00_00_07,
        ratatui::style::Color::Gray => 0x00_00_00_08,
        ratatui::style::Color::DarkGray => 0x00_00_00_09,
        ratatui::style::Color::LightRed => 0x00_00_00_0A,
        ratatui::style::Color::LightGreen => 0x00_00_00_0B,
        ratatui::style::Color::LightYellow => 0x00_00_00_0C,
        ratatui::style::Color::LightBlue => 0x00_00_00_0D,
        ratatui::style::Color::LightMagenta => 0x00_00_00_0E,
        ratatui::style::Color::LightCyan => 0x00_00_00_0F,
        ratatui::style::Color::White => 0x00_00_00_10,
        ratatui::style::Color::Indexed(i) => 0x01_00_00_00 | (i as u32),
        ratatui::style::Color::Rgb(r, g, b) => {
            0x02_00_00_00 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
        }
    }
}

/// Converts a packed u32 back to a ratatui `Color`.
fn u32_to_color(val: u32) -> ratatui::style::Color {
    match val >> 24 {
        0x00 => match val & 0xFF {
            0x00 => ratatui::style::Color::Reset,
            0x01 => ratatui::style::Color::Black,
            0x02 => ratatui::style::Color::Red,
            0x03 => ratatui::style::Color::Green,
            0x04 => ratatui::style::Color::Yellow,
            0x05 => ratatui::style::Color::Blue,
            0x06 => ratatui::style::Color::Magenta,
            0x07 => ratatui::style::Color::Cyan,
            0x08 => ratatui::style::Color::Gray,
            0x09 => ratatui::style::Color::DarkGray,
            0x0A => ratatui::style::Color::LightRed,
            0x0B => ratatui::style::Color::LightGreen,
            0x0C => ratatui::style::Color::LightYellow,
            0x0D => ratatui::style::Color::LightBlue,
            0x0E => ratatui::style::Color::LightMagenta,
            0x0F => ratatui::style::Color::LightCyan,
            0x10 => ratatui::style::Color::White,
            _ => ratatui::style::Color::Reset, // unknown named → Reset
        },
        0x01 => ratatui::style::Color::Indexed((val & 0xFF) as u8),
        0x02 => {
            let r = ((val >> 16) & 0xFF) as u8;
            let g = ((val >> 8) & 0xFF) as u8;
            let b = (val & 0xFF) as u8;
            ratatui::style::Color::Rgb(r, g, b)
        }
        _ => ratatui::style::Color::Reset, // unknown tag → Reset
    }
}

const UNDERLINE_STYLE_SHIFT: u16 = 12;
const UNDERLINE_STYLE_MASK: u16 = 0xF000;

/// Converts a ratatui `Modifier` bitmask to the frame representation.
pub(crate) fn modifier_to_u16(modifier: ratatui::style::Modifier) -> u16 {
    modifier.bits()
}

pub(crate) fn underline_style_from_modifier(modifier: u16) -> u8 {
    ((modifier & UNDERLINE_STYLE_MASK) >> UNDERLINE_STYLE_SHIFT) as u8
}

pub(crate) fn modifier_with_underline_style(
    modifier: ratatui::style::Modifier,
    underline_style: u8,
) -> ratatui::style::Modifier {
    let bits = modifier.bits() | ((u16::from(underline_style) & 0x0F) << UNDERLINE_STYLE_SHIFT);
    ratatui::style::Modifier::from_bits_retain(bits)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::style::{Color, Modifier};
    // ---- FrameData ↔ ratatui Buffer conversion ----

    #[test]
    fn frame_data_roundtrip_through_ratatui_buffer() {
        let area = ratatui::layout::Rect::new(0, 0, 5, 3);
        let mut buffer = ratatui::buffer::Buffer::filled(area, ratatui::buffer::Cell::new(" "));

        // Write some styled content.
        buffer.cell_mut((0, 0)).unwrap().set_symbol("H");
        buffer.cell_mut((0, 0)).unwrap().fg = Color::Red;
        buffer.cell_mut((0, 0)).unwrap().modifier = Modifier::BOLD;

        buffer.cell_mut((1, 0)).unwrap().set_symbol("i");
        buffer.cell_mut((1, 0)).unwrap().fg = Color::Green;
        buffer.cell_mut((1, 0)).unwrap().modifier = Modifier::ITALIC;

        buffer.cell_mut((2, 0)).unwrap().set_symbol("!");
        buffer.cell_mut((2, 0)).unwrap().fg = Color::Rgb(255, 128, 0);
        buffer.cell_mut((2, 0)).unwrap().bg = Color::Indexed(220);

        let cursor = CursorState {
            x: 1,
            y: 0,
            visible: true,
            shape: 0,
        };
        let frame = FrameData::from_ratatui_buffer(&buffer, Some(cursor.clone()));

        // Verify frame dimensions.
        assert_eq!(frame.width, 5);
        assert_eq!(frame.height, 3);
        assert_eq!(frame.cells.len(), 15);
        assert_eq!(frame.cursor, Some(cursor));

        // Verify specific cells survived the conversion.
        assert_eq!(frame.cells[0].symbol, "H");
        assert_eq!(frame.cells[0].fg, color_to_u32(Color::Red));
        assert_eq!(frame.cells[0].modifier, Modifier::BOLD.bits());

        assert_eq!(frame.cells[1].symbol, "i");
        assert_eq!(frame.cells[1].fg, color_to_u32(Color::Green));
        assert_eq!(frame.cells[1].modifier, Modifier::ITALIC.bits());

        assert_eq!(frame.cells[2].symbol, "!");
        assert_eq!(frame.cells[2].fg, color_to_u32(Color::Rgb(255, 128, 0)));
        assert_eq!(frame.cells[2].bg, color_to_u32(Color::Indexed(220)));

        let with_links = FrameData::from_ratatui_buffer_with_hyperlinks(
            &buffer,
            None,
            &[((1, 0), "i".to_owned(), "https://example.com".to_owned())],
        );
        assert_eq!(with_links.cells[1].hyperlink, Some(0));
        assert_eq!(
            with_links.hyperlinks,
            vec!["https://example.com".to_owned()]
        );

        // Convert back to ratatui buffer and compare.
        let restored = frame.to_ratatui_buffer().expect("should reconstruct");
        assert_eq!(restored.area, area);
        assert_eq!(restored.cell((0, 0)).unwrap().symbol(), "H");
        assert_eq!(restored.cell((0, 0)).unwrap().fg, Color::Red);
        assert_eq!(restored.cell((0, 0)).unwrap().modifier, Modifier::BOLD);
        assert_eq!(restored.cell((1, 0)).unwrap().symbol(), "i");
        assert_eq!(restored.cell((2, 0)).unwrap().symbol(), "!");
        assert_eq!(restored.cell((2, 0)).unwrap().fg, Color::Rgb(255, 128, 0));
    }

    #[test]
    fn inline_cells_preserve_long_graphemes_and_only_link_matching_positions() {
        let symbol = format!("a{}", "\u{301}".repeat(32));
        let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 3, 2));
        buffer[(0, 0)].set_symbol(&symbol);
        buffer[(2, 1)].set_symbol("z");
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(
            &buffer,
            None,
            &[
                ((0, 0), symbol.clone(), "https://one".into()),
                ((1, 0), "covered".into(), "https://stale".into()),
                ((3, 0), " ".into(), "https://outside".into()),
                ((2, 1), "z".into(), "https://one".into()),
            ],
        );
        assert_eq!(frame.hyperlinks, ["https://one"]);
        assert_eq!(frame.cells[0].hyperlink, Some(0));
        assert_eq!(frame.cells[5].hyperlink, Some(0));
        assert!(frame.cells[1..5].iter().all(|c| c.hyperlink.is_none()));
        assert_eq!(frame.to_ratatui_buffer().unwrap()[(0, 0)].symbol(), symbol);
        buffer[(0, 0)].set_fg(Color::Red);
        buffer[(2, 1)].set_symbol("x");
        frame.apply_overlay(&buffer);
        assert_eq!(frame.cells[0].symbol, symbol);
        assert_eq!(frame.cells[0].hyperlink, Some(0));
        assert_eq!(frame.cells[5].hyperlink, None);
    }

    #[test]
    fn frame_data_roundtrip_preserves_skipped_cells() {
        use ratatui::buffer::{Buffer, CellDiffOption};

        let mut buffer = Buffer::empty(ratatui::layout::Rect::new(0, 0, 2, 1));
        buffer
            .cell_mut((0, 0))
            .unwrap()
            .set_diff_option(CellDiffOption::Skip);

        let frame = FrameData::from_ratatui_buffer(&buffer, None);
        assert!(frame.cells[0].skip);
        assert!(!frame.cells[1].skip);

        let restored = frame.to_ratatui_buffer().unwrap();
        assert_eq!(
            restored.cell((0, 0)).unwrap().diff_option,
            CellDiffOption::Skip
        );
        assert_eq!(
            restored.cell((1, 0)).unwrap().diff_option,
            CellDiffOption::None
        );
    }

    #[test]
    fn frame_data_rejects_mismatched_cell_count() {
        let frame = FrameData {
            cells: vec![
                CellData {
                    symbol: "X".into(),
                    fg: 0,
                    bg: 0,
                    modifier: 0,
                    skip: false,
                    hyperlink: None,
                };
                5
            ], // 5 cells but 3×2 = 6 expected
            width: 3,
            height: 2,
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        assert!(frame.to_ratatui_buffer().is_none());
    }
}
