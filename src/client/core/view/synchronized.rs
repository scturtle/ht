//! A bounded synchronized update holds only this pane's last committed visuals.
//! The parser, replies, input protocols and unrelated panes keep progressing.
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use super::*;

const TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Update {
    active: bool,
    until: Option<Instant>,
}
impl Update {
    pub fn observe(&mut self, active: bool) {
        if !active {
            self.until = None;
        } else if !self.active {
            self.until = Some(Instant::now() + TIMEOUT);
        }
        self.active = active;
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.until
    }
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|until| now >= until) {
            // The caller resets only the local parser's 2026 mode. Subsequent
            // DATA without another BEGIN cannot rearm this bounded wait.
            self.active = false;
            self.until = None;
            true
        } else {
            false
        }
    }
}

pub(super) struct RetainedPane {
    pub id: PaneId,
    pub channel: u32,
    pub pane: SurfacePane,
}

/// The adapter presents one pane at the surface origin. Hold its committed
/// frame across synchronized updates, including temporary crops and regrowth.
pub(super) struct FrozenPane {
    pub id: PaneId,
    pub channel: u32,
    pub revision: u64,
    pub scroll: Option<SurfaceScrollMetrics>,
    pub scroll_serial: u64,
    frame: Option<Arc<FrameData>>,
    placements: Vec<GraphicsPlacement>,
    assets: Vec<GraphicsAssetKey>,
}
impl FrozenPane {
    pub fn capture(
        id: PaneId,
        channel: u32,
        previous: Option<(&RetainedPane, &RetainedSurface)>,
        delivery: &crate::kitty_graphics::surface::DeliveryCache,
    ) -> Self {
        let mut frozen = Self {
            id,
            channel,
            revision: 0,
            scroll: None,
            scroll_serial: 0,
            frame: None,
            placements: Vec::new(),
            assets: Vec::new(),
        };
        let Some((retained, surface)) = previous else {
            return frozen;
        };
        let pane = &retained.pane;
        frozen.revision = pane.content_revision;
        frozen.scroll = pane.scroll;
        frozen.scroll_serial = pane.scroll_serial;
        frozen.frame = Some(Arc::clone(&surface.frame));
        let belongs = |key: &GraphicsAssetKey| key.source.pane_id == pane.pane_id;
        frozen.placements = surface
            .graphics
            .placements
            .iter()
            .filter(|p| belongs(&p.asset) && delivery.contains(&p.asset))
            .cloned()
            .collect();
        frozen.assets = surface
            .graphics
            .retained_assets
            .iter()
            .filter(|k| belongs(k))
            .cloned()
            .collect();
        frozen
    }

    pub fn frame(&self, area: Rect) -> Arc<FrameData> {
        if let Some(frame) = &self.frame {
            if (frame.width, frame.height) == (area.width, area.height) {
                return Arc::clone(frame);
            }
        }
        // Never consult live cells during a resize. A pane without an earlier
        // paint stays blank until the update ends or its timeout expires.
        let blank = CellData::from_ratatui_cell(&ratatui::buffer::Cell::EMPTY);
        let mut frame = FrameData {
            width: area.width,
            height: area.height,
            cells: vec![blank.clone(); area.area() as usize],
            cursor: None,
            hyperlinks: Vec::new(),
            graphics: Vec::new(),
        };
        if let Some(source) = &self.frame {
            let width = usize::from(source.width.min(area.width));
            for (row, old) in frame
                .cells
                .chunks_mut(usize::from(area.width))
                .zip(source.cells.chunks(usize::from(source.width)))
            {
                row[..width].clone_from_slice(&old[..width]);
                // Do not strand half a wide glyph against a narrowed border.
                if row[width - 1].symbol.width() > 1 {
                    row[width - 1].clone_from(&blank);
                }
            }
            frame.hyperlinks.clone_from(&source.hyperlinks);
            frame.cursor = source.cursor.clone().map(|mut c| {
                c.visible &= c.x < area.width && c.y < area.height;
                c
            });
        }
        Arc::new(frame)
    }

    pub fn placement_count(&self) -> usize {
        // Reserve the whole committed scene, including temporarily cropped
        // images. They must stay cached if the pane grows again before END.
        self.placements.len() + self.assets.len()
    }

    pub fn graphics(
        &self,
        area: Rect,
        scene: &mut GraphicsScene,
        delivery: &mut crate::kitty_graphics::surface::DeliveryCache,
    ) {
        for key in &self.assets {
            scene.retained_assets.push(key.clone());
            delivery.retain_committed(key);
        }
        for p in &self.placements {
            delivery.retain_committed(&p.asset);
            if p.x >= area.width || p.y >= area.height {
                // These keys belong to the bounded, already-visible committed
                // scene, not new offscreen uploads. Keep bytes on the client so
                // a resize back cannot require a now-deleted native image.
                scene.retained_assets.push(p.asset.clone());
                continue;
            }
            let mut clipped = p.clone();
            clipped.cols = p.cols.min(u32::from(area.width - p.x));
            clipped.rows = p.rows.min(u32::from(area.height - p.y));
            clipped.source_width = ((u64::from(p.source_width) * u64::from(clipped.cols))
                / u64::from(p.cols.max(1)))
            .max(1) as u32;
            clipped.source_height = ((u64::from(p.source_height) * u64::from(clipped.rows))
                / u64::from(p.rows.max(1)))
            .max(1) as u32;
            clipped.x += area.x;
            clipped.y += area.y;
            delivery.retain_committed(&clipped.asset);
            scene.placements.push(clipped);
        }
    }
}
