//! A host-owned jump using the very same outline and heading IDs as Reader.
use super::{
    App, Mode, Target,
    split_scroll::{Waypoint, scroll_max},
    view::Viewport,
};
use jade_markdown::{
    HeadingId, ReaderDocument, ViewportAnchor,
    editor::VisualDocument,
    platform::windows::editor_toolbar::{MenuItem, popup_menu},
};
use std::{num::NonZeroIsize, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OutlineKey {
    document: u64,
    revision: u64,
}

pub(super) struct OutlineSnapshot {
    key: OutlineKey,
    projection: Arc<VisualDocument>,
}

#[derive(Clone, Copy)]
pub(super) struct HeadingJump {
    key: OutlineKey,
    source: Option<usize>,
    rich: ViewportAnchor,
}

impl App {
    fn outline_key(&self) -> OutlineKey {
        OutlineKey {
            document: self.document_serial,
            revision: self.editor.revision(),
        }
    }

    /// Source-only builds a parser snapshot on demand, never a rich layout.
    pub(super) fn outline_snapshot(&mut self) -> (OutlineKey, Arc<ReaderDocument>) {
        let key = self.outline_key();
        let projection = self.ensure_visual_projection();
        (key, projection.reader().clone())
    }

    pub(super) fn ensure_visual_projection(&mut self) -> Arc<VisualDocument> {
        let key = self.outline_key();
        if let Some(snapshot) = self.outline.as_ref().filter(|snapshot| snapshot.key == key) {
            return snapshot.projection.clone();
        }
        let projection = self
            .page
            .as_ref()
            .filter(|page| page.projection.revision() == key.revision)
            .map(|page| page.projection.clone())
            .unwrap_or_else(|| Arc::new(self.presentation.visual_document(&self.editor)));
        self.outline = Some(OutlineSnapshot {
            key,
            projection: projection.clone(),
        });
        projection
    }

    fn outline_source(&self, document: &ReaderDocument, id: HeadingId) -> Option<usize> {
        let entry = document.heading(id)?;
        let relative = entry.source_range?.start;
        let at = self.editor.editable_start().checked_add(relative)?;
        self.editor.source().is_char_boundary(at).then_some(at)
    }

    pub(super) fn outline_line(&self, document: &ReaderDocument, id: HeadingId) -> Option<usize> {
        let at = self.outline_source(document, id)?;
        let source = self
            .source_page
            .as_ref()
            .filter(|page| page.projection.revision() == self.editor.revision())?;
        Some(source.projection.position_at(at)?.block + 1)
    }

    pub(super) fn request_heading(&mut self, key: OutlineKey, id: HeadingId) -> bool {
        if key != self.outline_key() {
            return false;
        }
        let Some(snapshot) = self.outline.as_ref().filter(|snapshot| snapshot.key == key) else {
            return false;
        };
        let Ok(outline) = snapshot.projection.editor_outline(&self.editor) else {
            return false;
        };
        let Ok(anchor) = outline.anchor(&self.editor, id) else {
            return false;
        };
        let source = anchor.source_range.map(|range| range.start.get());
        if self.mode == Mode::Source && source.is_none() {
            return false;
        }
        self.outline_jump = Some(HeadingJump {
            key,
            source,
            rich: anchor.rendered,
        });
        self.reveal = None;
        self.scroll_to_end = None;
        self.scroll_sync = None;
        self.redraw();
        true
    }

    pub(super) fn apply_outline_jump(&mut self, viewport: Viewport) {
        let Some(jump) = self.outline_jump else {
            return;
        };
        if jump.key != self.outline_key() {
            self.outline_jump = None;
            return;
        }
        let source = jump.source.and_then(|at| {
            self.resolve_scroll_waypoint(
                viewport,
                Target::Source,
                Waypoint::Byte { at, inset: None },
            )
        });
        let rich = self.page.as_ref().and_then(|page| {
            let layout = page.layout()?;
            let y = (layout.measured_viewport_offset(jump.rich)? - 12.).max(0.);
            let max = scroll_max(layout, viewport.area.height());
            (page.ready() || y <= max).then_some(y.min(max))
        });
        if (self.mode.has_source() && jump.source.is_some() && source.is_none())
            || (self.mode.has_rich() && rich.is_none())
        {
            return; // measure the target normally; don't estimate across unmeasured content
        }
        if let Some(y) = source {
            self.source_scroll = y;
        }
        if let Some(y) = rich {
            self.rich_scroll = y;
        }
        self.outline_jump = None;
    }

    pub(super) fn show_outline(&mut self) {
        if self.preedit.is_some() {
            return;
        }
        let Some(viewport) = self.viewport() else {
            return;
        };
        let (key, document) = self.outline_snapshot();
        let headings: Vec<_> = document
            .outline()
            .map(|entry| {
                let label: String = entry
                    .text
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(100)
                    .collect();
                let indent = "  ".repeat(usize::from(entry.level.saturating_sub(1)));
                let line = self
                    .outline_line(&document, entry.id)
                    .map_or_else(String::new, |line| format!("\t第 {line} 行"));
                let can_jump = self.mode != Mode::Source || entry.source_range.is_some();
                (entry.id, format!("{indent}{label}{line}"), can_jump)
            })
            .collect();
        if headings.is_empty() {
            self.notice = "文档没有标题。".into();
            self.redraw();
            return;
        }
        let menu: Vec<_> = headings
            .iter()
            .map(|(_, label, enabled)| MenuItem {
                label,
                enabled: *enabled,
            })
            .collect();
        let anchor = self.outline_popup_anchor(viewport);
        let position = [
            (anchor[0] * viewport.scale).round() as i32,
            (anchor[1] * viewport.scale).round() as i32,
        ];
        let Some(hwnd) = NonZeroIsize::new(self.hwnd) else {
            return;
        };
        self.clear_caret();
        // The native menu supplies keyboard navigation and localized item names.
        match unsafe { popup_menu(hwnd, position, &menu, None) } {
            Ok(Some(index)) => {
                self.request_heading(key, headings[index].0);
            }
            Ok(None) => {}
            Err(error) => self.notice = error.to_string(),
        }
        self.redraw();
    }

    fn outline_popup_anchor(&self, viewport: Viewport) -> [f32; 2] {
        #[cfg(feature = "editor-toolbar")]
        if let Some(item) = self
            .configured_toolbar(viewport.width)
            .items
            .iter()
            .find(|item| item.id == super::view::builtin(super::view::Button::Outline))
        {
            return [item.bounds.left, item.bounds.bottom + 3.];
        }
        [viewport.area.left + 12., viewport.area.top + 2.]
    }
}
