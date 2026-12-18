//! Relate stable document offsets to the bounded native geometry snapshot.
use super::{literal_text::LiteralText, SourcePoint, TreeUpdate};
use accesskit::NodeId;
use crate::{
    accessibility::logical_text::{Content, LogicalText, Unit},
    AccessibilityId, ReaderDocument, Theme, ViewportAnchor,
};
use accesskit_windows::{LogicalDocument, LogicalRun, ReadingUnit};
use std::{ops::Range, sync::Arc};

pub(super) enum SourceText {
    Rendered(LogicalText),
    Literal(LiteralText),
}

impl SourceText {
    pub(super) fn new(document: Arc<ReaderDocument>, theme: &Theme) -> Self {
        Self::Rendered(LogicalText::new(document, theme.clone(), Content::Body))
    }

    pub(super) fn literal(document: Arc<ReaderDocument>, source: &str) -> Option<Self> {
        Some(Self::Literal(LiteralText::new(document, source)?))
    }

    pub(super) fn point(&self, offset: i32) -> Option<SourcePoint> {
        let (owner, utf16) = match self {
            Self::Rendered(text) => text.source_point(offset)?,
            Self::Literal(text) => return text.point(offset),
        };
        Some(SourcePoint { owner, utf16 })
    }

    pub(super) fn anchor(&self, offset: i32) -> Option<ViewportAnchor> {
        match self {
            Self::Rendered(text) => text.anchor(offset),
            Self::Literal(text) => text.anchor(offset),
        }
    }

    pub(super) fn offset_for_position(&self, position: crate::TextPosition) -> Option<i32> {
        match self {
            Self::Rendered(text) => text.offset_for_position(position),
            Self::Literal(text) => text.offset([position.block(), 0], position.utf16_offset()),
        }
    }
}

impl LogicalDocument for SourceText {
    fn len(&self) -> i32 {
        match self {
            Self::Rendered(text) => text.len(),
            Self::Literal(text) => text.len(),
        }
    }

    fn text(&self, range: Range<i32>) -> Option<String> {
        match self {
            Self::Rendered(text) => text.text(range.start, range.end),
            Self::Literal(text) => text.text(range),
        }
    }

    fn unit(&self, offset: i32, unit: ReadingUnit) -> Option<Range<i32>> {
        let Self::Rendered(text) = self else {
            let Self::Literal(text) = self else { unreachable!() };
            return text.unit(offset, unit);
        };
        let unit = match unit {
            ReadingUnit::Character => Unit::Grapheme,
            ReadingUnit::Word => Unit::Word,
            ReadingUnit::Line => Unit::Line,
            ReadingUnit::Paragraph => Unit::Paragraph,
        };
        text.text_at(offset, unit).map(|(_, from, to)| from..to)
    }

    fn offset(&self, [block, part]: [usize; 2], utf16: usize) -> Option<i32> {
        match self {
            Self::Rendered(text) => text.offset_for(AccessibilityId { block, part }, utf16),
            Self::Literal(text) => text.offset([block, part], utf16),
        }
    }

    fn break_len(&self, owner: [usize; 2]) -> i32 {
        match self {
            Self::Rendered(_) => 1,
            Self::Literal(text) => text.break_len(owner),
        }
    }
}

pub(super) struct BoundSource {
    pub root: NodeId,
    pub revision: u64,
    pub document: Arc<SourceText>,
    pub runs: Vec<LogicalRun>,
    pub selection: Option<(crate::TextPosition, crate::TextPosition)>,
}

/// One committed UIA tree together with its matching logical source mapping.
pub struct AccessibilityFrame {
    pub(super) tree: TreeUpdate,
    pub(super) sources: Vec<BoundSource>,
}

impl AccessibilityFrame {
    pub(super) fn plain(tree: TreeUpdate) -> Self {
        Self { tree, sources: Vec::new() }
    }
}
