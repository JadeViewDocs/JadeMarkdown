//! A width-independent document with one growing index and an immediate resize view.
use super::cache;
use jade_markdown::navigation::NavigationIndex;
#[cfg(feature = "linux-accessibility")]
use jade_markdown::ViewportAnchor;
use jade_markdown::{
    Layout, LayoutJob, ReaderDocument, Renderer, TextPosition, Theme, WindowLayout,
};
use std::{
    borrow::Cow,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const OVERSCAN: f32 = 96.0;
const RESIZE_IDLE: Duration = Duration::from_millis(120);
const MAX_SOURCE: u64 = 16 * 1024 * 1024;

pub struct Page {
    source: Arc<ReaderDocument>,
    folder: Option<PathBuf>,
    cache_source: Option<Arc<cache::Source>>,
    positioned_target: Option<f32>,
    width: f32,
    height: f32,
    indexed: Option<Layout>,
    indexing: Option<LayoutJob>,
    reuse: Option<(f32, Layout)>,
    reflow_at: Option<Instant>,
    temporary: Option<LocalView>,
    #[cfg(feature = "linux-accessibility")]
    reveal: Option<Reveal>,
    scroll: f32,
    colored_resize_frame: bool,
    #[cfg(feature = "syntax")]
    prefetch: jade_markdown::HighlightPrefetch,
}

#[cfg(feature = "linux-accessibility")]
struct Reveal {
    anchor: ViewportAnchor,
    measured: Option<(f32, LocalView)>,
}

struct LocalView {
    layout: LocalLayout,
    first: usize,
    scroll: f32,
}

enum LocalLayout {
    Resize(Box<WindowLayout>),
    Cached(Layout),
}

impl LocalView {
    fn layout(&self) -> &Layout {
        match &self.layout {
            LocalLayout::Resize(job) => job.measured(),
            LocalLayout::Cached(layout) => layout,
        }
    }
}

pub struct View<'a> {
    pub layout: &'a Layout,
    pub first: usize,
    pub scroll: f32,
}

impl View<'_> {
    pub fn hit(&self, x: f32, y: f32) -> Option<TextPosition> {
        self.layout
            .hit([x, y + self.scroll])?
            .with_block_base(self.first)
    }
}

impl Page {
    pub fn open(path: &Path, cache_enabled: bool) -> std::io::Result<Self> {
        let path = path.canonicalize()?;
        let file = File::open(&path)?;
        let length = file.metadata()?.len();
        if length > MAX_SOURCE {
            return Err(std::io::Error::other("Markdown exceeds 16 MiB"));
        }
        let mut bytes = Vec::with_capacity(length as usize);
        file.take(MAX_SOURCE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SOURCE {
            return Err(std::io::Error::other("Markdown exceeds 16 MiB"));
        }
        let text = String::from_utf8(bytes)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let mut page = Self::new(&text, path.parent().map(Path::to_path_buf));
        if cache_enabled {
            page.cache_source = page
                .source
                .navigation_block_count()
                .filter(|blocks| *blocks > 0)
                .map(|blocks| cache::Source::new(text, blocks));
        }
        Ok(page)
    }

    pub fn new(text: &str, folder: Option<PathBuf>) -> Self {
        Self {
            source: Arc::new(ReaderDocument::parse(text)),
            folder,
            cache_source: None,
            positioned_target: None,
            width: 0.0,
            height: 0.0,
            indexed: None,
            indexing: None,
            reuse: None,
            reflow_at: None,
            temporary: None,
            #[cfg(feature = "linux-accessibility")]
            reveal: None,
            scroll: 0.0,
            colored_resize_frame: false,
            #[cfg(feature = "syntax")]
            prefetch: Default::default(),
        }
    }

    #[cfg(feature = "linux-accessibility")]
    pub fn document(&self) -> &Arc<ReaderDocument> {
        &self.source
    }

    pub fn code_source(&self, block: usize) -> Option<Cow<'_, str>> {
        self.source.code_source(block)
    }

    pub fn cache_source(&self) -> Option<Arc<cache::Source>> {
        self.cache_source.clone()
    }

    pub fn position_at(&mut self, y: Option<f32>) {
        self.positioned_target = y.filter(|y| *y > 0.0);
    }

    pub fn navigation_index(&self) -> Option<NavigationIndex> {
        self.indexed.as_ref()?.navigation_index()
    }

    pub fn settled(&self) -> bool {
        self.indexed.is_some()
    }

    fn index(&self) -> Option<&Layout> {
        self.indexed
            .as_ref()
            .or_else(|| self.indexing.as_ref()?.measured())
    }

    pub fn view(&self) -> Option<View<'_>> {
        if let Some(local) = &self.temporary {
            return Some(View {
                layout: local.layout(),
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

    pub fn fit(&mut self, renderer: &Renderer, theme: &Theme, viewport: [f32; 2]) {
        let width = viewport[0].clamp(96.0, 8192.0);
        self.height = viewport[1];
        if width != self.width {
            self.colored_resize_frame = self.width > 0.0;
            let anchor = self.view().and_then(|view| {
                if view.first == 0 && view.scroll == 0.0 {
                    None
                } else {
                    view.layout
                        .viewport_anchor(view.scroll)?
                        .with_block_base(view.first)
                }
            });
            let live_resize = self.width > 0.0;
            if let Some(complete) = self.indexed.take() {
                self.reuse = Some((self.width, complete));
            }
            self.indexing = None;
            self.width = width;
            self.scroll = 0.0;
            self.temporary = None;
            if self
                .reuse
                .as_ref()
                .is_some_and(|(width, _)| *width == self.width)
            {
                // An immediate reversal can use the settled index without copying it.
                let (_, layout) = self.reuse.take().unwrap();
                self.scroll = anchor
                    .and_then(|a| layout.viewport_offset(a, 0))
                    .unwrap_or(0.0);
                self.indexed = Some(layout);
                self.reflow_at = None;
            } else if live_resize {
                // The new width has its own real viewport; only the offscreen index
                // is deferred. Superseded widths never start the large-background pass.
                let first = anchor.map_or(0, |anchor| anchor.block().saturating_sub(3));
                let mut job = renderer.start_window_layout(
                    self.source.clone(),
                    self.folder.clone(),
                    width,
                    theme.clone(),
                    first,
                );
                let scroll = renderer.measure_window(&mut job, anchor, self.height + OVERSCAN);
                self.temporary = Some(LocalView {
                    layout: LocalLayout::Resize(Box::new(job)),
                    first,
                    scroll,
                });
                self.reflow_at = Some(Instant::now() + RESIZE_IDLE);
            } else {
                self.start_index(renderer, theme);
            }
        }
        if self.temporary.is_some() {
            self.scroll_local(0.0, renderer, theme);
            return;
        }
        if let Some(indexing) = &mut self.indexing {
            let bottom = self.scroll + self.height + OVERSCAN;
            if indexing
                .measured()
                .is_none_or(|view| view.content_bottom() < bottom)
            {
                if let Some(layout) = renderer.layout_job_through(indexing, bottom) {
                    self.indexing = None;
                    self.indexed = Some(layout);
                }
            }
        }
        if let Some(index) = self.index() {
            self.scroll = self.scroll.min((index.size()[1] - self.height).max(0.0));
        }
        self.position_linear();
    }

    pub fn scroll(&mut self, delta: f32, renderer: &Renderer, theme: &Theme) {
        // Bound a single input so a large wheel event cannot synchronously finish the index.
        let delta = delta.clamp(-self.height.max(1.0), self.height.max(1.0));
        self.positioned_target = None;
        if self.temporary.is_some() {
            self.scroll_local(delta, renderer, theme);
        } else if self.indexed.is_some() || self.indexing.is_some() {
            self.scroll = (self.scroll + delta).max(0.0);
        }
    }

    fn scroll_local(&mut self, delta: f32, renderer: &Renderer, theme: &Theme) {
        let local = self.temporary.as_ref().unwrap();
        let wanted = local.scroll + delta;
        let backwards = wanted < 0.0 && local.first > 0;
        let beyond_cached = matches!(local.layout, LocalLayout::Cached(_))
            && wanted + self.height > local.layout().content_bottom();
        if backwards || beyond_cached {
            let layout = local.layout();
            let anchor = layout
                .viewport_anchor(local.scroll)
                .and_then(|anchor| anchor.with_block_base(local.first));
            if let Some(anchor) = anchor {
                let visible = layout
                    .block_at(local.scroll + self.height)
                    .saturating_sub(layout.block_at(local.scroll));
                let lead = if backwards {
                    3 + visible.saturating_mul(2).min(64)
                } else {
                    3
                };
                let first = anchor.block().saturating_sub(lead);
                let mut job = renderer.start_window_layout(
                    self.source.clone(),
                    self.folder.clone(),
                    self.width,
                    theme.clone(),
                    first,
                );
                let scroll =
                    renderer.measure_window(&mut job, Some(anchor), self.height + OVERSCAN);
                self.temporary = Some(LocalView {
                    layout: LocalLayout::Resize(Box::new(job)),
                    first,
                    scroll,
                });
            }
        }
        let local = self.temporary.as_mut().unwrap();
        let next = (local.scroll + delta).max(0.0);
        if let LocalLayout::Resize(job) = &mut local.layout {
            renderer.measure_window(job, None, next + self.height + OVERSCAN);
        }
        local.scroll = next.min((local.layout().size()[1] - self.height).max(0.0));
    }

    /// A cache only suggests which bounded source range to measure. We verify
    /// its relative geometry before using the Scroll offset, then all input is
    /// applied against actual layout geometry, not any persisted number.
    pub fn accept_hint(&mut self, index: NavigationIndex, renderer: &Renderer, theme: &Theme) {
        let Some(target) = self.positioned_target else {
            return;
        };
        if self.indexed.is_some() || index.is_empty() || self.temporary.is_some() {
            return;
        }
        let wanted = target.min((index.height() - self.height).max(0.0));
        if wanted <= self.height {
            return;
        }
        let first = index
            .block_at(wanted)
            .unwrap_or(index.len() - 1)
            .saturating_sub(2);
        let end = index
            .block_at(wanted + self.height + OVERSCAN)
            .map_or(index.len(), |block| block + 1);
        if !self.source.navigation_window_is_small(first..end) {
            return;
        }
        let measured = renderer.layout_reader_window(
            &self.source,
            self.folder.as_deref(),
            self.width,
            theme,
            first..end,
        );
        let shift = index.block_bounds(first).unwrap().start - measured.block_top(0).unwrap_or(0.0);
        let consistent = (first..end).enumerate().all(|(local, source)| {
            index
                .block_bounds(source)
                .zip(measured.block_bounds(local))
                .is_some_and(|(stored, real)| {
                    (stored.start - real.start - shift).abs() < 1.0
                        && (stored.end - real.end - shift).abs() < 1.0
                })
        });
        let scroll = wanted - shift;
        let bottom = if end == index.len() {
            measured.size()[1]
        } else {
            measured.content_bottom()
        };
        if consistent && scroll >= 0.0 && scroll + self.height <= bottom + 0.5 {
            self.temporary = Some(LocalView {
                layout: LocalLayout::Cached(measured),
                first,
                scroll,
            });
            self.positioned_target = None;
        }
    }

    fn position_linear(&mut self) -> bool {
        let Some(target) = self.positioned_target else {
            return false;
        };
        let Some(index) = self.index() else {
            return false;
        };
        if self.indexed.is_none() && index.content_bottom() < target + self.height {
            return false;
        }
        self.scroll = target.min((index.size()[1] - self.height).max(0.0));
        self.positioned_target = None;
        true
    }

    /// Leave the old view in place until a bounded local layout can show the source target.
    #[cfg(feature = "linux-accessibility")]
    pub fn reveal(&mut self, anchor: ViewportAnchor) {
        self.positioned_target = None;
        self.reveal = Some(Reveal { anchor, measured: None });
    }

    #[cfg(feature = "linux-accessibility")]
    pub fn cancel_reveal(&mut self) {
        self.reveal = None;
    }

    #[cfg(feature = "linux-accessibility")]
    fn advance_reveal(&mut self, renderer: &Renderer, theme: &Theme) -> Option<(bool, bool)> {
        if self.width == 0.0 || self.height <= 0.0 {
            return None;
        }
        let mut reveal = self.reveal.take()?;
        let anchor = reveal.anchor;
        if let Some(index) = self.index() {
            if let Some(y) = index.measured_viewport_offset(anchor).filter(|y| {
                self.indexed.is_some() || index.content_bottom() >= y + self.height
            }) {
                self.scroll = y.clamp(0.0, (index.size()[1] - self.height).max(0.0));
                self.temporary = None;
                return Some((self.indexing.is_some(), true));
            }
        }
        let first = anchor.block();
        let mut local = reveal.measured.take().filter(|(width, _)| *width == self.width)
            .map_or_else(|| LocalView {
                layout: LocalLayout::Resize(Box::new(renderer.start_window_layout(
                    self.source.clone(), self.folder.clone(), self.width, theme.clone(), first,
                ))),
                first,
                scroll: 0.0,
            }, |(_, local)| local);
        let LocalLayout::Resize(job) = &mut local.layout else {
            unreachable!("a source reveal uses an incremental window");
        };
        let target = |layout: &Layout| layout.measured_viewport_offset_from(anchor, first);
        let complete = renderer.advance_window(job, Duration::from_millis(3), |layout| {
            target(layout).is_some_and(|y| layout.content_bottom() >= y + self.height + OVERSCAN)
        });
        let layout = job.measured();
        if let Some(y) = target(layout).filter(|y| {
            complete || layout.content_bottom() >= y + self.height + OVERSCAN
        }) {
            local.scroll = y.clamp(0.0, (layout.size()[1] - self.height).max(0.0));
            self.temporary = Some(local);
            return Some((self.indexing.is_some(), true));
        }
        if !complete {
            reveal.measured = Some((self.width, local));
            self.reveal = Some(reveal);
            return Some((true, false));
        }
        Some((self.indexing.is_some(), false))
    }

    fn start_index(&mut self, renderer: &Renderer, theme: &Theme) {
        self.reflow_at = None;
        self.indexing = Some(
            self.reuse
                .take()
                .and_then(|(_, old)| renderer.start_reflow_job(&old, self.width))
                .unwrap_or_else(|| {
                    renderer.start_layout_job(
                        self.source.clone(),
                        self.folder.clone(),
                        self.width,
                        theme.clone(),
                    )
                }),
        );
    }

    pub fn reflow_at(&self) -> Option<Instant> {
        self.reflow_at
    }

    #[cfg(feature = "syntax")]
    pub fn prefetch_visible(&mut self, theme: &Theme) {
        if let Some(first) = self.view().map(|v| v.first + v.layout.block_at(v.scroll)) {
            self.prefetch.near(&self.source, first, theme);
        }
    }

    pub fn sync_resize_colors(&mut self) -> bool {
        let first = std::mem::take(&mut self.colored_resize_frame);
        first || self.temporary.is_some()
    }

    /// Run one short index slice, returning whether to continue and repaint.
    pub fn advance(&mut self, renderer: &Renderer, theme: &Theme) -> (bool, bool) {
        self.advance_at(renderer, theme, Instant::now())
    }

    fn advance_at(&mut self, renderer: &Renderer, theme: &Theme, now: Instant) -> (bool, bool) {
        #[cfg(feature = "linux-accessibility")]
        if let Some(progress) = self.advance_reveal(renderer, theme) {
            return progress;
        }
        if let Some(deadline) = self.reflow_at {
            if now < deadline {
                return (false, false);
            }
            self.start_index(renderer, theme);
        }
        let Some(job) = &mut self.indexing else {
            return (false, false);
        };
        if let Some(layout) = renderer.advance_layout_job(job, Duration::from_millis(3)) {
            self.indexing = None;
            self.indexed = Some(layout);
        }
        let handoff = self.temporary.as_ref().and_then(|local| {
            let next = self.index()?;
            let anchor = local
                .layout()
                .viewport_anchor(local.scroll)?
                .with_block_base(local.first)?;
            let y = next.measured_viewport_offset(anchor)?;
            (self.indexed.is_some() || next.content_bottom() >= y + self.height).then_some(y)
        });
        if let Some(y) = handoff {
            self.colored_resize_frame = true;
            self.temporary = None;
            self.scroll = y.max(0.0);
        } else if self.indexed.is_some() && self.temporary.take().is_some() {
            // Empty documents have no source anchor. A settled layout must
            // still release their preview rather than keep using it forever.
            self.scroll = 0.0;
        }
        let positioned = self.position_linear();
        let more = self.indexing.is_some();
        (more, handoff.is_some() || positioned || !more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_and_progress_keep_the_source_position() {
        let renderer = Renderer::default();
        let theme = Theme::dark();
        let text = (0..140)
            .map(|i| format!("Row {i}. {}\n\n", "wrap words ".repeat(9)))
            .collect::<String>();
        let mut page = Page::new(&text, None);
        page.fit(&renderer, &theme, [360., 220.]);
        while page.advance(&renderer, &theme).0 {}
        for _ in 0..4 {
            page.scroll(190., &renderer, &theme);
        }
        page.fit(&renderer, &theme, [360., 220.]);
        let block = |page: &Page| {
            let view = page.view().unwrap();
            view.first + view.layout.block_at(view.scroll)
        };
        let before = block(&page);
        assert!(before > 0);
        page.fit(&renderer, &theme, [660., 300.]);
        assert_eq!(block(&page), before);
        assert!(page.view().unwrap().layout.content_bottom() >= page.view().unwrap().scroll + 300.);
        let deadline = page.reflow_at().unwrap();
        assert_eq!(
            page.advance_at(&renderer, &theme, deadline - Duration::from_millis(1)),
            (false, false)
        );
        assert!(page.indexing.is_none());
        while page.advance_at(&renderer, &theme, deadline).0 {}
        assert_eq!(block(&page), before);
        assert!(page.temporary.is_none());
    }
    #[test]
    fn reversing_to_settled_width_skips_rebuilding_and_releases_preview() {
        let renderer = Renderer::default();
        let theme = Theme::dark();
        let text = "A line to wrap with some 中文 and an adjacent word. ".repeat(8) + "\n\n";
        let mut page = Page::new(&text.repeat(500), None);
        page.fit(&renderer, &theme, [520., 420.]);
        while page.advance(&renderer, &theme).0 {}
        page.scroll(420., &renderer, &theme);
        page.scroll(420., &renderer, &theme);
        page.fit(&renderer, &theme, [520., 420.]);
        let anchor = |page: &Page| {
            let view = page.view().unwrap();
            view.first + view.layout.block_at(view.scroll)
        };
        let before = anchor(&page);
        assert!(before > 0);
        for width in [604., 481., 697.] {
            page.fit(&renderer, &theme, [width, 380.]);
            assert_eq!(anchor(&page), before);
            assert!(page.reflow_at().is_some());
            assert!(page.indexing.is_none());
            assert_eq!(page.reuse.as_ref().unwrap().0, 520.);
        }
        page.fit(&renderer, &theme, [520., 420.]);
        assert_eq!(anchor(&page), before);
        assert!(page.settled());
        assert!(page.temporary.is_none());
        assert!(page.reflow_at().is_none());
    }
}
