//! Relate stable document offsets to the bounded native geometry snapshot.
use super::{SourcePoint, TreeUpdate};
use crate::{
    accessibility::logical_text::{Content, LogicalText, Unit},
    AccessibilityId, ReaderDocument, Theme, ViewportAnchor,
};
use accesskit_windows::{LogicalDocument, LogicalRun, ReadingUnit};
use std::{ops::Range, sync::Arc};

pub(super) struct SourceText(LogicalText);

impl SourceText {
    pub(super) fn new(document: Arc<ReaderDocument>, theme: &Theme) -> Self {
        Self(LogicalText::new(document, theme.clone(), Content::Body))
    }

    pub(super) fn point(&self, offset: i32) -> Option<SourcePoint> {
        let (owner, utf16) = self.0.source_point(offset)?;
        Some(SourcePoint { owner, utf16 })
    }

    pub(super) fn anchor(&self, offset: i32) -> Option<ViewportAnchor> {
        self.0.anchor(offset)
    }
}

impl LogicalDocument for SourceText {
    fn len(&self) -> i32 {
        self.0.len()
    }

    fn text(&self, range: Range<i32>) -> Option<String> {
        self.0.text(range.start, range.end)
    }

    fn unit(&self, offset: i32, unit: ReadingUnit) -> Option<Range<i32>> {
        let unit = match unit {
            ReadingUnit::Character => Unit::Grapheme,
            ReadingUnit::Word => Unit::Word,
            ReadingUnit::Line => Unit::Line,
            ReadingUnit::Paragraph => Unit::Paragraph,
        };
        self.0.text_at(offset, unit).map(|(_, from, to)| from..to)
    }

    fn offset(&self, [block, part]: [usize; 2], utf16: usize) -> Option<i32> {
        self.0.offset_for(AccessibilityId { block, part }, utf16)
    }
}

/// One committed UIA tree together with its matching logical source mapping.
pub struct AccessibilityFrame {
    pub(super) tree: TreeUpdate,
    pub(super) source: Option<(u64, Arc<SourceText>, Vec<LogicalRun>)>,
}

impl AccessibilityFrame {
    pub(super) fn plain(tree: TreeUpdate) -> Self {
        Self { tree, source: None }
    }
}
