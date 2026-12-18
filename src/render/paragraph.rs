//! Shaping, positioning, painting and hit-testing share one Skia paragraph per text region.
#[cfg(not(all(target_os = "emscripten", feature = "web-host-glyphs")))]
mod inline_padding;
#[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
#[path = "paragraph/web_slots.rs"]
mod inline_padding;
#[cfg(all(test, target_os = "windows", feature = "editor"))]
mod windows_weight_test;

use super::compact::{Cold, ParagraphPool, Pool, Source};
use super::fonts::{FontSet, RunWriter};
use super::layout::TextGeometry;
#[cfg(feature = "syntax")]
use super::syntax;
use crate::core::{Face, Kind, Script, SharedBlock};
use crate::{Theme, Type};
use inline_padding::Offsets;
use pulldown_cmark::Alignment;
use skia_safe::{
    Canvas, Color, Color4f, FontStyle, Paint, Rect,
    textlayout::{
        Paragraph, ParagraphBuilder, ParagraphStyle, RectHeightStyle, RectWidthStyle, TextAlign,
        TextDecoration, TextStyle,
    },
};
use std::ops::Range;
use std::{rc::Rc, sync::Arc};

enum Backing {
    Native(Paragraph),
    Geometry(Box<Cold>),
}

pub struct Content {
    backing: Backing,
    width: f32,
    height: f32,
    intrinsic_width: f32,
    single_line: bool,
    pub plain: Arc<str>,
    inline_padding: Option<Box<Offsets>>,
    pub links: Vec<(Range<usize>, String)>,
    underlines: Vec<(Rect, Color)>,
    backgrounds: Vec<(Rect, Color, f32)>,
}

impl Content {
    fn new(
        text: Paragraph,
        plain: Arc<str>,
        links: Vec<(Range<usize>, String)>,
        inline_padding: Option<Box<Offsets>>,
        underlines: Vec<(Rect, Color)>,
        backgrounds: Vec<(Rect, Color, f32)>,
    ) -> Self {
        Self {
            width: text.max_width(),
            height: text.height(),
            intrinsic_width: text.max_intrinsic_width(),
            single_line: text.line_number() == 1,
            backing: Backing::Native(text),
            plain,
            inline_padding,
            links,
            underlines,
            backgrounds,
        }
    }

    fn has_host_glyphs(&self) -> bool {
        #[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
        if self.inline_padding.as_ref().is_some_and(|offsets| offsets.has_glyphs()) { return true; }
        false
    }

    pub(super) fn reusable_geometry(&self, width: f32, hard_lines: bool) -> Option<TextGeometry> {
        let intrinsic_width = self.intrinsic_width;
        // Code can have multiple hard lines; if the widest fits, none rewrap.
        ((self.single_line || hard_lines)
            && intrinsic_width.is_finite()
            && intrinsic_width.ceil() + 1.0 <= self.width.min(width.floor())
            && self.links.is_empty()
            && self.underlines.is_empty()
            && self.backgrounds.is_empty()
            && !self.has_host_glyphs())
        .then_some(TextGeometry {
            height: self.height,
            intrinsic_width,
            single_line: self.single_line,
        })
    }

    pub(super) fn from_text_geometry(
        geometry: TextGeometry,
        block: &SharedBlock,
        pool: &Rc<ParagraphPool>,
        width: f32,
        source: Source,
    ) -> Self {
        let plain = Arc::clone(block.display_text());
        Self {
            backing: Backing::Geometry(Box::new(Cold::new(
                Rc::clone(pool),
                source,
                width,
                plain.len(),
            ))),
            // The paragraph builder uses Skia's default width rounding.
            width: width.floor(),
            height: geometry.height,
            intrinsic_width: geometry.intrinsic_width,
            single_line: geometry.single_line,
            plain,
            inline_padding: None,
            links: Vec::new(),
            underlines: Vec::new(),
            backgrounds: Vec::new(),
        }
    }

    pub(super) fn park(&mut self, pool: &Pool, width: f32, source: impl FnOnce() -> Source) {
        if let Some(pool) = pool {
            let cold = Box::new(Cold::new(Rc::clone(pool), source(), width, self.plain.len()));
            let former = std::mem::replace(&mut self.backing, Backing::Geometry(cold));
            if pool.keep_measured.get() {
                if let (Backing::Native(text), Backing::Geometry(cold)) = (former, &self.backing) {
                    cold.seed(text);
                }
            }
        }
    }

    pub(super) fn into_text(self) -> Paragraph {
        let Backing::Native(text) = self.backing else {
            unreachable!("a freshly shaped paragraph")
        };
        text
    }

    pub(super) fn with_text<T>(&self, f: impl FnOnce(&Paragraph) -> T) -> T {
        match &self.backing {
            Backing::Native(text) => f(text),
            Backing::Geometry(cold) => f(&cold.paragraph(&self.plain)),
        }
    }

    pub(super) fn width(&self) -> f32 {
        self.width
    }
    pub(super) fn height(&self) -> f32 {
        self.height
    }
    pub(super) fn intrinsic_width(&self) -> f32 {
        self.intrinsic_width
    }

    pub(super) fn layout_offset(&self, source: usize, after_edge: bool) -> usize {
        self.inline_padding.as_ref().map_or(source, |map| map.to_shaped(source, after_edge))
    }

    pub(super) fn source_offset(&self, shaped: usize) -> usize {
        self.inline_padding.as_ref().map_or(shaped, |map| map.to_source(shaped))
    }

    pub(super) fn source_bytes(&self, shaped: Range<usize>) -> Range<usize> {
        match &self.inline_padding {
            Some(map) => map.byte_range(shaped),
            None => shaped,
        }
    }

    pub fn rects(&self, range: Range<usize>) -> impl Iterator<Item = Rect> {
        let start = self.layout_offset(range.start, true);
        let end = self.layout_offset(range.end, false);
        self.with_text(|text| {
            text.get_rects_for_range(start..end.max(start), RectHeightStyle::Tight, RectWidthStyle::Tight)
        })
        .into_iter()
        .map(|b| b.rect)
    }
}

pub(super) fn marker_style(theme: &Theme) -> TextStyle {
    let mut style = text_style(theme, theme.body, Face::default());
    style.set_color(theme.muted);
    style
}

pub(super) fn code_title_style(theme: &Theme) -> TextStyle {
    let title = &theme.code_title;
    let size = title.font_size.max(1.0);
    let mut style = text_style(
        theme,
        Type {
            size,
            line: title.height.max(size),
        },
        Face {
            code: true,
            ..Face::default()
        },
    );
    style.set_color(title.color);
    style
}

pub fn plain(fonts: &FontSet, text: &str, style: &TextStyle, width: f32) -> Paragraph {
    plain_with(fonts, text, style, width, None)
}

pub(super) fn code_title(
    fonts: &FontSet,
    text: &str,
    width: f32,
    theme: &Theme,
) -> Paragraph {
    plain_with(fonts, text, &code_title_style(theme), width, Some(theme))
}

fn plain_with(
    fonts: &FontSet,
    text: &str,
    style: &TextStyle,
    width: f32,
    code_theme: Option<&Theme>,
) -> Paragraph {
    let mut builder = builder(fonts, style, Alignment::None);
    if fonts.resolved.is_some() {
        RunWriter::new(fonts, text, code_theme).push(&mut builder, style, text, code_theme.is_some());
    } else {
        builder.add_text(text);
    }
    let mut paragraph = builder.build();
    paragraph.layout(width);
    paragraph
}

pub(super) fn code_title_content(
    fonts: &FontSet,
    text: &str,
    width: f32,
    theme: &Theme,
) -> Content {
    unstyled_content(code_title(fonts, text, width, theme), text)
}

pub(crate) fn plain_content(fonts: &FontSet, text: &str, style: &TextStyle, width: f32) -> Content {
    unstyled_content(plain(fonts, text, style, width), text)
}

fn unstyled_content(paragraph: Paragraph, text: &str) -> Content {
    Content::new(
        paragraph,
        text.into(),
        Vec::new(),
        None,
        Vec::new(),
        Vec::new(),
    )
}

pub fn shape_aligned(
    fonts: &FontSet,
    block: &SharedBlock,
    theme: &Theme,
    width: f32,
    align: Alignment,
) -> Content {
    shape_with(fonts, block, theme, width, align, Highlight::Inline)
}

/// 初始布局先按纯色排版，等可视区高亮完成后再用 [`shape_highlighted`] 替换。
pub(crate) fn shape_plain(
    fonts: &FontSet,
    block: &SharedBlock,
    theme: &Theme,
    width: f32,
) -> Content {
    shape_with(
        fonts,
        block,
        theme,
        width,
        block.align,
        Highlight::None(std::marker::PhantomData),
    )
}

#[cfg(feature = "syntax")]
pub(crate) fn shape_highlighted(
    fonts: &FontSet,
    block: &SharedBlock,
    theme: &Theme,
    width: f32,
    spans: &[(Range<usize>, Color)],
) -> Content {
    shape_with(
        fonts,
        block,
        theme,
        width,
        block.align,
        Highlight::Spans(spans),
    )
}

enum Highlight<'a> {
    None(std::marker::PhantomData<&'a ()>),
    Inline,
    #[cfg(feature = "syntax")]
    Spans(&'a [(Range<usize>, Color)]),
}

fn shape_with(
    fonts: &FontSet,
    block: &SharedBlock,
    theme: &Theme,
    width: f32,
    align: Alignment,
    highlight: Highlight<'_>,
) -> Content {
    let fenced = matches!(block.kind, Kind::Code);
    let heading = if let Kind::Heading(ref heading) = block.kind {
        Some(heading.level)
    } else {
        None
    };
    let size = match heading {
        Some(n) => theme.heading[usize::from(n.saturating_sub(1)).min(5)],
        None if fenced => theme.code,
        _ => theme.body,
    };
    let base = text_style(
        theme,
        size,
        Face {
            bold: heading.is_some(),
            code: fenced,
            ..Face::default()
        },
    );
    let mut builder = builder(fonts, &base, align);
    let mut writer = RunWriter::new(fonts, block.display_text(), Some(theme));
    let mut links = Vec::new();
    let mut underlines = Vec::new();
    let mut backgrounds = Vec::new();
    let mut offset = 0;
    let mut bytes = 0;
    let mut padding = Offsets::default();
    let mut inline_start = None;
    macro_rules! write_run {
        ($style:expr, $text:expr, $code:expr) => {{
            #[cfg(not(all(target_os = "emscripten", feature = "web-host-glyphs")))]
            writer.push(&mut builder, $style, $text, $code);
            #[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
            {
                let run: &str = $text;
                let mut last = bytes;
                let mut unit = offset;
                writer.push_web(&mut builder, $style, run, $code, |builder, style, start, grapheme| {
                    unit += block.display_text()[last..start].encode_utf16().count();
                    last = start;
                    padding.replace_glyph(builder, style, (unit, start), grapheme)
                });
            }
        }};
    }
    #[cfg(feature = "syntax")]
    let mut code_cursor = 0usize;
    let mut runs = block.styled_text().peekable();
    while let Some((s, run)) = runs.next() {
        let face = Face {
            bold: heading.is_some() || run.face.bold,
            code: fenced || run.face.code,
            ..run.face
        };
        let base_size = if face.code { theme.code } else { size };
        let run_size = match face.script {
            Script::Normal => base_size,
            Script::Sub | Script::Sup => Type {
                size: (base_size.size * 0.75).max(1.0),
                line: base_size.line,
            },
        };
        let mut style = text_style(theme, run_size, face);
        if run.link.is_none() && (block.quotes > 0 || heading == Some(6)) {
            style.set_color(theme.muted);
        }
        match face.script {
            Script::Normal => {}
            Script::Sub => {
                style.set_baseline_shift(-base_size.size * 0.18);
            }
            Script::Sup => {
                style.set_baseline_shift(base_size.size * 0.34);
            }
        }
        let mut decoration = TextDecoration::NO_DECORATION;
        if run.strike {
            decoration |= TextDecoration::LINE_THROUGH;
        }
        let end = offset + s.encode_utf16().count();
        let inline_code = face.code && !fenced && !face.highlight;
        if inline_code && inline_start.is_none() {
            inline_start = Some(padding.to_shaped(offset, false));
            padding.reserve(&mut builder, &style, (offset, bytes), true);
        }
        let shaped_start = padding.to_shaped(offset, true);
        let mut underline = None;
        if let Some(url) = &run.link {
            if theme.link.underline {
                underline = Some(theme.link.color);
            }
            style.set_color(theme.link.color);
            if theme.link.enabled {
                links.push((offset..end, url.clone()));
            }
        }
        if face.underline {
            underline = Some(if run.link.is_some() {
                theme.link.color
            } else {
                theme.ink
            });
        }
        style.set_decoration_type(decoration);
        if fenced {
            #[cfg(feature = "syntax")]
            let run_start = {
                let start = code_cursor;
                code_cursor += s.len();
                start
            };
            match highlight {
                Highlight::None(_) => {
                    write_run!(&style, s, face.code);
                }
                #[cfg(feature = "syntax")]
                Highlight::Spans(spans) => {
                    push_span_styles(&mut builder, &mut writer, &style, s, run_start, spans);
                }
                Highlight::Inline => {
                    #[cfg(feature = "syntax")]
                    if !s.is_empty() {
                        for segment in syntax::highlight(s, block.language.as_deref(), theme) {
                            style.set_color(segment.color);
                            writer.push(&mut builder, &style, segment.text, face.code);
                        }
                    } else {
                        writer.push(&mut builder, &style, s, face.code);
                    }
                    #[cfg(not(feature = "syntax"))]
                    write_run!(&style, s, face.code);
                }
            }
            offset = end;
            bytes += s.len();
            continue;
        }
        write_run!(&style, s, face.code);
        let shaped_end = padding.to_shaped(end, false);
        if face.highlight {
            backgrounds.push((shaped_start..shaped_end, theme.mark_background, 2.0, 2.0, 3.0));
        }
        if let Some(color) = underline {
            underlines.push((shaped_start..shaped_end, color, run_size.size));
        }
        offset = end;
        bytes += s.len();
        if inline_code && !runs.peek().is_some_and(|(_, next)| next.face.code && !next.face.highlight) {
            padding.reserve(&mut builder, &style, (offset, bytes), false);
            let left = inline_start.take().expect("inline code opened");
            backgrounds.push((left..padding.to_shaped(offset, true), theme.code_inline_background, 0.0, 2.0, 4.0));
        }
    }
    let mut text = builder.build();
    text.layout(width);
    if !theme.wrap {
        let wide = text.max_intrinsic_width().ceil() + 1.0;
        if wide > width {
            text.layout(wide);
        }
    }
    let underlines = underline_rects(&text, underlines);
    let backgrounds = shape_backgrounds(&text, backgrounds);
    Content::new(
        text,
        Arc::clone(block.display_text()),
        links,
        padding.into_map(),
        underlines,
        backgrounds,
    )
}

#[cfg(feature = "syntax")]
fn push_span_styles(
    builder: &mut ParagraphBuilder,
    writer: &mut RunWriter<'_>,
    base: &TextStyle,
    text: &str,
    run_start: usize,
    spans: &[(Range<usize>, Color)],
) {
    if text.is_empty() {
        return;
    }
    let run_end = run_start + text.len();
    let mut cursor = 0usize;
    for (range, color) in spans {
        let start = range.start.max(run_start);
        let end = range.end.min(run_end);
        if end <= start {
            continue;
        }
        let local_start = start - run_start;
        let local_end = end - run_start;
        if local_end <= cursor {
            continue;
        }
        if local_start > cursor {
            writer.push(builder, base, &text[cursor..local_start], true);
        }
        let overlap_start = local_start.max(cursor);
        let mut colored = base.clone();
        colored.set_color(*color);
        writer.push(builder, &colored, &text[overlap_start..local_end], true);
        cursor = local_end;
    }
    if cursor < text.len() {
        writer.push(builder, base, &text[cursor..], true);
    }
}

fn shape_backgrounds(
    text: &Paragraph,
    pending: Vec<(Range<usize>, Color, f32, f32, f32)>,
) -> Vec<(Rect, Color, f32)> {
    let mut result = Vec::new();
    for (range, color, pad_x, inset_y, radius) in pending {
        let mut rects: Vec<Rect> = text
            .get_rects_for_range(range, RectHeightStyle::Max, RectWidthStyle::Tight)
            .into_iter()
            .map(|b| b.rect)
            .filter(|r| r.width() > 0.0)
            .collect();
        rects.sort_by(|a, b| a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left)));
        let mut current: Option<Rect> = None;
        for rect in rects {
            let touches = current.is_some_and(|c| {
                rect.top < c.bottom && rect.bottom > c.top && rect.left <= c.right + 2.0
            });
            if touches {
                if let Some(c) = current {
                    current = Some(Rect::from_ltrb(
                        c.left.min(rect.left),
                        c.top.min(rect.top),
                        c.right.max(rect.right),
                        c.bottom.max(rect.bottom),
                    ));
                }
            } else {
                if let Some(c) = current.take() {
                    result.push(expand_background(c, color, pad_x, inset_y, radius));
                }
                current = Some(rect);
            }
        }
        if let Some(c) = current {
            result.push(expand_background(c, color, pad_x, inset_y, radius));
        }
    }
    result
}

fn expand_background(
    rect: Rect,
    color: Color,
    pad_x: f32,
    inset_y: f32,
    radius: f32,
) -> (Rect, Color, f32) {
    let top = rect.top + inset_y;
    let bottom = (rect.bottom - inset_y).max(top + 1.0);
    (
        Rect::from_ltrb(rect.left - pad_x, top, rect.right + pad_x, bottom),
        color,
        radius,
    )
}

fn underline_rects(
    text: &Paragraph,
    pending: Vec<(Range<usize>, Color, f32)>,
) -> Vec<(Rect, Color)> {
    if pending.is_empty() {
        return Vec::new();
    }
    let metrics = text.get_line_metrics();
    let mut result = Vec::new();
    for (range, color, font_size) in pending {
        // 与基线保持明显间距，避免下划线与文字或下降部贴在一起。
        let gap = (font_size * 0.18).max(2.0);
        let thickness = (font_size * 0.07).clamp(1.0, 2.0);
        for b in text.get_rects_for_range(range, RectHeightStyle::Max, RectWidthStyle::Tight) {
            if b.rect.width() <= 0.0 {
                continue;
            }
            let center = b.rect.center_y() as f64;
            let baseline = metrics
                .iter()
                .find(|m| center >= m.baseline - m.ascent && center <= m.baseline + m.descent)
                .or_else(|| {
                    metrics.iter().min_by(|a, c| {
                        (a.baseline - center)
                            .abs()
                            .total_cmp(&(c.baseline - center).abs())
                    })
                })
                .map_or(b.rect.bottom, |m| m.baseline as f32);
            let y = baseline + gap;
            result.push((
                Rect::from_ltrb(b.rect.left, y, b.rect.right, y + thickness),
                color,
            ));
        }
    }
    result
}

pub fn paint(content: &Content, canvas: &Canvas, x: f32, y: f32) {
    paint_backgrounds(content, canvas, x, y);
    paint_foreground(content, canvas, x, y);
}

pub(super) fn paint_foreground(content: &Content, canvas: &Canvas, x: f32, y: f32) {
    content.with_text(|text| text.paint(canvas, (x, y)));
    #[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
    if let Some(offsets) = &content.inline_padding {
        content.with_text(|text| offsets.paint(text, canvas, x, y));
    }
    paint_underlines(content, canvas, x, y);
}

pub(super) fn paint_backgrounds(content: &Content, canvas: &Canvas, x: f32, y: f32) {
    for &(rect, color, radius) in &content.backgrounds {
        canvas.draw_round_rect(
            rect.with_offset((x, y)),
            radius,
            radius,
            &Paint::new(Color4f::from(color), None),
        );
    }
}

pub(crate) fn paint_underlines(content: &Content, canvas: &Canvas, x: f32, y: f32) {
    for &(rect, color) in &content.underlines {
        canvas.draw_rect(
            rect.with_offset((x, y)),
            &Paint::new(Color4f::from(color), None),
        );
    }
}

pub fn text_style(theme: &Theme, size: Type, face: Face) -> TextStyle {
    let mut style = TextStyle::new();
    let families = if face.code {
        &theme.fonts.code
    } else {
        &theme.fonts.body
    };
    let weight = if face.bold {
        skia_safe::font_style::Weight::BOLD
    } else if face.code {
        skia_safe::font_style::Weight::NORMAL
    } else {
        skia_safe::font_style::Weight::from(i32::from(theme.body_weight.clamp(1, 1000)))
    };
    let slant = if face.italic {
        skia_safe::font_style::Slant::Italic
    } else {
        skia_safe::font_style::Slant::Upright
    };
    if !families.is_empty() {
        style.set_font_families(families);
    }
    style
        .set_color(theme.ink)
        .set_font_style(FontStyle::new(
            weight,
            skia_safe::font_style::Width::NORMAL,
            slant,
        ))
        .set_font_size(size.size)
        .set_height(size.line / size.size)
        .set_height_override(true);
    style
}

fn builder(fonts: &FontSet, text: &TextStyle, align: Alignment) -> ParagraphBuilder {
    let mut settings = ParagraphStyle::new();
    settings.set_text_style(text).set_text_align(match align {
        Alignment::Left | Alignment::None => TextAlign::Left,
        Alignment::Center => TextAlign::Center,
        Alignment::Right => TextAlign::Right,
    });
    ParagraphBuilder::new(&settings, fonts.collection.clone())
}

#[cfg(test)]
mod body_weight_tests {
    use super::*;
    use skia_safe::font_style::Slant;

    #[test]
    fn body_weight_is_native_and_does_not_change_heading_bold_or_code() {
        let mut theme = Theme::light();
        let expected = if cfg!(target_os = "windows") { 500 } else { 400 };
        assert_eq!(theme.body_weight, expected);
        assert_eq!(Theme::dark().body_weight, expected);
        let default = Face::default();
        assert_eq!(*text_style(&theme, theme.body, default).font_style().weight(), i32::from(expected));
        theme.body_weight = 575;
        let normal = text_style(&theme, theme.body, default);
        let italic = text_style(&theme, theme.body, Face { italic: true, ..default });
        assert_eq!(*normal.font_style().weight(), 575);
        assert_eq!(*italic.font_style().weight(), 575);
        assert_eq!(italic.font_style().slant(), Slant::Italic);
        assert_eq!(normal.font_size(), theme.body.size);
        let bold = Face { bold: true, ..default };
        assert_eq!(*text_style(&theme, theme.body, bold).font_style().weight(), 700);
        assert_eq!(*text_style(&theme, theme.heading[0], bold).font_style().weight(), 700);
        assert_eq!(*text_style(&theme, theme.code, Face { code: true, ..default }).font_style().weight(), 400);
        assert_eq!(*code_title_style(&theme).font_style().weight(), 400);
    }
}

#[cfg(test)]
mod inline_padding_tests {
    use crate::{ReaderDocument, Renderer, Theme};
    use skia_safe::Rect;
    use std::ops::Range;

    fn offsets(text: &str, part: &str) -> Range<usize> {
        let start = text[..text.find(part).unwrap()].encode_utf16().count();
        start..start + part.encode_utf16().count()
    }

    #[test]
    fn code_capsules_reserve_real_space_before_chinese_punctuation() {
        let renderer = Renderer::default();
        let document = ReaderDocument::parse("甲`a🙂`，`SELECT`。[`sdk`](https://example.invalid)！");
        let layout = renderer.layout_reader(&document, None, 460.0, &Theme::dark());
        let block = &layout.blocks[0];
        let content = block.content.as_ref().unwrap();
        assert_eq!(content.plain.as_ref(), "甲a🙂，SELECT。sdk！");
        assert_eq!(content.backgrounds.len(), 3);
        let union = |text| {
            content.rects(offsets(&content.plain, text)).reduce(|a, b| {
                Rect::from_ltrb(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
            }).unwrap()
        };
        let code = union("a🙂");
        let left = union("甲");
        let comma = union("，");
        let first = content.backgrounds[0].0;
        assert!(first.left <= code.left - 2.5, "{first:?} vs {code:?}");
        assert!(first.right >= code.right + 2.5, "{first:?} vs {code:?}");
        assert!(first.left >= left.right - 0.4, "{first:?} vs {left:?}");
        assert!(first.right <= comma.left + 0.4, "{first:?} vs {comma:?}");

        let [x, y] = block.origin;
        let link = union("sdk");
        assert_eq!(layout.link_at([x + link.center_x(), y + link.center_y()]), Some("https://example.invalid"));
        let emoji = union("🙂");
        let (from, to) = layout.word_at([x + emoji.center_x(), y + emoji.center_y()]).unwrap();
        assert_eq!(layout.selected_text(from, to), "🙂");
        let found = &layout.find("a🙂，SELECT")[0];
        assert_eq!(layout.selected_text(found.from, found.to), "a🙂，SELECT");
        assert!(!layout.match_rects(found).is_empty());
    }

    #[test]
    fn long_inline_code_still_wraps_without_synthetic_copy_or_lines() {
        let renderer = Renderer::default();
        let body = "alpha beta gamma delta epsilon zeta";
        let doc = ReaderDocument::parse(&format!("甲`{body}`。"));
        let theme = Theme::dark();
        for width in [112.0, 145.0, 200.0] {
            let layout = renderer.layout_reader(&doc, None, width, &theme);
            let content = layout.blocks[0].content.as_ref().unwrap();
            assert!(content.backgrounds.len() > 1, "code did not wrap at width {width}");
            content.with_text(|p| {
                for line in p.get_line_metrics() {
                    let start = content.source_offset(line.start_index);
                    let end = content.source_offset(line.end_index);
                    assert!(end > start, "padding was stranded on a line at width {width}");
                }
            });
            let found = &layout.find(body)[0];
            assert_eq!(layout.selected_text(found.from, found.to), body);
            assert!(layout.match_rects(found).len() > 1);
        }
    }
}
