//! Literal fenced-code editing with the reader's body as the mapping proof.
use super::*;
use crate::core::CODE_BODY_CELL;
use std::{borrow::Cow, time::Duration};

const MAX_CODE_EDIT_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub(super) struct Fence {
    pub(super) body: Range<usize>,
}

fn eol_len(text: &str) -> usize {
    if text.starts_with("\r\n") {
        2
    } else {
        usize::from(text.starts_with(['\r', '\n']))
    }
}

fn normalized(raw: &str) -> Cow<'_, str> {
    if raw.contains('\r') {
        Cow::Owned(raw.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(raw)
    }
}

fn matches_normalized(raw: &str, displayed: &str) -> bool {
    if !raw.contains('\r') {
        return raw == displayed;
    }
    let mut bytes = raw.bytes().peekable();
    displayed.bytes().all(|expected| {
        let Some(mut value) = bytes.next() else {
            return false;
        };
        if value == b'\r' {
            if bytes.peek() == Some(&b'\n') {
                bytes.next();
            }
            value = b'\n';
        }
        value == expected
    }) && bytes.next().is_none()
}

impl Fence {
    pub(super) fn match_rendered(
        source: &str,
        origin: &Range<usize>,
        block: &SharedBlock,
    ) -> Option<Self> {
        if !matches!(block.kind, Kind::Code)
            || block.depth != 0
            || block.quotes != 0
            || block.marker.is_some()
        {
            return None;
        }
        if origin.start > super::super::bom(source)
            && !source
                .as_bytes()
                .get(origin.start - 1)
                .is_some_and(|b| matches!(b, b'\r' | b'\n'))
        {
            // A parser range may start after an opening indentation prefix;
            // a local trial would not preserve that prefix's body de-indent.
            return None;
        }
        let raw = source.get(origin.clone())?;
        let first_break = raw.find(['\r', '\n'])?;
        let body_start = first_break + eol_len(&raw[first_break..]);
        let opening = &raw[..first_break];
        let fence = *opening.as_bytes().first()?;
        let width = opening.bytes().take_while(|&b| b == fence).count();
        if !matches!(fence, b'`' | b'~') || width < 3 {
            return None;
        }

        let raw = raw.trim_end_matches(['\r', '\n']);
        let close_start = raw.rfind(['\r', '\n'])? + 1;
        let closing = raw[close_start..].trim_end_matches([' ', '\t']);
        let indent = closing.bytes().take_while(|&b| b == b' ').count();
        let token = &closing[indent..];
        if indent > 3
            || token.len() < width
            || !token.bytes().all(|b| b == fence)
            || close_start <= body_start
        {
            return None;
        }
        // Keep the physical EOL before the closing fence structural, matching
        // SharedBlock's non-painted final LF. Editing cannot consume it.
        let end = close_start
            - if raw[..close_start].ends_with("\r\n") {
                2
            } else {
                1
            };
        let text = raw.get(body_start..end)?;
        if !matches_normalized(text, block.display_text()) {
            return None;
        }
        Some(Self {
            body: origin.start + body_start..origin.start + end,
        })
    }

    fn info_range(&self, source: &str, fence_start: usize) -> Option<Range<usize>> {
        let opening = source
            .get(fence_start..self.body.start)?
            .trim_end_matches(['\r', '\n']);
        // The existing fence was already proved, including which marker it uses.
        let marker = opening.chars().next()?;
        let payload = opening
            .trim_start_matches(marker)
            .trim_start_matches([' ', '\t']);
        let start = fence_start + opening.len() - payload.len();
        Some(start..start + payload.trim_end_matches([' ', '\t']).len())
    }

    fn to_raw(&self, source: &str, offset: usize) -> Option<usize> {
        let raw = source.get(self.body.clone())?.as_bytes();
        let mut answer = offset;
        let mut cursor = 0;
        while cursor < answer && cursor + 1 < raw.len() {
            if raw[cursor..].starts_with(b"\r\n") {
                answer += 1;
                cursor += 1;
            }
            cursor += 1;
        }
        let at = self.body.start + answer;
        (at <= self.body.end && source.is_char_boundary(at)).then_some(at)
    }

    fn from_raw(&self, source: &str, byte: usize) -> Option<usize> {
        if !(self.body.start..=self.body.end).contains(&byte)
            || !super::super::valid_offset(source, byte)
        {
            return None;
        }
        let before = source.get(self.body.start..byte)?.as_bytes();
        Some(before.len() - before.windows(2).filter(|pair| *pair == b"\r\n").count())
    }
}

impl VisualDocument {
    /// Raw info string of an editable closed fence, without surrounding ASCII
    /// space or tabs. This query also works while read-only.
    pub fn code_info<'a>(&self, editor: &'a Editor, block: usize) -> Result<&'a str, EditError> {
        let (_, info) = self.code_info_fence(editor, block)?;
        Ok(&editor.source()[info])
    }

    /// Replace only the plain authored language token in a closed fence.
    /// `None` clears it only when no remaining token would become the new
    /// language. Attributes and surrounding whitespace are not rewritten.
    /// Only fences with an exact reversible source mapping support this edit;
    /// otherwise expose the existing Source view. Rebuild the projection
    /// after a successful edit before querying or modifying the block again.
    ///
    /// ```
    /// use jade_markdown::{ParseOptions, editor::{Editor, VisualDocument}};
    /// let mut editor = Editor::new("```rust linenums\r\nlet x = 1;\r\n```\r\n".into());
    /// let view = VisualDocument::new(&editor, ParseOptions::default());
    /// assert!(view.set_code_language(&mut editor, 0, Some("text")).unwrap());
    /// assert_eq!(editor.source(), "```text linenums\r\nlet x = 1;\r\n```\r\n");
    /// ```
    pub fn set_code_language(
        &self,
        editor: &mut Editor,
        block: usize,
        language: Option<&str>,
    ) -> Result<bool, EditError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        let (fence, info) = self.code_info_fence(editor, block)?;
        let text = &editor.source()[info.clone()];
        let trimmed = text.trim_start();
        let current = trimmed.split_whitespace().next();
        let ReaderBlock::Basic(parsed) = &self.doc.nodes[block] else {
            return Err(EditError::Unsupported);
        };
        // Escaped/entity-decoded language boundaries are deliberately left to
        // the explicit whole-info edit rather than guessed from the label.
        if current != parsed.language.as_deref()
            || language.is_some_and(|name| name.is_empty() || name.chars().any(char::is_whitespace))
        {
            return Err(EditError::Unsupported);
        }
        let start = info.start + text.len() - trimmed.len();
        let range = start..start + current.map_or(0, str::len);
        self.replace_code_info(
            editor,
            block,
            fence,
            range,
            language.unwrap_or(""),
            Some(language),
        )
    }

    /// Replace the authored single-line info payload as one undoable edit.
    /// An empty string clears it; outer whitespace, the markers, body, and
    /// line endings are preserved. Do not pass new outer whitespace.
    pub fn set_code_info(
        &self,
        editor: &mut Editor,
        block: usize,
        info: &str,
    ) -> Result<bool, EditError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        let (fence, range) = self.code_info_fence(editor, block)?;
        self.replace_code_info(editor, block, fence, range, info, None)
    }

    fn code_info_fence(
        &self,
        editor: &Editor,
        block: usize,
    ) -> Result<(&Fence, Range<usize>), EditError> {
        self.check(editor)?;
        let fence = self.fences.get(&block).ok_or(EditError::Unsupported)?;
        let origin = &self.blocks[block].origin;
        if origin.len() > MAX_CODE_EDIT_BYTES {
            return Err(EditError::Unsupported);
        }
        let range = fence
            .info_range(editor.source(), origin.start)
            .ok_or(EditError::Unsupported)?;
        Ok((fence, range))
    }

    fn replace_code_info(
        &self,
        editor: &mut Editor,
        block: usize,
        fence: &Fence,
        range: Range<usize>,
        input: &str,
        expected_language: Option<Option<&str>>,
    ) -> Result<bool, EditError> {
        if editor.source().get(range.clone()) == Some(input) {
            return Ok(false);
        }
        if input.len() > MAX_CODE_EDIT_BYTES
            || input.trim() != input
            || input.contains(['`', '~', '\u{2028}', '\u{2029}'])
            || input.chars().any(|c| c.is_control() && c != '\t')
        {
            return Err(EditError::Unsupported);
        }
        let ReaderBlock::Basic(original) = &self.doc.nodes[block] else {
            return Err(EditError::Unsupported);
        };
        let old = self.blocks[block].origin.start;
        let shift = |at: usize| at - range.len() + input.len();
        let expected = shift(fence.body.start - old)..shift(fence.body.end - old);
        self.prove_fence_patch(editor, block, &range, input, |fence, block| {
            fence.body == expected
                && block.display_text() == original.display_text()
                && expected_language.is_none_or(|language| block.language.as_deref() == language)
        })?;
        let selection = editor.selection();
        let point = |at| {
            if at <= range.start {
                at
            } else if at >= range.end {
                shift(at)
            } else {
                range.start + input.len()
            }
        };
        let after = Selection {
            anchor: point(selection.anchor),
            focus: point(selection.focus),
        };
        editor.with_edit_cause(crate::editor::EditCause::Structure, |editor| {
            editor.replace(self.revision, range, input, after)
        })
    }

    fn fenced_caret(&self, editor: &Editor, byte: usize) -> Option<(usize, &Fence, &str)> {
        let block = self.block_at_source(byte)?;
        let fence = self.fences.get(&block)?;
        if fence.body.len() > MAX_CODE_EDIT_BYTES {
            return None;
        }
        let ReaderBlock::Basic(parsed) = self.doc.nodes.get(block)? else {
            return None;
        };
        let normalized = fence.from_raw(editor.source(), byte)?;
        let text = parsed.display_text().as_ref();
        (snap_grapheme(text, normalized, false)? == normalized).then_some((block, fence, text))
    }

    /// Translate a document-relative code-body hit. Header, copy and code
    /// blocks without an exact reversible fence are not editable.
    pub fn code_source_hit(
        &self,
        editor: &Editor,
        pos: TextPosition,
        toward_end: bool,
    ) -> Option<usize> {
        self.check(editor).ok()?;
        if pos.region() != CODE_BODY_CELL {
            return None;
        }
        let fence = self.fences.get(&pos.block())?;
        if fence.body.len() > MAX_CODE_EDIT_BYTES {
            return None;
        }
        self.code_source_caret(editor, pos, toward_end)
    }

    pub(super) fn code_source_caret(
        &self,
        editor: &Editor,
        pos: TextPosition,
        toward_end: bool,
    ) -> Option<usize> {
        let fence = self.fences.get(&pos.block())?;
        let ReaderBlock::Basic(parsed) = self.doc.nodes.get(pos.block())? else {
            return None;
        };
        let at = grapheme_at_utf16(parsed.display_text(), pos.utf16_offset(), toward_end)?;
        fence.to_raw(editor.source(), at)
    }

    /// Translate a raw body caret without exposing the fence delimiters.
    pub fn code_position_at(&self, editor: &Editor, byte: usize) -> Option<TextPosition> {
        self.check(editor).ok()?;
        let (block, fence, text) = self.fenced_caret(editor, byte)?;
        if fence.body.len() > MAX_CODE_EDIT_BYTES {
            return None;
        }
        Some(TextPosition {
            block,
            cell: CODE_BODY_CELL,
            offset: byte_to_utf16(text, fence.from_raw(editor.source(), byte)?)?,
        })
    }

    /// Step by one grapheme, treating CRLF as one unit and staying inside the body.
    pub fn step_code_body(&self, editor: &Editor, byte: usize, forward: bool) -> Option<usize> {
        self.code_position_at(editor, byte)?;
        let (_, fence, _) = self.fenced_caret(editor, byte)?;
        let raw = editor.source().get(fence.body.clone())?;
        adjacent_grapheme(raw, byte - fence.body.start, forward).map(|at| fence.body.start + at)
    }

    fn selected_fence(&self, editor: &Editor, range: &Range<usize>) -> Option<(usize, &Fence)> {
        let (block, fence, _) = self.fenced_caret(editor, range.start)?;
        (fence.body.len() <= MAX_CODE_EDIT_BYTES
            && self.fenced_caret(editor, range.end)?.0 == block)
            .then_some((block, fence))
    }

    pub(super) fn code_accepts_range(&self, editor: &Editor, range: &Range<usize>) -> bool {
        self.selected_fence(editor, range).is_some()
    }

    pub(super) fn insert_code_body(
        &self,
        editor: &mut Editor,
        input: &str,
        typed_at: Option<Duration>,
    ) -> Option<Result<bool, EditError>> {
        let range = editor.selection().range();
        let (block, fence) = self.selected_fence(editor, &range)?;
        if input.len() > MAX_CODE_EDIT_BYTES || input.contains('\0') {
            return Some(Err(EditError::Unsupported));
        }
        let input = if input.contains(['\r', '\n']) {
            Cow::Owned(normalized(input).replace('\n', preferred_eol(editor.source(), range.start)))
        } else {
            Cow::Borrowed(input)
        };
        let proof = self.validate_fenced_edit(editor, block, fence, &range, &input);
        Some(proof.and_then(|()| {
            let after = Selection::caret(range.start + input.len());
            if let Some(now) =
                typed_at.filter(|_| range.is_empty() && !input.contains(['\r', '\n']))
            {
                editor.replace_typed(self.revision, range, &input, after, now)
            } else {
                editor.replace(self.revision, range, &input, after)
            }
        }))
    }

    pub(super) fn code_cut_range(
        &self,
        editor: &Editor,
        range: &Range<usize>,
    ) -> Option<Result<Range<usize>, EditError>> {
        let (block, fence) = self.selected_fence(editor, range)?;
        Some(
            self.validate_fenced_edit(editor, block, fence, range, "")
                .map(|()| range.clone()),
        )
    }

    pub(super) fn delete_code_grapheme(
        &self,
        editor: &mut Editor,
        forward: bool,
    ) -> Option<Result<bool, EditError>> {
        let at = editor.selection().focus;
        let (block, fence) = self.selected_fence(editor, &(at..at))?;
        let Some(next) = self.step_code_body(editor, at, forward) else {
            return Some(Ok(false));
        };
        let range = at.min(next)..at.max(next);
        let proof = self.validate_fenced_edit(editor, block, fence, &range, "");
        Some(proof.and_then(|()| {
            let after = Selection::caret(range.start);
            editor.replace(self.revision, range, "", after)
        }))
    }

    fn validate_fenced_edit(
        &self,
        editor: &Editor,
        block: usize,
        fence: &Fence,
        range: &Range<usize>,
        input: &str,
    ) -> Result<(), EditError> {
        let start = self.blocks[block].origin.start;
        let expected = fence.body.start - start..fence.body.end - start - range.len() + input.len();
        self.prove_fence_patch(editor, block, range, input, |fence, _| {
            fence.body == expected
        })
    }

    fn prove_fence_patch(
        &self,
        editor: &Editor,
        block: usize,
        range: &Range<usize>,
        input: &str,
        valid: impl FnOnce(&Fence, &SharedBlock) -> bool,
    ) -> Result<(), EditError> {
        let origin = &self.blocks[block].origin;
        if origin.len() - range.len() + input.len() > MAX_CODE_EDIT_BYTES {
            return Err(EditError::Unsupported);
        }
        let mut raw = editor.source()[origin.clone()].to_owned();
        raw.replace_range(range.start - origin.start..range.end - origin.start, input);
        let (read, origins) = ReaderDocument::parse_with_origins(&raw, self.doc.options);
        let ([ReaderBlock::Basic(parsed)], [actual]) = (read.nodes.as_slice(), origins.as_slice())
        else {
            return Err(EditError::Unsupported);
        };
        let result = Fence::match_rendered(&raw, actual, parsed).ok_or(EditError::Unsupported)?;
        valid(&result, parsed)
            .then_some(())
            .ok_or(EditError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{ClipboardSurface, VisualSourceTargetKind};

    #[test]
    fn closed_code_body_uses_real_region_utf16_and_local_line_endings() {
        let raw = "\u{feff}before\r\n\r\n```rust\r\n有😀\r\nsecond\r\n  ```\r\n\r\nAfter";
        let mut editor = Editor::new(raw.into());
        let view = VisualDocument::new(&editor, ParseOptions::default());
        let start = raw.find('有').unwrap();
        let pos = TextPosition {
            block: 1,
            cell: CODE_BODY_CELL,
            offset: 2,
        };
        assert_eq!(
            view.code_source_hit(&editor, pos, false),
            Some(start + '有'.len_utf8())
        );
        assert_eq!(
            view.code_source_hit(&editor, pos, true),
            Some(start + "有😀".len())
        );
        assert_eq!(
            view.code_source_hit(&editor, TextPosition { cell: 0, ..pos }, false),
            None
        );
        let at = raw.find("second").unwrap();
        let location = view
            .source_target_at(&editor, view.code_position_at(&editor, at + 2).unwrap())
            .unwrap();
        assert_eq!(location.kind, VisualSourceTargetKind::CodeBody);
        assert_eq!(&raw[location.range], "second");
        assert_eq!(location.caret, at + 2);
        editor.set_selection(Selection::caret(at)).unwrap();
        assert_eq!(
            view.apply_visual_input(&mut editor, VisualInput::Enter),
            Ok(true)
        );
        assert_eq!(editor.source(), raw.replace("second", "\r\nsecond"));
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
        let view = VisualDocument::new(&editor, ParseOptions::default());
        assert_eq!(view.delete(&mut editor, false), Ok(true));
        assert_eq!(editor.source(), raw.replace("有😀\r\nsecond", "有😀second"));
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
    }

    #[test]
    fn language_edit_preserves_code_and_attributes_as_one_undo() {
        let raw = "\u{feff}Before  \r\n\r\n```` \trust\t linenums {#x} \t\r\n甲👩‍💻\r\n  a\n  ````  \r\n\r\nAfter";
        let mut editor = Editor::new(raw.into());
        let view = VisualDocument::new(&editor, ParseOptions::default());
        assert_eq!(view.code_info(&editor, 1), Ok("rust\t linenums {#x}"));
        let selected = Selection {
            anchor: raw.find('甲').unwrap() + "甲👩‍💻".len(),
            focus: 3,
        };
        editor.set_selection(selected).unwrap();
        assert_eq!(
            view.set_code_language(&mut editor, 1, Some("cpp")),
            Ok(true)
        );
        let updated = raw.replacen("rust", "cpp", 1);
        assert_eq!(editor.source(), updated);
        assert_eq!(
            editor.selection(),
            Selection {
                anchor: selected.anchor - 1,
                ..selected
            }
        );
        assert_eq!(view.code_info(&editor, 1), Err(EditError::Stale));
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
        assert_eq!(editor.selection(), selected);
        assert!(!editor.can_undo());
        assert!(editor.redo());
        assert_eq!(editor.source(), updated);
    }

    #[test]
    fn explicit_info_edit_handles_tilde_fences_and_clear_without_reformatting() {
        let raw = "~~~~   text lint settings  \t\r\nbody\r\n~~~~\r\n";
        let mut editor = Editor::new(raw.into());
        let view = VisualDocument::new(&editor, ParseOptions::default());
        let before = editor.state();
        assert_eq!(
            view.set_code_language(&mut editor, 0, None),
            Err(EditError::Unsupported)
        );
        assert_eq!(editor.state(), before);
        assert_eq!(
            view.set_code_info(&mut editor, 0, "C++\t{#sample}"),
            Ok(true)
        );
        let edited = "~~~~   C++\t{#sample}  \t\r\nbody\r\n~~~~\r\n";
        assert_eq!(editor.source(), edited);
        let view = VisualDocument::new(&editor, ParseOptions::default());
        assert_eq!(view.set_code_info(&mut editor, 0, ""), Ok(true));
        assert_eq!(editor.source(), "~~~~     \t\r\nbody\r\n~~~~\r\n");
        assert!(editor.undo());
        assert_eq!(editor.source(), edited);

        let mut unnamed = Editor::new("```\t \nbody\n```\n".into());
        let view = VisualDocument::new(&unnamed, ParseOptions::default());
        assert_eq!(view.code_info(&unnamed, 0), Ok(""));
        assert_eq!(
            view.set_code_language(&mut unnamed, 0, Some("java")),
            Ok(true)
        );
        assert_eq!(unnamed.source(), "```\t java\nbody\n```\n");
        let view = VisualDocument::new(&unnamed, ParseOptions::default());
        assert_eq!(view.set_code_language(&mut unnamed, 0, None), Ok(true));
        assert_eq!(unnamed.source(), "```\t \nbody\n```\n");
    }

    #[test]
    fn risky_or_stale_header_edits_are_atomic() {
        let raw = "```rust\nbody\n```\n";
        let mut editor = Editor::new(raw.into());
        let view = VisualDocument::new(&editor, ParseOptions::default());
        let before = editor.state();
        for input in [
            "go\r\nmore",
            "go\0",
            "go\u{2028}more",
            "go`",
            "~~~",
            " outside space",
        ] {
            assert_eq!(
                view.set_code_info(&mut editor, 0, input),
                Err(EditError::Unsupported)
            );
        }
        assert_eq!(
            view.set_code_language(&mut editor, 0, Some("two words")),
            Err(EditError::Unsupported)
        );
        assert_eq!(editor.state(), before);
        assert_eq!(editor.source(), raw);

        editor.set_read_only(true);
        assert_eq!(view.code_info(&editor, 0), Ok("rust"));
        assert_eq!(
            view.set_code_language(&mut editor, 0, Some("go")),
            Err(EditError::ReadOnly)
        );
        editor.set_read_only(false);
        let mut foreign = Editor::new(raw.into());
        assert_eq!(
            view.set_code_info(&mut foreign, 0, "go"),
            Err(EditError::Stale)
        );

        assert_eq!(
            view.set_code_language(&mut editor, 0, Some("rust")),
            Ok(false)
        );
        assert_eq!(editor.state(), before);
        assert_eq!(view.set_code_language(&mut editor, 0, Some("go")), Ok(true));
        assert_eq!(
            view.set_code_info(&mut editor, 0, "new"),
            Err(EditError::Stale)
        );
        assert_eq!(editor.source(), "```go\nbody\n```\n");

        let mut no_close = Editor::new("```rust\nbody\n".into());
        let view = VisualDocument::new(&no_close, ParseOptions::default());
        assert_eq!(
            view.set_code_language(&mut no_close, 0, Some("go")),
            Err(EditError::Unsupported)
        );
    }

    #[test]
    fn body_edits_never_rewrite_fence_headers_or_delimiters() {
        let raw = "~~~~md\nhello\n~~~~\nmore";
        let mut editor = Editor::new(raw.into());
        let view = VisualDocument::new(&editor, ParseOptions::default());
        let at = raw.find("hello").unwrap();
        editor
            .set_selection(Selection {
                anchor: at,
                focus: at + "hello".len(),
            })
            .unwrap();
        assert_eq!(
            view.insert(&mut editor, "~~~~"),
            Err(EditError::Unsupported)
        );
        assert_eq!(
            view.insert(&mut editor, "a\n~~~~\nb"),
            Err(EditError::Unsupported)
        );
        assert_eq!(editor.source(), raw);
        let surface = ClipboardSurface::Visual(&view);
        let cut = editor.prepare_cut(surface).unwrap().unwrap();
        assert_eq!(cut.text(), "hello");
        assert_eq!(&raw[cut.source_range()], "hello");
        assert_eq!(editor.commit_cut(cut), Ok(true));
        assert_eq!(editor.source(), "~~~~md\n\n~~~~\nmore");
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);

        let mut unclosed = Editor::new("```rust\nbody\n".into());
        let doc = VisualDocument::new(&unclosed, ParseOptions::default());
        unclosed.set_selection(Selection::caret(10)).unwrap();
        assert_eq!(doc.insert(&mut unclosed, "X"), Err(EditError::Unsupported));
    }
}
