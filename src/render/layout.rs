//! Build a reusable, width-dependent display list without creating a window.
mod anchor;
#[cfg(feature = "syntax")]
mod highlight;
mod viewport;
pub use anchor::ViewportAnchor;
mod pass;
#[cfg(feature = "syntax")]
mod prefetch;
mod reuse;
pub use pass::{LayoutJob, WindowLayout};
#[cfg(feature = "syntax")]
pub use prefetch::HighlightPrefetch;
pub(super) use reuse::TextGeometry;

use super::compact::{Pool, Source};
use super::event::{Event, EventHandler, NoticeStatus};
use super::fonts::FontSet;
use super::paragraph::{self, Content};
use super::supplement::{self, Extra};
use crate::core::SharedBlock;
use crate::core::{ImageSpec, Kind};
use crate::Theme;
use pulldown_cmark::Alignment;
use skia_safe::{Color, Rect};
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(feature = "syntax")]
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

pub struct Renderer {
    identity: Arc<()>,
    font_generation: Arc<()>,
    fonts: FontSet,
    image_loader: Option<Arc<dyn super::ImageLoader>>,
    event_handler: Option<EventHandler>,
}
pub struct Layout {
    input: Option<pass::LayoutInput>,
    navigation_complete: bool,
    has_image_geometry: bool,
    width: f32,
    height: f32,
    content_width: f32,
    pub(crate) blocks: Vec<BlockPaint>,
    background: Color,
    pub(crate) selectable: bool,
    pub(super) accessibility_code_copy: Option<Box<str>>,
    events: Option<EventHandler>,
    pub(super) fonts: FontSet,
    pub(super) paragraph_pool: Pool,
    pub(crate) viewport: RefCell<ViewportState>,
    #[cfg(feature = "syntax")]
    highlights: highlight::Inbox,
}

/// 已离开可视区但仍保留在缓存里的高亮结果。
#[derive(Default)]
pub(crate) struct ViewportState {
    pub(crate) cache: HashMap<usize, Content>,
    #[cfg(feature = "syntax")]
    order: VecDeque<usize>,
}

/// Geometry and text of a code block, for host actions such as copying.
#[derive(Clone, Copy, Debug)]
pub struct CodeBlock<'a> {
    pub index: usize,
    pub bounds: Rect,
    pub text: &'a str,
    pub language: Option<&'a str>,
}

impl CodeBlock<'_> {
    /// 构造点击代码块复制按钮时应派发的操作事件。
    pub fn copy_event(&self) -> Event {
        Event::CodeCopy {
            index: self.index,
            language: self.language.map(str::to_owned),
            text: self.text.to_owned(),
        }
    }
}

/// A decoded image and its scaled document bounds, for host selection or copying.
#[derive(Clone, Copy, Debug)]
pub struct Picture<'a> {
    pub index: usize,
    pub bounds: Rect,
    pub image: &'a skia_safe::Image,
}

type PlacedText = (Content, [f32; 2]);

pub(crate) struct BlockPaint {
    pub(crate) origin: [f32; 2],
    pub(crate) top: f32,
    pub(crate) bottom: f32,
    pub(crate) panel: Option<Rect>,
    pub(crate) accent: Option<Rect>,
    // Decoration is rare; plain paragraphs shouldn't reserve two full text records.
    pub(crate) marker: Option<Box<PlacedText>>,
    pub(crate) title: Option<Box<PlacedText>>,
    pub(crate) content: Option<Content>,
    pub(crate) is_code: bool,
    code_language: Option<String>,
    pub(crate) extra: Option<Extra>,
    pub(crate) heading_rule: Option<(Rect, Color)>,
    pub(crate) code_header_line: Option<Rect>,
    #[cfg(feature = "syntax")]
    pub(crate) code_source: Option<CodeSource>,
    image: Option<ImageSpec>,
    pub(crate) task: Option<(Rect, bool)>,
}

/// 供可视区后台高亮后重新排版的代码块来源信息。
#[cfg(feature = "syntax")]
pub(crate) struct CodeSource {
    pub(crate) block: SharedBlock,
    pub(crate) width: f32,
}

impl Default for Renderer {
    fn default() -> Self {
        let fonts = FontSet::default();
        Self {
            identity: Arc::new(()),
            font_generation: Arc::new(()),
            fonts,
            image_loader: None,
            event_handler: None,
        }
    }
}

impl Renderer {
    /// Replace all configured fonts atomically for subsequent layouts. Existing
    /// layouts, incremental passes, and their viewport caches retain their fonts.
    pub fn set_font_config(
        &mut self,
        config: &crate::FontConfig,
    ) -> Result<(), crate::FontConfigError> {
        let fonts = FontSet::configured(config)?;
        self.fonts = fonts;
        self.font_generation = Arc::new(());
        Ok(())
    }

    pub fn with_font_config(
        mut self,
        config: &crate::FontConfig,
    ) -> Result<Self, crate::FontConfigError> {
        self.set_font_config(config)?;
        Ok(self)
    }

    pub fn clear_font_config(&mut self) {
        if self.fonts.resolved.is_some() {
            self.fonts = FontSet::default();
            self.font_generation = Arc::new(());
        }
    }

    /// Include this in a host's persistent layout fingerprint. None has no
    /// stable environment key; a host using configured fonts should not read
    /// a disk coordinate hint in this case. A default/unconfigured renderer
    /// can retain the host's existing font environment key.
    pub fn font_cache_fingerprint(&self) -> Option<[u8; 16]> {
        self.fonts.resolved.as_ref()?.persistent_key
    }

    pub fn has_font_config(&self) -> bool {
        self.fonts.resolved.is_some()
    }

    /// 注入自定义图片加载器；启用后优先于内置的同目录本地图片读取。
    pub fn with_image_loader(mut self, loader: Arc<dyn super::ImageLoader>) -> Self {
        self.image_loader = Some(loader);
        self
    }

    /// 注册事件回调；布局通知、点击操作与宿主主动派发的事件都会回调到这里。
    pub fn with_event_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(&Event) + Send + Sync + 'static,
    {
        self.event_handler = Some(Arc::new(handler));
        self
    }

    fn emit(&self, event: Event) {
        if let Some(handler) = &self.event_handler {
            handler(&event);
        }
    }

    fn image_extra(
        &self,
        spec: &ImageSpec,
        align: Alignment,
        root: Option<&Path>,
        available: f32,
    ) -> Option<Extra> {
        let image = if let Some(loader) = &self.image_loader {
            loader.load(&spec.dest)?
        } else {
            supplement::image(root?, &spec.dest)?
        };
        supplement::scale_image(image, spec.width, spec.height, available, align)
    }

    fn basic(
        &self,
        fonts: &FontSet,
        block: &SharedBlock,
        y: f32,
        margin: f32,
        width: f32,
        theme: &Theme,
        pool: &Pool,
        reused: Option<TextGeometry>,
    ) -> BlockPaint {
        let step = theme.list_indent;
        let placement = reuse::BlockWidth::new(block, margin, width, theme);
        let (x, area, pad) = (placement.x, placement.area, placement.pad);
        let mut out = BlockPaint::new([x, y]);
        if matches!(block.kind, Kind::Rule) {
            out.accent = Some(Rect::from_xywh(x, y + 4.0, area, theme.rule_width));
            out.bottom = y + 10.0;
            return out;
        }
        let fenced = matches!(block.kind, Kind::Code);
        let heading = match block.kind {
            Kind::Heading(ref heading) => Some(heading.level),
            _ => None,
        };
        out.is_code = fenced;
        out.code_language = block.language.clone();
        let shape_width = placement.content();
        // 初始布局先按纯色排版，可视区语法高亮在后台完成后替换为着色版本。
        let source = || Source::Block {
            block: block.clone(),
            align: block.align,
            inline: false,
        };
        let content = if let Some((geometry, pool)) = reused.zip(pool.as_ref()) {
            Content::from_text_geometry(geometry, block, pool, shape_width, source())
        } else {
            let mut content = paragraph::shape_plain(fonts, block, theme, shape_width);
            content.park(pool, shape_width, source);
            content
        };
        #[cfg(feature = "syntax")]
        if fenced && super::syntax::can_highlight(block.language.as_deref()) {
            out.code_source = Some(CodeSource {
                block: block.clone(),
                width: shape_width,
            });
        }
        let header = if fenced && theme.code_toolbar_enabled {
            theme
                .code_header_height
                .max(theme.code_copy.header_height())
                .max(theme.code_title.header_height())
        } else {
            0.0
        };
        out.origin = [x + pad, y + pad + header];
        out.bottom = y
            + header
            + content.height().max(if block.marker.is_some() {
                theme.body.line
            } else {
                0.0
            })
            + 2.0 * pad;
        if fenced {
            out.panel = Some(Rect::from_ltrb(x, y, x + area, out.bottom));
            if header > 0.0 {
                let line_y = y + header + theme.code_padding * 0.5;
                out.code_header_line =
                    Some(Rect::from_xywh(x + 1.0, line_y, (area - 2.0).max(0.0), 1.0));
            }
            if theme.code_toolbar_enabled && theme.code_title.enabled {
                let label = theme.code_title.label(block.language.as_deref());
                let mut title = paragraph::code_title_content(fonts, label, area, theme);
                title.park(pool, area, || Source::CodeTitle);
                out.title = Some(Box::new((
                    title,
                    [x + theme.code_title.inset.max(0.0), y + 6.0],
                )));
            }
        }
        if block.quotes > 0 {
            out.accent = Some(Rect::from_ltrb(
                x,
                y,
                x + theme.quote_rule_width,
                out.bottom,
            ));
        }
        if block.quotes == 0 && matches!(heading, Some(1 | 2)) {
            if let Some(color) = theme.heading_rule {
                let gap = theme.heading_rule_gap.max(0.0);
                out.heading_rule = Some((Rect::from_xywh(x, out.bottom + gap, area, 1.0), color));
                out.bottom += gap + 1.0;
            }
        }
        if let Some(marker) = &block.marker {
            match marker.checked {
                Some(checked) => {
                    let size = 15.0_f32.min((theme.body.size + 1.0).max(12.0));
                    let left = (x - step).max(margin);
                    let top = out.origin[1] + (theme.body.line - size).max(0.0) * 0.5;
                    out.task = Some((Rect::from_xywh(left, top, size, size), checked));
                }
                None => {
                    let label = marker.ordinal.map_or_else(|| "•".into(), |n| format!("{n}."));
                    let style = paragraph::marker_style(theme);
                    let mut p = paragraph::plain_content(fonts, &label, &style, width);
                    p.park(pool, width, || Source::Marker);
                    let dx = if label.ends_with('.') {
                        step.max(p.intrinsic_width() + 4.0)
                    } else {
                        step
                    };
                    let pos = [(x - dx).max(margin), y];
                    out.marker = Some(Box::new((p, pos)));
                }
            }
        }
        out.content = Some(content);
        out
    }
}

impl Layout {
    /// Export compact navigation hints from a completed, full-document layout.
    /// Partial windows, unfinished jobs and layouts with image geometry return None.
    pub fn navigation_index(&self) -> Option<crate::navigation::NavigationIndex> {
        if !self.navigation_complete || self.has_image_geometry {
            return None;
        }
        crate::navigation::NavigationIndex::new(
            self.height,
            self.blocks.iter().map(|block| [block.top, block.bottom]),
        )
    }

    /// Top position of a block in this layout.
    pub fn block_top(&self, index: usize) -> Option<f32> {
        self.blocks.get(index).map(|block| block.top)
    }

    /// Top and bottom of a block that this layout has actually measured.
    pub fn block_bounds(&self, index: usize) -> Option<std::ops::Range<f32>> {
        self.blocks.get(index).map(|block| block.top..block.bottom)
    }

    /// Index of the first block at or below this vertical position.
    pub fn block_at(&self, y: f32) -> usize {
        self.blocks.partition_point(|block| block.bottom <= y)
    }

    /// 向宿主注册的回调派发一个事件。
    pub fn emit(&self, event: Event) {
        if let Some(handler) = &self.events {
            handler(&event);
        }
    }

    /// 派发一条通知：成功、失败或错误信息。
    pub fn notify(&self, status: NoticeStatus, message: impl Into<String>) {
        self.emit(Event::Notice {
            status,
            message: message.into(),
        });
    }

    /// 命中点击位置的操作并派发事件；同时返回事件便于宿主直接处理。
    pub fn click(&self, point: [f32; 2]) -> Option<Event> {
        self.click_with_block_base(point, 0)
    }

    /// Dispatch a hit from a locally numbered viewport using document block numbers.
    #[doc(hidden)]
    pub fn click_with_block_base(&self, point: [f32; 2], first: usize) -> Option<Event> {
        let event = if let Some(picture) = self.picture_at(point) {
            let spec = self
                .blocks
                .get(picture.index)
                .and_then(|block| block.image.as_ref());
            Event::ImageClick {
                index: first.checked_add(picture.index)?,
                dest: spec.map_or_else(String::new, |spec| spec.dest.clone()),
                alt: spec.map_or_else(String::new, |spec| spec.alt.clone()),
                bounds: picture.bounds,
            }
        } else if let Some((url, bounds)) = self.link_hit(point) {
            Event::LinkClick {
                url: url.to_owned(),
                bounds,
            }
        } else if let Some((index, checked, bounds)) = self.task_at(point) {
            Event::TaskClick {
                index: first.checked_add(index)?,
                checked,
                bounds,
            }
        } else {
            return None;
        };
        self.emit(event.clone());
        Some(event)
    }

    /// Return the local task block only when the point is inside the painted
    /// checkbox, not its label or the broader reader click padding.
    #[cfg(feature = "editor")]
    pub fn task_checkbox_at(&self, point: [f32; 2]) -> Option<usize> {
        use skia_safe::Contains;
        let (index, _, rect) = self.task_at(point)?;
        rect.contains(skia_safe::Point::from((point[0], point[1])))
            .then_some(index)
    }

    fn task_at(&self, point: [f32; 2]) -> Option<(usize, bool, Rect)> {
        use skia_safe::Contains;
        let index = self
            .blocks
            .partition_point(|block| block.bottom <= point[1]);
        let block = self.blocks.get(index)?;
        let (rect, checked) = block.task?;
        let hit = Rect::from_ltrb(
            rect.left - 4.0,
            rect.top - 2.0,
            rect.right + 4.0,
            rect.bottom + 2.0,
        );
        hit.contains(skia_safe::Point::from((point[0], point[1])))
            .then_some((index, checked, rect))
    }

    pub fn picture(&self, index: usize) -> Option<Picture<'_>> {
        let block = self.blocks.get(index)?;
        let Extra::Picture(image, bounds) = block.extra.as_ref()? else {
            return None;
        };
        Some(Picture {
            index,
            bounds: bounds.with_offset((block.origin[0], block.origin[1])),
            image,
        })
    }

    pub fn picture_at(&self, point: [f32; 2]) -> Option<Picture<'_>> {
        use skia_safe::Contains;
        let index = self
            .blocks
            .partition_point(|block| block.bottom <= point[1]);
        self.picture(index).filter(|p| {
            p.bounds
                .contains(skia_safe::Point::from((point[0], point[1])))
        })
    }

    /// Iterates code blocks that intersect a vertical viewport, in document coordinates.
    pub fn code_blocks(
        &self,
        visible: std::ops::Range<f32>,
    ) -> impl Iterator<Item = CodeBlock<'_>> {
        let start = self.blocks.partition_point(|b| b.bottom <= visible.start);
        self.blocks
            .iter()
            .enumerate()
            .skip(start)
            .take_while(move |(_, b)| b.top < visible.end)
            .filter_map(|(index, b)| {
                b.is_code.then_some(CodeBlock {
                    index,
                    bounds: b.panel?,
                    text: &b.content.as_ref()?.plain,
                    language: b.code_language.as_deref(),
                })
            })
    }
}

impl BlockPaint {
    fn new(origin: [f32; 2]) -> Self {
        Self {
            origin,
            top: origin[1],
            bottom: origin[1],
            panel: None,
            accent: None,
            marker: None,
            title: None,
            content: None,
            is_code: false,
            code_language: None,
            extra: None,
            heading_rule: None,
            code_header_line: None,
            #[cfg(feature = "syntax")]
            code_source: None,
            image: None,
            task: None,
        }
    }

    fn extra(origin: [f32; 2], extra: Extra) -> Self {
        Self {
            bottom: origin[1] + extra.height(),
            extra: Some(extra),
            ..Self::new(origin)
        }
    }
}

impl Layout {
    #[doc(hidden)]
    pub fn block_buffer_bytes(&self) -> usize {
        self.blocks.capacity() * std::mem::size_of::<BlockPaint>()
    }

    /// Internal diagnostics: span cache, queued/running sources, unclaimed result bytes, asset load.
    #[doc(hidden)]
    #[cfg(feature = "syntax")]
    pub fn highlight_diagnostics() -> ([usize; 3], Option<std::time::Duration>) {
        let (queued, ready) = highlight::bytes();
        ([super::syntax::cached_span_bytes(), queued, ready], super::syntax::asset_init_time())
    }

    /// Bottom of the currently measured content, excluding the outside margin.
    #[doc(hidden)]
    pub fn content_bottom(&self) -> f32 {
        self.blocks.last().map_or(0.0, |block| block.bottom)
    }

    pub fn size(&self) -> [f32; 2] {
        [self.width, self.height]
    }
    pub fn content_width(&self) -> f32 {
        self.content_width
    }

    pub fn background(&self) -> Color {
        self.background
    }
}

#[cfg(test)]
mod compact_tests {
    use super::*;
    use crate::ReaderDocument;
    use skia_safe::surfaces;

    #[test]
    fn widths_share_parsed_code_and_copyable_text() {
        let theme = Theme::dark();
        let doc = ReaderDocument::parse("```rust\nfn demo() { let x = 11; }\n```");
        let renderer = Renderer::default();
        let a = renderer.layout_reader(&doc, None, 320.0, &theme);
        let b = renderer.layout_reader(&doc, None, 680.0, &theme);
        let a_text = &a.blocks[0].content.as_ref().unwrap().plain;
        let b_text = &b.blocks[0].content.as_ref().unwrap().plain;
        assert!(Arc::ptr_eq(a_text, b_text));
        assert_eq!(&**a_text, "fn demo() { let x = 11; }");
        #[cfg(feature = "syntax")]
        assert!(Arc::ptr_eq(
            a_text,
            a.blocks[0]
                .code_source
                .as_ref()
                .unwrap()
                .block
                .display_text()
        ));
    }

    #[test]
    fn large_layout_keeps_offscreen_geometry_and_paints_only_the_current_frame() {
        let input = (0..400).map(|i| format!("### Row {i}\n\n**Bold** text with `code`, [example](https://example.invalid) and 表格。\n\n")).collect::<String>();
        let doc = ReaderDocument::parse(&input);
        let theme = Theme::dark();
        let renderer = Renderer::default();
        let layout = renderer.layout_reader(&doc, None, 420.0, &theme);
        let eager = renderer.layout_reader_window(&doc, None, 420.0, &theme, 0..doc.nodes.len());
        let pool = layout
            .paragraph_pool
            .as_ref()
            .expect("large documents use compact geometry");
        let before = layout.find("Row 399");
        assert_eq!(before.len(), 1);
        assert_eq!(
            pool.cached_count(),
            0,
            "text search must not shape offscreen text"
        );
        let [w, h] = eager.size();
        assert_eq!(layout.size(), [w, h]);
        let sample = |page: &Layout, offset: f32| {
            let mut s = surfaces::raster_n32_premul((420, 120)).unwrap();
            let c = s.canvas();
            c.clear(theme.background);
            c.translate((0.0, -offset));
            page.paint(c, offset..offset + 120.0, &theme);
            s.peek_pixels().unwrap().bytes().unwrap().to_vec()
        };
        for y in [0.0, (h - 120.0).max(0.0), 0.0] {
            assert_eq!(sample(&layout, y), sample(&eager, y));
            assert!((1..20).contains(&pool.cached_count()));
        }
        assert_eq!(
            layout.match_rects(&before[0]),
            eager.match_rects(&eager.find("Row 399")[0])
        );
        assert_eq!(
            layout.selected_text(before[0].from, before[0].to),
            "Row 399"
        );
    }
}
