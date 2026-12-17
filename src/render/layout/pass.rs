//! Synchronous and resumable passes share the same block measurement and geometry.
use super::reuse;
use super::{BlockPaint, Event, Layout, Renderer, ViewportAnchor, ViewportState};
use crate::core::{blocks::ReaderBlock, Block, Face, ImageSpec, Kind, Run, SharedBlock};
use crate::render::{
    compact::ParagraphPool,
    supplement::{self, Extra},
};
use crate::{Document, ParseOptions, ReaderDocument, Theme};
use pulldown_cmark::Alignment;
use std::{
    cell::RefCell,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

/// A resumable document layout. Keep it on the renderer thread and execute
/// short slices between viewport frames. Dropping it cancels unmeasured blocks.
pub struct LayoutJob {
    input: LayoutInput,
    remaining: Option<LayoutPass>,
}

impl LayoutJob {
    #[doc(hidden)]
    pub fn block_buffer_bytes(&self) -> usize {
        self.measured().map_or(0, Layout::block_buffer_bytes)
    }

    /// Interactive prefix already measured by this job. The same layout grows;
    /// its previously measured block and cell indices are unchanged.
    pub fn measured(&self) -> Option<&Layout> {
        self.remaining.as_ref().map(|pass| &pass.layout)
    }

    /// Stop the job but keep the measured prefix as a temporary view.
    pub fn into_measured(self) -> Option<Layout> {
        self.remaining.map(|pass| pass.layout)
    }
}

/// Measured view starting at a source block. Additional height can be added
/// without repeating already measured blocks or rows.
pub struct WindowLayout {
    input: LayoutInput,
    pass: LayoutPass,
    first: usize,
}

impl WindowLayout {
    pub fn measured(&self) -> &Layout {
        &self.pass.layout
    }
}

#[derive(Clone)]
pub(super) struct LayoutInput {
    renderer: Arc<()>,
    font_generation: Arc<()>,
    document: Arc<ReaderDocument>,
    root: Option<PathBuf>,
    theme: Theme,
}

struct LayoutPass {
    next: usize,
    end: usize,
    margin: f32,
    y: f32,
    announce: bool,
    table_open: bool,
    layout: Layout,
    cells: supplement::CellCache,
    reuse: reuse::WidthReuse,
}

impl Renderer {
    pub fn layout(&self, document: &Document, width: f32, theme: &Theme) -> Layout {
        let nodes = document
            .blocks
            .iter()
            .cloned()
            .map(|block| ReaderBlock::Basic(block.into()))
            .collect();
        self.layout_reader(
            &ReaderDocument {
                nodes,
                options: ParseOptions::default(),
            },
            None,
            width,
            theme,
        )
    }

    pub fn layout_reader(
        &self,
        doc: &ReaderDocument,
        root: Option<&Path>,
        width: f32,
        theme: &Theme,
    ) -> Layout {
        self.layout_reader_range(doc, root, width, theme, 0..doc.nodes.len(), true)
    }

    /// Lay out a consecutive block range without reporting a full document render.
    /// Useful for drawing a new viewport before the full-width index is rebuilt.
    pub fn layout_reader_window(
        &self,
        doc: &ReaderDocument,
        root: Option<&Path>,
        width: f32,
        theme: &Theme,
        blocks: Range<usize>,
    ) -> Layout {
        self.layout_reader_range(doc, root, width, theme, blocks, false)
    }

    fn layout_reader_range(
        &self,
        doc: &ReaderDocument,
        root: Option<&Path>,
        width: f32,
        theme: &Theme,
        blocks: Range<usize>,
        announce: bool,
    ) -> Layout {
        let mut pass = self.start_pass(doc, width, theme, blocks, announce);
        pass.layout.blocks.reserve_exact(pass.end - pass.next);
        self.scan_layout(doc, root, theme, &mut pass, None, |_| false);
        self.finish_pass(pass)
    }

    /// Start an initially unmeasured local viewport at a source block.
    pub fn start_window_layout(
        &self,
        document: Arc<ReaderDocument>,
        root: Option<PathBuf>,
        width: f32,
        theme: Theme,
        first: usize,
    ) -> WindowLayout {
        let end = document.nodes.len();
        let first = first.min(end);
        let pass = self.start_pass(&document, width, &theme, first..end, false);
        WindowLayout {
            input: LayoutInput {
                renderer: self.identity.clone(),
                font_generation: self.font_generation.clone(),
                document,
                root,
                theme,
            },
            pass,
            first,
        }
    }

    /// Extend a local layout through the view measured from the resolved source
    /// anchor, returning its new y. An anchor inside a table is not restored
    /// until its row is available. Use the renderer that started this pass.
    pub fn measure_window(
        &self,
        window: &mut WindowLayout,
        anchor: Option<ViewportAnchor>,
        height: f32,
    ) -> f32 {
        assert!(Arc::ptr_eq(&self.identity, &window.input.renderer));
        let anchor = anchor.filter(|anchor| anchor.block() >= window.first);
        let mut offset = anchor.is_none().then_some(0.0);
        self.scan_layout(
            &window.input.document,
            window.input.root.as_deref(),
            &window.input.theme,
            &mut window.pass,
            None,
            |layout| {
                if offset.is_none() {
                    offset = anchor
                        .and_then(|anchor| layout.measured_viewport_offset_from(anchor, window.first))
                        .map(|y| y.max(0.0));
                }
                offset.is_some_and(|y| layout.content_bottom() >= y + height)
            },
        );
        offset.unwrap_or(0.0)
    }

    /// Time-sliced extension of a local window, for document jumps whose
    /// target line or table row has not been measured yet. True at the end.
    #[doc(hidden)]
    pub fn advance_window(
        &self,
        window: &mut WindowLayout,
        budget: Duration,
        enough: impl FnMut(&Layout) -> bool,
    ) -> bool {
        assert!(Arc::ptr_eq(&self.identity, &window.input.renderer));
        self.scan_layout(
            &window.input.document,
            window.input.root.as_deref(),
            &window.input.theme,
            &mut window.pass,
            Some(budget),
            enough,
        );
        window.pass.next == window.pass.end
    }

    /// Start an incremental full document layout with the same geometry as
    /// `layout_reader`. Use the same renderer when advancing the job.
    pub fn start_layout_job(
        &self,
        document: Arc<ReaderDocument>,
        root: Option<PathBuf>,
        width: f32,
        theme: Theme,
    ) -> LayoutJob {
        let input = LayoutInput {
            renderer: self.identity.clone(),
            font_generation: self.font_generation.clone(),
            document,
            root,
            theme,
        };
        self.job_from_input(input, width)
    }

    /// Reflow only the width of a finished incremental layout. Its document, theme
    /// and assets root are unchanged. For other changes start a fresh layout job.
    pub fn start_reflow_job(&self, previous: &Layout, width: f32) -> Option<LayoutJob> {
        let input = previous.input.as_ref()?;
        if !Arc::ptr_eq(&self.identity, &input.renderer)
            || !Arc::ptr_eq(&self.font_generation, &input.font_generation)
        {
            return None;
        }
        let mut job = self.job_from_input(input.clone(), width);
        if let Some(pass) = job.remaining.as_mut().filter(|pass| pass.layout.paragraph_pool.is_some()) {
            pass.reuse = reuse::WidthReuse::new(
                previous,
                &input.document,
                pass.layout.width,
                pass.margin,
                &input.theme,
            );
        }
        Some(job)
    }

    fn job_from_input(&self, input: LayoutInput, width: f32) -> LayoutJob {
        let mut pass = self.start_pass(
            &input.document,
            width,
            &input.theme,
            0..input.document.nodes.len(),
            true,
        );
        // Reserve the full array only after the first viewport is available.
        pass.layout.blocks = Vec::with_capacity(pass.end.min(64));
        LayoutJob {
            input,
            remaining: Some(pass),
        }
    }

    /// Measure at least one block or table row, then yield once the time budget
    /// is reached. A single native paragraph or table row is atomic.
    pub fn advance_layout_job(&self, job: &mut LayoutJob, budget: Duration) -> Option<Layout> {
        let pass = job.remaining.as_mut()?;
        if pass.layout.blocks.capacity() < pass.end {
            pass.layout.blocks.reserve_exact(pass.end - pass.layout.blocks.len());
        }
        self.step_layout_job(job, Some(budget), None)
    }

    /// Measure enough of the first viewport without starting a second pass.
    /// Keep its newly shaped paragraphs in the ordinary bounded paint cache.
    pub fn layout_job_through(&self, job: &mut LayoutJob, bottom: f32) -> Option<Layout> {
        let pool = job.remaining.as_ref()?.layout.paragraph_pool.clone();
        if let Some(pool) = &pool {
            pool.keep_measured.set(true);
        }
        let complete = self.step_layout_job(job, None, Some(bottom));
        if let Some(pool) = pool {
            pool.keep_measured.set(false);
        }
        complete
    }

    fn step_layout_job(
        &self,
        job: &mut LayoutJob,
        budget: Option<Duration>,
        bottom: Option<f32>,
    ) -> Option<Layout> {
        let pass = job.remaining.as_mut()?;
        self.scan_layout(
            &job.input.document,
            job.input.root.as_deref(),
            &job.input.theme,
            pass,
            budget,
            |layout| bottom.is_some_and(|bottom| layout.content_bottom() >= bottom),
        );
        if pass.next == pass.end {
            let mut layout = self.finish_pass(job.remaining.take().unwrap());
            layout.input = Some(job.input.clone());
            Some(layout)
        } else {
            None
        }
    }

    fn start_pass(
        &self,
        doc: &ReaderDocument,
        width: f32,
        theme: &Theme,
        blocks: Range<usize>,
        announce: bool,
    ) -> LayoutPass {
        let start = blocks.start.min(doc.nodes.len());
        let end = blocks.end.clamp(start, doc.nodes.len());
        let emit = |event| {
            if announce {
                self.emit(event);
            }
        };
        let width = if width.is_finite() {
            width.clamp(96.0, 8192.0)
        } else {
            emit(Event::RenderFailed {
                message: "Invalid width; using 600".into(),
            });
            600.0
        };
        emit(Event::RenderStarted { width });
        let margin = theme.margin.min(width / 4.0);
        let compact = announce
            && doc.nodes[start..end]
                .iter()
                .map(|node| match node {
                    ReaderBlock::Table(t) => t.rows.len().saturating_mul(t.align.len().max(1)),
                    _ => 1,
                })
                .take(256)
                .sum::<usize>()
                >= 256;
        let pool = compact.then(|| ParagraphPool::new(self.fonts.clone(), theme.clone()));

        let layout = Layout {
            input: None,
            navigation_complete: false,
            has_image_geometry: false,
            width,
            height: margin * 2.0,
            content_width: width,
            blocks: Vec::new(),
            background: theme.background,
            selectable: theme.selection.enabled,
            accessibility_code_copy: if theme.code_toolbar_enabled {
                theme.code_copy.accessibility_label().map(Box::from)
            } else {
                None
            },
            events: self.event_handler.clone(),
            fonts: self.fonts.clone(),
            paragraph_pool: pool,
            viewport: RefCell::new(ViewportState::default()),
            #[cfg(feature = "syntax")]
            highlights: super::highlight::Inbox::new(self.event_handler.clone()),
        };
        LayoutPass {
            next: start,
            end,
            margin,
            y: margin,
            announce,
            table_open: false,
            layout,
            cells: supplement::CellCache::default(),
            reuse: reuse::WidthReuse::default(),
        }
    }

    fn scan_layout(
        &self,
        doc: &ReaderDocument,
        root: Option<&Path>,
        theme: &Theme,
        pass: &mut LayoutPass,
        budget: Option<Duration>,
        mut enough: impl FnMut(&Layout) -> bool,
    ) {
        let started = budget.map(|_| Instant::now());
        let (width, margin) = (pass.layout.width, pass.margin);
        let pool = pass.layout.paragraph_pool.clone();
        let fonts = pass.layout.fonts.clone();
        let pool = &pool;
        let announce = pass.announce;
        let emit = |event| {
            if announce {
                self.emit(event);
            }
        };
        let paint_image = |spec: &ImageSpec, align: Alignment, y: f32| -> BlockPaint {
            let available = width - 2.0 * margin;
            let extra = self.image_extra(spec, align, root, available);
            if let Some(extra) = extra {
                emit(Event::ImageLoaded {
                    dest: spec.dest.clone(),
                });
                let mut paint = BlockPaint::extra([margin, y], extra);
                paint.image = Some(spec.clone());
                return paint;
            }
            emit(Event::ImageLoadFailed {
                dest: spec.dest.clone(),
            });
            let alt = if spec.alt.is_empty() {
                "未加载图片"
            } else {
                &spec.alt
            };
            self.basic(
                &fonts,
                &SharedBlock::from(Block {
                    align,
                    runs: vec![Run {
                        text: format!("[{alt}]"),
                        face: Face {
                            italic: true,
                            ..Face::default()
                        },
                        link: None,
                    link_start: false,
                        strike: false,
                    }],
                    ..Block::default()
                }),
                y,
                margin,
                width,
                theme,
                pool,
                None,
            )
        };
        if !pass.layout.blocks.is_empty() && enough(&pass.layout) {
            return;
        }
        let mut reached = |pass: &LayoutPass| {
            enough(&pass.layout)
                || started.zip(budget).is_some_and(|(start, limit)| start.elapsed() >= limit)
        };
        while pass.next < pass.end {
            let i = pass.next;
            let node = &doc.nodes[i];
            let mut y = pass.y;
            let (paint, gap) = match node {
                ReaderBlock::Basic(block) => {
                    if let Kind::Image(spec) = &block.kind {
                        pass.layout.has_image_geometry = true;
                        (paint_image(spec, block.align, y), theme.paragraph_gap)
                    } else {
                        if i > 0 && matches!(block.kind, Kind::Heading(_)) {
                            y += theme.heading_top;
                        }
                        let gap = match block.kind {
                            Kind::Heading(_) => theme.heading_bottom,
                            _ if matches!(doc.nodes.get(i+1), Some(ReaderBlock::Basic(b)) if b.depth > 0) => {
                                theme.item_gap
                            }
                            _ => theme.paragraph_gap,
                        };
                        (
                            self.basic(&fonts, block, y, margin, width, theme, pool, pass.reuse.at(i)),
                            gap,
                        )
                    }
                }
                ReaderBlock::Table(table) => {
                    if !pass.table_open {
                        pass.layout.blocks.push(BlockPaint::extra([margin, y], Extra::Table(Vec::new())));
                        pass.table_open = true;
                    }
                    let paint = pass.layout.blocks.last_mut().expect("open table block");
                    let Some(Extra::Table(rows)) = &mut paint.extra else { unreachable!() };
                    if let Some(row) = table.rows.get(rows.len()) {
                        let row_y = rows.last().map_or(0.0, |r| r.rect.bottom);
                        rows.push(supplement::table_row(
                            &fonts, table, row, row_y, &mut pass.cells, pool,
                            width - 2.0 * margin, theme, doc.options,
                        ));
                        paint.bottom = y + rows.last().unwrap().rect.bottom;
                    }
                    pass.layout.height = paint.bottom + margin;
                    if let Some(row) = rows.first() {
                        pass.layout.content_width = pass.layout.content_width.max(paint.origin[0] + row.rect.width() + margin);
                    }
                    if rows.len() == table.rows.len() {
                        pass.y = paint.bottom + theme.paragraph_gap;
                        pass.next += 1;
                        pass.table_open = false;
                    }
                    if reached(pass) { break; }
                    continue;
                }
                ReaderBlock::Image(image) => {
                    pass.layout.has_image_geometry = true;
                    (paint_image(&image.spec, image.align, y), theme.paragraph_gap)
                },
            };
            pass.y = paint.bottom + gap;
            pass.layout.height = paint.bottom + margin;
            let extent = paint.content.as_ref().map_or(0.0, |c| c.width())
                .max(paint.extra.as_ref().map_or(0.0, Extra::width));
            pass.layout.content_width = pass.layout.content_width.max(paint.origin[0] + extent + margin);
            pass.layout.blocks.push(paint);
            pass.next += 1;
            if reached(pass) { break; }
        }
    }

    fn finish_pass(&self, mut pass: LayoutPass) -> Layout {
        if pass.announce {
            pass.layout.navigation_complete = true;
            self.emit(Event::Rendered { width: pass.layout.width, height: pass.layout.height });
        }
        pass.layout
    }
}
