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
impl Region<'_> {
    fn position(&self, block: usize, at: [f32; 2]) -> TextPosition {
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
            .map(move |(cell, (pad, (r, c)))| Region {
                cell,
                rect: Rect::from_xywh(x + r.left + pad, y + r.top + pad, c.width(), c.height()),
                content: c,
            });
        title.into_iter().chain(body).chain(table)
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
        let region = block.regions().find(|r| r.cell == at.cell)?;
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
                    return bounds.map(|bounds| (url.as_str(), bounds));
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
        let [x, _, bottom] = self.caret_edges(at, end, skia_safe::textlayout::RectHeightStyle::Tight)?;
        Some([x, bottom])
    }

    /// Full shaped line height at an insertion edge; width is assigned by the host's text system.
    #[cfg(feature = "editor")]
    pub fn selection_caret_line(&self, at: TextPosition, end: bool) -> Option<Rect> {
        if self.selectable && at.cell == 0 && at.offset == 0 {
            let block = self.blocks.get(at.block)?;
            if (block.marker.is_some() || block.task.is_some())
                && block.content.as_ref().is_some_and(|c| c.plain.is_empty())
            {
                let [x, y] = block.origin;
                return Some(Rect::from_ltrb(x, y, x, block.bottom.max(y + 1.)));
            }
        }
        let [x, top, bottom] = self.caret_edges(at, end, skia_safe::textlayout::RectHeightStyle::Max)?;
        Some(Rect::from_ltrb(x, top, x, bottom))
    }

    fn caret_edges(
        &self,
        at: TextPosition,
        end: bool,
        height: skia_safe::textlayout::RectHeightStyle,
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
        let region = self
            .blocks
            .get(at.block)?
            .regions()
            .find(|r| r.cell == at.cell)?;
        region.content.with_text(|text| {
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
                        boxes.into_iter().rev().find(|b| b.rect.width() > 0.0)
                    } else {
                        boxes.into_iter().find(|b| b.rect.width() > 0.0)
                    };
                    if let Some(glyph) = glyph {
                        return Some((glyph, trailing));
                    }
                }
                None
            };
            let (box_, trailing) = nearest(end).or_else(|| nearest(!end))?;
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
