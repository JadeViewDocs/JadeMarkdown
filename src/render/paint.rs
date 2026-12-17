//! Paint a visible slice of the cached display list.
use super::document_search::SearchInk;
use super::layout::Layout;
use super::paragraph;
use crate::core::Face;
use crate::{Theme, Type};
use skia_safe::{
    Canvas, Color, Color4f, Paint, PaintCap, PaintJoin, PaintStyle, PathBuilder, Rect,
};
use std::ops::Range;

impl Layout {
    pub fn paint(&self, canvas: &Canvas, visible: Range<f32>, theme: &Theme) {
        self.paint_overlays_sync(canvas, visible, theme, &[]);
    }

    /// 渐进式绘制：只同步绘制可视区，缺失的代码高亮在后台完成后再通知重绘。
    pub fn paint_overlays(
        &self,
        canvas: &Canvas,
        visible: Range<f32>,
        theme: &Theme,
        highlights: &[(Rect, Color)],
    ) {
        self.prepare_viewport(visible.clone(), theme);
        self.paint_with(canvas, visible, theme, highlights, &mut paragraph::paint);
    }

    /// Draw overlays and visible code colors in the same frame. Use during a
    /// live reflow, where a new layout's asynchronous cache would start empty.
    /// Coloring spans are independent of width and reused across layouts.
    pub fn paint_overlays_sync(
        &self,
        canvas: &Canvas,
        visible: Range<f32>,
        theme: &Theme,
        highlights: &[(Rect, Color)],
    ) {
        self.prepare_visible_sync(visible.clone(), theme);
        self.paint_with(canvas, visible, theme, highlights, &mut paragraph::paint);
    }

    pub(crate) fn paint_with(
        &self,
        canvas: &Canvas,
        visible: Range<f32>,
        theme: &Theme,
        highlights: &[(Rect, Color)],
        paint_text: &mut impl FnMut(&paragraph::Content, &Canvas, f32, f32),
    ) {
        self.paint_with_search(canvas, visible, theme, highlights, &[], paint_text);
    }

    pub(super) fn paint_with_search(
        &self,
        canvas: &Canvas,
        visible: Range<f32>,
        theme: &Theme,
        highlights: &[(Rect, Color)],
        mut search: &[SearchInk],
        paint_text: &mut impl FnMut(&paragraph::Content, &Canvas, f32, f32),
    ) {
        if let Some(pool) = &self.paragraph_pool {
            pool.begin_frame();
        }
        let panel = Paint::new(Color4f::from(theme.panel), None);
        let outline = Paint::new(Color4f::from(theme.outline), None);
        let start = self.blocks.partition_point(|b| b.bottom <= visible.start);
        let cache = self.viewport.borrow();
        for (offset, block) in self.blocks[start..].iter().enumerate() {
            if block.top >= visible.end {
                break;
            }
            let index = start + offset;
            let (marks, remaining) = search.split_at(search.partition_point(|ink| ink.block <= index));
            search = remaining;
            let [x, y] = block.origin;
            if let Some(rect) = block.panel {
                let radius = theme.code_corner.max(0.0);
                canvas.draw_round_rect(rect, radius, radius, &panel);
                let mut border = Paint::new(Color4f::from(theme.outline), None);
                border
                    .set_anti_alias(true)
                    .set_stroke(true)
                    .set_stroke_width(1.0);
                let inner = rect.with_inset((0.5, 0.5));
                canvas.draw_round_rect(
                    inner,
                    (radius - 0.5).max(0.0),
                    (radius - 0.5).max(0.0),
                    &border,
                );
            }
            if let Some(rect) = block.code_header_line {
                canvas.draw_rect(rect, &outline);
            }
            if let Some(rect) = block.accent {
                canvas.draw_rect(rect, &outline);
            }
            if let Some((rect, color)) = block.heading_rule {
                canvas.draw_rect(rect, &Paint::new(Color4f::from(color), None));
            }
            for &(rect, color) in highlights
                .iter()
                .filter(|(r, _)| r.top >= block.top && r.bottom <= block.bottom + 1.0)
            {
                canvas.draw_rect(rect, &Paint::new(Color4f::from(color), None));
            }
            if let Some(extra) = &block.extra {
                extra.paint(canvas, [x, y], theme, &visible, marks, paint_text);
            }
            if let Some((p, pos)) = block.marker.as_deref() {
                paragraph::paint(p, canvas, pos[0], pos[1]);
            }
            if let Some((rect, checked)) = block.task {
                paint_task_box(canvas, rect, checked, theme);
            }
            if let Some((title, pos)) = block.title.as_deref() {
                paint_text(title, canvas, pos[0], pos[1]);
            }
            if let Some(content) = cache.cache.get(&index).or(block.content.as_ref()) {
                if marks.is_empty() {
                    paint_text(content, canvas, x, y);
                } else {
                    paragraph::paint_backgrounds(content, canvas, x, y);
                    SearchInk::paint_all(marks, canvas);
                    paragraph::paint_foreground(content, canvas, x, y);
                }
            }
        }
        if let Some(pool) = &self.paragraph_pool {
            pool.retain_frame();
        }
    }

    /// 鼠标悬停在链接上时绘制 URL 提示框；`viewport` 为文档坐标下的可见区域。
    pub fn paint_link_tip(&self, canvas: &Canvas, point: [f32; 2], viewport: Rect, theme: &Theme) {
        let tip = &theme.link_tip;
        if !tip.enabled || !theme.link.enabled {
            return;
        }
        let Some((url, bounds)) = self.link_hit(point) else {
            return;
        };
        let pad_x = tip.padding_x.max(0.0);
        let pad_y = tip.padding_y.max(0.0);
        let size = tip.font_size.max(1.0);
        let mut style = paragraph::text_style(
            theme,
            Type {
                size,
                line: (size * 1.4).max(size),
            },
            Face::default(),
        );
        style.set_color(tip.foreground);
        let margin = 8.0;
        let max_text = (tip.max_width - 2.0 * pad_x)
            .min((viewport.width() - 2.0 * margin - 2.0 * pad_x).max(24.0))
            .max(24.0);
        let label = fit_url(&self.fonts, &style, display_url(url), max_text);
        let content = paragraph::plain_content(&self.fonts, &label, &style, max_text);
        let width = content.intrinsic_width().min(max_text) + 2.0 * pad_x;
        let height = content.height() + 2.0 * pad_y;
        let left = bounds.left.clamp(
            viewport.left + margin,
            (viewport.right - margin - width).max(viewport.left + margin),
        );
        let mut top = bounds.bottom + tip.offset;
        if top + height > viewport.bottom - margin {
            let above = bounds.top - tip.offset - height;
            top = if above >= viewport.top + margin {
                above
            } else {
                (viewport.bottom - margin - height).max(viewport.top + margin)
            };
        }
        let rect = Rect::from_xywh(left, top, width, height);
        let radius = tip.radius.min(height * 0.5).max(0.0);
        let fill = Paint::new(Color4f::from(tip.background), None);
        let blur = tip.blur.max(0.0);
        let filter = (blur > 0.0)
            .then(|| {
                skia_safe::image_filters::blur((blur, blur), skia_safe::TileMode::Clamp, None, None)
            })
            .flatten();
        if let Some(filter) = filter {
            let rrect = skia_safe::RRect::new_rect_xy(rect, radius, radius);
            canvas.save();
            canvas.clip_rrect(rrect, skia_safe::ClipOp::Intersect, true);
            let layer = skia_safe::canvas::SaveLayerRec::default()
                .bounds(&rect)
                .backdrop(&filter);
            canvas.save_layer(&layer);
            canvas.draw_round_rect(rect, radius, radius, &fill);
            canvas.restore();
            canvas.restore();
        } else {
            canvas.draw_round_rect(rect, radius, radius, &fill);
        }
        if tip.border != tip.background {
            let mut border = Paint::default();
            border
                .set_anti_alias(true)
                .set_style(PaintStyle::Stroke)
                .set_stroke_width(1.0)
                .set_color(tip.border);
            let inner = rect.with_inset((0.5, 0.5));
            canvas.draw_round_rect(
                inner,
                (radius - 0.5).max(0.0),
                (radius - 0.5).max(0.0),
                &border,
            );
        }
        content.with_text(|text| text.paint(canvas, (left + pad_x, top + pad_y)));
    }
}

/// 去掉常见协议和 `www.` 前缀，接近浏览器状态栏的展示方式。
fn display_url(url: &str) -> &str {
    let stripped = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let stripped = stripped.strip_prefix("www.").unwrap_or(stripped);
    if stripped.is_empty() {
        url
    } else {
        stripped
    }
}

/// 超出最大宽度时保留首尾、中间省略；按实际排版宽度做二分。
fn fit_url(
    fonts: &skia_safe::textlayout::FontCollection,
    style: &skia_safe::textlayout::TextStyle,
    text: &str,
    max_width: f32,
) -> String {
    let width = |s: &str| paragraph::plain(fonts, s, style, 100_000.0).max_intrinsic_width();
    if width(text) <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut best = String::from("…");
    let (mut lo, mut hi) = (2usize, chars.len());
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let head = mid * 2 / 3;
        let tail = mid - head;
        let candidate = format!(
            "{}…{}",
            chars[..head].iter().collect::<String>(),
            chars[chars.len().saturating_sub(tail)..]
                .iter()
                .collect::<String>()
        );
        if width(&candidate) <= max_width {
            best = candidate;
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }
    best
}

fn paint_task_box(canvas: &Canvas, rect: Rect, checked: bool, theme: &Theme) {
    let radius = 3.2_f32.min(rect.width().min(rect.height()) * 0.28);
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    if checked {
        paint.set_color(theme.link.color);
        canvas.draw_round_rect(rect, radius, radius, &paint);
        paint
            .set_color(Color::WHITE)
            .set_style(PaintStyle::Stroke)
            .set_stroke_width((rect.width() * 0.12).clamp(1.5, 2.2))
            .set_stroke_cap(PaintCap::Round)
            .set_stroke_join(PaintJoin::Round);
        let mut builder = PathBuilder::new();
        builder.move_to((
            rect.left + rect.width() * 0.25,
            rect.top + rect.height() * 0.52,
        ));
        builder.line_to((
            rect.left + rect.width() * 0.43,
            rect.top + rect.height() * 0.70,
        ));
        builder.line_to((
            rect.left + rect.width() * 0.76,
            rect.top + rect.height() * 0.33,
        ));
        let path = builder.detach();
        canvas.draw_path(&path, &paint);
    } else {
        paint
            .set_color(theme.muted)
            .set_style(PaintStyle::Stroke)
            .set_stroke_width(1.4);
        let inner = rect.with_inset((0.7, 0.7));
        canvas.draw_round_rect(inner, radius, radius, &paint);
    }
}
