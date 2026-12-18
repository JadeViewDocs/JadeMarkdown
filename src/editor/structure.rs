//! Lossless keyboard operations on a proved Markdown projection. The view
//! chooses the key binding, then applies one source transaction or none.
use super::super::commands::{Prefix, leading_prefix};
use super::*;
use crate::core::Marker;

/// Editing intents, not platform keycodes or plain-text clipboard insertion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisualInput {
    Enter,
    SoftBreak,
    Backspace,
    Indent,
    Outdent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ListToken {
    Bullet(u8),
    Ordered {
        number: u64,
        separator: u8,
        digits: usize,
    },
}

pub(super) struct FlatItem {
    row: Range<usize>,
    pub(super) body: Range<usize>,
    token: ListToken,
    indent: usize,
    task: bool,
    single_line: bool,
}

impl FlatItem {
    pub(super) fn new(source: &str, row: Range<usize>, marker: &Marker) -> Option<Self> {
        let line = source.get(row.clone())?;
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        let (kind, marker_len) = leading_prefix(line.get(indent..)?);
        let token = match (kind, marker.ordinal) {
            (Prefix::Bullet, None) => ListToken::Bullet(line.as_bytes()[indent]),
            (Prefix::Ordered, Some(number)) => {
                let digits = line.as_bytes()[indent..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                ListToken::Ordered {
                    number,
                    separator: line.as_bytes()[indent + digits],
                    digits,
                }
            }
            _ => return None,
        };
        let rest = line.get(indent + marker_len..)?;
        let text = rest.trim_start_matches([' ', '\t']);
        let mut start = line.len() - text.len();
        if let Some(checked) = marker.checked {
            match text.as_bytes().get(..3)? {
                b"[ ]" if !checked => {}
                b"[x]" | b"[X]" if checked => {}
                _ => return None,
            }
            start = line.len() - text.get(3..)?.trim_start_matches([' ', '\t']).len();
        }
        Some(Self {
            body: row.start + start..row.end,
            row,
            token,
            indent,
            task: marker.checked.is_some(),
            single_line: marker.source_single_line,
        })
    }

    pub(super) fn next_marker(&self) -> String {
        let mut marker = " ".repeat(self.indent);
        match self.token {
            ListToken::Bullet(c) => marker.push(char::from(c)),
            ListToken::Ordered {
                number,
                separator,
                digits,
            } => {
                // CommonMark list markers have at most nine digits. The parser
                // still displays the semantic ordinal beyond that raw limit.
                let next = number.saturating_add(1).min(999_999_999);
                marker.push_str(&format!("{next:0digits$}"));
                marker.push(char::from(separator));
            }
        }
        marker.push(' ');
        if self.task {
            // The terminal space is required for an empty checkbox at EOF.
            marker.push_str("[ ] ");
        }
        marker
    }

    fn compatible(&self, other: &Self) -> bool {
        self.task == other.task
            && self.indent == other.indent
            && match (self.token, other.token) {
                (ListToken::Bullet(a), ListToken::Bullet(b)) => a == b,
                (
                    ListToken::Ordered { separator: a, .. },
                    ListToken::Ordered { separator: b, .. },
                ) => a == b,
                _ => false,
            }
    }
}

impl VisualDocument {
    /// Apply one semantic key action. Ordinary typing and clipboard insertion
    /// keep using their own APIs. A structurally ambiguous edit returns
    /// `Unsupported` without changing text or history.
    pub fn apply_visual_input(
        &self,
        editor: &mut Editor,
        action: VisualInput,
    ) -> Result<bool, EditError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        self.check(editor)?;
        let range = editor.selection().range();
        if self.code_accepts_range(editor, &range) {
            return match action {
                VisualInput::Backspace => self.delete(editor, false),
                VisualInput::Enter | VisualInput::SoftBreak => self.insert(editor, "\n"),
                VisualInput::Indent | VisualInput::Outdent => Ok(false),
            };
        }
        if !Self::entire_source_selected(editor, &range) && self.table_accepts_range(editor, &range)
        {
            return match action {
                VisualInput::Backspace => self.delete(editor, false),
                _ => Err(EditError::Unsupported),
            };
        }
        let focused = self.position_at(editor.selection().focus);
        if let Some(p) = focused {
            if let Some(result) = self.apply_nested_input(editor, action, p.block, &range) {
                return result;
            }
        }
        let item = focused.and_then(|p| {
            let block = self.blocks.get(p.block)?;
            Some((p.block, block.list.as_ref()?, block.map.as_ref()?))
        });
        match action {
            VisualInput::Enter if Self::entire_source_selected(editor, &range) => {
                self.insert(editor, "\n")
            }
            VisualInput::Enter => {
                if let Some((_, item, map)) = item {
                    if !item.single_line {
                        return Err(EditError::Unsupported);
                    }
                    if map.text.is_empty() {
                        return self.lift_item(editor, item);
                    }
                    return self.split_item(editor, item, map, range);
                }
                if let Some(p) = focused {
                    let block = &self.blocks[p.block];
                    if matches!(self.doc.nodes.get(p.block), Some(ReaderBlock::Basic(b)) if matches!(b.kind, Kind::Heading(_)))
                        && range.is_empty()
                        && block.map.as_ref().is_some_and(|map| {
                            map.display_boundary_at(range.start) == Some(map.text.len())
                        })
                    {
                        let raw = editor
                            .source()
                            .get(block.origin.clone())
                            .ok_or(EditError::Unsupported)?;
                        let end = block.origin.start + raw.trim_end_matches(['\r', '\n']).len();
                        // Place the new paragraph after optional ATX closing hashes,
                        // not inside a heading's rendered text or its raw suffix.
                        let source = editor.source();
                        let eol = preferred_eol(source, end);
                        let needs_suffix = matches!(
                            self.doc.nodes.get(p.block + 1),
                            Some(ReaderBlock::Basic(b))
                                if matches!(b.kind, Kind::Paragraph)
                                    && b.depth == 0
                                    && b.quotes == 0
                                    && b.marker.is_none()
                        ) && self.blocks.get(p.block + 1).is_some_and(|next| {
                            source.get(end..next.origin.start).is_some_and(|gap| {
                                gap.bytes()
                                    .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                                    && !has_blank_boundary(gap.trim_end_matches([' ', '\t']))
                            })
                        });
                        return editor.replace(
                            self.revision,
                            end..end,
                            &eol.repeat(2 + usize::from(needs_suffix)),
                            Selection::caret(end + 2 * eol.len()),
                        );
                    }
                }
                self.check_plain_paragraph_split(editor, &range)?;
                self.insert(editor, "\n")
            }
            VisualInput::SoftBreak => {
                if item.is_some()
                    || !self.safe_span(&range).is_some_and(|(b, map)| {
                        map.plain_paragraph(editor.source(), b.origin.clone())
                            && !(range.is_empty() && map.hard_break_at(range.start))
                    })
                {
                    return Err(EditError::Unsupported);
                }
                // A hard break is two spaces plus the local line ending. Spaces
                // also leave no literal backslash when the line is still empty.
                let eol = preferred_eol(editor.source(), range.start);
                let start = range.start;
                editor.replace(
                    self.revision,
                    range,
                    &format!("  {eol}"),
                    Selection::caret(start + 2 + eol.len()),
                )
            }
            VisualInput::Backspace => {
                if range.is_empty() {
                    if let Some((index, item, map)) = item {
                        if map.display_boundary_at(range.start) == Some(0) {
                            if !item.single_line {
                                return Err(EditError::Unsupported);
                            }
                            if !map.text.is_empty() {
                                if let Some(result) =
                                    self.join_previous_item(editor, index, item, map)?
                                {
                                    return Ok(result);
                                }
                            }
                            return self.lift_item(editor, item);
                        }
                    }
                    // A visual blank at EOF can be deleted even if Markdown has
                    // no corresponding reader block. Remove only line endings.
                    if range.start == editor.source().len()
                        && self.trailing_blank_slot(editor, range.start).is_some()
                    {
                        let prefix = &editor.source()[editor.editable_start()..range.start];
                        let n = last_eol(prefix);
                        if n > 0 {
                            let len = n + last_eol(&prefix[..prefix.len() - n]);
                            let at = range.start - len;
                            return editor.replace(
                                self.revision,
                                at..range.start,
                                "",
                                Selection::caret(at),
                            );
                        }
                    }
                }
                self.delete(editor, false)
            }
            VisualInput::Indent => Ok(false),
            VisualInput::Outdent => {
                let Some((_, item, _)) = item else {
                    return Ok(false);
                };
                if !item.single_line || !range.is_empty() {
                    return Err(EditError::Unsupported);
                }
                self.lift_item(editor, item)
            }
        }
    }

    // Enter must not promote the untouched right (or left) half to a
    // list, heading, code block, HTML block, etc. Reparse only this
    // paragraph with the same options; the document isn't modified.
    fn check_plain_paragraph_split(
        &self,
        editor: &Editor,
        range: &Range<usize>,
    ) -> Result<(), EditError> {
        let Some((block, map)) = self.safe_span(range) else {
            return Ok(());
        };
        let index = self
            .position_at(range.start)
            .ok_or(EditError::Unsupported)?
            .block;
        if !matches!(self.doc.nodes.get(index), Some(ReaderBlock::Basic(b))
            if matches!(b.kind, Kind::Paragraph)
                && b.depth == 0 && b.quotes == 0 && b.marker.is_none())
            || !map.plain_paragraph(editor.source(), block.origin.clone())
        {
            return Ok(());
        }
        let source = editor.source();
        let left = source
            .get(block.origin.start..range.start)
            .ok_or(EditError::Unsupported)?;
        let right = source
            .get(range.end..block.origin.end)
            .ok_or(EditError::Unsupported)?;
        let eol = preferred_eol(source, range.start);
        if left
            .len()
            .saturating_add(right.len())
            .saturating_add(2 * eol.len())
            > 32 * 1024
        {
            return Err(EditError::Unsupported);
        }
        let sample = format!("{left}{eol}{eol}{right}");
        let parsed = ReaderDocument::parse_with_options(&sample, self.doc.options);
        let count = usize::from(!left.trim().is_empty()) + usize::from(!right.trim().is_empty());
        if parsed.nodes.len() != count
            || !parsed.nodes.iter().all(|node| {
                matches!(node, ReaderBlock::Basic(b)
                if matches!(b.kind, Kind::Paragraph)
                    && b.depth == 0
                    && b.marker.is_none()
                    && b.quotes == 0)
            })
        {
            return Err(EditError::Unsupported);
        }
        Ok(())
    }

    fn split_item(
        &self,
        editor: &mut Editor,
        item: &FlatItem,
        map: &Map,
        mut range: Range<usize>,
    ) -> Result<bool, EditError> {
        if !map.contains_literal_span(&range) {
            return Err(EditError::Unsupported);
        }
        let at = map
            .display_boundary_at(range.start)
            .ok_or(EditError::Unsupported)?;
        let mut after_markers = 0;
        if range.is_empty() && at == map.text.len() {
            // Closing emphasis remains on the previous item.
            range = item.body.end..item.body.end;
        } else if range.is_empty() && at == 0 {
            // The new item keeps the former opening markers.
            after_markers = range.start.saturating_sub(item.body.start);
            range = item.body.start..item.body.start;
        } else if map
            .marks
            .iter()
            .any(|m| m.raw.start < range.end && range.start < m.raw.end)
            || map
                .marks
                .iter()
                .any(|m| m.raw.start < range.start && range.start < m.raw.end)
        {
            return Err(EditError::Unsupported);
        }
        let source = editor.source();
        let eol = preferred_eol(source, range.start);
        let inserted = format!("{}{}", eol, item.next_marker());
        // Reject a right half that would parse as a nested/alternate structure,
        // e.g. a raw context-sensitive bullet cut out of a normal sentence.
        if item.row.len().saturating_add(inserted.len()) > 32 * 1024 {
            return Err(EditError::Unsupported);
        }
        let mut sample = source[item.row.clone()].to_owned();
        let local = range.start - item.row.start..range.end - item.row.start;
        sample.replace_range(local, &inserted);
        let trial = Self::new(&Editor::new(sample), self.doc.options);
        if trial.blocks.len() != 2
            || trial.blocks.iter().any(|b| {
                !b.list
                    .as_ref()
                    .is_some_and(|l| l.single_line && item.compatible(l))
            })
        {
            return Err(EditError::Unsupported);
        }
        let next = range.start + inserted.len() + after_markers;
        editor.replace(self.revision, range, &inserted, Selection::caret(next))
    }

    fn lift_item(&self, editor: &mut Editor, item: &FlatItem) -> Result<bool, EditError> {
        let source = editor.source();
        let base = editor.editable_start();
        let before = source
            .get(base..item.row.start)
            .ok_or(EditError::Unsupported)?;
        let after = &source[item.row.end..];
        let eol = preferred_eol(source, item.row.start);
        let left_gap = before.trim_end_matches(['\r', '\n']).is_empty()
            || before.is_empty()
            || has_blank_boundary(before);
        let right = after.trim_start_matches(['\r', '\n']);
        let right_gap = right.is_empty() || after.len() - right.len() > first_eol(after);
        let body = &source[item.body.clone()];
        if !body.trim().is_empty() {
            let doc = ReaderDocument::parse_with_options(body, self.doc.options);
            if !matches!(doc.nodes.as_slice(), [ReaderBlock::Basic(b)] if matches!(b.kind, Kind::Paragraph)
                && b.marker.is_none() && b.quotes == 0)
            {
                return Err(EditError::Unsupported);
            }
        }
        let mut replacement = String::new();
        if !left_gap {
            replacement.push_str(eol);
        }
        let caret = item.row.start
            + replacement.len()
            + editor
                .selection()
                .focus
                .saturating_sub(item.body.start)
                .min(body.len());
        replacement.push_str(body);
        if !right_gap {
            replacement.push_str(eol);
        }
        editor.replace(
            self.revision,
            item.row.clone(),
            &replacement,
            Selection::caret(caret),
        )
    }

    fn join_previous_item(
        &self,
        editor: &mut Editor,
        index: usize,
        item: &FlatItem,
        map: &Map,
    ) -> Result<Option<bool>, EditError> {
        let Some(prev) = index.checked_sub(1).and_then(|i| self.blocks.get(i)) else {
            return Ok(None);
        };
        let Some((other, previous_map)) = prev.list.as_ref().zip(prev.map.as_ref()) else {
            return Ok(None);
        };
        let source = editor.source();
        if !item.compatible(other)
            || !matches!(
                source.get(other.row.end..item.row.start),
                Some("\n" | "\r" | "\r\n")
            )
        {
            return Ok(None);
        }
        if !other.single_line
            || previous_map.text.is_empty()
            || !previous_map.marks.is_empty()
            || !map.marks.is_empty()
            || previous_map
                .pieces
                .iter()
                .chain(&map.pieces)
                .any(|p| p.protected)
        {
            return Err(EditError::Unsupported);
        }
        let at = other.row.end;
        let raw_left = &source[other.body.start..at];
        let new_body = format!("{raw_left}{}", &source[item.body.clone()]);
        if snap_grapheme(&new_body, raw_left.len(), false) != Some(raw_left.len())
            || new_body.len() > 32 * 1024
        {
            return Err(EditError::Unsupported);
        }
        // Concatenating two innocent fragments can create HTML or Markdown
        // delimiters. Confirm that joining preserves their displayed text.
        let candidate = format!("{}{}", &source[other.row.start..other.body.start], new_body);
        let trial = Self::new(&Editor::new(candidate), self.doc.options);
        let display = format!("{}{}", previous_map.text, map.text);
        if !matches!(trial.blocks.as_slice(), [b] if b.list.as_ref().is_some_and(|item| other.compatible(item))
            && b.map.as_ref().is_some_and(|m| m.text.as_ref() == display))
        {
            return Err(EditError::Unsupported);
        }
        editor
            .replace(self.revision, at..item.body.start, "", Selection::caret(at))
            .map(Some)
    }

    /// Offset in visual rows from the first empty caret row after the last
    /// rendered block. Rendering the document does not paint synthetic text;
    /// a host may use this to position and scroll its insertion caret.
    pub fn trailing_blank_slot(&self, editor: &Editor, byte: usize) -> Option<usize> {
        self.check(editor).ok()?;
        let range = byte..byte;
        if !self.blank_tail(editor.source(), &range) {
            return None;
        }
        let source = editor.source();
        let content_end = if let Some(block) = self.blocks.last() {
            block.content_end(source)?
        } else {
            editor.editable_start()
        };
        let tail = source.get(content_end..byte)?;
        if !tail.trim().is_empty() {
            return None;
        }
        let mut breaks = 0usize;
        let mut rest = tail;
        while let Some(i) = rest.find(['\r', '\n']) {
            breaks += 1;
            rest = &rest[i + first_eol(&rest[i..])..];
        }
        if self.blocks.is_empty() {
            Some(breaks / 2)
        } else {
            Some(breaks.checked_sub(1)? / 2)
        }
    }

    /// A single line ending after a list or quote still allows Markdown's
    /// lazy continuation. At a Visual tail row insert one more local EOL
    /// with the first real payload so that it starts a top-level paragraph.
    pub(super) fn needs_visual_tail_separator(&self, editor: &Editor, at: usize) -> bool {
        let Some(ReaderBlock::Basic(last)) = self.doc.nodes.last() else {
            return false;
        };
        if last.marker.is_none() && last.depth == 0 && last.quotes == 0 {
            return false;
        }
        if self.trailing_blank_slot(editor, at).is_none() {
            return false;
        }
        self.blocks
            .last()
            .and_then(|block| block.content_end(editor.source()))
            .and_then(|end| editor.source().get(end..at))
            .is_some_and(|tail| !has_blank_boundary(tail.trim_end_matches([' ', '\t'])))
    }

    /// First empty physical line represented by the gap between consecutive
    /// rendered blocks. Layout spacing alone does not establish an insertion
    /// point (e.g. adjacent list items, overlapping quotes or hidden HTML).
    pub fn blank_caret_between_blocks(&self, editor: &Editor, next: usize) -> Option<usize> {
        self.check(editor).ok()?;
        if editor.is_read_only() {
            return None;
        }
        let previous = self.blocks.get(next.checked_sub(1)?)?;
        let following = self.blocks.get(next)?;
        let source = editor.source();
        let mut at = previous.content_end(source)?;
        let gap = source.get(at..following.origin.start)?;
        // Do not treat hidden comments, definitions, or delimiters as whitespace.
        if !gap
            .bytes()
            .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        {
            return None;
        }
        let mut remaining = gap;
        while let Some(i) = remaining.find(['\r', '\n']) {
            let step = i + first_eol(&remaining[i..]);
            at += step;
            remaining = &remaining[step..];
            if at < following.origin.start && self.detached_blank_line(editor, &(at..at)) {
                return Some(at);
            }
        }
        None
    }

    /// Keep adjacent top-level paragraphs separate when inserting in a
    /// proved physical blank line. The caller owns the caret before the suffix.
    pub(super) fn visual_gap_separators(&self, editor: &Editor, at: usize) -> Option<(bool, bool)> {
        let next = self.block_at_source(at)?;
        let previous = next.checked_sub(1)?;
        let is_paragraph = |i| {
            matches!(self.doc.nodes.get(i), Some(ReaderBlock::Basic(b))
            if matches!(b.kind, Kind::Paragraph)
                && b.depth == 0 && b.quotes == 0 && b.marker.is_none())
        };
        if !is_paragraph(previous)
            || !is_paragraph(next)
            || !self.detached_blank_line(editor, &(at..at))
            || self.blank_caret_between_blocks(editor, next).is_none()
        {
            return None;
        }
        let left = self.blocks.get(previous)?.content_end(editor.source())?;
        let right = self.blocks.get(next)?.origin.start;
        let prefix = editor.source().get(left..at)?.trim_end_matches([' ', '\t']);
        let suffix = editor
            .source()
            .get(at..right)?
            .trim_end_matches([' ', '\t']);
        Some((!has_blank_boundary(prefix), !has_blank_boundary(suffix)))
    }

    // A keyboard operation may leave the caret on a truly empty physical line
    // between two reader blocks. Allow literal insertion there without claiming
    // that a line inside HTML, fenced code or another owned block is editable.
    pub(super) fn detached_blank_line(&self, editor: &Editor, range: &Range<usize>) -> bool {
        if !range.is_empty() {
            return false;
        }
        let source = editor.source();
        let base = editor.editable_start();
        let at = range.start;
        if self.blocks.last().is_none_or(|b| at >= b.origin.end) {
            // Suppressed HTML and reference definitions may have no rendered
            // block at all. The real raw suffix still has to be insertable.
            return self.blank_tail(source, range);
        }
        let Some(before) = source.get(base..at) else {
            return false;
        };
        let Some(after) = source.get(at..) else {
            return false;
        };
        let left = before.rsplit(['\r', '\n']).next().unwrap_or_default();
        let right = after.split(['\r', '\n']).next().unwrap_or_default();
        left.len() + right.len() <= 3
            && left.bytes().chain(right.bytes()).all(|b| b == b' ')
            && !self.blocks.iter().any(|b| b.origin.contains(&at))
    }
}

fn first_eol(s: &str) -> usize {
    if s.starts_with("\r\n") {
        2
    } else {
        usize::from(s.starts_with(['\r', '\n']))
    }
}

fn last_eol(s: &str) -> usize {
    if s.ends_with("\r\n") {
        2
    } else {
        usize::from(s.ends_with(['\r', '\n']))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::ClipboardSurface;

    #[test]
    fn blank_gap_requires_a_real_unowned_markdown_line() {
        let mut editor = Editor::new("First\r\n\r\nSecond".into());
        let document = project(&editor);
        assert_eq!(document.blank_caret_between_blocks(&editor, 1), Some(7));
        editor.set_read_only(true);
        assert_eq!(document.blank_caret_between_blocks(&editor, 1), None);

        for raw in ["- one\n- two\n", "First\n\n<!-- hidden -->\n\nSecond"] {
            let editor = Editor::new(raw.into());
            let document = project(&editor);
            assert_eq!(document.blank_caret_between_blocks(&editor, 1), None);
        }
    }

    #[test]
    fn typing_after_a_list_or_quote_inserts_a_top_level_paragraph_in_one_undo() {
        for (raw, expected) in [
            (
                "# Heading\r\n\r\n- Last item\r\n",
                "# Heading\r\n\r\n- Last item\r\n\r\nX",
            ),
            ("> Last quote\n", "> Last quote\n\nX"),
            ("> Last quote\n\n", "> Last quote\n\nX"),
        ] {
            let mut editor = Editor::new(raw.into());
            editor.set_selection(Selection::caret(raw.len())).unwrap();
            assert!(project(&editor).insert(&mut editor, "X").unwrap());
            assert_eq!(editor.source(), expected);
            let rendered = project(&editor);
            assert!(
                matches!(rendered.reader().nodes.last(), Some(ReaderBlock::Basic(block))
                if matches!(block.kind, Kind::Paragraph)
                    && block.marker.is_none() && block.depth == 0 && block.quotes == 0)
            );
            assert!(editor.undo());
            assert_eq!(editor.source(), raw);
            assert_eq!(editor.selection(), Selection::caret(raw.len()));
        }
    }

    #[test]
    fn typing_in_a_crlf_visual_gap_keeps_three_separate_paragraphs() {
        let raw = "First\r\n\r\nSecond";
        let mut editor = Editor::new(raw.into());
        editor.set_selection(Selection::caret(7)).unwrap();
        assert!(project(&editor).insert(&mut editor, "X").unwrap());
        assert_eq!(editor.source(), "First\r\n\r\nX\r\n\r\nSecond");
        assert_eq!(editor.selection(), Selection::caret(10));
        assert_eq!(project(&editor).reader().nodes.len(), 3);
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
        assert_eq!(editor.selection(), Selection::caret(7));
    }

    fn project(e: &Editor) -> VisualDocument {
        VisualDocument::new(e, ParseOptions::default())
    }
    fn key(editor: &mut Editor, input: VisualInput) -> Result<bool, EditError> {
        project(editor).apply_visual_input(editor, input)
    }

    #[test]
    fn enter_splits_flat_bullets_numbered_and_tasks_without_touching_neighbors() {
        let fixtures = [
            ("- 前👩‍💻后", "- 前👩‍💻", "- "),
            ("\u{feff}01) 前👩‍💻后\r\n01) 保留", "\u{feff}01) 前👩‍💻", "02) "),
            ("- [x] 前👩‍💻后\r\n- [X] 保留", "- [x] 前👩‍💻", "- [ ] "),
        ];
        for (start, left, marker) in fixtures {
            let mut e = Editor::new(start.into());
            let cursor = left.len();
            e.set_selection(Selection::caret(cursor)).unwrap();
            let eol = if start.contains("\r\n") { "\r\n" } else { "\n" };
            assert!(key(&mut e, VisualInput::Enter).unwrap(), "{start:?}");
            assert_eq!(
                e.source(),
                format!("{left}{eol}{marker}{}", &start[cursor..])
            );
            let p = project(&e);
            assert!(p.accepts_text(&e));
            assert!(e.paste_text(ClipboardSurface::Visual(&p), "新😀").unwrap());
            assert!(e.source().contains(&format!("{marker}新😀后")));
            assert!(e.undo() && e.undo());
            assert_eq!(
                (e.source(), e.selection()),
                (start, Selection::caret(cursor))
            );
        }
    }

    #[test]
    fn checked_item_enter_creates_usable_unchecked_empty_item_and_enter_unwraps() {
        let initial = "- [x] 完成👩‍💻";
        let mut e = Editor::new(initial.into());
        e.set_selection(Selection::caret(initial.len())).unwrap();
        assert!(key(&mut e, VisualInput::Enter).unwrap());
        assert_eq!(e.source(), "- [x] 完成👩‍💻\n- [ ] ");
        let p = project(&e);
        let pos = p.position_at(e.selection().focus).unwrap();
        assert!(p.reader().nodes.iter().skip(pos.block).next().is_some_and(|block| {
            matches!(block, ReaderBlock::Basic(b) if b.marker.as_ref().and_then(|m| m.checked) == Some(false))
        }));
        assert!(p.accepts_text(&e));
        assert!(key(&mut e, VisualInput::Enter).unwrap());
        assert_eq!(e.source(), "- [x] 完成👩‍💻\n\n");
        assert_eq!(e.selection(), Selection::caret(e.source().len()));
        assert!(project(&e).insert(&mut e, "正文").unwrap());
        assert_eq!(e.source(), "- [x] 完成👩‍💻\n\n正文");
        assert!(e.undo() && e.undo());
        assert_eq!(e.source(), "- [x] 完成👩‍💻\n- [ ] ");
    }

    #[test]
    fn backspace_joins_proven_items_outdent_lifts_and_nested_stays_untouched() {
        let mut join = Editor::new("- 一😀\r\n- 二".into());
        join.set_selection(Selection::caret("- 一😀\r\n- ".len()))
            .unwrap();
        assert!(key(&mut join, VisualInput::Backspace).unwrap());
        assert_eq!(join.source(), "- 一😀二");
        assert_eq!(join.selection(), Selection::caret("- 一😀".len()));
        assert!(join.undo());
        let markup = "- 字<\n- em>保留";
        let mut guarded = Editor::new(markup.into());
        guarded
            .set_selection(Selection::caret("- 字<\n- ".len()))
            .unwrap();
        assert_eq!(
            key(&mut guarded, VisualInput::Backspace),
            Err(EditError::Unsupported)
        );
        assert_eq!(guarded.source(), markup);

        let mut lift = Editor::new("1. 一\r\n2. 二\r\n3. 三".into());
        lift.set_selection(Selection::caret("1. 一\r\n2. ".len()))
            .unwrap();
        assert!(key(&mut lift, VisualInput::Outdent).unwrap());
        assert_eq!(lift.source(), "1. 一\r\n\r\n二\r\n\r\n3. 三");

        let before = "- 父\n  - 子\n- 尾";
        let mut nested = Editor::new(before.into());
        for prefix in ["- 父"] {
            nested
                .set_selection(Selection::caret(prefix.len()))
                .unwrap();
            assert_eq!(
                key(&mut nested, VisualInput::Enter),
                Err(EditError::Unsupported)
            );
            assert_eq!((nested.source(), nested.revision()), (before, 0));
        }
    }

    #[test]
    fn heading_enter_keeps_adjacent_body_separate_after_typing() {
        let original = "\u{feff}## Title ##\r\nFollowing\n";
        let mut editor = Editor::new(original.into());
        editor
            .set_selection(Selection::caret("\u{feff}## Title".len()))
            .unwrap();
        assert!(key(&mut editor, VisualInput::Enter).unwrap());
        assert_eq!(
            editor.source(),
            "\u{feff}## Title ##\r\n\r\n\r\n\r\nFollowing\n"
        );
        assert!(
            project(&editor)
                .insert(&mut editor, "New paragraph")
                .unwrap()
        );
        assert_eq!(
            editor.source(),
            "\u{feff}## Title ##\r\n\r\nNew paragraph\r\n\r\nFollowing\n"
        );
        assert_eq!(project(&editor).reader().nodes.len(), 3);
        assert!(editor.undo());
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn plain_enter_does_not_promote_a_paragraph_fragment_to_another_markdown_block() {
        for tail in [
            "- new list",
            "1. new list",
            "# new heading",
            "> quote",
            "```",
        ] {
            let raw = format!("\u{feff}Hello {tail}\r\n");
            let mut editor = Editor::new(raw.clone());
            let caret = Selection::caret("\u{feff}Hello ".len());
            editor.set_selection(caret).unwrap();
            assert_eq!(
                key(&mut editor, VisualInput::Enter),
                Err(EditError::Unsupported),
                "{tail}"
            );
            assert_eq!(editor.source(), raw);
            assert_eq!(editor.selection(), caret);
            assert!(!editor.can_undo());
        }
        let mut editor = Editor::new("Hello world".into());
        editor.set_selection(Selection::caret(6)).unwrap();
        assert!(key(&mut editor, VisualInput::Enter).unwrap());
        assert_eq!(editor.source(), "Hello \n\nworld");
        assert!(editor.undo());
        assert_eq!(editor.source(), "Hello world");
    }

    #[test]
    fn heading_closes_raw_delimiters_and_normal_soft_break_does_not_split_paragraph() {
        let initial = "\u{feff}## 标题 ##\r\n\r\n下段";
        let mut e = Editor::new(initial.into());
        e.set_selection(Selection::caret("\u{feff}## 标题".len()))
            .unwrap();
        assert!(key(&mut e, VisualInput::Enter).unwrap());
        assert_eq!(e.source(), "\u{feff}## 标题 ##\r\n\r\n\r\n\r\n下段");
        let p = project(&e);
        assert!(p.is_detached_blank_line(&e, e.selection().focus));
        assert!(p.insert(&mut e, "新的正文").unwrap());
        assert_eq!(e.source(), "\u{feff}## 标题 ##\r\n\r\n新的正文\r\n\r\n下段");
        let mut p = Editor::new("前😀后\n\n下段".into());
        p.set_selection(Selection::caret("前😀".len())).unwrap();
        assert!(key(&mut p, VisualInput::SoftBreak).unwrap());
        assert_eq!(p.source(), "前😀  \n后\n\n下段");
        assert_eq!(project(&p).reader().nodes.len(), 2);
        let mut tail = Editor::new("末段".into());
        tail.set_selection(Selection::caret(tail.source().len()))
            .unwrap();
        assert!(key(&mut tail, VisualInput::SoftBreak).unwrap());
        assert!(project(&tail).insert(&mut tail, "续行").unwrap());
        assert_eq!(tail.source(), "末段  \n续行");
        assert_eq!(project(&tail).reader().nodes.len(), 1);
    }

    #[test]
    fn mixed_runs_only_allow_literal_neighbours_and_keep_protected_bytes() {
        for prefix in ["", "- ", "> "] {
            let md = format!(
                "{prefix}**粗体** `行内代码` [链接](https://example.invalid/2026) 普通尾巴"
            );
            let mut e = Editor::new(md.clone());
            let from = md.find("普通").unwrap();
            e.set_selection(Selection::caret(from)).unwrap();
            let p = project(&e);
            assert!(p.position_at(from).is_some());
            assert!(p.insert(&mut e, "新增").unwrap());
            assert_eq!(e.source(), md.replacen("普通", "新增普通", 1));
            assert!(e.undo());
            let a = md.find("粗体").unwrap();
            e.set_selection(Selection {
                anchor: a,
                focus: from,
            })
            .unwrap();
            let p = project(&e);
            assert_eq!(p.delete(&mut e, false), Err(EditError::Unsupported));
            assert_eq!(e.source(), md);
        }
    }
}

pub(super) fn has_blank_boundary(s: &str) -> bool {
    let eol = last_eol(s);
    last_eol(s[..s.len() - eol].trim_end_matches([' ', '\t'])) > 0
}
