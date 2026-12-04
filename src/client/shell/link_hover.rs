use super::*;
use crate::protocol::{PaneSurfacePane, SurfaceRect};
use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

/// Only web URLs are eligible for host opening; paths and other schemes stay local.
pub(in crate::client) fn safe_web_url(url: &str) -> Option<&str> {
    (url.starts_with("http://") || url.starts_with("https://")).then_some(url)
}

struct LinkHoverTarget {
    pane_id: String,
    inner_rect: Rect,
    source_rect: SurfaceRect,
    content_revision: u64,
    offset_from_bottom: Option<u64>,
}

impl LinkHoverTarget {
    fn matches_pane(&self, pane: &PaneSurfacePane) -> bool {
        self.pane_id == pane.pane_id
            && self.source_rect == pane.inner_rect
            && self.content_revision == pane.content_revision
            && self.offset_from_bottom == pane.scroll.map(|scroll| scroll.offset_from_bottom)
    }

    fn matches_hit(&self, hit: &PaneHit) -> bool {
        self.pane_id == hit.pane_id && self.inner_rect == hit.inner_rect
    }
}

/// Inclusive display-cell columns on one viewport row.
pub(super) struct LinkRegion {
    pub(super) row: u16,
    pub(super) start_col: u16,
    pub(super) end_col: u16,
}

impl LinkRegion {
    fn contains(&self, col: u16, row: u16) -> bool {
        self.row == row && (self.start_col..=self.end_col).contains(&col)
    }
}

pub(super) struct LinkHover {
    target: LinkHoverTarget,
    pub(super) regions: Vec<LinkRegion>,
}

impl ClientShellState {
    pub(super) fn clear_link_hover(&mut self) -> bool {
        self.link_hover.take().is_some()
    }

    fn link_surface(&self) -> Option<&PaneSurfaceFrame> {
        if self.mode != ClientShellMode::Terminal
            || self.overlay.is_some()
            || self.outer_focused == Some(false)
            || self.chrome_drag.is_some()
            || self.pane_mouse_gesture.is_some()
            || !self.endpoint_is_online()
        {
            return None;
        }
        let surface = self.pane_surface.as_ref()?;
        let snapshot = self.endpoint.snapshot.as_ref()?;
        (surface.boot_id == snapshot.boot_id && surface.projection_revision == snapshot.revision)
            .then_some(surface)
    }

    fn link_pane_at(&self, mouse: MouseEvent) -> Option<(&FrameData, &PaneHit, &PaneSurfacePane)> {
        let surface = self.link_surface()?;
        let point = (mouse.column, mouse.row);
        if contains(self.hits.notification_toast, point) {
            return None;
        }
        let hit = self
            .hits
            .panes
            .iter()
            .find(|hit| contains(hit.inner_rect, point))?;
        let pane = surface
            .panes
            .iter()
            .find(|pane| pane.pane_id == hit.pane_id && pane.content_revision.is_multiple_of(2))?;
        Some((&surface.frame, hit, pane))
    }

    fn link_hover_target_current(&self, target: &LinkHoverTarget) -> bool {
        self.link_surface()
            .is_some_and(|surface| surface.panes.iter().any(|pane| target.matches_pane(pane)))
            && self.hits.panes.iter().any(|hit| target.matches_hit(hit))
    }

    pub(super) fn invalidate_link_hover(&mut self) {
        if self
            .link_hover
            .as_ref()
            .is_some_and(|hover| !self.link_hover_target_current(&hover.target))
        {
            self.clear_link_hover();
        }
    }

    /// Take ownership of a click only if the current surface has a safe OSC 8
    /// destination at that cell. Otherwise the original gesture is untouched.
    pub(super) fn open_surface_link(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some((frame, hit, pane)) = self.link_pane_at(mouse) else {
            return false;
        };
        let col = mouse.column - hit.inner_rect.x;
        let row = mouse.row - hit.inner_rect.y;
        let Some(uri) =
            web_link_at(frame, pane.inner_rect, col, row).map(|(_, uri)| uri.to_owned())
        else {
            return false;
        };
        self.last_pane_click = None;
        self.url_click_consumes_until_up = true;
        outcome.actions.push(ClientShellAction::OpenSafeWebUrl(uri));
        true
    }

    pub(super) fn update_link_hover(&mut self, mouse: MouseEvent, outcome: &mut ClientShellInput) {
        if mouse.kind != MouseEventKind::Moved || !mouse.modifiers.contains(KeyModifiers::CONTROL) {
            outcome.repaint |= self.clear_link_hover();
            return;
        }
        let Some((frame, hit, pane)) = self.link_pane_at(mouse) else {
            outcome.repaint |= self.clear_link_hover();
            return;
        };
        let col = mouse.column - hit.inner_rect.x;
        let row = mouse.row - hit.inner_rect.y;
        if self.link_hover.as_ref().is_some_and(|hover| {
            hover.target.matches_hit(hit)
                && hover.target.matches_pane(pane)
                && hover.regions.iter().any(|region| region.contains(col, row))
        }) {
            return;
        }
        let next = web_link_at(frame, pane.inner_rect, col, row)
            .and_then(|(id, _)| link_regions(frame, pane.inner_rect, id, col, row))
            .map(|regions| LinkHover {
                target: LinkHoverTarget {
                    pane_id: hit.pane_id.clone(),
                    inner_rect: hit.inner_rect,
                    source_rect: pane.inner_rect,
                    content_revision: pane.content_revision,
                    offset_from_bottom: pane.scroll.map(|scroll| scroll.offset_from_bottom),
                },
                regions,
            });
        outcome.repaint |= self.link_hover.is_some() || next.is_some();
        self.link_hover = next;
    }

    #[cfg(test)]
    pub(super) fn link_hover_blocks_patch(
        &self,
        patch: &crate::protocol::PaneSurfacePatch,
    ) -> bool {
        self.link_hover.as_ref().is_some_and(|hover| {
            !hover.regions.is_empty()
                && patch
                    .panes
                    .iter()
                    .any(|pane| pane.pane_id == hover.target.pane_id)
        })
    }

    pub(super) fn render_link_hover(
        &self,
        frame: &mut FrameData,
        occlusion: &mut crate::kitty_graphics::surface::Occlusion,
    ) {
        let Some(hover) = self
            .link_hover
            .as_ref()
            .filter(|hover| self.link_hover_target_current(&hover.target))
        else {
            return;
        };
        let rect = hover.target.inner_rect;
        for region in &hover.regions {
            let row = rect.y.saturating_add(region.row);
            if row >= frame.height {
                continue;
            }
            occlusion.cover(
                Rect::new(
                    rect.x.saturating_add(region.start_col),
                    row,
                    region
                        .end_col
                        .saturating_sub(region.start_col)
                        .saturating_add(1),
                    1,
                )
                .intersection(Rect::new(0, 0, frame.width, frame.height)),
            );
            for col in region.start_col..=region.end_col {
                let col = rect.x.saturating_add(col);
                if col >= frame.width {
                    continue;
                }
                if let Some(cell) = frame
                    .cells
                    .get_mut(usize::from(row) * usize::from(frame.width) + usize::from(col))
                {
                    cell.modifier |= Modifier::UNDERLINED.bits();
                }
            }
        }
    }
}

fn hyperlink_at(frame: &FrameData, rect: SurfaceRect, col: u16, row: u16) -> Option<u32> {
    let cell = |col, row| {
        if col >= rect.width || row >= rect.height {
            return None;
        }
        let x = usize::from(rect.x) + usize::from(col);
        let y = usize::from(rect.y) + usize::from(row);
        if x >= usize::from(frame.width) || y >= usize::from(frame.height) {
            return None;
        }
        frame.cells.get(y * usize::from(frame.width) + x)
    };
    let current = cell(col, row)?;
    current.hyperlink.or_else(|| {
        // Wide-cell spacers may not carry their own OSC 8 metadata.
        if col == 0 || !current.symbol.trim().is_empty() {
            return None;
        }
        let previous = cell(col - 1, row)?;
        (previous.symbol.width() == 2)
            .then_some(previous.hyperlink)
            .flatten()
    })
}

fn web_link_at(frame: &FrameData, rect: SurfaceRect, col: u16, row: u16) -> Option<(u32, &str)> {
    let id = hyperlink_at(frame, rect, col, row)?;
    Some((id, safe_web_url(frame.hyperlinks.get(id as usize)?)?))
}

fn link_regions(
    frame: &FrameData,
    rect: SurfaceRect,
    id: u32,
    col: u16,
    row: u16,
) -> Option<Vec<LinkRegion>> {
    let width = usize::from(rect.width);
    let clicked = usize::from(row) * width + usize::from(col);
    let mut start = clicked;
    let mut end = clicked;
    let matches = |index: usize| {
        hyperlink_at(frame, rect, (index % width) as u16, (index / width) as u16) == Some(id)
    };
    // IDs are destinations, not runs. Group adjacent cells across rows but
    // cap the scan so pointer motion cannot walk an unbounded linked viewport.
    let mut remaining = 8191usize;
    while start > 0 && matches(start - 1) {
        remaining = remaining.checked_sub(1)?;
        start -= 1;
    }
    while end + 1 < width * usize::from(rect.height) && matches(end + 1) {
        remaining = remaining.checked_sub(1)?;
        end += 1;
    }
    Some(
        (start / width..=end / width)
            .map(|row| LinkRegion {
                row: row as u16,
                start_col: if row == start / width {
                    (start % width) as u16
                } else {
                    0
                },
                end_col: if row == end / width {
                    (end % width) as u16
                } else {
                    rect.width - 1
                },
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::safe_web_url;

    #[test]
    fn host_opening_keeps_the_existing_http_scheme_allowlist() {
        for url in ["https://example.com/a?q=1", "http://localhost:8080/"] {
            assert_eq!(safe_web_url(url), Some(url));
        }
        for other in [
            "/tmp/file",
            "file:///tmp/file",
            "javascript:alert(1)",
            "ftp://example.com",
            "HTTPS://example.com",
            "",
        ] {
            assert_eq!(safe_web_url(other), None);
        }
    }
}
