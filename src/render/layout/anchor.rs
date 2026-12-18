//! Pin the beginning of the first visible source line across width changes.
use super::Layout;
use crate::render::supplement::Extra;

#[derive(Clone, Copy, Debug)]
pub struct ViewportAnchor {
    block: usize,
    block_offset: f32,
    line: Option<WithinBlock>,
}

impl ViewportAnchor {
    pub(crate) fn for_block(block: usize) -> Self {
        Self { block, block_offset: 0.0, line: None }
    }

    pub(crate) fn for_accessibility(
        block: usize,
        region: Option<crate::search::SearchRegion>,
        offset: usize,
    ) -> Self {
        use crate::search::SearchRegion;
        let line = match region {
            Some(SearchRegion::Text) => Some(WithinBlock::Text { offset, inset: 0.0 }),
            Some(SearchRegion::TableCell { row, .. }) => Some(WithinBlock::Table { row, inset: 0.0 }),
            None => None,
        };
        Self { block, block_offset: 0.0, line }
    }

    /// Global block number, or local to a sliced layout until rebased.
    pub fn block(self) -> usize {
        self.block
    }

    /// Leading UTF-16 position and inset of the visible shaped line.
    #[cfg(feature = "editor")]
    pub fn editor_line(self) -> Option<(usize, f32)> {
        if let Some(WithinBlock::Text { offset, inset }) = self.line {
            Some((offset, inset))
        } else {
            None
        }
    }

    /// Row and inset of the visible part of a measured table.
    #[cfg(feature = "editor")]
    pub fn editor_table_row(self) -> Option<(usize, f32)> {
        if let Some(WithinBlock::Table { row, inset }) = self.line {
            Some((row, inset))
        } else {
            None
        }
    }

    /// Rebase an anchor taken from a source block range into the whole document.
    pub fn with_block_base(self, first: usize) -> Option<Self> {
        Some(Self {
            block: self.block.checked_add(first)?,
            ..self
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum WithinBlock {
    // A UTF-16 source offset is stable when a different width wraps the same text.
    Text { offset: usize, inset: f32 },
    Table { row: usize, inset: f32 },
}

impl Layout {
    /// Renderer-local measured geometry, not an estimate for unfinished rows.
    #[cfg(feature = "editor")]
    pub fn editor_table_row_bounds(&self, block: usize, row: usize) -> Option<std::ops::Range<f32>> {
        let item = self.blocks.get(block)?;
        let Some(Extra::Table(rows)) = &item.extra else {
            return None;
        };
        let rect = rows.get(row)?.rect;
        Some(item.origin[1] + rect.top..item.origin[1] + rect.bottom)
    }

    pub fn viewport_anchor(&self, y: f32) -> Option<ViewportAnchor> {
        let block = self.block_at(y);
        let paint = self.blocks.get(block)?;
        let local = y - paint.origin[1];
        let line = paint.content.as_ref().and_then(|content| {
            if !(0.0..content.height()).contains(&local) {
                return None;
            }
            content.with_text(|text| {
                let (mut lo, mut hi) = (0, text.line_number());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let metrics = text.get_line_metrics_at(mid)?;
                    if (metrics.baseline + metrics.descent) as f32 <= local {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                let metrics = text.get_line_metrics_at(lo)?;
                let top = (metrics.baseline - metrics.ascent) as f32;
                Some(WithinBlock::Text {
                    offset: content.source_offset(metrics.start_index),
                    inset: local - top,
                })
            })
        });
        let line = line.or_else(|| {
            let Some(Extra::Table(rows)) = &paint.extra else {
                return None;
            };
            let row = rows.partition_point(|r| r.rect.bottom <= local);
            let inset = local - rows.get(row)?.rect.top;
            (inset >= 0.0).then_some(WithinBlock::Table { row, inset })
        });
        Some(ViewportAnchor {
            block,
            block_offset: y - paint.top,
            line,
        })
    }

    /// An incomplete table prefix must not restore an anchor in a row it has not measured.
    #[doc(hidden)]
    pub fn measured_viewport_offset(&self, anchor: ViewportAnchor) -> Option<f32> {
        self.measured_viewport_offset_from(anchor, 0)
    }

    /// Measured offset in a bounded viewport; an unmeasured table row has no offset yet.
    #[doc(hidden)]
    pub fn measured_viewport_offset_from(
        &self,
        anchor: ViewportAnchor,
        first: usize,
    ) -> Option<f32> {
        if let Some(WithinBlock::Table { row, .. }) = anchor.line {
            let Some(Extra::Table(rows)) = &self.blocks.get(anchor.block.checked_sub(first)?)?.extra
            else {
                return None;
            };
            if row >= rows.len() {
                return None;
            }
        }
        self.viewport_offset(anchor, first)
    }

    /// Restore an anchor. Pass zero for a full layout, or the first source block
    /// for a temporary layout created by `layout_reader_window`.
    pub fn viewport_offset(&self, anchor: ViewportAnchor, first_block: usize) -> Option<f32> {
        let paint = self.blocks.get(anchor.block.checked_sub(first_block)?)?;
        let y = match anchor.line {
            Some(WithinBlock::Text { offset, inset }) => {
                paint.content.as_ref().and_then(|content| {
                    content.with_text(|text| {
                        let line = text.get_line_number_at_utf16_offset(content.layout_offset(offset, true))?;
                        let metrics = text.get_line_metrics_at(line)?;
                        Some(paint.origin[1] + (metrics.baseline - metrics.ascent) as f32 + inset)
                    })
                })
            }
            Some(WithinBlock::Table { row, inset }) => match &paint.extra {
                Some(Extra::Table(rows)) => rows.get(row).map(|r| {
                    paint.origin[1] + r.rect.top + inset.min((r.rect.height() - 0.5).max(0.0))
                }),
                _ => None,
            },
            None => None,
        };
        Some(y.unwrap_or(paint.top + anchor.block_offset))
    }
}
