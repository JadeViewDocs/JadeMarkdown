//! Window event routing; both panes correspond through their shared Markdown byte offsets.
use super::{
    App, Mode, Target,
    view::{Page, Viewport},
};
use jade_markdown::{
    Layout,
    editor::{
        EditorScrollbar, ScrollAnchor, ScrollSpan, SourceDocument, VisualDocument, VisualPosition,
        synchronized_edge,
    },
};
use std::{ops::Range, sync::Arc};

const GUIDE: f32 = 12.;

#[derive(Clone, Copy, Debug)]
pub(super) enum Waypoint {
    Top,
    Bottom,
    Byte { at: usize, inset: Option<f32> },
}

#[derive(Clone, Copy)]
pub(super) enum ScrollSync {
    Lead(Target),
    Reflow { revision: u64, point: Waypoint },
}

#[derive(Clone, Copy)]
pub(super) struct ScrollDrag {
    pub(super) pane: Target,
    pub(super) bar: EditorScrollbar,
    pub(super) grab: f32,
}

pub(super) fn scroll_max(layout: &Layout, height: f32) -> f32 {
    (layout.content_bottom() + 32. - height).max(0.)
}

fn local_span(raw: Range<usize>, y: Range<f32>) -> Option<ScrollSpan> {
    ScrollSpan::new(
        ScrollAnchor {
            source: raw.start,
            y: y.start,
        },
        ScrollAnchor {
            source: raw.end,
            y: y.end,
        },
    )
}

fn within(row: Range<f32>, inset: Option<f32>) -> f32 {
    row.start
        + inset
            .unwrap_or_default()
            .clamp(0., (row.end - row.start - 0.5).max(0.))
}

fn point_in_source(page: &Page<SourceDocument>, y: f32, text: &str) -> Option<Waypoint> {
    let layout = page.layout()?;
    let anchor = layout.viewport_anchor(y)?;
    let block = anchor.block();
    if let Some((utf16, inset)) = anchor.editor_line() {
        if let Some(at) = page
            .projection
            .source_at(VisualPosition { block, utf16 }, false)
        {
            return Some(Waypoint::Byte {
                at,
                inset: Some(inset),
            });
        }
    }
    let raw = page.projection.line_range(block)?;
    let bounds = layout.block_bounds(block)?;
    let at = local_span(raw, bounds.clone())?
        .source_at_y_with_text(y.clamp(bounds.start, bounds.end), text)?;
    Some(Waypoint::Byte { at, inset: None })
}

fn point_in_rich(page: &Page<Arc<VisualDocument>>, y: f32, text: &str) -> Option<Waypoint> {
    let layout = page.layout()?;
    let anchor = layout.viewport_anchor(y)?;
    let block = anchor.block();
    if let Some((row, inset)) = anchor.editor_table_row() {
        if let Some(at) = page.projection.table_row_source(block, row) {
            return Some(Waypoint::Byte {
                at,
                inset: Some(inset),
            });
        }
    }
    if let Some((utf16, inset)) = anchor.editor_line() {
        if let Some(at) = page
            .projection
            .source_at(VisualPosition { block, utf16 }, false)
        {
            return Some(Waypoint::Byte {
                at,
                inset: Some(inset),
            });
        }
    }
    let raw = page.projection.source_range(block)?;
    let bounds = layout.block_bounds(block)?;
    let at = local_span(raw, bounds.clone())?
        .source_at_y_with_text(y.clamp(bounds.start, bounds.end), text)?;
    Some(Waypoint::Byte { at, inset: None })
}

fn source_y(page: &Page<SourceDocument>, at: usize, inset: Option<f32>) -> Option<f32> {
    let line = App::source_caret(page, at)?;
    Some(within(line.top..line.bottom, inset))
}

fn rich_y(page: &Page<Arc<VisualDocument>>, at: usize, inset: Option<f32>) -> Option<f32> {
    let layout = page.layout()?;
    let block = page.projection.block_at_source(at)?;
    let origin = page.projection.source_range(block)?;
    let bounds = layout.block_bounds(block)?;
    if !origin.contains(&at) && at <= origin.start {
        return Some(bounds.start);
    }
    if let Some(row) = page.projection.source_table_row(block, at) {
        return Some(within(layout.editor_table_row_bounds(block, row)?, inset));
    }
    if let Some(line) = page
        .projection
        .position_in_block(block, at)
        .and_then(|p| layout.selection_caret_line(p.reader_position(0)?, false))
    {
        return Some(within(line.top..line.bottom, inset));
    }
    local_span(origin.clone(), bounds)?.y_at_source(at.clamp(origin.start, origin.end))
}

impl App {
    pub(super) fn pane_scroll(&self, target: Target) -> f32 {
        match target {
            Target::Source => self.source_scroll,
            Target::Rich => self.rich_scroll,
        }
    }

    fn assign_scroll(&mut self, target: Target, y: f32) {
        match target {
            Target::Source => self.source_scroll = y,
            Target::Rich => self.rich_scroll = y,
        }
    }

    fn pane_geometry(&self, v: Viewport, target: Target) -> Option<(&Layout, f32, bool)> {
        match target {
            Target::Source => {
                let p = self.source_page.as_ref()?;
                Some((p.layout()?, v.source?.height(), p.ready()))
            }
            Target::Rich if self.mode.has_rich() => {
                let p = self.page.as_ref()?;
                Some((p.layout()?, v.area.height(), p.ready()))
            }
            Target::Rich => None,
        }
    }

    pub(super) fn pane_content_bottom(&self, layout: &Layout, target: Target) -> f32 {
        let bottom = layout.content_bottom();
        if target == Target::Rich {
            return self
                .visual_tail_caret(self.editor.source().len())
                .map_or(bottom, |line| bottom.max(line.bottom));
        }
        bottom
    }

    fn pane_scroll_max(&self, layout: &Layout, height: f32, target: Target) -> f32 {
        (self.pane_content_bottom(layout, target) + 32. - height).max(0.)
    }

    pub(super) fn clamp_measured_scrolls(&mut self, v: Viewport) {
        for target in [Target::Source, Target::Rich] {
            if let Some((layout, height, _)) = self.pane_geometry(v, target) {
                let maximum = self.pane_scroll_max(layout, height, target);
                self.assign_scroll(target, self.pane_scroll(target).min(maximum));
            } else if (target == Target::Source && v.source.is_some())
                || (target == Target::Rich && self.mode.has_rich())
            {
                self.assign_scroll(target, 0.);
            }
        }
    }

    pub(super) fn pane_scrollbar(&self, v: Viewport, target: Target) -> Option<EditorScrollbar> {
        let (layout, height, _) = self.pane_geometry(v, target)?;
        let area = if target == Target::Source {
            v.source?
        } else {
            v.area
        };
        self.scrollbar_style.measure(
            area,
            self.pane_scroll(target),
            self.pane_scroll_max(layout, height, target),
        )
    }

    pub(super) fn start_scroll_drag(&mut self, v: Viewport) -> bool {
        for pane in [Target::Source, Target::Rich] {
            if let Some(bar) = self.pane_scrollbar(v, pane).filter(|b| b.hit(self.pointer)) {
                self.drag = None;
                let thumb = bar.thumb_bounds();
                let grab = if bar.on_thumb(self.pointer) {
                    self.pointer[1] - thumb.top
                } else {
                    thumb.height() * 0.5
                };
                self.scroll_drag = Some(ScrollDrag { pane, bar, grab });
                self.move_scroll_drag();
                return true;
            }
        }
        false
    }

    pub(super) fn move_scroll_drag(&mut self) {
        if let Some(ScrollDrag { pane, bar, grab }) = self.scroll_drag {
            let y = bar.scroll_at(self.pointer[1] - grab);
            self.scroll_by(pane, y - self.pane_scroll(pane));
        }
    }

    pub(super) fn request_scroll_sync(&mut self, leader: Target) {
        if self.mode == Mode::Split {
            self.last_scroll_leader = leader;
            self.scroll_sync = Some(ScrollSync::Lead(leader));
        }
    }

    pub(super) fn committed_scroll_waypoint(&self) -> Option<Waypoint> {
        if let Some(ScrollSync::Reflow { revision, point }) = self.scroll_sync {
            if revision == self.editor.revision() {
                return Some(point);
            }
        }
        let shown = self
            .displayed
            .filter(|shown| shown.revision == self.editor.revision())?;
        let pane = if self.mode == Mode::Split {
            self.last_scroll_leader
        } else {
            self.active
        };
        self.scroll_waypoint(shown.projection, pane)
    }

    pub(super) fn prepare_scroll_reflow(&mut self) {
        if let Some(point) = self.committed_scroll_waypoint() {
            self.scroll_sync = Some(ScrollSync::Reflow {
                revision: self.editor.revision(),
                point,
            });
        }
    }

    pub(super) fn scroll_waypoint(&self, v: Viewport, target: Target) -> Option<Waypoint> {
        let (layout, height, ready) = self.pane_geometry(v, target)?;
        let scroll = self.pane_scroll(target);
        let max = ready.then(|| self.pane_scroll_max(layout, height, target));
        if let Some(edge) = synchronized_edge(scroll, max, Some(1.)) {
            return Some(if edge == 0. {
                Waypoint::Top
            } else {
                Waypoint::Bottom
            });
        }
        let y = scroll + GUIDE;
        let text = self.editor.source();
        match target {
            Target::Source => point_in_source(self.source_page.as_ref()?, y, text),
            Target::Rich => point_in_rich(self.page.as_ref()?, y, text),
        }
    }

    pub(super) fn resolve_scroll_waypoint(
        &self,
        v: Viewport,
        pane: Target,
        point: Waypoint,
    ) -> Option<f32> {
        let (layout, height, ready) = self.pane_geometry(v, pane)?;
        let maximum = self.pane_scroll_max(layout, height, pane);
        match point {
            Waypoint::Top => Some(0.),
            Waypoint::Bottom => ready.then_some(maximum),
            Waypoint::Byte { at, inset } => {
                let y = match pane {
                    Target::Source => source_y(self.source_page.as_ref()?, at, inset)?,
                    Target::Rich => rich_y(self.page.as_ref()?, at, inset)?,
                };
                let y = (y - GUIDE).max(0.);
                // Even if the target byte has been measured, wait until the
                // synchronized viewport below it can be drawn, not clamped
                // prematurely to the temporary end of the measured prefix.
                (ready || y <= maximum).then_some(y.min(maximum))
            }
        }
    }

    pub(super) fn apply_scroll_sync(&mut self, v: Viewport) {
        if let Some(pane) = self.scroll_to_end {
            if let Some((layout, height, ready)) = self.pane_geometry(v, pane) {
                self.assign_scroll(pane, self.pane_scroll_max(layout, height, pane));
                if ready {
                    self.scroll_to_end = None;
                }
                self.request_scroll_sync(pane);
            }
        }
        match self.scroll_sync {
            Some(ScrollSync::Lead(leader)) => {
                let follower = if leader == Target::Source {
                    Target::Rich
                } else {
                    Target::Source
                };
                let synchronized = self
                    .scroll_waypoint(v, leader)
                    .and_then(|point| self.resolve_scroll_waypoint(v, follower, point));
                if let Some(scroll) = synchronized {
                    // Program-generated movement must never become another lead event.
                    self.assign_scroll(follower, scroll);
                    self.scroll_sync = None;
                }
            }
            Some(ScrollSync::Reflow { revision, point }) if revision == self.editor.revision() => {
                let source = self.resolve_scroll_waypoint(v, Target::Source, point);
                let rich = self.resolve_scroll_waypoint(v, Target::Rich, point);
                if let Some(y) = source {
                    self.assign_scroll(Target::Source, y);
                }
                if let Some(y) = rich {
                    self.assign_scroll(Target::Rich, y);
                }
                if (!self.mode.has_source() || source.is_some())
                    && (!self.mode.has_rich() || rich.is_some())
                {
                    self.scroll_sync = None;
                }
            }
            _ => self.scroll_sync = None,
        }
    }
}
