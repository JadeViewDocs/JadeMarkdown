//! Project only the real committed document view and the host's actual Copy control.
use super::{measured_text::WindowsText, State, TreeUpdate};
use accesskit::Rect;
use crate::{skia::Font, AccessibilityId, AccessibilityRole, Layout, ReaderDocument, TextPosition, Theme};
use std::{collections::HashSet, ops::Range};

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

// One additional viewport and a small admission cap are enough to cross
// a page boundary without projecting the whole document. The shared text
// geometry scan still enforces its total cluster/run budget.
const FOLLOWING_NODES: usize = 48;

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

    pub(super) fn text_bounds(self, b: [f32; 4]) -> Option<Rect> {
        let x = |v: f32| f64::from((v - self.offset[0]) * self.factor + self.origin[0]);
        let y = |v: f32| f64::from((v - self.offset[1]) * self.factor + self.origin[1]);
        let (x0, y0, x1, y1) = (x(b[0]), y(b[1]), x(b[2]), y(b[3]));
        ([x0, y0, x1, y1].into_iter().all(f64::is_finite) && x0 < x1 && y0 < y1)
            .then(|| Rect::new(x0, y0, x1, y1))
    }

    pub(super) fn bounds(self, b: [f32; 4]) -> Option<Rect> {
        let view = self.viewport();
        let raw = self.text_bounds(b)?;
        let (x0, y0) = (raw.x0.max(view.x0), raw.y0.max(view.y0));
        let (x1, y1) = (raw.x1.min(view.x1), raw.y1.min(view.y1));
        (x0 < x1 && y0 < y1).then(|| Rect::new(x0, y0, x1, y1))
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
        let bottom = y + height;
        let limit = if view.first_block == 0 && projection.scroll_max > 0.0 {
            (bottom + height).min(view.layout.content_bottom())
        } else {
            bottom
        };
        if limit > bottom {
            let mut ids: HashSet<_> = items.iter().map(|item| item.id).collect();
            let following = view.layout.accessibility_window(
                view.document, view.first_block, bottom..limit,
            );
            items.extend(following.into_iter().filter(|item| {
                // Toolbars are never invented outside the physical viewport;
                // only source text is admitted to the continuation.
                matches!(item.role, AccessibilityRole::Paragraph | AccessibilityRole::Heading { .. }
                    | AccessibilityRole::ListItem { .. } | AccessibilityRole::Task { .. }
                    | AccessibilityRole::BlockQuote { .. } | AccessibilityRole::CodeBlock
                    | AccessibilityRole::Table { .. } | AccessibilityRole::TableCell { .. })
                    && ids.insert(item.id)
            }).take(FOLLOWING_NODES));
            items.sort_unstable_by_key(|item| view.document.accessibility_order(item.id));
        }
        let runs = view.layout.accessibility_text_geometry(
            view.document, view.first_block, &items, [x, y, x + width, limit.max(bottom)],
        );
        let update = self.project_snapshot(
            document_revision, title, projection, items,
            WindowsText { runs, selection, selectable: view.theme.selection.enabled },
            view.document,
        );
        // A temporary slice may have local, not document, scroll coordinates.
        // Do not turn a native reveal into a jump to an unrelated document offset.
        self.text_scroll = (view.first_block == 0
            && projection.scroll_max.is_finite() && projection.scroll_max > 0.0)
            .then_some(projection);
        update
    }
}
