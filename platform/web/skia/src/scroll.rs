//! Translate the renderer's measured geometry for the browser scroll host.
use jade_markdown::{
    editor::{ScrollAnchor, ScrollSpan, VisualDocument, VisualPosition},
    Layout,
};
use std::ops::Range;

#[repr(C)]
#[derive(Default)]
pub(crate) struct SourceAnchor {
    byte: u32,
    /// Negative for an anchor produced by local block interpolation.
    inset: f32,
}

fn span(raw: Range<usize>, bounds: Range<f32>) -> Option<ScrollSpan> {
    ScrollSpan::new(
        ScrollAnchor {
            source: raw.start,
            y: bounds.start,
        },
        ScrollAnchor {
            source: raw.end,
            y: bounds.end,
        },
    )
}

fn table_span(
    layout: &Layout,
    projection: &VisualDocument,
    block: usize,
    row: usize,
) -> Option<(Range<usize>, Range<f32>)> {
    let start = projection.table_row_source(block, row)?;
    let end = projection
        .table_row_source(block, row + 1)
        .or_else(|| projection.source_range(block).map(|range| range.end))?;
    Some((start..end, layout.editor_table_row_bounds(block, row)?))
}

pub(crate) fn source_anchor(
    layout: &Layout,
    projection: &VisualDocument,
    text: &str,
    y: f32,
) -> Option<SourceAnchor> {
    let anchor = layout.viewport_anchor(y)?;
    let block = anchor.block();
    let measured = anchor
        .editor_table_row()
        .and_then(|(row, _)| {
            let (raw, bounds) = table_span(layout, projection, block, row)?;
            let sample = y.clamp(bounds.start, bounds.end);
            Some((span(raw, bounds)?.source_at_y_with_text(sample, text)?, -1.))
        })
        .or_else(|| {
            anchor.editor_line().and_then(|(utf16, inset)| {
                Some((
                    projection.source_at(VisualPosition { block, utf16 }, false)?,
                    inset.max(0.),
                ))
            })
        });
    let (byte, inset) = if let Some((byte, inset)) = measured {
        (byte, inset)
    } else {
        let bounds = layout.block_bounds(block)?;
        let sample = y.clamp(bounds.start, bounds.end);
        (
            span(projection.source_range(block)?, bounds)?.source_at_y_with_text(sample, text)?,
            -1.,
        )
    };
    Some(SourceAnchor {
        byte: byte.try_into().ok()?,
        inset,
    })
}

pub(crate) fn scroll_offset(
    layout: &Layout,
    projection: &VisualDocument,
    byte: usize,
    inset: f32,
) -> Option<f32> {
    let block = projection.block_at_source(byte)?;
    let raw = projection.source_range(block)?;
    let bounds = layout.block_bounds(block)?;
    if byte <= raw.start && !raw.contains(&byte) {
        return Some(bounds.start);
    }
    if let Some((raw, bounds)) = projection
        .source_table_row(block, byte)
        .and_then(|row| table_span(layout, projection, block, row))
    {
        let byte = byte.clamp(raw.start, raw.end);
        return span(raw, bounds)?.y_at_source(byte);
    }
    let line = (|| {
        let at = projection
            .position_in_block(block, byte)?
            .reader_position(0)?;
        let rect = layout.selection_caret_line(at, false)?;
        Some(rect.top..rect.bottom)
    })();
    if let Some(line) = line {
        return Some(line.start + inset.clamp(0., (line.end - line.start - 0.5).max(0.)));
    }
    let byte = byte.clamp(raw.start, raw.end);
    span(raw, bounds)?.y_at_source(byte)
}
