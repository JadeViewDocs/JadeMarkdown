//! Cached coordinates locate the first screen. Every subsequent move follows
//! the last presented source anchor and the user's unconsumed scroll delta.
use super::{perf, Reader};
use jade_markdown::{navigation::NavigationIndex, Layout, Renderer, ViewportAnchor};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Jump {
    pub(super) target: Option<f32>, // Only the initial, explicit positioned open.
    pub(super) hot: Option<HotView>,
    hint: Option<NavigationIndex>,
    painted: Option<ViewportAnchor>,
    delta: f32,
    applied: bool,
    blocked: Option<(Size, f32)>,
    pub(super) submitted: bool,
    ready: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    width: f32,
    height: f32,
    factor: f32,
}

pub(super) struct HotView {
    pub(super) layout: Layout,
    pub(super) first: usize,
    end: usize,
    total: usize,
    pub(super) y: f32,
    shift: Option<f32>, // Cache-coordinate hint only; never the actual scroll offset.
    size: Size,
}

impl HotView {
    fn anchor(&self) -> Option<ViewportAnchor> {
        self.layout
            .viewport_anchor(self.y)?
            .with_block_base(self.first)
    }

    pub(super) fn hint_y(&self) -> Option<f32> {
        Some(self.y + self.shift?)
    }

    fn same_geometry(&self, size: Size) -> bool {
        self.size.width == size.width && self.size.factor == size.factor
    }

    fn nearby_range(
        &self,
        anchor: ViewportAnchor,
        delta: f32,
        size: Size,
        hint: Option<&NavigationIndex>,
    ) -> Range<usize> {
        let pivot = anchor.block();
        if let Some((hint, y)) = hint.zip(self.hint_y()) {
            let goal = (y + delta)
                .max(0.0)
                .min((hint.height() - size.height).max(0.0));
            let range = hints_near(hint, goal, size.height);
            return range.start.min(pivot)..range.end.max(pivot + 1);
        }
        let span = self
            .layout
            .block_at(self.y + self.size.height)
            .saturating_sub(self.layout.block_at(self.y))
            .max(1);
        let screens = (delta.abs() / size.height.max(1.0)).ceil().clamp(0.0, 8.0) as usize;
        let before = if delta < 0.0 {
            span * (1 + screens) + 2
        } else {
            1
        };
        let after = span * (2 + if delta > 0.0 { screens } else { 0 }) + 3;
        pivot.saturating_sub(before)..(pivot + after).min(self.total)
    }
}

impl Jump {
    pub(super) fn scroll(&mut self, delta: f32) -> bool {
        if self.hot.is_none() || !delta.is_finite() {
            return false;
        }
        self.delta = (self.delta + delta).clamp(-1.0e9, 1.0e9);
        true
    }

    pub(super) fn waiting(&self) -> bool {
        self.blocked.is_some()
    }

    pub(super) fn anchor(&self) -> Option<ViewportAnchor> {
        self.painted
    }
}

impl Reader {
    pub(super) fn accept_navigation_hint(
        &mut self,
        renderer: &Renderer,
        index: NavigationIndex,
    ) -> bool {
        let Some(target) = self.jump.target else {
            return false;
        };
        let [width, height] = self.viewport();
        let size = Size {
            width,
            height,
            factor: self.factor(),
        };
        let y = target.min((index.height() - height).max(0.0));
        if index.is_empty() || self.layout_final || y <= height {
            return false;
        }
        let range = hints_near(&index, y, height);
        let measured = perf::start();
        let Some(mut hot) = self.measure_hot(renderer, size, range, index.len()) else {
            perf::record(
                "navigation_cache",
                format_args!("fallback=large_target_window"),
            );
            return false;
        };
        let Some(shift) = verified_shift(&index, &hot.layout, hot.first..hot.end) else {
            perf::record(
                "navigation_cache",
                format_args!("fallback=coordinates_changed"),
            );
            return false;
        };
        let Some(local) = local_viewport(&hot, y - shift, height) else {
            return false;
        };
        hot.y = local;
        hot.shift = Some(shift);
        perf::duration("navigation_local_layout", measured);
        self.jump.target = None;
        self.jump.hot = Some(hot);
        self.jump.hint = Some(index);
        self.jump.ready = Some("warm");
        self.fresh_layout = true;
        true
    }

    fn measure_hot(
        &self,
        renderer: &Renderer,
        size: Size,
        range: Range<usize>,
        total: usize,
    ) -> Option<HotView> {
        if !self.document().navigation_window_is_small(range.clone()) {
            return None;
        }
        let layout = renderer.layout_reader_window(
            self.document(),
            None,
            size.width,
            &self.theme,
            range.clone(),
        );
        Some(HotView {
            layout,
            first: range.start,
            end: range.end,
            total,
            y: 0.0,
            shift: None,
            size,
        })
    }

    /// Return the absolute offset only when a real layout can draw this request.
    fn indexed_jump(&self, [width, height]: [f32; 2]) -> Option<f32> {
        if self.index_width() != Some(width) {
            return None;
        }
        let layout = self.index_layout()?;
        let wanted = match &self.jump.hot {
            Some(hot) => resolve_anchor(
                layout,
                self.jump.painted.or_else(|| hot.anchor())?,
                self.jump.delta,
            )?,
            None => self.jump.target?,
        };
        let height_ready = self.layout_final || layout.content_bottom() >= wanted + height;
        height_ready.then(|| wanted.clamp(0.0, (layout.size()[1] - height).max(0.0)))
    }

    pub(super) fn update_jump(&mut self, renderer: &Renderer, view: [f32; 2]) -> bool {
        if let Some(y) = self.indexed_jump(view) {
            let was_hot = self.jump.hot.is_some();
            let submitted = self.jump.submitted;
            self.jump = Jump {
                submitted,
                ready: (!submitted).then_some("linear"),
                ..Jump::default()
            };
            self.scroll[1] = y;
            self.scroll_target = None;
            self.fresh_layout |= was_hot;
            if was_hot {
                perf::record("navigation_handoff", format_args!("y={y}"));
            }
            return false;
        }

        let [width, height] = view;
        let size = Size {
            width,
            height,
            factor: self.factor(),
        };
        let Some(hot) = self.jump.hot.as_ref() else {
            return false;
        };
        let same_geometry = hot.same_geometry(size);
        if !same_geometry {
            self.jump.hint = None;
        }
        let delta = self.jump.delta;
        if let Some(y) = same_geometry
            .then(|| local_viewport(hot, hot.y + delta, height))
            .flatten()
        {
            let hot = self.jump.hot.as_mut().unwrap();
            hot.y = y;
            hot.size = size;
            self.jump.applied = true;
            self.jump.blocked = None;
        } else if self.jump.blocked != Some((size, delta)) {
            let candidate = self
                .jump
                .painted
                .or_else(|| hot.anchor())
                .and_then(|anchor| {
                    let hint = self.jump.hint.as_ref();
                    let range = hot.nearby_range(anchor, delta, size, hint);
                    let mut next = self.measure_hot(renderer, size, range.clone(), hot.total)?;
                    // The hint can choose a range, but not where the source line lands.
                    let anchored = next.layout.viewport_offset(anchor, next.first)?;
                    next.y = local_viewport(&next, anchored + delta, height)?;
                    next.shift = hint.and_then(|hint| verified_shift(hint, &next.layout, range));
                    Some(next)
                });
            if let Some(next) = candidate {
                self.jump.hot = Some(next);
                self.jump.applied = true;
                self.jump.blocked = None;
                self.fresh_layout = true;
            } else {
                self.jump.blocked = Some((size, delta));
                perf::record(
                    "navigation_pending",
                    format_args!("delta={delta} width={width}"),
                );
            }
        }
        let hot = self.jump.hot.as_ref().unwrap();
        self.scroll[0] = self.scroll[0].clamp(0.0, (hot.layout.content_width() - width).max(0.0));
        true
    }

    pub(super) fn jump_ready_to_draw(&self) -> bool {
        if self.jump.target.is_none() && self.jump.hot.is_none() {
            return false;
        }
        self.indexed_jump(self.viewport()).is_some()
    }

    pub(super) fn navigation_frame_submitted(&mut self) {
        if let Some(hot) = &self.jump.hot {
            let applied = std::mem::take(&mut self.jump.applied);
            // A moved viewport picks a new source anchor. A rewrap alone must
            // not reset it to an earlier line start at the intermediate width.
            if self.jump.painted.is_none() || applied && self.jump.delta != 0.0 {
                self.jump.painted = hot.anchor().or(self.jump.painted);
            }
            if applied {
                self.jump.delta = 0.0;
            }
        }
        if let Some(method) = self.jump.ready.take() {
            self.jump.submitted = true;
            let y = self
                .jump
                .hot
                .as_ref()
                .and_then(HotView::hint_y)
                .unwrap_or(self.scroll[1]);
            perf::record(
                "navigation_target_presented",
                format_args!("method={method} y={y} indexed={}", self.layout_final),
            );
        }
    }
}

fn resolve_anchor(layout: &Layout, anchor: ViewportAnchor, delta: f32) -> Option<f32> {
    Some((layout.measured_viewport_offset(anchor)? + delta).max(0.0))
}

fn local_viewport(hot: &HotView, mut y: f32, height: f32) -> Option<f32> {
    if hot.first == 0 {
        y = y.max(0.0);
    }
    if hot.end == hot.total {
        y = y.min((hot.layout.size()[1] - height).max(0.0));
    }
    let bottom = if hot.end == hot.total {
        hot.layout.size()[1]
    } else {
        hot.layout.content_bottom()
    };
    (y >= 0.0 && (y + height <= bottom + 0.5 || hot.first == 0 && hot.end == hot.total))
        .then_some(y)
}

fn hints_near(index: &NavigationIndex, y: f32, height: f32) -> Range<usize> {
    let first = index
        .block_at(y)
        .unwrap_or(index.len() - 1)
        .saturating_sub(1);
    let end = index
        .block_at(y + height * 1.33)
        .map_or(index.len(), |block| block + 1);
    first..end
}

fn verified_shift(index: &NavigationIndex, measured: &Layout, range: Range<usize>) -> Option<f32> {
    let first = index.block_bounds(range.start)?.start;
    let shift = first - measured.block_top(0)?;
    for (local, document) in range.enumerate() {
        let hint = index.block_bounds(document)?;
        let actual = measured.block_bounds(local)?;
        if (hint.start - actual.start - shift).abs() > 1.0
            || (hint.end - actual.end - shift).abs() > 1.0
        {
            return None;
        }
    }
    Some(shift)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jade_markdown::{ReaderDocument, Theme};

    #[test]
    fn a_matching_local_cache_slice_cannot_override_a_shifted_prefix_or_width() {
        let renderer = Renderer::default();
        let theme = Theme::dark();
        let target = "[ANCHOR_LINK](https://example.invalid) Target text.\n\n";
        let rest = "ordinary work.\n\n".repeat(80);
        let old = ReaderDocument::parse(&format!("short prefix\n\n{target}{rest}"));
        let changed_prefix = "prefix with more words 中文 abc ".repeat(100);
        let changed = ReaderDocument::parse(&format!("{changed_prefix}\n\n{target}{rest}"));
        let layout = renderer.layout_reader(&old, None, 640., &theme);
        let separately_measured = renderer.layout_reader_window(&changed, None, 640., &theme, 1..6);
        let local_y = separately_measured.match_rects(&separately_measured.find("ANCHOR_LINK")[0])
            [0]
        .center_y();
        let hint = layout.navigation_index().unwrap();
        let fake_global_y = local_y + verified_shift(&hint, &separately_measured, 1..6).unwrap();
        let anchor = separately_measured
            .viewport_anchor(local_y)
            .unwrap()
            .with_block_base(1)
            .unwrap();
        assert_eq!(anchor.block(), 1);
        for width in [640., 340.] {
            let measured = renderer.layout_reader(&changed, None, width, &theme);
            let exact = resolve_anchor(&measured, anchor, 0.0).unwrap();
            let found = &measured.find("ANCHOR_LINK")[0];
            let rect = measured.match_rects(found)[0];
            assert!((exact - fake_global_y).abs() > 100.0);
            assert!((exact - rect.center_y()).abs() < 1.0);
            assert_eq!(
                measured.link_at([rect.center_x(), exact]),
                Some("https://example.invalid")
            );
            assert_eq!(measured.selected_text(found.from, found.to), "ANCHOR_LINK");
            assert!(
                (resolve_anchor(&measured, anchor, 120.0).unwrap() - exact - 120.0).abs() < 0.01
            );
        }
    }

    #[test]
    fn a_large_nearby_range_keeps_the_presented_anchor_and_all_scroll_input() {
        use std::sync::{Arc, Mutex};
        let renderer = Renderer::default();
        let view = [640., 240.];
        let mut reader = super::super::reader(Arc::new(Mutex::new(Vec::new())), Arc::default());
        let mut source = "An ordinary paragraph.\n\n".repeat(22);
        source.push_str("| Col A | Col B |\n| --- | --- |\n");
        source.push_str(&"| Tall table row | Some words |\n".repeat(140));
        source.push_str(&"\nAfter the tall table.\n\n".repeat(30));
        let doc = Arc::new(ReaderDocument::parse(&source));
        let total = doc.navigation_block_count().unwrap();
        reader.doc = Some(doc.clone());
        let size = Size {
            width: view[0],
            height: view[1],
            factor: 1.0,
        };
        let mut hot = reader.measure_hot(&renderer, size, 4..20, total).unwrap();
        hot.y = hot.layout.block_top(2).unwrap();
        reader.jump.hot = Some(hot);
        reader.navigation_frame_submitted();
        let anchor = reader.jump.anchor().unwrap();
        let y = reader.jump.hot.as_ref().unwrap().y;
        reader.scroll_by(670.);
        reader.scroll_by(120.);
        assert!(reader.update_jump(&renderer, view));
        assert!(reader.jump.waiting());
        reader.navigation_frame_submitted();
        assert_eq!(reader.jump.anchor().unwrap().block(), anchor.block());
        assert_eq!(reader.jump.hot.as_ref().unwrap().y, y);
        assert_eq!(reader.jump.delta, 790.);
        reader.layout_width = view[0];
        reader.layout = Some(renderer.layout_reader(&doc, None, view[0], &reader.theme));
        reader.layout_final = true;
        let expected = resolve_anchor(reader.index_layout().unwrap(), anchor, 790.).unwrap();
        assert!(!reader.update_jump(&renderer, view));
        assert!((reader.scroll[1] - expected).abs() < 0.1);
    }

    #[test]
    fn a_late_cache_reply_cannot_override_a_new_scroll_intent() {
        use std::sync::{Arc, Mutex};
        let renderer = Renderer::default();
        let mut reader = super::super::reader(Arc::new(Mutex::new(Vec::new())), Arc::default());
        // Artwork in the project README makes it ineligible for the navigation cache.
        reader.doc = Some(Arc::new(ReaderDocument::parse(
            &"A cacheable paragraph.\n\n".repeat(160),
        )));
        let index = renderer
            .layout_reader(reader.document(), None, 640., &reader.theme)
            .navigation_index()
            .unwrap();
        assert!(index.block_at(2800.).is_some());
        reader.jump.target = Some(2800.);
        reader.scroll_by(96.);
        assert!(!reader.accept_navigation_hint(&renderer, index));
        assert_eq!(reader.scroll_target, Some(96.));
    }
}
