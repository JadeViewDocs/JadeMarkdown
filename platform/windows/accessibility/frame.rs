//! Project only the real committed document view and the host's actual Copy control.
use super::{measured_text::WindowsText, State, TreeUpdate};
use accesskit::Rect;
use crate::{skia::Font, AccessibilityId, AccessibilityRole, Layout, ReaderDocument, TextPosition, Theme};
use std::ops::Range;

/// Map logical layout coordinates to physical pixels in the HWND's client area.
/// AccessKit adds the current screen position when a system client queries a node.
#[derive(Clone, Copy, PartialEq)]
pub struct Projection {
    pub offset: [f32; 2],
    pub origin: [f32; 2],
    pub extent: [f32; 2],
    pub factor: f32,
    pub scroll_max: f32,
}

impl Projection {
    fn visible_y(self) -> Range<f32> {
        self.offset[1]..self.offset[1] + self.extent[1]
    }

    pub(super) fn viewport(self) -> Rect {
        let [x, y] = self.origin.map(f64::from);
        Rect::new(
            x,
            y,
            x + f64::from(self.extent[0]) * f64::from(self.factor),
            y + f64::from(self.extent[1]) * f64::from(self.factor),
        )
    }

    pub(super) fn bounds(self, b: [f32; 4]) -> Option<Rect> {
        let viewport = self.viewport();
        let x = |v: f32| f64::from((v - self.offset[0]) * self.factor + self.origin[0]);
        let y = |v: f32| f64::from((v - self.offset[1]) * self.factor + self.origin[1]);
        let (x0, y0) = (x(b[0]).max(viewport.x0), y(b[1]).max(viewport.y0));
        let (x1, y1) = (x(b[2]).min(viewport.x1), y(b[3]).min(viewport.y1));
        (b.iter().all(|v| v.is_finite()) && x0 < x1 && y0 < y1)
            .then(|| Rect::new(x0, y0, x1, y1))
    }
}

/// View data borrowed from the render owner after a successful presentation.
pub struct PresentedView<'a> {
    pub layout: &'a Layout,
    pub document: &'a ReaderDocument,
    pub theme: &'a Theme,
    pub first_block: usize,
    pub projection: Projection,
    /// Actual font used to draw the toolbar. None means the host has no Copy control.
    pub copy_font: Option<&'a Font>,
}

impl PresentedView<'_> {
    fn copy_bounds(&self, id: AccessibilityId) -> Option<[f32; 4]> {
        let b = self.layout.accessibility_code_copy_bounds(
            id,
            self.first_block,
            self.projection.visible_y(),
            self.theme,
            self.copy_font?,
        )?;
        self.projection.bounds(b)?;
        Some(b)
    }

    /// Check an explicit Copy request again against the latest accepted view.
    pub fn can_copy(&self, id: AccessibilityId) -> bool {
        self.copy_bounds(id).is_some()
    }
}

/// Only an accepted viewport, document/format change or real selection change
/// invalidates the projection. Hover, unrelated repaint and file index progress
/// that does not change the viewport do not publish duplicate snapshots.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct FrameStamp {
    pub document_revision: u64,
    layout_revision: u64,
    layout: usize,
    size: [f32; 2],
    first: usize,
    projection: Projection,
    selection: Option<(TextPosition, TextPosition)>,
}

impl State {
    /// Build a native update after successful presentation. Before the first
    /// system discovery request this returns without accessing any document text.
    pub fn present(
        &mut self,
        view: PresentedView<'_>,
        document_revision: u64,
        layout_revision: u64,
        title: &str,
        selection: Option<(TextPosition, TextPosition)>,
    ) -> Option<TreeUpdate> {
        if !self.active {
            return None;
        }
        let stamp = FrameStamp {
            document_revision,
            layout_revision,
            layout: view.layout as *const _ as usize,
            size: view.layout.size(),
            first: view.first_block,
            projection: view.projection,
            selection,
        };
        if self.stamp == Some(stamp) {
            return None;
        }
        self.stamp = Some(stamp);

        let projection = view.projection;
        let mut items = view.layout.accessibility_window(view.document, view.first_block, projection.visible_y());
        items.retain_mut(|item| {
            if item.role != AccessibilityRole::CodeCopy {
                return true;
            }
            item.bounds = view.copy_bounds(item.id);
            item.bounds.is_some()
        });
        let [x, y] = projection.offset;
        let [width, height] = projection.extent;
        let runs = view.layout.accessibility_text_geometry(
            view.document, view.first_block, &items, [x, y, x + width, y + height],
        );
        self.project_snapshot(
            document_revision, title, projection, items,
            WindowsText { runs, selection, selectable: view.theme.selection.enabled },
            view.document,
        )
    }
}
