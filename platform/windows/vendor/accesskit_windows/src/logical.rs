// JadeMarkdown extension to the AccessKit Windows adapter.
// Licensed under Apache-2.0 or MIT at your option.

#![allow(non_upper_case_globals)]

use accesskit::{NodeId, Role};
use accesskit_consumer::{NodeRef, TextPosition, TextRange};
use std::{collections::HashMap, ops::Range, sync::Arc};

/// Source offsets are scalar positions. The Windows adapter handles UTF-16
/// export and the currently measured UIA coordinate space separately.
pub trait LogicalDocument: Send + Sync {
    fn len(&self) -> i32;
    fn text(&self, range: Range<i32>) -> Option<String>;
    fn unit(&self, offset: i32, unit: ReadingUnit) -> Option<Range<i32>>;
    fn offset(&self, owner: [usize; 2], utf16: usize) -> Option<i32>;
    fn break_len(&self, _owner: [usize; 2]) -> i32 { 1 }
}

#[derive(Clone, Copy)]
pub enum ReadingUnit {
    Character,
    Word,
    Line,
    Paragraph,
}

pub struct LogicalRun {
    pub node: NodeId,
    pub owner: [usize; 2],
    pub utf16_base: usize,
    pub offsets: Arc<[usize]>,
}

pub enum LogicalAction {
    Reveal { offset: i32, top: bool },
    Select(Range<i32>),
}

/// Snapshot of the stable source and this frame's mapping to measured text.
pub struct LogicalProjection {
    pub(crate) document: Arc<dyn LogicalDocument>,
    root: Option<NodeId>,
    pub(crate) selection: Option<Arc<dyn Fn() -> Option<Range<i32>> + Send + Sync>>,
    runs: HashMap<NodeId, LogicalRun>,
    pub(crate) notify: Arc<dyn Fn(LogicalAction) + Send + Sync>,
}

impl LogicalProjection {
    pub fn new(
        document: Arc<dyn LogicalDocument>,
        runs: Vec<LogicalRun>,
        notify: impl Fn(LogicalAction) + Send + Sync + 'static,
    ) -> Self {
        Self {
            document,
            root: None,
            selection: None,
            runs: runs.into_iter().map(|run| (run.node, run)).collect(),
            notify: Arc::new(notify),
        }
    }

    /// Bind this transcript to one specific control in a multi-pane HWND.
    pub fn for_root(mut self, root: NodeId) -> Self {
        self.root = Some(root);
        self
    }

    pub fn with_selection(mut self, selection: Option<Arc<dyn Fn() -> Option<Range<i32>> + Send + Sync>>) -> Self {
        self.selection = selection;
        self
    }

    pub(crate) fn belongs_to(&self, node: &NodeRef) -> bool {
        self.root.map_or_else(
            || node.role() == Role::Document,
            |root| node.tree_state.locate_node(node.id()).is_some_and(|(id, _)| id == root),
        )
    }

    pub(crate) fn offset(&self, position: TextPosition) -> Option<i32> {
        let raw = position.to_raw();
        let run = self.runs.get(&raw.node)?;
        let offset = *run.offsets.get(raw.character_index)?;
        let origin = self.document.offset(run.owner, run.utf16_base + offset)?;
        // The measured layer represents a structural end-of-paragraph break
        // by mapping both sides to the final source caret.
        let after_break = raw.character_index + 1 == run.offsets.len()
            && raw.character_index > 0
            && run.offsets[raw.character_index - 1] == offset;
        origin.checked_add(if after_break { self.document.break_len(run.owner) } else { 0 })
    }

    pub(crate) fn range_offsets(&self, range: &TextRange) -> Option<Range<i32>> {
        let start = self.offset(range.start())?;
        let end = self.offset(range.end())?;
        (start <= end).then_some(start..end)
    }

    pub(crate) fn measured<'a>(
        &self,
        node: &'a NodeRef,
        span: Range<i32>,
        exact: bool,
    ) -> Option<TextRange<'a>> {
        let whole = node.document_range();
        let mut current = 0usize;
        let mut lo = None;
        let mut hi = None;
        let mut seen_lo = i32::MAX;
        let mut seen_hi = 0;
        whole.traverse_text(|node, text| {
            let count = text.chars().count();
            if let Some((id, _)) = node.tree_state.locate_node(node.id()) {
                if let Some(run) = self.runs.get(&id) {
                    if let Some(base) = run
                        .offsets
                        .first()
                        .and_then(|&at| self.document.offset(run.owner, run.utf16_base + at))
                    {
                        let last = base + count as i32;
                        seen_lo = seen_lo.min(base);
                        seen_hi = seen_hi.max(last);
                        if span.start <= last && span.end >= base {
                            if !(span.start < span.end && (span.start == last || span.end == base))
                            {
                                let left = span.start.clamp(base, last);
                                let right = span.end.clamp(base, last);
                                lo.get_or_insert(current + (left - base) as usize);
                                hi = Some(current + (right - base) as usize);
                            }
                        }
                    }
                }
            }
            current += count;
            None::<()>
        });
        if exact && (span.start < seen_lo || span.end > seen_hi) {
            return None;
        }
        let mut range = whole;
        range.set_start(node.text_position_from_global_usv_index(lo?)?);
        range.set_end(node.text_position_from_global_usv_index(hi?)?);
        Some(range)
    }
}

use std::sync::RwLock;
use windows::Win32::UI::Accessibility::{
    TextUnit, TextUnit_Character, TextUnit_Document, TextUnit_Format, TextUnit_Line, TextUnit_Page,
    TextUnit_Paragraph, TextUnit_Word,
};

pub(crate) struct SourceRange {
    pub(crate) document: Arc<dyn LogicalDocument>,
    pub(crate) span: RwLock<Range<i32>>,
}

impl SourceRange {
    pub(crate) fn new(document: Arc<dyn LogicalDocument>) -> Self {
        let len = document.len();
        Self {
            document,
            span: RwLock::new(0..len),
        }
    }

    pub(crate) fn unit(&self, offset: i32, unit: TextUnit) -> Option<Range<i32>> {
        if matches!(unit, TextUnit_Document | TextUnit_Page) {
            return Some(0..self.document.len());
        }
        let unit = match unit {
            TextUnit_Character => ReadingUnit::Character,
            TextUnit_Word => ReadingUnit::Word,
            TextUnit_Line => ReadingUnit::Line,
            TextUnit_Paragraph | TextUnit_Format => ReadingUnit::Paragraph,
            _ => return None,
        };
        self.document.unit(offset, unit)
    }

    pub(crate) fn moved(&self, mut at: i32, unit: TextUnit, count: i32) -> Option<(i32, i32)> {
        let mut steps = 0;
        let len = self.document.len();
        for _ in 0..count.unsigned_abs() {
            let next = if count > 0 && at < len {
                self.unit(at, unit)?.end
            } else if count < 0 && at > 0 {
                self.unit(at - 1, unit)?.start
            } else {
                break;
            };
            if (count > 0 && next <= at) || (count < 0 && next >= at) {
                break;
            }
            at = next;
            steps += count.signum();
        }
        Some((at, steps))
    }
}

impl Clone for SourceRange {
    fn clone(&self) -> Self {
        Self {
            document: self.document.clone(),
            span: RwLock::new(self.span.read().unwrap().clone()),
        }
    }
}
