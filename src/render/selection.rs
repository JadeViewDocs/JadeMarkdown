//! UTF-16 offsets are the boundary with Skia; clipboard/search work on Rust strings.
use super::layout::{BlockPaint, Layout};
use super::paragraph::Content;
use super::supplement::Extra;
use crate::{core::CODE_BODY_CELL, TextPosition};
use skia_safe::{Contains, Rect};
use std::ops::Range;

#[derive(Clone, Debug)]
pub struct Match {
    pub from: TextPosition,
    pub to: TextPosition,
}

/// 鼠标悬停命中的链接及其文档坐标范围。
#[derive(Clone, Copy, Debug)]
pub struct LinkTip<'a> {
    pub url: &'a str,
    pub bounds: Rect,
}

struct Region<'a> {
    cell: usize,
    rect: Rect,
    content: &'a Content,
}
impl<'a> Region<'a> {
    fn table(cell: usize, [x, y]: [f32; 2], pad: f32, r: Rect, c: &'a Content) -> Self {
        Self {
            cell,
            rect: Rect::from_xywh(x + r.left + pad, y + r.top + pad, c.width(), c.height()),
            content: c,
        }
    }

    fn position(&self, block: usize, at: [f32; 2]) -> TextPosition {
        if self.content.plain.is_empty() {
            return TextPosition { block, cell: self.cell, offset: 0 };
        }
        let offset = self.content.with_text(|text| {
            text.get_glyph_position_at_coordinate((at[0] - self.rect.left, at[1] - self.rect.top))
                .position
        });
        TextPosition {
            block,
            cell: self.cell,
            offset: self.content.source_offset(offset.max(0) as usize).min(self.len()),
        }
    }
    fn len(&self) -> usize {
        self.content.plain.encode_utf16().count()
    }
}

impl BlockPaint {
    fn regions(&self) -> impl Iterator<Item = Region<'_>> {
        let [x, y] = self.origin;
        let title = self.title.as_deref().map(|(title, pos)| Region {
            cell: 0,
            rect: Rect::from_xywh(pos[0], pos[1], title.width(), title.height()),
            content: title,
        });
        let body = self.content.as_ref().map(|c| Region {
            cell: if self.is_code { CODE_BODY_CELL } else { 0 },
            rect: Rect::from_xywh(x, y, c.width(), c.height()),
            content: c,
        });
        let rows = match &self.extra {
            Some(Extra::Table(rows)) => rows.as_slice(),
            _ => &[],
        };
        let table = rows
            .iter()
            .flat_map(|row| row.cells.iter().map(move |cell| (row.pad, cell)))
            .enumerate()
            .map(move |(cell, (pad, (r, c)))| Region::table(cell, [x, y], pad, *r, c));
        title.into_iter().chain(body).chain(table)
    }

    fn table_region(&self, cell: usize) -> Option<(Region<'_>, Rect)> {
        let Some(Extra::Table(rows)) = &self.extra else { return None };
        let columns = rows.first()?.cells.len();
        let row = rows.get(cell.checked_div(columns)?)?;
        let (outer, content) = row.cells.get(cell % columns)?;
        Some((
            Region::table(cell, self.origin, row.pad, *outer, content),
            outer.with_offset((self.origin[0], self.origin[1])),
        ))
    }

    #[cfg(feature = "editor")]
    fn table_hit(&self, index: usize, at: [f32; 2]) -> Option<TextPosition> {
        let Some(Extra::Table(rows)) = &self.extra else { return None };
        let [x, y] = [at[0] - self.origin[0], at[1] - self.origin[1]];
        let row = rows.partition_point(|row| row.rect.bottom <= y);
        let line = rows.get(row)?;
        let column = line.cells.partition_point(|(cell, _)| cell.right <= x);
        line.cells.get(column)?;
        let cell = row * line.cells.len() + column;
        let (region, bounds) = self.table_region(cell)?;
        // Hit the grid before choosing the nearest text region. Padding, a
        // short paragraph beside a tall one, and blank explicit cells still
        // belong to their actual column, not a neighbour with nearer glyphs.
        bounds.contains(skia_safe::Point::new(at[0], at[1]))
            .then(|| region.position(index, at))
    }

    #[cfg(feature = "editor")]
    fn code_body(&self) -> Option<(Region<'_>, Rect)> {
        if !self.is_code { return None; }
        let region = self.region(CODE_BODY_CELL)?;
        let panel = self.panel?;
        let body = Rect::from_ltrb(
            panel.left,
            region.rect.top,
            panel.right,
            region.rect.bottom.max(region.rect.top + 1.).min(panel.bottom),
        );
        Some((region, body))
    }

    fn region(&self, cell: usize) -> Option<Region<'_>> {
        if matches!(self.extra, Some(Extra::Table(_))) {
            self.table_region(cell).map(|(region, _)| region)
        } else {
            self.regions().find(|r| r.cell == cell)
        }
    }
}

// Code expansion follows the source newline, not a soft wrap in the viewport.
fn source_line_range(text: &str, offset: usize) -> Option<Range<usize>> {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let next = start + line.encode_utf16().count();
        if offset < next {
            let body = line.trim_end_matches(['\r', '\n']);
            return Some(start..start + body.encode_utf16().count());
        }
        start = next;
    }
    None
}

fn distance(r: Rect, p: [f32; 2]) -> f32 {
    (p[0].clamp(r.left, r.right) - p[0]).powi(2) + (p[1].clamp(r.top, r.bottom) - p[1]).powi(2)
}

impl Layout {
    /// Intersect a document selection with this consecutive block range.
    #[doc(hidden)]
    pub fn local_selection(&self, a: TextPosition, b: TextPosition, base: usize) -> Option<(TextPosition, TextPosition)> {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let last = self.blocks.len().checked_sub(1)?;
        if b.block < base || a.block > base.saturating_add(last) {
            return None;
        }
        let first = TextPosition { block: 0, cell: 0, offset: 0 };
        let end = TextPosition { block: last, cell: usize::MAX, offset: usize::MAX };
        Some((a.relative_to_block(base).unwrap_or(first), b.relative_to_block(base)?.min(end)))
    }

    pub fn paint_selection(
        &self,
        canvas: &skia_safe::Canvas,
        a: TextPosition,
        b: TextPosition,
        visible: Range<f32>,
        style: crate::SelectionStyle,
    ) {
        if !self.selectable || !style.enabled {
            return;
        }
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        // A picture is one selectable object with a before/after position. Include it
        // only when the drag spans both boundaries, in either drag direction.
        let first = self.block_at(visible.start).max(start.block);
        for index in first..=end.block {
            if self.block_top(index).is_none_or(|top| top >= visible.end) {
                break;
            }
            if (index == start.block && start.offset > 0) || (index == end.block && end.offset == 0)
            {
                continue;
            }
            self.paint_picture_selection(canvas, index, visible.clone(), style);
        }
        let background = skia_safe::Paint::new(skia_safe::Color4f::from(style.background), None);
        let mut tint = skia_safe::Paint::default();
        if let Some(fg) = style.foreground {
            tint.set_color_filter(skia_safe::color_filters::blend(
                fg,
                skia_safe::BlendMode::SrcIn,
            ));
        }
        self.for_selection(a, b, Some(&visible), |r, range| {
            for rect in r.content.rects(range) {
                let rect = rect.with_offset((r.rect.left, r.rect.top));
                if rect.bottom <= visible.start || rect.top >= visible.end {
                    continue;
                }
                canvas.draw_rect(rect, &background);
                if style.foreground.is_some() {
                    canvas.save();
                    canvas.clip_rect(rect, None, false);
                    canvas.save_layer(
                        &skia_safe::canvas::SaveLayerRec::default()
                            .bounds(&rect)
                            .paint(&tint),
                    );
                    r.content
                        .with_text(|text| text.paint(canvas, (r.rect.left, r.rect.top)));
                    super::paragraph::paint_underlines(r.content, canvas, r.rect.left, r.rect.top);
                    canvas.restore();
                    canvas.restore();
                }
            }
        });
    }

    /// Uses the text selection color for a single image as well as for mixed drag selection.
    pub fn paint_picture_selection(
        &self,
        canvas: &skia_safe::Canvas,
        index: usize,
        visible: Range<f32>,
        style: crate::SelectionStyle,
    ) {
        if !self.selectable || !style.enabled {
            return;
        }
        let Some(picture) = self.picture(index) else {
            return;
        };
        let rect = picture.bounds;
        if rect.bottom <= visible.start || rect.top >= visible.end {
            return;
        }
        let mut paint = skia_safe::Paint::new(skia_safe::Color4f::from(style.background), None);
        canvas.draw_rect(rect, &paint);
        paint
            .set_color(style.background.with_a(255))
            .set_stroke(true)
            .set_stroke_width(2.0);
        canvas.draw_rect(rect.with_inset((1.0, 1.0)), &paint);
    }

    pub fn hit(&self, p: [f32; 2]) -> Option<TextPosition> {
        if let Some(picture) = self.picture_at(p) {
            return Some(TextPosition {
                block: picture.index,
                cell: 0,
                offset: usize::from(p[1] >= picture.bounds.center_y()),
            });
        }
        let index = self
            .blocks
            .partition_point(|b| b.bottom <= p[1])
            .min(self.blocks.len().saturating_sub(1));
        let candidates = (index..self.blocks.len()).chain((0..index).rev());
        for i in candidates {
            if let Some(region) = self.blocks[i]
                .regions()
                .min_by(|a, b| distance(a.rect, p).total_cmp(&distance(b.rect, p)))
            {
                return Some(region.position(i, p));
            }
        }
        None
    }

    /// A reader selection edge at a point in the whole measured layout.
    /// The top and bottom margins resolve to the actual beginning/end, not
    /// the nearest character on whichever line shares the pointer's x.
    pub fn selection_hit(&self, point: [f32; 2]) -> Option<TextPosition> {
        if !self.selectable || !point.into_iter().all(f32::is_finite) {
            return None;
        }
        let last = self.blocks.len().checked_sub(1)?;
        if point[1] < self.blocks[0].top {
            Some(TextPosition { block: 0, cell: 0, offset: 0 })
        } else if point[1] >= self.blocks[last].bottom {
            Some(TextPosition { block: last, cell: usize::MAX, offset: usize::MAX })
        } else {
            self.hit(point)
        }
    }

    /// Returns the word at a painted glyph, or a whole grapheme (for example an emoji).
    /// Unlike drag hit testing, a point in the margin never snaps to the nearest text.
    pub fn word_at(&self, p: [f32; 2]) -> Option<(TextPosition, TextPosition)> {
        if !self.selectable {
            return None;
        }
        let block = self.blocks.partition_point(|b| b.bottom <= p[1]);
        let point = skia_safe::Point::new(p[0], p[1]);
        for r in self.blocks.get(block)?.regions() {
            if !r.rect.contains(point) {
                continue;
            }
            let local = (p[0] - r.rect.left, p[1] - r.rect.top);
            let Some(info) = r
                .content
                .with_text(|text| text.get_closest_glyph_cluster_at(local))
            else {
                continue;
            };
            if !info.bounds.contains(skia_safe::Point::from(local)) {
                continue;
            }
            let text = &r.content.plain;
            let source = r.content.source_bytes(info.text_range);
            if source.is_empty() {
                continue;
            }
            let (Some(before), Some(cluster)) =
                (text.get(..source.start), text.get(source))
            else {
                continue;
            };
            let start = before.encode_utf16().count();
            let glyph = start..start + cluster.encode_utf16().count();
            let layout_offset = r.content.layout_offset(glyph.start, true);
            let word = r.content.with_text(|text| text.get_word_boundary(layout_offset as u32));
            let word = r.content.source_offset(word.start)..r.content.source_offset(word.end);
            // Preserve the full grapheme even if the break iterator supplies no word.
            let span = if word.start <= glyph.start && glyph.end <= word.end {
                word
            } else {
                glyph
            };
            let end = span.end.min(r.len());
            if span.start < end {
                let from = TextPosition {
                    block,
                    cell: r.cell,
                    offset: span.start,
                };
                return Some((
                    from,
                    TextPosition {
                        offset: end,
                        ..from
                    },
                ));
            }
        }
        None
    }

    /// Expands a text position to a paragraph, table cell, or one source line in a code block.
    pub fn expanded_selection_at(&self, at: TextPosition) -> Option<(TextPosition, TextPosition)> {
        if !self.selectable {
            return None;
        }
        let block = self.blocks.get(at.block)?;
        let region = block.region(at.cell)?;
        let range = if block.is_code {
            source_line_range(&region.content.plain, at.offset)?
        } else {
            0..region.len()
        };
        Some((
            TextPosition {
                offset: range.start,
                ..at
            },
            TextPosition {
                offset: range.end,
                ..at
            },
        ))
    }

    pub fn link_at(&self, p: [f32; 2]) -> Option<&str> {
        self.link_hit(p).map(|(url, _)| url)
    }

    /// 鼠标悬停在链接上时返回 URL 和链接区域，用于绘制提示框。
    pub fn link_tip(&self, p: [f32; 2]) -> Option<LinkTip<'_>> {
        self.link_hit(p)
            .map(|(url, bounds)| LinkTip { url, bounds })
    }

    pub(crate) fn link_hit(&self, p: [f32; 2]) -> Option<(&str, Rect)> {
        self.link_match(p).map(|(url, bounds, _, _)| (url, bounds))
    }

    /// Shaped text of the same link hit used by a renderer tooltip.
    /// The ID identifies the rendered block, not a raw Markdown range.
    #[cfg(feature = "editor")]
    pub fn editor_link_label_at(&self, p: [f32; 2]) -> Option<String> {
        let (_, _, plain, span) = self.link_match(p)?;
        let text = plain.encode_utf16().skip(span.start).take(span.len()).collect::<Vec<_>>();
        Some(String::from_utf16_lossy(&text))
    }

    fn link_match(&self, p: [f32; 2]) -> Option<(&str, Rect, &str, Range<usize>)> {
        let index = self.blocks.partition_point(|b| b.bottom <= p[1]);
        for r in self.blocks.get(index)?.regions() {
            for (range, url) in &r.content.links {
                let mut hit = false;
                let mut bounds: Option<Rect> = None;
                for glyph in r.content.rects(range.clone()) {
                    let rect = glyph.with_offset((r.rect.left, r.rect.top));
                    if rect.contains(skia_safe::Point::new(p[0], p[1])) {
                        hit = true;
                    }
                    bounds = Some(match bounds {
                        Some(current) => Rect::from_ltrb(
                            current.left.min(rect.left),
                            current.top.min(rect.top),
                            current.right.max(rect.right),
                            current.bottom.max(rect.bottom),
                        ),
                        None => rect,
                    });
                }
                if hit {
                    return bounds.map(|bounds| {
                        (url.as_str(), bounds, r.content.plain.as_ref(), range.clone())
                    });
                }
            }
        }
        None
    }

    pub fn selected_text(&self, a: TextPosition, b: TextPosition) -> String {
        if !self.selectable {
            return String::new();
        }
        let mut text = Vec::new();
        self.for_selection(a, b, None, |r, range| {
            let utf16: Vec<_> = r
                .content
                .plain
                .encode_utf16()
                .skip(range.start)
                .take(range.len())
                .collect();
            text.push(String::from_utf16_lossy(&utf16));
        });
        text.join("\n")
    }

    /// Physical-layout coordinates for one logical selection endpoint. The leading
    /// and trailing positions use the selected grapheme's direction, not the
    /// direction of the entire paragraph.
    #[doc(hidden)]
    pub fn selection_caret(&self, at: TextPosition, end: bool) -> Option<[f32; 2]> {
        let [x, _, bottom] = self.caret_edges(at, end, skia_safe::textlayout::RectHeightStyle::Tight, false)?;
        Some([x, bottom])
    }

    /// Hit the actual painted table grid in this editor viewport, including
    /// padding and empty cells. Unlike ordinary reader selection, do not snap
    /// positions outside a table to its nearest shaped text.
    #[cfg(feature = "editor")]
    pub fn editor_table_cell_hit(&self, at: [f32; 2]) -> Option<TextPosition> {
        let index = self.blocks.partition_point(|block| block.bottom <= at[1]);
        self.blocks.get(index)?.table_hit(index, at)
    }

    /// Actual measured outer cell bounds, including padding, in document coordinates.
    #[cfg(feature = "editor")]
    pub fn editor_table_cell_bounds(&self, at: TextPosition) -> Option<Rect> {
        self.blocks.get(at.block)?.table_region(at.cell).map(|(_, bounds)| bounds)
    }

    /// Hit the painted code body, or the separate, protected code header.
    /// The header keeps region zero; copying and opening remain host actions.
    #[cfg(feature = "editor")]
    pub fn editor_code_hit(&self, at: [f32; 2]) -> Option<TextPosition> {
        let index = self.blocks.partition_point(|block| block.bottom <= at[1]);
        let block = self.blocks.get(index)?;
        let (text, body) = block.code_body()?;
        let point = skia_safe::Point::new(at[0], at[1]);
        if body.contains(point) {
            Some(text.position(index, at))
        } else if at[1] < body.top && block.panel?.contains(point) {
            Some(TextPosition { block: index, cell: 0, offset: 0 })
        } else {
            None
        }
    }

    /// Measured body bounds for a position inside the code text region.
    #[cfg(feature = "editor")]
    pub fn editor_code_body_bounds(&self, at: TextPosition) -> Option<Rect> {
        if at.cell != CODE_BODY_CELL { return None; }
        self.blocks.get(at.block)?.code_body().map(|(_, rect)| rect)
    }

    /// Full shaped line height at an insertion edge; width is assigned by the host's text system.
    #[cfg(feature = "editor")]
    pub fn selection_caret_line(&self, at: TextPosition, end: bool) -> Option<Rect> {
        if self.selectable && at.offset == 0 {
            let block = self.blocks.get(at.block)?;
            if let Some((region, outer)) = block.table_region(at.cell) {
                if region.content.plain.is_empty() {
                    let left = region.content.with_text(|paragraph| {
                        paragraph.get_line_metrics_at(0).map_or(0., |m| m.left as f32)
                    });
                    let x = (region.rect.left + left).clamp(outer.left, (outer.right - 1.).max(outer.left));
                    let top = region.rect.top;
                    let bottom = region.rect.bottom.max(top + 1.).min(outer.bottom);
                    return Some(Rect::from_ltrb(x, top, x, bottom));
                }
            }
            if at.cell == 0 && (block.marker.is_some() || block.task.is_some())
                && block.content.as_ref().is_some_and(|c| c.plain.is_empty())
            {
                let [x, y] = block.origin;
                return Some(Rect::from_ltrb(x, y, x, block.bottom.max(y + 1.)));
            }
        }
        let [x, top, bottom] = self.caret_edges(at, end, skia_safe::textlayout::RectHeightStyle::Max, true)?;
        Some(Rect::from_ltrb(x, top, x, bottom))
    }

    /// Move from a shaped row to the next/previous shaped row at the same x.
    /// Do not estimate movement from the document's body font: a large heading,
    /// a wrapped line, and a neighboring paragraph have different heights.
    #[cfg(feature = "editor")]
    pub fn editor_adjacent_row(
        &self,
        at: TextPosition,
        caret: Rect,
        forward: bool,
    ) -> Option<TextPosition> {
        let block = self.blocks.get(at.block)?;
        let here = block.region(at.cell)?;
        // Table-cell vertical navigation is kept in the editor's grid-aware path.
        if block.table_region(at.cell).is_some() {
            return None;
        }
        let local = caret.center_y() - here.rect.top;
        let next_y = here.content.with_text(|text| {
            let (mut lo, mut hi) = (0, text.line_number());
            while lo < hi {
                let middle = (lo + hi) / 2;
                let m = text.get_line_metrics_at(middle)?;
                if (m.baseline + m.descent) as f32 <= local {
                    lo = middle + 1;
                } else {
                    hi = middle;
                }
            }
            let next = if forward { lo.checked_add(1)? } else { lo.checked_sub(1)? };
            let metrics = text.get_line_metrics_at(next)?;
            Some((metrics.baseline + (metrics.descent - metrics.ascent) / 2.) as f32)
        });
        if let Some(y) = next_y {
            return Some(here.position(at.block, [caret.left, here.rect.top + y]));
        }
        let mut index = at.block;
        loop {
            index = if forward { index.checked_add(1)? } else { index.checked_sub(1)? };
            let next = self.blocks.get(index)?;
            // A code title is not a text editing row. For a table, retain the
            // top/bottom row and choose its nearest column in document space.
            let proximity = |region: &Region<'_>| {
                let vertical = if forward { region.rect.top } else { -region.rect.bottom };
                let horizontal = (caret.left - caret.left.clamp(region.rect.left, region.rect.right)).abs();
                (vertical, horizontal)
            };
            if let Some(region) = next.regions()
                .filter(|region| !next.is_code || region.cell == CODE_BODY_CELL)
                .min_by(|a, b| {
                    let (ay, ax) = proximity(a);
                    let (by, bx) = proximity(b);
                    ay.total_cmp(&by).then_with(|| ax.total_cmp(&bx))
                })
            {
                let y = region.content.with_text(|text| {
                    let index = if forward { 0 } else { text.line_number().checked_sub(1)? };
                    let metrics = text.get_line_metrics_at(index)?;
                    Some(region.rect.top + (metrics.baseline + (metrics.descent - metrics.ascent) / 2.) as f32)
                }).unwrap_or_else(|| region.rect.center_y());
                return Some(region.position(index, [caret.left, y]));
            }
        }
    }

    fn caret_edges(
        &self,
        at: TextPosition,
        end: bool,
        height: skia_safe::textlayout::RectHeightStyle,
        restrict_code_to_line: bool,
    ) -> Option<[f32; 3]> {
        if !self.selectable {
            return None;
        }
        if let Some(picture) = self.picture(at.block) {
            let rect = picture.bounds;
            return Some([
                if at.offset == 0 {
                    rect.left
                } else {
                    rect.right
                },
                rect.top,
                rect.bottom,
            ]);
        }
        let block = self.blocks.get(at.block)?;
        let region = block.region(at.cell)?;
        region.content.with_text(|text| {
            let code_line = (restrict_code_to_line && block.is_code && at.cell == CODE_BODY_CELL)
                .then(|| {
                    let offset = region.content.layout_offset(at.offset, true);
                    let line = text.get_line_number_at_utf16_offset(offset)
                        .or_else(|| text.line_number().checked_sub(1))?;
                    let m = text.get_line_metrics_at(line)?;
                    Some(Rect::from_ltrb(
                        m.left as f32,
                        (m.baseline - m.ascent) as f32,
                        (m.left + m.width) as f32,
                        (m.baseline + m.descent) as f32,
                    ))
                })
                .flatten();
            let blank = |line: Rect| [
                region.rect.left + line.left,
                region.rect.top + line.top,
                region.rect.top + line.bottom,
            ];
            if let Some(line) = code_line.filter(|r| r.width() <= 0.) {
                return Some(blank(line));
            }
            let in_line = |r: Rect| code_line.is_none_or(|line| {
                let center = r.center_y();
                center >= line.top && center <= line.bottom
            });
            // SkParagraph only returns rects for complete graphemes. Look just
            // around the endpoint, independent of the selected range's size.
            let nearest = |trailing: bool| {
                for length in 1..=32 {
                    let range = if trailing {
                        at.offset.saturating_sub(length)..at.offset
                    } else {
                        at.offset..at.offset.saturating_add(length)
                    };
                    let start = region.content.layout_offset(range.start, true);
                    let end = region.content.layout_offset(range.end, false).max(start);
                    let boxes = text.get_rects_for_range(
                        start..end,
                        height,
                        skia_safe::textlayout::RectWidthStyle::Tight,
                    );
                    let glyph = if trailing {
                        boxes.into_iter().rev().find(|b| b.rect.width() > 0.0 && in_line(b.rect))
                    } else {
                        boxes.into_iter().find(|b| b.rect.width() > 0.0 && in_line(b.rect))
                    };
                    if let Some(glyph) = glyph {
                        return Some((glyph, trailing));
                    }
                }
                None
            };
            let Some((box_, trailing)) = nearest(end).or_else(|| nearest(!end)) else {
                return code_line.map(blank);
            };
            let r = box_.rect;
            let rtl = box_.direct == skia_safe::textlayout::TextDirection::RTL;
            let x = if trailing != rtl { r.right } else { r.left };
            Some([
                region.rect.left + x,
                region.rect.top + r.top,
                region.rect.top + r.bottom,
            ])
        })
    }

    pub fn selection_rects(&self, a: TextPosition, b: TextPosition) -> Vec<Rect> {
        if !self.selectable {
            return Vec::new();
        }
        self.match_rects(&Match { from: a, to: b })
    }

    pub fn match_rects(&self, found: &Match) -> Vec<Rect> {
        self.match_rects_in(found, None)
    }

    pub fn visible_match_rects(&self, found: &Match, visible: Range<f32>) -> Vec<Rect> {
        self.match_rects_in(found, Some(&visible))
    }

    fn match_rects_in(&self, found: &Match, visible: Option<&Range<f32>>) -> Vec<Rect> {
        let (a, b) = (found.from, found.to);
        let mut result = Vec::new();
        self.for_selection(a, b, visible, |r, range| {
            result.extend(
                r.content
                    .rects(range)
                    .map(|q| q.with_offset((r.rect.left, r.rect.top))),
            );
        });
        result
    }

    fn for_selection(
        &self,
        a: TextPosition,
        b: TextPosition,
        visible: Option<&Range<f32>>,
        mut visit: impl FnMut(Region<'_>, Range<usize>),
    ) {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let first = visible.map_or(a.block, |v| self.block_at(v.start).max(a.block));
        for i in first..=b.block {
            let Some(block) = self.blocks.get(i) else {
                break;
            };
            if visible.is_some_and(|v| block.top >= v.end) {
                break;
            }
            for r in block.regions() {
                if visible.is_some_and(|v| r.rect.bottom <= v.start || r.rect.top >= v.end) {
                    continue;
                }
                if i == a.block && r.cell < a.cell || i == b.block && r.cell > b.cell {
                    continue;
                }
                let start = if i == a.block && r.cell == a.cell {
                    a.offset
                } else {
                    0
                };
                let end = if i == b.block && r.cell == b.cell {
                    b.offset
                } else {
                    r.len()
                };
                if start < end {
                    visit(r, start..end);
                }
            }
        }
    }

    pub fn find(&self, query: &str) -> Vec<Match> {
        if query.is_empty() {
            return Vec::new();
        }
        let query = query.to_ascii_lowercase();
        let fold_ascii = query.bytes().any(|b| b.is_ascii_lowercase());
        let query_utf16 = query.encode_utf16().count();
        let mut folded = String::new();
        let mut result = Vec::new();
        for (block, b) in self.blocks.iter().enumerate() {
            for r in b.regions() {
                let source = r.content.plain.as_ref();
                let haystack = if fold_ascii {
                    folded.clear();
                    folded.push_str(source);
                    folded.make_ascii_lowercase();
                    folded.as_str()
                } else {
                    source
                };
                let (mut previous_byte, mut offset) = (0, 0);
                for (byte, _) in haystack.match_indices(&query) {
                    offset += source[previous_byte..byte].encode_utf16().count();
                    previous_byte = byte;
                    let from = TextPosition {
                        block,
                        cell: r.cell,
                        offset,
                    };
                    let to = TextPosition {
                        offset: offset + query_utf16,
                        ..from
                    };
                    result.push(Match { from, to });
                    if result.len() == 2048 {
                        return result;
                    }
                }
            }
        }
        result
    }
}

#[cfg(all(test, feature = "editor"))]
mod table_cell_tests {
    use super::*;
    use crate::{ParseOptions, ReaderDocument, Renderer, Theme};

    #[test]
    fn painted_grid_hits_empty_and_wrapped_cells_without_crossing_borders() {
        let document = ReaderDocument::parse_with_options(
            "| a | right |\n| --- | ---: |\n|  | 中文和 Emoji 😀，会多行折行。更多字。 |\n",
            ParseOptions::default(),
        );
        for width in [154.0, 460.0] {
            let layout = Renderer::default().layout_reader(&document, None, width, &Theme::light());
            for cell in 0..4 {
                let at = TextPosition { block: 0, cell, offset: 0 };
                let rect = layout.editor_table_cell_bounds(at).unwrap();
                for x in [rect.left + 0.25, rect.right - 0.25] {
                    for y in [rect.top + 0.25, rect.bottom - 0.25] {
                        assert_eq!(layout.editor_table_cell_hit([x, y]).unwrap().region(), cell);
                    }
                }
            }
            let empty = TextPosition { block: 0, cell: 2, offset: 0 };
            let rect = layout.editor_table_cell_bounds(empty).unwrap();
            assert_eq!(
                layout.editor_table_cell_hit([rect.center_x(), rect.center_y()]),
                Some(empty),
            );
            let line = layout.selection_caret_line(empty, false).unwrap();
            assert!(line.top >= rect.top && line.bottom <= rect.bottom && line.height() > 1.);
            let hit = layout.find("😀").remove(0);
            assert_eq!(hit.from.region(), 3);
            assert_eq!(hit.to.utf16_offset() - hit.from.utf16_offset(), 2);
        }
    }
}

#[cfg(test)]
mod document_selection_tests {
    use crate::{ParseOptions, ReaderDocument, Renderer, Theme};

    #[test]
    fn margins_use_document_edges_independent_of_horizontal_position() {
        let reader = ReaderDocument::parse_with_options("Header\n\nLast **body**", ParseOptions::default());
        let full = reader.full_selection().unwrap();
        let mut theme = Theme::light();
        let renderer = Renderer::default();
        for width in [210., 430.] {
            let layout = renderer.layout_reader(&reader, None, width, &theme);
            for x in [-40., width + 40.] {
                assert_eq!(layout.selection_hit([x, -1.]), Some(full.anchor));
                assert_eq!(
                    layout.selection_hit([x, layout.content_bottom() + 1.]),
                    Some(full.focus)
                );
            }
            assert_eq!(layout.selection_hit([f32::NAN, 0.]), None);
        }
        theme.selection.enabled = false;
        let layout = renderer.layout_reader(&reader, None, 210., &theme);
        assert_eq!(layout.selection_hit([0., 0.]), None);
    }
}
