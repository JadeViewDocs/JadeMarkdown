//! Carry only width-independent measurements across a large-document reflow.
use super::Layout;
use crate::core::{blocks::ReaderBlock, Kind, SharedBlock};
use crate::{ReaderDocument, Theme};
use pulldown_cmark::Alignment;

#[derive(Clone, Copy)]
pub(in crate::render) struct TextGeometry {
    pub height: f32,
    pub intrinsic_width: f32,
    pub single_line: bool,
}

#[derive(Default)]
pub(super) struct WidthReuse(Vec<Option<TextGeometry>>);

impl WidthReuse {
    pub(super) fn new(
        previous: &Layout,
        document: &ReaderDocument,
        width: f32,
        margin: f32,
        theme: &Theme,
    ) -> Self {
        Self(
            previous
                .blocks
                .iter()
                .zip(&document.nodes)
                // Bound the geometry copied at resize time even for extreme documents.
                .take(65_536)
                .map(|(paint, node)| {
                    let ReaderBlock::Basic(block) = node else {
                        return None;
                    };
                    if !matches!(block.kind, Kind::Paragraph | Kind::Heading(_) | Kind::Code)
                        || !matches!(block.align, Alignment::None | Alignment::Left)
                    {
                        return None;
                    }
                    let placement = BlockWidth::new(block, margin, width, theme);
                    let hard_lines = matches!(block.kind, Kind::Code);
                    paint
                        .content
                        .as_ref()?
                        .reusable_geometry(placement.content(), hard_lines)
                })
                .collect(),
        )
    }

    pub(super) fn at(&self, block: usize) -> Option<TextGeometry> {
        self.0.get(block).copied().flatten()
    }
}

pub(super) struct BlockWidth {
    pub x: f32,
    pub area: f32,
    pub pad: f32,
}

impl BlockWidth {
    pub(super) fn new(block: &SharedBlock, margin: f32, width: f32, theme: &Theme) -> Self {
        let x = margin + (theme.list_indent * block.depth as f32).min(width * 0.23);
        let area = (width - margin - x).max(1.0);
        let pad = match block.kind {
            Kind::Code => theme.code_padding,
            _ if block.quotes > 0 => theme.quote_padding,
            _ => 0.0,
        }
        .min((area - 1.0) * 0.5);
        Self { x, area, pad }
    }

    pub(super) fn content(&self) -> f32 {
        self.area - 2.0 * self.pad
    }
}
