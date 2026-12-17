//! Harmony host scrolling and generations. All geometry, text, tables and
//! code layout are the existing crate's Renderer/Layout/WindowLayout.
use jade_markdown::{
    search::SearchHit, Layout, LayoutJob, ReaderDocument, Renderer, TextPosition, Theme,
    ViewportAnchor, WindowLayout,
};
use std::{
    borrow::Cow,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) const SPARE: f32 = 96.0;
const SETTLE: Duration = Duration::from_millis(120);
const SLICE: Duration = Duration::from_millis(3);

pub(super) struct Page {
    source: Arc<ReaderDocument>,
    width: f32,
    height: f32,
    scroll: f32,
    indexed: Option<Layout>,
    job: Option<LayoutJob>,
    preview: Option<Local>,
    find_window: Option<FindWindow>,
    reuse: Option<(f32, Layout)>,
    settle: Option<Instant>,
    prefetch: jade_markdown::HighlightPrefetch,
}

struct FindWindow {
    hit: SearchHit,
    local: Local,
    position: Option<[f32; 2]>,
}

pub(super) enum Seek {
    Visible(f32),
    Local,
    Index,
    Missing,
}

struct Local {
    layout: WindowLayout,
    first: usize,
    scroll: f32,
}

pub(super) struct View<'a> {
    pub layout: &'a Layout,
    pub first: usize,
    pub scroll: f32,
}

impl View<'_> {
    pub(super) fn hit(&self, point: [f32; 2]) -> Option<TextPosition> {
        self.layout
            .hit([point[0], point[1] + self.scroll])?
            .with_block_base(self.first)
    }
}

impl Page {
    pub(super) fn open(text: &str) -> Self {
        Self {
            source: Arc::new(ReaderDocument::parse(text)),
            width: 0.0,
            height: 0.0,
            scroll: 0.0,
            indexed: None,
            job: None,
            preview: None,
            find_window: None,
            reuse: None,
            settle: None,
            prefetch: Default::default(),
        }
    }

    pub(super) fn source(&self) -> Arc<ReaderDocument> {
        self.source.clone()
    }

    pub(super) fn cancel_find_window(&mut self) {
        self.find_window = None;
    }

    pub(super) fn seek(&mut self, renderer: &Renderer, theme: &Theme, hit: SearchHit) -> Seek {
        let height = self.height;
        if let Some(index) = self.index() {
            if let Some([x, y]) = landing(index, 0, hit, height) {
                if self.indexed.is_some() || index.content_bottom() >= y + height {
                    self.scroll = y.min((index.size()[1] - height).max(0.0));
                    self.preview = None;
                    self.find_window = None;
                    return Seek::Visible(x);
                }
            }
            if self.indexed.is_some() {
                self.find_window = None;
                return Seek::Missing;
            }
        }
        if let Some(local) = &mut self.preview {
            let layout = local.layout.measured();
            if let Some([x, y]) = landing(layout, local.first, hit, height) {
                if layout.content_bottom() >= y + height {
                    local.scroll = y;
                    self.find_window = None;
                    return Seek::Visible(x);
                }
            }
        }
        // Jump straight to ordinary text. A very large paragraph or late table
        // row keeps using the existing resumable index instead of shaping its
        // entire prefix again in an extra viewport.
        if self.find_window.as_ref().is_none_or(|view| view.hit != hit) {
            let end = hit.block.saturating_add(1);
            if !self.source.navigation_window_is_small(hit.block..end) {
                self.find_window = None;
                return Seek::Index;
            }
            let first = hit.block.saturating_sub(8);
            let first = if self.source.navigation_window_is_small(first..end) {
                first
            } else {
                hit.block
            };
            self.find_window = Some(FindWindow {
                hit,
                local: Local {
                    first,
                    scroll: 0.0,
                    layout: renderer.start_window_layout(
                        self.source.clone(),
                        None,
                        self.width,
                        theme.clone(),
                        first,
                    ),
                },
                position: None,
            });
        }
        let window = self.find_window.as_mut().unwrap();
        let first = window.local.first;
        let position = &mut window.position;
        let complete = renderer.advance_window(&mut window.local.layout, SLICE, |layout| {
            if position.is_none() {
                *position = landing(layout, first, hit, height);
            }
            position.is_some_and(|[_, y]| layout.content_bottom() >= y + height + SPARE)
        });
        let layout = window.local.layout.measured();
        if let Some([x, y]) = *position {
            if complete || layout.content_bottom() >= y + height + SPARE {
                window.local.scroll = y.min((layout.size()[1] - height).max(0.0));
                self.preview = self.find_window.take().map(|window| window.local);
                return Seek::Visible(x);
            }
        }
        if complete {
            self.find_window = None;
            Seek::Missing
        } else {
            Seek::Local
        }
    }

    pub(super) fn code_source(&self, index: usize) -> Option<Cow<'_, str>> {
        self.source.code_source(index)
    }

    pub(super) fn reveal_accessibility(
        &mut self,
        renderer: &Renderer,
        theme: &Theme,
        anchor: ViewportAnchor,
    ) -> bool {
        if let Some(view) = self.view() {
            if let Some(y) = view.layout.viewport_offset(anchor, view.first) {
                if y >= view.scroll && y < view.scroll + self.height {
                    return true;
                }
            }
        }
        if let Some(index) = self.index() {
            if let Some(y) = index.measured_viewport_offset(anchor) {
                if self.indexed.is_some() || index.content_bottom() >= y + self.height {
                    self.scroll = y.min((index.size()[1] - self.height).max(0.0));
                    self.preview = None;
                    return true;
                }
            }
        }
        if !self
            .source
            .navigation_window_is_small(anchor.block()..anchor.block().saturating_add(1))
        {
            return false;
        }
        let first = anchor.block().saturating_sub(2);
        let mut layout = renderer.start_window_layout(
            self.source.clone(),
            None,
            self.width,
            theme.clone(),
            first,
        );
        let y = renderer.measure_window(&mut layout, Some(anchor), self.height + SPARE);
        self.preview = Some(Local {
            layout,
            first,
            scroll: y,
        });
        self.fill(renderer);
        true
    }

    pub(super) fn document(&self) -> &ReaderDocument {
        &self.source
    }

    pub(super) fn view(&self) -> Option<View<'_>> {
        if let Some(local) = &self.preview {
            return Some(View {
                layout: local.layout.measured(),
                first: local.first,
                scroll: local.scroll,
            });
        }
        Some(View {
            layout: self.index()?,
            first: 0,
            scroll: self.scroll,
        })
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.settle
    }
    pub(super) fn indexing(&self) -> bool {
        self.job.is_some()
    }

    fn index(&self) -> Option<&Layout> {
        self.indexed
            .as_ref()
            .or_else(|| self.job.as_ref()?.measured())
    }

    fn start_index(&mut self, renderer: &Renderer, theme: &Theme) {
        self.settle = None;
        self.job = Some(
            self.reuse
                .take()
                .and_then(|(_, layout)| renderer.start_reflow_job(&layout, self.width))
                .unwrap_or_else(|| {
                    renderer.start_layout_job(self.source.clone(), None, self.width, theme.clone())
                }),
        );
    }

    pub(super) fn fit(
        &mut self,
        renderer: &Renderer,
        theme: &Theme,
        width: f32,
        height: f32,
        style_changed: bool,
    ) {
        // Only a width change invalidates line breaks. Theme identity protects
        // cached text colors and syntax styles, not the input document itself.
        let width = width.clamp(96.0, 8192.0);
        let height = height.max(0.0);
        if self.height != height {
            self.find_window = None;
        }
        self.height = height;
        if width != self.width || style_changed {
            self.find_window = None;
            let anchor = self.view().and_then(|v| {
                (v.scroll > 0.0 || v.first != 0).then_some(())?;
                v.layout.viewport_anchor(v.scroll)?.with_block_base(v.first)
            });
            let live = self.width > 0.0;
            if style_changed {
                self.indexed = None;
                self.reuse = None;
            } else if let Some(indexed) = self.indexed.take() {
                self.reuse = Some((self.width, indexed));
            }
            self.job = None;
            self.preview = None;
            self.scroll = 0.0;
            self.width = width;
            if self.reuse.as_ref().is_some_and(|(w, _)| *w == width) {
                let (_, measured) = self.reuse.take().unwrap();
                self.scroll = anchor
                    .and_then(|a| measured.viewport_offset(a, 0))
                    .unwrap_or(0.0);
                self.indexed = Some(measured);
                self.settle = None;
            } else if live {
                let first = anchor.map_or(0, |a| a.block().saturating_sub(3));
                let mut layout = renderer.start_window_layout(
                    self.source.clone(),
                    None,
                    width,
                    theme.clone(),
                    first,
                );
                let scroll = renderer.measure_window(&mut layout, anchor, self.height + SPARE);
                self.preview = Some(Local {
                    layout,
                    first,
                    scroll,
                });
                self.settle = Some(Instant::now() + SETTLE);
            } else {
                self.start_index(renderer, theme);
            }
        }
        self.fill(renderer);
    }

    fn fill(&mut self, renderer: &Renderer) {
        if let Some(view) = &mut self.preview {
            renderer.measure_window(&mut view.layout, None, view.scroll + self.height + SPARE);
            view.scroll = view
                .scroll
                .min((view.layout.measured().size()[1] - self.height).max(0.0));
        } else {
            let bottom = self.scroll + self.height + SPARE;
            if let Some(job) = &mut self.job {
                if job
                    .measured()
                    .is_none_or(|view| view.content_bottom() < bottom)
                {
                    if let Some(layout) = renderer.layout_job_through(job, bottom) {
                        self.job = None;
                        self.indexed = Some(layout);
                    }
                }
            }
            if let Some(index) = self.index() {
                self.scroll = self.scroll.min((index.size()[1] - self.height).max(0.0));
            }
        }
    }

    pub(super) fn scroll(&mut self, renderer: &Renderer, theme: &Theme, delta: f32) {
        let delta = delta.clamp(-self.height.max(1.0), self.height.max(1.0));
        if let Some(local) = &self.preview {
            if local.scroll + delta < 0.0 && local.first > 0 {
                let anchor = local
                    .layout
                    .measured()
                    .viewport_anchor(local.scroll)
                    .and_then(|anchor| anchor.with_block_base(local.first));
                if let Some(anchor) = anchor {
                    let current = local.layout.measured();
                    let visible = current
                        .block_at(local.scroll + self.height)
                        .saturating_sub(current.block_at(local.scroll));
                    let first = anchor
                        .block()
                        .saturating_sub(3 + visible.saturating_mul(2).min(64));
                    let mut layout = renderer.start_window_layout(
                        self.source.clone(),
                        None,
                        self.width,
                        theme.clone(),
                        first,
                    );
                    let scroll =
                        renderer.measure_window(&mut layout, Some(anchor), self.height + SPARE);
                    self.preview = Some(Local {
                        layout,
                        first,
                        scroll,
                    });
                }
            }
        }
        if let Some(local) = &mut self.preview {
            local.scroll = (local.scroll + delta).max(0.0);
        } else {
            self.scroll = (self.scroll + delta).max(0.0);
        }
        self.fill(renderer);
    }

    pub(super) fn prefetch(&mut self, theme: &Theme) {
        if let Some(index) = self.view().map(|v| v.first + v.layout.block_at(v.scroll)) {
            self.prefetch.near(&self.source, index, theme);
        }
    }

    pub(super) fn advance(&mut self, renderer: &Renderer, theme: &Theme) -> bool {
        if self.settle.is_some_and(|due| Instant::now() >= due) {
            self.start_index(renderer, theme);
        }
        let Some(job) = &mut self.job else {
            return false;
        };
        if let Some(indexed) = renderer.advance_layout_job(job, SLICE) {
            self.job = None;
            self.indexed = Some(indexed);
        }
        let ready = self.preview.as_ref().and_then(|local| {
            let index = self.index()?;
            let anchor = local
                .layout
                .measured()
                .viewport_anchor(local.scroll)?
                .with_block_base(local.first)?;
            let y = index.measured_viewport_offset(anchor)?;
            (self.indexed.is_some() || index.content_bottom() >= y + self.height).then_some(y)
        });
        if let Some(y) = ready {
            self.preview = None;
            self.scroll = y.max(0.0);
            true
        } else if self.indexed.is_some() && self.preview.take().is_some() {
            self.scroll = 0.0;
            true
        } else {
            false
        }
    }
}

fn landing(layout: &Layout, first: usize, hit: SearchHit, height: f32) -> Option<[f32; 2]> {
    let rects = layout.document_match_rects(hit, first)?;
    let Some(rect) = rects.first() else {
        return Some([0.0, layout.block_top(hit.block.checked_sub(first)?)?]);
    };
    Some([
        (rect.left - 16.0).max(0.0),
        (rect.top - (height * 0.2).min(72.0)).max(0.0),
    ])
}
