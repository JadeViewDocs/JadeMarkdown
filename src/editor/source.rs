//! The literal-source projection for any host, laid out by the same reader renderer.
use super::offsets::grapheme_at_utf16;
use super::{
    adjacent_grapheme, byte_to_utf16, preferred_eol, snap_grapheme, EditError, Editor, Selection,
    VisualPosition,
};
use crate::{
    core::{blocks::ReaderBlock, Block, Face, Run},
    ParseOptions, ReaderDocument,
};
use std::{ops::Range, sync::Arc};

/// Revision-scoped literal lines and positions for the source pane. Markdown is not parsed here.
pub struct SourceDocument {
    revision: u64,
    reader: Arc<ReaderDocument>,
    lines: Vec<Range<usize>>,
}

impl SourceDocument {
    pub fn new(editor: &Editor) -> Self {
        Self::literal(
            editor.source(),
            editor.editable_start(),
            editor.revision(),
            Face::default(),
            false,
        )
    }

    pub(super) fn literal(
        source: &str,
        base: usize,
        revision: u64,
        face: Face,
        strike: bool,
    ) -> Self {
        let mut lines = Vec::new();
        let mut nodes = Vec::new();
        let mut push = |range: Range<usize>| {
            // An invisible space gives an empty line real height and hit geometry.
            // The source range stays empty; it is not a stored or copyable character.
            let text = if range.is_empty() {
                " "
            } else {
                &source[range.clone()]
            };
            nodes.push(ReaderBlock::Basic(
                Block {
                    runs: vec![Run {
                        text: text.to_owned(),
                        face,
                        link: None,
                        link_start: false,
                        strike,
                    }],
                    ..Block::default()
                }
                .into(),
            ));
            lines.push(range);
        };
        let mut start = base;
        for (i, ending) in source[base..].match_indices(['\r', '\n']) {
            let i = base + i;
            if i < start {
                continue;
            }
            push(start..i);
            start = i + if ending == "\r" && source.as_bytes().get(i + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
        }
        push(start..source.len());
        Self {
            revision,
            reader: Arc::new(ReaderDocument {
                nodes,
                options: ParseOptions { html: false },
            }),
            lines,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn reader(&self) -> &Arc<ReaderDocument> {
        &self.reader
    }

    pub fn line_range(&self, block: usize) -> Option<Range<usize>> {
        self.lines.get(block).cloned()
    }

    fn line_text(&self, block: usize) -> Option<&str> {
        match self.reader.nodes.get(block)? {
            ReaderBlock::Basic(line) => Some(line.display_text()),
            _ => None,
        }
    }

    pub fn position_at(&self, source_byte: usize) -> Option<VisualPosition> {
        let block = self
            .lines
            .partition_point(|r| r.start <= source_byte)
            .checked_sub(1)?;
        let range = &self.lines[block];
        if source_byte > range.end {
            return None;
        }
        let byte = source_byte - range.start;
        let text = self.line_text(block)?;
        let byte = snap_grapheme(text, byte, false)?;
        Some(VisualPosition {
            block,
            utf16: byte_to_utf16(text, byte)?,
        })
    }

    pub fn source_at(&self, p: VisualPosition, trailing: bool) -> Option<usize> {
        let range = self.lines.get(p.block)?;
        if range.is_empty() {
            return Some(range.start);
        }
        let text = self.line_text(p.block)?;
        Some(range.start + grapheme_at_utf16(text, p.utf16, trailing)?)
    }
}

impl Editor {
    /// Insert literal source as one independent undo entry, suitable for paste
    /// or committed IME text. New line breaks adopt the local line ending.
    pub fn insert_source(&mut self, text: &str) -> Result<bool, EditError> {
        self.insert_source_inner(text, None)
    }

    /// Type a keyboard text input. Adjacent insertions within 500 ms share one undo
    /// group; pass elapsed time from the same monotonic origin for this editor.
    /// Each input still emits a document edit event. Use [Self::insert_source] for
    /// IME commits and other standalone edits.
    pub fn type_source(&mut self, text: &str, now: std::time::Duration) -> Result<bool, EditError> {
        self.insert_source_inner(text, Some(now))
    }

    fn insert_source_inner(
        &mut self,
        text: &str,
        typed_at: Option<std::time::Duration>,
    ) -> Result<bool, EditError> {
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        if text.contains('\0') {
            return Err(EditError::Unsupported);
        }
        let range = self.selection().range();
        if !text.contains(['\r', '\n']) {
            let selection = Selection::caret(range.start + text.len());
            return if let Some(now) = typed_at {
                self.replace_typed(self.revision(), range, text, selection, now)
            } else {
                self.replace(self.revision(), range, text, selection)
            };
        }
        let eol = preferred_eol(self.source(), range.start);
        let crlf = text.matches("\r\n").count();
        let extra = if eol == "\r\n" {
            text.matches(['\r', '\n']).count() - crlf
        } else {
            0
        };
        super::history::check_budget(range.len(), (text.len() - crlf).saturating_add(extra))?;
        let insert = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\n', eol);
        let selection = Selection::caret(range.start + insert.len());
        self.replace(self.revision(), range, &insert, selection)
    }

    /// Delete a selection or one complete extended grapheme (also treating CRLF as a unit).
    pub fn delete_source(&mut self, forward: bool) -> Result<bool, EditError> {
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        let mut range = self.selection().range();
        let start = self.editable_start();
        if range.is_empty() {
            let at = range.start;
            let bytes = &self.source()[start..];
            let p = at - start;
            let Some((min, max)) =
                snap_grapheme(bytes, p, false).zip(snap_grapheme(bytes, p, true))
            else {
                return Err(EditError::InvalidBoundary);
            };
            if min != max {
                range = start + min..start + max;
            } else if let Some(next) = adjacent_grapheme(bytes, p, forward) {
                range = (start + next).min(at)..(start + next).max(at);
            }
        }
        let selection = Selection::caret(range.start);
        self.replace(self.revision(), range, "", selection)
    }
}
