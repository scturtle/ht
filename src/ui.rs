//! Pure client-side drawing and geometry.
mod colors;
mod palette;
pub(crate) use colors::palette_from_config;
pub(crate) use palette::Palette;
pub(crate) mod dialog;
mod panes;
mod scrollbar;
mod status;
mod text;
pub(crate) mod widgets;
pub(crate) use panes::render_selection_highlight;
pub(crate) use scrollbar::{
    render_scrollbar_buffer, scrollbar_offset_from_drag_row, scrollbar_offset_from_row,
    scrollbar_thumb, scrollbar_thumb_grab_offset,
};
pub(crate) use status::{render_config_diagnostic_buffer, toast_rect};
pub(crate) use text::truncate_end;
pub(crate) use widgets::panel_contrast_fg;
