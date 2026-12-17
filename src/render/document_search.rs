//! Resolve document-search positions against already measured Skia text.
use super::{layout::Layout, supplement::Extra};
use crate::{
    search::{SearchHit, SearchOverlay, SearchRegion},
    Theme,
};
use skia_safe::{Canvas, Color, Color4f, Paint, Rect};
use std::ops::Range;

impl Layout {
    /// Actual glyph rectangles for a document hit, relative to this layout.
    /// None means its block or table row has not been measured in this view.
    pub fn document_match_rects(&self, hit: SearchHit, first_block: usize) -> Option<Vec<Rect>> {
        if hit.start >= hit.end {
            return None;
        }
        let paint = self.blocks.get(hit.block.checked_sub(first_block)?)?;
        let (content, [x, y]) = match hit.region {
            SearchRegion::Text => (paint.content.as_ref()?, paint.origin),
            SearchRegion::TableCell { row, column } => {
                let Some(Extra::Table(rows)) = &paint.extra else {
                    return None;
                };
                let row = rows.get(row)?;
                let (rect, content) = row.cells.get(column)?;
                (
                    content.as_ref(),
                    [
                        paint.origin[0] + rect.left + row.pad,
                        paint.origin[1] + rect.top + row.pad,
                    ],
                )
            }
        };
        let mut rects: Vec<_> = content
            .rects(hit.start..hit.end)
            .map(|r| r.with_offset((x, y)))
            .collect();
        if rects.is_empty() {
            // A substring may be shorter than one grapheme (emoji/combining
            // marks). Keep its visible line navigable even without a tight box.
            if let Some(rect) = content.with_text(|text| {
                let line =
                    text.get_line_number_at_utf16_offset(content.layout_offset(hit.start, true))?;
                let m = text.get_line_metrics_at(line)?;
                Some(Rect::from_xywh(
                    x + m.left as f32,
                    y + (m.baseline - m.ascent) as f32,
                    (m.width as f32).max(1.0),
                    ((m.ascent + m.descent) as f32).max(1.0),
                ))
            }) {
                rects.push(rect);
            }
        }
        Some(rects)
    }

    /// Draw the visible document hits over structural backgrounds, but beneath
    /// the text. Synchronous code coloring is useful during live width changes.
    pub fn paint_document_search(
        &self,
        canvas: &Canvas,
        visible: Range<f32>,
        theme: &Theme,
        overlay: SearchOverlay<'_>,
        synchronous_code_colors: bool,
    ) {
        if synchronous_code_colors {
            self.prepare_visible_sync(visible.clone(), theme);
        } else {
            self.prepare_viewport(visible.clone(), theme);
        }
        let mut ink = Vec::new();
        let first = overlay
            .first_block
            .saturating_add(self.block_at(visible.start));
        let end = overlay.first_block.saturating_add(
            self.block_at(visible.end)
                .saturating_add(1)
                .min(self.blocks.len()),
        );
        let start = overlay.hits.partition_point(|hit| hit.block < first);
        for (offset, hit) in overlay.hits[start..].iter().enumerate() {
            if hit.block >= end {
                break;
            }
            let block = hit.block - overlay.first_block;
            let row = match hit.region {
                SearchRegion::Text => None,
                SearchRegion::TableCell { row, .. } => {
                    let Some(Extra::Table(rows)) = &self.blocks[block].extra else {
                        continue;
                    };
                    let Some(r) = rows.get(row) else {
                        continue;
                    };
                    let y = self.blocks[block].origin[1];
                    if r.rect.top + y >= visible.end || r.rect.bottom + y <= visible.start {
                        continue;
                    }
                    Some(row)
                }
            };
            let color = if Some(start + offset) == overlay.active {
                theme.active_search_highlight
            } else {
                theme.search_highlight
            };
            if color.a() == 0 {
                continue;
            }
            if let Some(rects) = self.document_match_rects(*hit, overlay.first_block) {
                ink.extend(
                    rects
                        .into_iter()
                        .filter(|r| r.top < visible.end && r.bottom > visible.start)
                        .map(|rect| SearchInk {
                            block,
                            row,
                            rect,
                            color,
                        }),
                );
            }
        }
        self.paint_with_search(
            canvas,
            visible,
            theme,
            &[],
            &ink,
            &mut super::paragraph::paint,
        );
    }
}

pub(super) struct SearchInk {
    pub(super) block: usize,
    pub(super) row: Option<usize>,
    rect: Rect,
    color: Color,
}

impl SearchInk {
    pub(super) fn paint_all(items: &[Self], canvas: &Canvas) {
        for found in items {
            canvas.draw_rect(found.rect, &Paint::new(Color4f::from(found.color), None));
        }
    }
}
