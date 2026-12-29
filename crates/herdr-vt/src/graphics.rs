//! Read the native image store without materializing pixels for retained placements.
use super::{ActiveScreen, Error, Terminal};
use qwertty_term_vt::{
    apc,
    kitty::{self, TerminalGeometry, command::Format, image::Limits, render::PlacementKind},
    point::Tag,
};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::Arc,
};

pub const KITTY_UNICODE_PLACEHOLDER: u32 = kitty::unicode::PLACEHOLDER;
const KITTY_IMAGE_STORAGE_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const APC_MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum KittyImageFormat {
    Rgb,
    Rgba,
    Png,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KittyImagePlacement {
    pub image_id: u32,
    pub placement_id: u32,
    pub z: i32,
    pub x_offset: u32,
    pub y_offset: u32,
    pub image_width: u32,
    pub image_height: u32,
    pub format: KittyImageFormat,
    pub data_len: usize,
    pub data_fingerprint: u64,
    pub data: Option<Arc<Vec<u8>>>,
    pub render: KittyPlacementRenderInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KittyImageDescriptor {
    pub image_id: u32,
    pub placement_id: u32,
    pub image_width: u32,
    pub image_height: u32,
    pub format: KittyImageFormat,
    pub data_len: usize,
    pub data_fingerprint: u64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct KittyImageFingerprintEntry {
    pub(super) generation: u64,
    fingerprint: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KittyPlacementRenderInfo {
    /// Neither c nor r was requested: the cell grid only bounds the pixels.
    pub native_size: bool,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub grid_cols: u32,
    pub grid_rows: u32,
    pub viewport_col: i32,
    pub viewport_row: i32,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
}

#[cfg(test)]
thread_local! {
    pub(super) static PNG_DECODE_CALLS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};
}

fn decode_png(data: &[u8]) -> Result<kitty::image::DecodedPng, kitty::image::Error> {
    #[cfg(test)]
    PNG_DECODE_CALLS.with(|count| count.set(count.get() + 1));
    kitty::image::decode_png(data)
}

impl<R> super::TerminalState<R> {
    fn configure_images(&mut self, limits: Limits, decoder: kitty::image::PngDecoder) {
        let engine = self.engine_mut();
        engine.set_kitty_graphics_size_limit(KITTY_IMAGE_STORAGE_LIMIT_BYTES);
        engine.set_kitty_graphics_loading_limits(limits);
        for key in [ActiveScreen::Primary, ActiveScreen::Alternate] {
            if let Some(screen) = engine.screens.get_mut(key) {
                screen.kitty_images.png_decoder = Some(decoder);
            }
        }
    }
}

impl super::CoreTerminal {
    pub(super) fn enable_direct_graphics(&mut self) {
        self.configure_images(Limits::DIRECT, |bytes| {
            kitty::image::decode_png_limited(bytes, KITTY_IMAGE_STORAGE_LIMIT_BYTES)
        });
    }
}

impl Terminal {
    pub fn enable_kitty_graphics(&mut self) {
        self.configure_images(Limits::all_with_temp_dir(std::env::temp_dir()), decode_png);
        self.stream
            .0
            .set_apc_max_bytes(apc::Protocol::Kitty, Some(APC_MAX_BYTES));
    }

    #[cfg(test)]
    pub(super) fn kitty_graphics_generation(&self) -> u64 {
        self.engine().screen().kitty_images.generation
    }
    #[cfg(test)]
    pub(super) fn kitty_graphics_may_have_placements(&self) -> bool {
        let generation = self.kitty_graphics_generation();
        generation != 0 && self.role.kitty_empty_generation.get() != Some(generation)
    }

    /// Current fingerprint of each stored image, placed or not, when it is known
    /// without hashing pixels. `None` means deleted or replaced since last seen.
    pub fn kitty_image_fingerprints(&self, image_ids: &[u32]) -> Vec<Option<u64>> {
        let storage = &self.engine().screen().kitty_images;
        let cache = self.role.kitty_fingerprints.borrow();
        image_ids
            .iter()
            .map(|id| {
                let image = storage.image_by_id(*id)?;
                cache
                    .get(id)
                    .filter(|entry| entry.generation == image.generation)
                    .map(|entry| entry.fingerprint)
            })
            .collect()
    }
    #[cfg(test)]
    pub(super) fn kitty_image_placements(&self) -> Result<Vec<KittyImagePlacement>, Error> {
        self.kitty_image_placements_with_data_filter(|_| true)
    }

    pub fn kitty_image_placements_with_data_filter<F>(
        &self,
        mut needs_data: F,
    ) -> Result<Vec<KittyImagePlacement>, Error>
    where
        F: FnMut(KittyImageDescriptor) -> bool,
    {
        let engine = self.engine();
        let screen = engine.screen();
        let storage = &screen.kitty_images;
        if self.role.kitty_empty_generation.get() == Some(storage.generation) {
            return Ok(Vec::new());
        }
        self.role
            .kitty_fingerprints
            .borrow_mut()
            .retain(|id, _| storage.images.contains_key(id));
        if storage.placements.is_empty() {
            self.role
                .kitty_empty_generation
                .set(Some(storage.generation));
            return Ok(Vec::new());
        }

        let offset = if screen.viewport_is_bottom() {
            0
        } else {
            let pages = screen.pages();
            let top = pages
                .point_from_pin(Tag::Screen, pages.get_top_left(Tag::Viewport))
                .ok_or(Error("missing viewport"))?;
            self.scrollback_rows().saturating_sub(top.coord.y as usize)
        };
        // A fresh pane can receive images before the first pixel resize.
        let geometry = TerminalGeometry::new(
            engine.cols(),
            engine.rows(),
            engine.width_px.max(engine.cols().into()),
            engine.height_px.max(engine.rows().into()),
        );
        let resolved = kitty::resolve_placements(storage, screen.pages(), &geometry, offset);
        let mut placements = Vec::with_capacity(resolved.len());
        for p in resolved {
            let Some(image) = storage.image_by_id(p.image_id) else {
                continue;
            };
            let Some((format, bytes)) = image.delivery_data() else {
                continue;
            };
            let format = match format {
                Format::Png => KittyImageFormat::Png,
                Format::Rgb => KittyImageFormat::Rgb,
                Format::Rgba => KittyImageFormat::Rgba,
                _ => return Err(Error("unsupported Kitty pixel format")),
            };
            let placement_id = placement_id(&p);
            let data_fingerprint = {
                let mut cache = self.role.kitty_fingerprints.borrow_mut();
                let entry = cache
                    .entry(p.image_id)
                    .or_insert(KittyImageFingerprintEntry {
                        generation: 0,
                        fingerprint: 0,
                    });
                if entry.generation != image.generation {
                    entry.fingerprint =
                        kitty_image_fingerprint(bytes, image.width, image.height, format);
                    entry.generation = image.generation;
                }
                entry.fingerprint
            };
            let descriptor = KittyImageDescriptor {
                image_id: p.image_id,
                placement_id,
                image_width: image.width,
                image_height: image.height,
                format,
                data_len: bytes.len(),
                data_fingerprint,
            };
            placements.push(KittyImagePlacement {
                image_id: p.image_id,
                placement_id,
                z: p.z,
                x_offset: p.cell_offset_x,
                y_offset: p.cell_offset_y,
                image_width: image.width,
                image_height: image.height,
                format,
                data_len: bytes.len(),
                data_fingerprint,
                data: needs_data(descriptor).then(|| Arc::clone(bytes)),
                render: KittyPlacementRenderInfo {
                    native_size: p.native_size,
                    pixel_width: p.dest_width,
                    pixel_height: p.dest_height,
                    grid_cols: p.cols,
                    grid_rows: p.rows,
                    viewport_col: p.grid_col,
                    viewport_row: p.grid_row,
                    source_x: p.source_x,
                    source_y: p.source_y,
                    source_width: p.source_width,
                    source_height: p.source_height,
                },
            });
        }
        placements.sort_by_key(|p| p.z);
        Ok(placements)
    }
}

// Implicit IDs are reported as zero, and each virtual run needs an identity
// distinct from the other runs sharing its parent image.
fn placement_id(p: &kitty::RenderImagePlacement) -> u32 {
    if p.placement_id != 0 && p.kind != PlacementKind::Virtual {
        return p.placement_id;
    }
    let mut hash = DefaultHasher::new();
    (
        p.image_id,
        p.placement_id,
        p.grid_col,
        p.grid_row,
        p.cols,
        p.rows,
        p.source_x,
        p.source_y,
    )
        .hash(&mut hash);
    1 + (hash.finish() as u32 % 900_000)
}
// Hashes the full payload. Callers cache the result per image id and only
// recompute it when the image generation changes.
pub(super) fn kitty_image_fingerprint(
    data: &[u8],
    image_width: u32,
    image_height: u32,
    format: KittyImageFormat,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    data.len().hash(&mut hasher);
    image_width.hash(&mut hasher);
    image_height.hash(&mut hasher);
    format.hash(&mut hasher);
    data.hash(&mut hasher);
    hasher.finish()
}
