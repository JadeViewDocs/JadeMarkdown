//! An opt-in sidecar for the reader parse. Never equate a glyph offset to a source byte.
use super::commands::{Prefix, leading_prefix};
use super::{
    EditError, Editor, Selection, adjacent_grapheme, byte_to_utf16, offsets::grapheme_at_utf16,
    preferred_eol, snap_grapheme, utf16_to_byte,
};
use crate::{
    ParseOptions, ReaderDocument, TextPosition,
    core::{Face, Kind, SharedBlock, blocks::ReaderBlock},
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{ops::Range, sync::Arc};

#[path = "structure.rs"]
mod structure;
use structure::FlatItem;
pub use structure::VisualInput;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Bold,
    Italic,
}

impl Format {
    pub(super) fn delimiter(self) -> &'static str {
        match self {
            Self::Bold => "**",
            Self::Italic => "*",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VisualPosition {
    pub block: usize,
    pub utf16: usize,
}
impl VisualPosition {
    pub fn from_reader(position: TextPosition, block_base: usize) -> Option<Self> {
        (position.region() == 0).then_some(Self {
            block: position.block().checked_add(block_base)?,
            utf16: position.utf16_offset(),
        })
    }

    pub fn reader_position(self, block_base: usize) -> Option<TextPosition> {
        Some(TextPosition {
            block: self.block.checked_sub(block_base)?,
            cell: 0,
            offset: self.utf16,
        })
    }
}

struct Mark {
    kind: Format,
    raw: Range<usize>,
    inner: Range<usize>,
}
struct Piece {
    displayed: Range<usize>,
    raw: Range<usize>,
    exact: bool,
    protected: bool,
}
struct Map {
    text: Arc<str>,
    pieces: Vec<Piece>,
    marks: Vec<Mark>,
}
struct Block {
    origin: Range<usize>,
    map: Option<Map>,
    list: Option<FlatItem>,
}

/// Read-only rendering and a reversible subset of visual editing positions from the same parse.
pub struct VisualDocument {
    id: Arc<()>,
    revision: u64,
    doc: Arc<ReaderDocument>,
    blocks: Vec<Block>,
    disjoint_origins: bool,
    table_rows: std::collections::HashMap<usize, Box<[usize]>>,
}

fn markdown_table_rows(source: &str, origin: Range<usize>, count: usize) -> Option<Box<[usize]>> {
    // Match the source already validated by pulldown-cmark. Never guess a row
    // mapping for standalone HTML tables or irregular origin spans.
    let text = source.get(origin.clone())?;
    if count == 0 {
        return None;
    }
    let mut starts = vec![origin.start];
    let mut next = 0;
    for (at, ending) in text.match_indices(['\r', '\n']) {
        if at < next {
            continue;
        }
        next = at
            + if ending == "\r" && text.as_bytes().get(at + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
        if next < text.len() {
            starts.push(origin.start + next);
        }
        if starts.len() > count + 1 {
            return None;
        }
    }
    if starts.len() != count + 1 {
        return None;
    }
    let delimiter = source.get(starts[1]..starts.get(2).copied().unwrap_or(origin.end))?;
    if !delimiter.contains('-')
        || !delimiter
            .chars()
            .all(|c| c.is_ascii_whitespace() || matches!(c, ':' | '|' | '-'))
    {
        return None;
    }
    starts.remove(1);
    Some(starts.into_boxed_slice())
}

fn editable_map(
    source: &str,
    origin: &Range<usize>,
    block: &SharedBlock,
) -> Option<(Range<usize>, Map, Option<FlatItem>)> {
    if matches!(block.kind, Kind::Paragraph | Kind::Heading(_))
        && block.marker.is_none()
        && block.depth == 0
        && block.quotes == 0
    {
        return Some((
            origin.clone(),
            Map::new(source, origin.clone(), Arc::clone(block.display_text()))?,
            None,
        ));
    }
    // A top-level, single-line list item or quotation can be edited literally.
    // The reader's origin may start at its first text event, after the marker
    // or even after opening emphasis. Expand only to this validated raw line.
    if !matches!(block.kind, Kind::Paragraph) {
        return None;
    }
    let expected = match (block.quotes, block.depth, block.marker.as_ref()) {
        (1, 0, None) => Prefix::Quote,
        (0, 1, Some(marker)) => {
            if marker.ordinal.is_some() {
                Prefix::Ordered
            } else {
                Prefix::Bullet
            }
        }
        _ => return None,
    };
    let base = super::bom(source);
    let line_start = source
        .get(base..origin.start)?
        .rfind(['\r', '\n'])
        .map_or(base, |i| base + i + 1);
    let line = source.get(line_start..)?.split(['\r', '\n']).next()?;
    let line_end = line_start + line.len();
    let actual_end = origin.start
        + source
            .get(origin.clone())?
            .trim_end_matches(['\r', '\n'])
            .len();
    if actual_end > line_end {
        return None;
    }
    let indent = line.bytes().take_while(|b| *b == b' ').count();
    let (kind, prefix) = leading_prefix(line.get(indent..)?);
    if indent > 3 || kind != expected {
        return None;
    }
    let row = line_start..line_end;
    let list = match block.marker.as_ref() {
        Some(marker) => Some(FlatItem::new(source, row.clone(), marker)?),
        None => None,
    };
    let payload = list
        .as_ref()
        .map_or(line_start + indent + prefix..line_end, |item| {
            item.body.clone()
        });
    let display = block.display_text();
    let map = if list.is_some() && display.is_empty() && source[payload.clone()].trim().is_empty() {
        Map {
            text: Arc::clone(display),
            pieces: vec![Piece {
                displayed: 0..0,
                raw: payload.end..payload.end,
                exact: true,
                protected: false,
            }],
            marks: Vec::new(),
        }
    } else {
        Map::new(source, payload, Arc::clone(display))?
    };
    Some((row, map, list))
}

impl VisualDocument {
    pub fn new(editor: &Editor, options: ParseOptions) -> Self {
        let start = editor.editable_start();
        let source = editor.source();
        let (doc, origins) = ReaderDocument::parse_with_origins(&source[start..], options);
        let mut table_rows = std::collections::HashMap::new();
        let blocks: Vec<_> = doc
            .nodes
            .iter()
            .zip(origins)
            .enumerate()
            .map(|(index, (node, relative))| {
                let origin = start + relative.start..start + relative.end;
                if let ReaderBlock::Table(table) = node {
                    if let Some(rows) =
                        markdown_table_rows(source, origin.clone(), table.rows.len())
                    {
                        table_rows.insert(index, rows);
                    }
                }
                if let ReaderBlock::Basic(block) = node {
                    if let Some((origin, map, list)) = editable_map(source, &origin, block) {
                        return Block {
                            origin,
                            map: Some(map),
                            list,
                        };
                    }
                }
                Block {
                    origin,
                    map: None,
                    list: None,
                }
            })
            .collect();
        let disjoint_origins = blocks
            .windows(2)
            .all(|pair| pair[0].origin.end <= pair[1].origin.start);
        Self {
            id: Arc::clone(&editor.id),
            revision: editor.revision(),
            doc: Arc::new(doc),
            blocks,
            disjoint_origins,
            table_rows,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn reader(&self) -> &Arc<ReaderDocument> {
        &self.doc
    }
    pub fn source_range(&self, block: usize) -> Option<Range<usize>> {
        Some(self.blocks.get(block)?.origin.clone())
    }
    pub fn editable(&self, block: usize) -> bool {
        self.blocks.get(block).is_some_and(|b| b.map.is_some())
    }
    pub fn block_at_source(&self, source_byte: usize) -> Option<usize> {
        if self.disjoint_origins {
            let containing = self.blocks.partition_point(|b| b.origin.end <= source_byte);
            if self
                .blocks
                .get(containing)
                .is_some_and(|b| b.origin.contains(&source_byte))
            {
                return Some(containing);
            }
            let next = self
                .blocks
                .partition_point(|b| b.origin.start < source_byte);
            return Some(next.min(self.blocks.len().checked_sub(1)?));
        }
        // Equal or overlapping rich block ranges are permitted; prefer an actually containing one.
        self.blocks
            .iter()
            .position(|b| b.origin.start <= source_byte && source_byte < b.origin.end)
            .or_else(|| {
                self.blocks
                    .iter()
                    .position(|b| b.origin.start >= source_byte)
            })
            .or_else(|| self.blocks.len().checked_sub(1))
    }

    /// Get the source position of a Markdown table row. The delimiter line has
    /// no rendered row; HTML tables and unmatched source ranges have no map.
    pub fn table_row_source(&self, block: usize, row: usize) -> Option<usize> {
        self.table_rows.get(&block)?.get(row).copied()
    }

    pub fn source_table_row(&self, block: usize, source: usize) -> Option<usize> {
        let rows = self.table_rows.get(&block)?;
        Some(
            rows.partition_point(|&start| start <= source)
                .saturating_sub(1),
        )
    }

    /// Resolve a scroll position inside a known block without scanning the
    /// document or requiring the byte to be an editable caret.
    pub fn position_in_block(&self, block: usize, source: usize) -> Option<VisualPosition> {
        let map = self.blocks.get(block)?.map.as_ref()?;
        let display = map.display_at(source).unwrap_or_else(|| {
            let next = map.pieces.partition_point(|p| p.raw.start < source);
            map.pieces
                .get(next)
                .map_or(map.text.len(), |piece| piece.displayed.start)
        });
        Some(VisualPosition {
            block,
            utf16: byte_to_utf16(&map.text, display)?,
        })
    }

    /// First or last representable visual caret, skipping read-only blocks.
    pub fn document_edge(&self, end: bool) -> Option<usize> {
        if end {
            self.blocks
                .iter()
                .rev()
                .find_map(|b| b.map.as_ref()?.pieces.last().map(|p| p.raw.end))
        } else {
            self.blocks
                .iter()
                .find_map(|b| b.map.as_ref()?.pieces.first().map(|p| p.raw.start))
        }
    }

    pub(super) fn composition_style(&self, source: usize) -> Option<(Face, bool, Option<u8>)> {
        let block = self.block_at_source(source)?;
        let info = self.blocks.get(block)?;
        let map = info.map.as_ref()?;
        let display = map.display_at(source)?;
        let ReaderBlock::Basic(parsed) = self.doc.nodes.get(block)? else {
            return None;
        };
        let neighbor = display.min(map.text.len().saturating_sub(1));
        let (_, style) = parsed.styled_spans(neighbor).next()?;
        let mut face = style.face;
        let heading = match &parsed.kind {
            Kind::Heading(heading) => Some(heading.level),
            _ => None,
        };
        // A caret just before a closing delimiter inherits the inner style
        // even if the next displayed run begins at the same shaped position.
        face.bold = heading.is_some()
            || map.marks.iter().any(|mark| {
                mark.kind == Format::Bold && (mark.inner.start..=mark.inner.end).contains(&source)
            });
        face.italic = map.marks.iter().any(|mark| {
            mark.kind == Format::Italic && (mark.inner.start..=mark.inner.end).contains(&source)
        });
        Some((face, style.strike, heading))
    }

    /// A display caret on a formatting edge can use either adjacent source boundary.
    pub fn source_at(&self, p: VisualPosition, toward_end: bool) -> Option<usize> {
        let map = self.blocks.get(p.block)?.map.as_ref()?;
        map.source_at(
            grapheme_at_utf16(&map.text, p.utf16, toward_end)?,
            toward_end,
        )
    }

    /// A pointer hit inside an opaque inline code/link span must not move
    /// the editing caret to a different glyph. Ordinary adjacent text and
    /// the edges remain editable; the protected interior remains selectable.
    pub fn editable_source_hit(&self, p: VisualPosition, toward_end: bool) -> Option<usize> {
        let map = self.blocks.get(p.block)?.map.as_ref()?;
        let at = grapheme_at_utf16(&map.text, p.utf16, toward_end)?;
        if map
            .pieces
            .iter()
            .any(|piece| piece.protected && piece.displayed.start < at && at < piece.displayed.end)
        {
            return None;
        }
        map.source_at(at, toward_end)
    }

    pub fn is_detached_blank_line(&self, editor: &Editor, byte: usize) -> bool {
        self.check(editor).is_ok() && self.detached_blank_line(editor, &(byte..byte))
    }

    pub fn position_at(&self, source_byte: usize) -> Option<VisualPosition> {
        self.blocks.iter().enumerate().find_map(|(block, info)| {
            let map = info.map.as_ref()?;
            let display = map.display_boundary_at(source_byte)?;
            Some(VisualPosition {
                block,
                utf16: byte_to_utf16(&map.text, display)?,
            })
        })
    }

    pub fn nearest_position(&self, source_byte: usize) -> Option<VisualPosition> {
        if let Some(p) = self.position_at(source_byte) {
            return Some(p);
        }
        let block = self.block_at_source(source_byte)?;
        let map = self.blocks.get(block)?.map.as_ref()?;
        let edge = if let Some(byte) = map.display_at(source_byte) {
            snap_grapheme(&map.text, byte, false)?
        } else {
            let edge = map
                .pieces
                .iter()
                .flat_map(|p| {
                    [
                        (p.raw.start, p.displayed.start),
                        (p.raw.end, p.displayed.end),
                    ]
                })
                .min_by_key(|(source, _)| source.abs_diff(source_byte))?
                .1;
            snap_grapheme(&map.text, edge, false)?
        };
        Some(VisualPosition {
            block,
            utf16: byte_to_utf16(&map.text, edge)?,
        })
    }

    pub fn step(&self, source_byte: usize, forward: bool) -> Option<usize> {
        let position = self.position_at(source_byte)?;
        let map = self.blocks.get(position.block)?.map.as_ref()?;
        let offset = utf16_to_byte(&map.text, position.utf16)?;
        if let Some(next) = adjacent_grapheme(&map.text, offset, forward) {
            return map.source_at(next, !forward);
        }
        // Never jump across uneditable blocks with a text-editing keystroke.
        let block = if forward {
            self.blocks.get(position.block + 1)
        } else {
            self.blocks.get(position.block.checked_sub(1)?)
        }?;
        let map = block.map.as_ref()?;
        map.source_at(if forward { 0 } else { map.text.len() }, forward)
    }

    fn safe_span(&self, range: &Range<usize>) -> Option<(&Block, &Map)> {
        self.blocks.iter().find_map(|b| {
            let map = b.map.as_ref()?;
            map.contains_literal_span(range).then_some((b, map))
        })
    }

    pub fn accepts_text(&self, editor: &Editor) -> bool {
        let range = editor.selection().range();
        !editor.is_read_only()
            && self.check(editor).is_ok()
            && (self.safe_span(&range).is_some()
                || self.blank_tail(editor.source(), &range)
                || self.detached_blank_line(editor, &range))
    }

    fn blank_tail(&self, source: &str, range: &Range<usize>) -> bool {
        let floor = self
            .blocks
            .last()
            .map_or_else(|| super::bom(source), |b| b.origin.end);
        range.is_empty()
            && range.start >= floor
            && (source.get(floor..).is_some_and(|s| s.trim().is_empty())
                || (range.start == source.len()
                    && source.get(floor..).is_some_and(|tail| {
                        let head = tail.trim_start_matches(['\r', '\n']);
                        let levels = head.bytes().take_while(|b| *b == b'#').count();
                        (1..=6).contains(&levels)
                            && head.get(levels..).is_some_and(|s| {
                                !s.is_empty() && s.bytes().all(|b| b == b' ' || b == b'\t')
                            })
                    })))
    }

    pub(super) fn can_arm_block(&self, editor: &Editor) -> bool {
        let range = editor.selection().range();
        if self.check(editor).is_err()
            || !(self.blank_tail(editor.source(), &range)
                || self.detached_blank_line(editor, &range))
        {
            return false;
        }
        let raw = &editor.source()[editor.editable_start()..range.start];
        let indent = raw.rsplit(['\r', '\n']).next().unwrap_or_default();
        indent.len() <= 3 && indent.bytes().all(|b| b == b' ')
    }

    pub(super) fn can_arm_emphasis(&self, editor: &Editor) -> bool {
        let range = editor.selection().range();
        range.is_empty()
            && self.check(editor).is_ok()
            && (self.blank_tail(editor.source(), &range)
                || self.detached_blank_line(editor, &range)
                || self.safe_span(&range).is_some_and(|(_, map)| {
                    !map.marks
                        .iter()
                        .any(|mark| (mark.inner.start..=mark.inner.end).contains(&range.start))
                }))
    }

    fn recognizes_typing_marks(
        &self,
        editor: &Editor,
        range: &Range<usize>,
        replacement: &str,
        inner: Range<usize>,
    ) -> bool {
        let source = editor.source();
        let scope = self
            .safe_span(range)
            .map(|(b, _)| b.origin.clone())
            .unwrap_or_else(|| {
                let base = editor.editable_start();
                let start = source[base..range.start]
                    .rfind(['\r', '\n'])
                    .map_or(base, |i| base + i + 1);
                let end = source[range.end..]
                    .find(['\r', '\n'])
                    .map_or(source.len(), |i| range.end + i);
                start..end
            });
        // Ordinary typing never reparses a large document just to decide if a
        // newly inserted delimiter is legal. Inspect its small local block.
        if scope.len().saturating_add(replacement.len()) > 16 * 1024 {
            return false;
        }
        let mut trial = source[scope.clone()].to_owned();
        let before = inner.start - scope.start..inner.end - scope.start;
        trial.replace_range(
            range.start - scope.start..range.end - scope.start,
            replacement,
        );
        let snapshot = VisualDocument::new(&Editor::new(trial), self.doc.options);
        let typing = editor.visual_typing();
        snapshot
            .blocks
            .iter()
            .filter_map(|b| b.map.as_ref())
            .any(|map| {
                (!typing.bold
                    || map.marks.iter().any(|m| {
                        m.kind == Format::Bold
                            && m.inner.start <= before.start
                            && m.inner.end >= before.end
                    }))
                    && (!typing.italic
                        || map.marks.iter().any(|m| {
                            m.kind == Format::Italic
                                && m.inner.start <= before.start
                                && m.inner.end >= before.end
                        }))
            })
    }

    pub fn insert(&self, editor: &mut Editor, input: &str) -> Result<bool, EditError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        self.check(editor)?;
        let range = editor.selection().range();
        if !self.accepts_text(editor) || input.contains('\0') {
            return Err(EditError::Unsupported);
        }
        let eol = preferred_eol(editor.source(), range.start);
        let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
        let typing = editor.visual_typing();
        let left = editor.source()[..range.start]
            .rsplit(['\r', '\n'])
            .next()
            .unwrap_or("");
        if !typing.is_empty() && !normalized.trim().is_empty() {
            if normalized.contains('\n')
                || (typing.block.is_some() && !self.can_arm_block(editor))
                || (!typing.emphasis().is_empty() && !self.can_arm_emphasis(editor))
            {
                return Err(EditError::Unsupported);
            }
            let first = normalized.len() - normalized.trim_start().len();
            let last = first + normalized.trim().len();
            let mark = typing.emphasis();
            let candidate = |first, last| {
                let mut inserted = typing.block_prefix();
                inserted.push_str(&literal(&normalized[..first], left, eol));
                inserted.push_str(mark);
                let from = range.start + inserted.len();
                inserted.push_str(&literal(&normalized[first..last], left, eol));
                let inside = range.start + inserted.len();
                inserted.push_str(mark);
                inserted.push_str(&literal(&normalized[last..], left, eol));
                (inserted, from..inside)
            };
            let (inserted, inner) = candidate(first, last);
            if mark.is_empty()
                || self.recognizes_typing_marks(editor, &range, &inserted, inner.clone())
            {
                let at = if last == normalized.len() {
                    inner.end
                } else {
                    range.start + inserted.len()
                };
                return editor.replace(self.revision, range, &inserted, Selection::caret(at));
            }

            // An emoji or punctuation at a span edge can prevent the Markdown
            // delimiter from closing next to a word. Keep full graphemes and
            // format the word inside when that boundary is legal.
            use unicode_segmentation::UnicodeSegmentation;
            let mut alphanumerics = normalized
                .grapheme_indices(true)
                .filter(|(_, g)| g.chars().any(char::is_alphanumeric));
            if let Some((start, first)) = alphanumerics.next() {
                let (end, final_g) = alphanumerics.next_back().unwrap_or((start, first));
                let (inserted, inner) = candidate(start, end + final_g.len());
                if self.recognizes_typing_marks(editor, &range, &inserted, inner) {
                    let after = Selection::caret(range.start + inserted.len());
                    let changed = editor.replace(self.revision, range, &inserted, after)?;
                    editor.visual_typing = super::VisualTyping {
                        block: None,
                        ..typing
                    };
                    return Ok(changed);
                }
            }
            // If no span is safe, keep the pending mark but insert literal text
            // instead of showing an unparsed formatting marker in Visual.
            let mut inserted = typing.block_prefix();
            inserted.push_str(&literal(&normalized, left, eol));
            let after = Selection::caret(range.start + inserted.len());
            let changed = editor.replace(self.revision, range, &inserted, after)?;
            editor.visual_typing = super::VisualTyping {
                block: None,
                ..typing
            };
            return Ok(changed);
        }
        if normalized.contains('\n')
            && self.safe_span(&range).is_some_and(|(b, map)| {
                !map.plain_paragraph(editor.source(), b.origin.clone())
                    && !(range.is_empty()
                        && map.pieces.last().is_some_and(|p| p.raw.end == range.end)
                        && editor.source()[range.end..b.origin.end].trim().is_empty()
                        && !map
                            .marks
                            .iter()
                            .any(|m| m.inner.start <= range.start && range.start <= m.inner.end))
            })
        {
            return Err(EditError::Unsupported);
        }
        let inserted = literal(&normalized, left, eol);
        let after = Selection::caret(range.start + inserted.len());
        let preserve_typing =
            typing.block.is_none() && !normalized.contains('\n') && normalized.trim().is_empty();
        let changed = editor.replace(self.revision, range, &inserted, after)?;
        if preserve_typing && !typing.is_empty() {
            editor.visual_typing = typing;
        }
        Ok(changed)
    }

    pub fn delete(&self, editor: &mut Editor, forward: bool) -> Result<bool, EditError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        self.check(editor)?;
        let select = editor.selection();
        let mut range = select.range();
        if range.is_empty() {
            let Some(p) = self.position_at(select.focus) else {
                return Ok(false);
            };
            let map = self.blocks[p.block]
                .map
                .as_ref()
                .ok_or(EditError::Unsupported)?;
            let from = utf16_to_byte(&map.text, p.utf16).ok_or(EditError::InvalidBoundary)?;
            let Some(to) = adjacent_grapheme(&map.text, from, forward) else {
                return self.merge_paragraphs(editor, p.block, forward);
            };
            let (raw0, raw1) = (
                map.source_at(from.min(to), true),
                map.source_at(from.max(to), false),
            );
            range = raw0.ok_or(EditError::Unsupported)?..raw1.ok_or(EditError::Unsupported)?;
        }
        let range = self.selected_delete_range(range)?;
        let after = Selection::caret(range.start);
        editor.replace(self.revision, range, "", after)
    }

    pub(super) fn selected_delete_range(
        &self,
        mut range: Range<usize>,
    ) -> Result<Range<usize>, EditError> {
        let (_, map) = self.safe_span(&range).ok_or(EditError::Unsupported)?;
        // Dropping the last character of a decorated span must not leave empty
        // delimiters behind (four asterisks would create a horizontal rule).
        while let Some(mark) = map.marks.iter().find(|m| m.inner == range) {
            range = mark.raw.clone();
        }
        Ok(range)
    }

    fn merge_paragraphs(
        &self,
        editor: &mut Editor,
        block: usize,
        forward: bool,
    ) -> Result<bool, EditError> {
        let first = if forward {
            block
        } else if let Some(i) = block.checked_sub(1) {
            i
        } else {
            return Ok(false);
        };
        let Some(a) = self.blocks.get(first) else {
            return Ok(false);
        };
        let Some(b) = self.blocks.get(first + 1) else {
            return Ok(false);
        };
        let (Some(ma), Some(mb)) = (&a.map, &b.map) else {
            return Err(EditError::Unsupported);
        };
        let source = editor.source();
        if !ma.plain_paragraph(source, a.origin.clone())
            || !mb.plain_paragraph(source, b.origin.clone())
        {
            return Err(EditError::Unsupported);
        }
        let (Some(end), Some(start)) = (ma.pieces.last(), mb.pieces.first()) else {
            return Ok(false);
        };
        let gap = end.raw.end..start.raw.start;
        // Never remove references, blank lines containing markup, or an overlapping block.
        if !source
            .get(gap.clone())
            .is_some_and(|s| s.trim().is_empty() && s.contains(['\n', '\r']))
        {
            return Err(EditError::Unsupported);
        }
        let at = gap.start;
        editor.replace(self.revision, gap, "", Selection::caret(at))
    }

    pub fn toggle(&self, editor: &mut Editor, kind: Format) -> Result<bool, EditError> {
        self.plan_toggle(editor, kind)?.apply(editor)
    }

    pub(super) fn plan_toggle(
        &self,
        editor: &Editor,
        kind: Format,
    ) -> Result<super::commands::CommandPatch, EditError> {
        self.check(editor)?;
        let range = editor.selection().range();
        let (block, map) = self.safe_span(&range).ok_or(EditError::Unsupported)?;
        if range.is_empty() {
            return Err(EditError::Unsupported);
        }
        let reverse = editor.selection().anchor > editor.selection().focus;
        let value = &editor.source()[range.clone()];
        let (affected, insert, selection) =
            if let Some(mark) = map
                .marks
                .iter()
                .find(|m| m.kind == kind && m.inner == range)
            {
                (
                    mark.raw.clone(),
                    value.to_owned(),
                    mark.raw.start..mark.raw.start + value.len(),
                )
            } else {
                if map.marks.iter().any(|m| {
                    m.kind == kind && m.inner.start < range.end && range.start < m.inner.end
                }) || value.trim() != value
                    || value.contains(['\n', '\r'])
                {
                    return Err(EditError::Unsupported);
                }
                let d = kind.delimiter();
                let start = range.start + d.len();
                (range, format!("{d}{value}{d}"), start..start + value.len())
            };
        let local = affected.start - block.origin.start..affected.end - block.origin.start;
        let mut trial = editor.source()[block.origin.clone()].to_owned();
        trial.replace_range(local, &insert);
        let checked = Map::new(&trial, 0..trial.len(), Arc::clone(&map.text))
            .ok_or(EditError::Unsupported)?;
        let selected = selection.start - block.origin.start..selection.end - block.origin.start;
        let before = map
            .marks
            .iter()
            .any(|m| m.kind == kind && m.inner == editor.selection().range());
        let after = checked
            .marks
            .iter()
            .any(|m| m.kind == kind && m.inner == selected);
        if before == after {
            return Err(EditError::Unsupported);
        }
        let next = if reverse {
            Selection {
                anchor: selection.end,
                focus: selection.start,
            }
        } else {
            Selection {
                anchor: selection.start,
                focus: selection.end,
            }
        };
        Ok(super::commands::CommandPatch {
            range: affected,
            replacement: insert,
            selection: next,
        })
    }

    pub(super) fn plan_block(
        &self,
        editor: &Editor,
        command: super::MarkdownCommand,
    ) -> Result<super::commands::CommandPatch, EditError> {
        self.check(editor)?;
        let (block, map) = self
            .safe_span(&editor.selection().range())
            .ok_or(EditError::Unsupported)?;
        let source = editor.source();
        let unstyled_block = source[block.origin.clone()].trim_end_matches(['\r', '\n']);
        if unstyled_block.contains(['\r', '\n']) {
            return Err(EditError::Unsupported);
        }
        let patch = super::commands::source_block(editor, command)?;
        if patch.range.start < block.origin.start || patch.range.end > block.origin.end {
            return Err(EditError::Unsupported);
        }
        let mut trial = source[block.origin.clone()].to_owned();
        let range = patch.range.start - block.origin.start..patch.range.end - block.origin.start;
        trial.replace_range(range, &patch.replacement);
        // A candidate conversion must keep the same display text in one
        // still-editable block. Do not surface a heading marker as text,
        // create a task item, or convert into a nested container implicitly.
        let candidate = VisualDocument::new(&Editor::new(trial), self.doc.options);
        if candidate.blocks.len() != 1
            || candidate.blocks[0]
                .map
                .as_ref()
                .is_none_or(|m| m.text != map.text)
        {
            return Err(EditError::Unsupported);
        }
        Ok(patch)
    }

    pub(super) fn check(&self, editor: &Editor) -> Result<(), EditError> {
        if self.revision == editor.revision() && Arc::ptr_eq(&self.id, &editor.id) {
            Ok(())
        } else {
            Err(EditError::Stale)
        }
    }
}

impl Map {
    fn new(source: &str, origin: Range<usize>, expected: Arc<str>) -> Option<Self> {
        let raw = source.get(origin.clone())?;
        let mut result = Self {
            text: expected,
            pieces: Vec::new(),
            marks: Vec::new(),
        };
        let (mut shown, mut opened, mut ended) = (0, false, false);
        let mut link: Option<(Range<usize>, String)> = None;
        for (event, r) in Parser::new_ext(
            raw,
            Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES,
        )
        .into_offset_iter()
        {
            let mut piece = origin.start + r.start..origin.start + r.end;
            let mut protected = false;
            let (visible, exact) = if let Some((raw_link, label)) = &mut link {
                match event {
                    Event::End(TagEnd::Link) if *raw_link == piece => {
                        let (_, label) = link.take()?;
                        if label.is_empty() {
                            return None;
                        }
                        protected = true;
                        (label.into(), false)
                    }
                    Event::Text(text) | Event::Code(text) => {
                        label.push_str(&text);
                        continue;
                    }
                    Event::SoftBreak => {
                        label.push(' ');
                        continue;
                    }
                    Event::HardBreak => {
                        label.push('\n');
                        continue;
                    }
                    Event::Start(Tag::Strong | Tag::Emphasis)
                    | Event::End(TagEnd::Strong | TagEnd::Emphasis) => continue,
                    _ => return None,
                }
            } else {
                match event {
                    Event::Start(Tag::Link { .. }) if opened && !ended => {
                        link = Some((piece, String::new()));
                        continue;
                    }
                    Event::Code(text) if opened && !ended => {
                        protected = true;
                        (text, false)
                    }
                    Event::Start(Tag::Paragraph | Tag::Heading { .. }) if !opened => {
                        opened = true;
                        continue;
                    }
                    Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) if opened && !ended => {
                        ended = true;
                        continue;
                    }
                    Event::Start(Tag::Strong | Tag::Emphasis) if opened && !ended => {
                        let kind = if matches!(event, Event::Start(Tag::Strong)) {
                            Format::Bold
                        } else {
                            Format::Italic
                        };
                        let s = source.get(piece.clone())?;
                        let width = kind.delimiter().len();
                        let open = s.get(..width)?;
                        if !matches!(open, "*" | "**" | "_" | "__")
                            || !s.ends_with(open)
                            || s.len() <= 2 * width
                        {
                            return None;
                        }
                        let inner = piece.start + width..piece.end - width;
                        result.marks.push(Mark {
                            kind,
                            raw: piece,
                            inner,
                        });
                        continue;
                    }
                    Event::End(TagEnd::Strong | TagEnd::Emphasis) if opened && !ended => continue,
                    Event::Text(text) if opened && !ended => {
                        let s = source.get(piece.clone())?;
                        if s == text.as_ref() {
                            // pulldown can start a punctuation event after its backslash.
                            if text.len() == 1
                                && text.as_bytes()[0].is_ascii_punctuation()
                                && piece.start > origin.start
                                && source.as_bytes()[piece.start - 1] == b'\\'
                                && result
                                    .pieces
                                    .last()
                                    .is_none_or(|p| p.raw.end <= piece.start - 1)
                            {
                                piece.start -= 1;
                                (text, false)
                            } else {
                                (text, true)
                            }
                        } else if s.strip_prefix('\\') == Some(text.as_ref())
                            && text.len() == 1
                            && text.as_bytes()[0].is_ascii_punctuation()
                        {
                            (text, false)
                        } else {
                            // An entity, HTML normalization, etc. is readable but is not editable here.
                            return None;
                        }
                    }
                    Event::SoftBreak if opened && !ended => (" ".into(), false),
                    Event::HardBreak if opened && !ended => ("\n".into(), false),
                    _ => return None,
                }
            };
            if result.text.get(shown..shown + visible.len())? != visible.as_ref()
                || result
                    .pieces
                    .last()
                    .is_some_and(|last| last.raw.end > piece.start)
            {
                return None;
            }
            let displayed = shown..shown + visible.len();
            shown += visible.len();
            result.pieces.push(Piece {
                displayed,
                raw: piece,
                exact,
                protected,
            });
        }
        (opened
            && ended
            && link.is_none()
            && shown == result.text.len()
            && !result.pieces.is_empty())
        .then_some(result)
    }

    fn source_at(&self, display: usize, toward_end: bool) -> Option<usize> {
        let lookup = |p: &Piece| {
            if display == p.displayed.start {
                Some(p.raw.start)
            } else if display == p.displayed.end {
                Some(p.raw.end)
            } else if p.exact && p.displayed.contains(&display) {
                Some(p.raw.start + display - p.displayed.start)
            } else if p.protected && p.displayed.contains(&display) {
                Some(if toward_end { p.raw.start } else { p.raw.end })
            } else {
                None
            }
        };
        if toward_end {
            self.pieces.iter().rev().find_map(lookup)
        } else {
            self.pieces.iter().find_map(lookup)
        }
    }

    fn display_at(&self, source: usize) -> Option<usize> {
        self.pieces.iter().find_map(|p| {
            if source == p.raw.start {
                Some(p.displayed.start)
            } else if source == p.raw.end {
                Some(p.displayed.end)
            } else if p.exact && p.raw.contains(&source) {
                Some(p.displayed.start + source - p.raw.start)
            } else {
                None
            }
        })
    }

    fn plain_paragraph(&self, source: &str, origin: Range<usize>) -> bool {
        self.marks.is_empty()
            && !self.pieces.iter().any(|piece| piece.protected)
            && self.pieces.first().is_some_and(|p| {
                source
                    .get(origin.start..p.raw.start)
                    .is_some_and(|s| s.trim().is_empty())
            })
    }

    fn display_boundary_at(&self, source: usize) -> Option<usize> {
        let byte = self.display_at(source)?;
        (snap_grapheme(&self.text, byte, false)? == byte).then_some(byte)
    }

    fn contains_literal_span(&self, range: &Range<usize>) -> bool {
        if self.display_boundary_at(range.start).is_none()
            || self.display_boundary_at(range.end).is_none()
        {
            return false;
        }
        let mut end = range.start;
        for p in self
            .pieces
            .iter()
            .filter(|p| p.raw.end > range.start && p.raw.start < range.end)
        {
            if p.protected || p.raw.start > end {
                return false;
            }
            end = end.max(p.raw.end);
        }
        end >= range.end
    }
}

fn literal(input: &str, left: &str, eol: &str) -> String {
    let mut result = String::new();
    let mut indentation = left.trim().is_empty();
    let mut marker_digits = left.trim_start().chars().all(|c| c.is_ascii_digit());
    for c in input.chars() {
        if c == '\n' {
            result.push_str(eol);
            result.push_str(eol);
            indentation = true;
            marker_digits = true;
            continue;
        }
        if matches!(
            c,
            '\\' | '*' | '_' | '\u{60}' | '[' | ']' | '<' | '>' | '&' | '|' | '~'
        ) || (indentation && matches!(c, '#' | '+' | '-' | '='))
            || (marker_digits && matches!(c, '.' | ')'))
        {
            result.push('\\');
        }
        result.push(c);
        indentation &= c.is_whitespace();
        marker_digits &= c.is_ascii_digit() || indentation;
    }
    result
}
