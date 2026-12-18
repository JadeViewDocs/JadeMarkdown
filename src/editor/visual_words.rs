//! Word keys share the underlying text projection; destructive edits additionally
//! require the existing contiguous-literal/whole-format deletion planner.
use super::*;

impl VisualDocument {
    fn word_segment(&self, editor: &Editor, at: usize) -> Option<Range<usize>> {
        if let Some(position) = self.code_position_at(editor, at) {
            let fence = self.fences.get(&position.block())?;
            // Word edit must not remove a code line break, indentation of another
            // line, or a fence. Only the current proven body line is eligible.
            let source = editor.source();
            let start = source
                .get(fence.body.start..at)?
                .rfind(['\r', '\n'])
                .map_or(fence.body.start, |i| fence.body.start + i + 1);
            let end = source
                .get(at..fence.body.end)?
                .find(['\r', '\n'])
                .map_or(fence.body.end, |i| at + i);
            return Some(start..end);
        }
        self.table_word_range(editor, at)
    }

    /// Resolve a Visual directional word key without treating raw syntax as text.
    pub fn word_position(&self, editor: &Editor, at: usize, forward: bool) -> Option<usize> {
        self.check(editor).ok()?;
        if let Some(segment) = self.word_segment(editor, at) {
            let next = super::super::word_edge(
                editor.source().get(segment.clone())?,
                at - segment.start,
                forward,
            )?;
            return Some(segment.start + next);
        }
        let pos = self.position_at(at)?;
        let map = self.blocks.get(pos.block)?.map.as_ref()?;
        let byte = map.display_boundary_at(at)?;
        let next = super::super::word_edge(&map.text, byte, forward)?;
        if next == byte {
            return Some(at);
        }
        // Choose source just before a forward boundary / just after a backward
        // boundary; do not include an unrelated neighboring format delimiter.
        map.source_at(next, !forward)
    }

    /// Delete one visible word, with the same protection as selection Delete.
    /// Never merge paragraphs/list items, strip a table delimiter, or cross
    /// an opaque inline object just because Ctrl was pressed.
    pub fn delete_word(&self, editor: &mut Editor, forward: bool) -> Result<bool, EditError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        self.check(editor)?;
        let at = editor.selection();
        if at.anchor != at.focus {
            return self.delete(editor, forward);
        }
        let Some(other) = self.word_position(editor, at.focus, forward) else {
            return Ok(false);
        };
        if other == at.focus {
            return Ok(false);
        }
        let range = self.selected_delete_range(editor, other.min(at.focus)..other.max(at.focus))?;
        let caret = Selection::caret(range.start);
        editor.replace(self.revision(), range, "", caret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_delete_consumes_one_literal_span_but_preserves_blocks_and_objects() {
        for (raw, caret, forward, expected) in [
            (
                "Alpha beta gamma\r\n\r\n- next",
                10,
                false,
                "Alpha  gamma\r\n\r\n- next",
            ),
            ("Alpha **beta** gamma", 8, true, "Alpha  gamma"),
            (
                "\u{feff}## title\r\n\r\nbody",
                "\u{feff}## title".len(),
                true,
                "\u{feff}## title\r\n\r\nbody",
            ),
            ("say 👩🏽‍💻 next", "say 👩🏽‍💻".len(), false, "say  next"),
            (
                "|a|b|\n|-|-|\n|alpha beta|x|",
                "|a|b|\n|-|-|\n|alpha beta".len(),
                false,
                "|a|b|\n|-|-|\n|alpha |x|",
            ),
            (
                "~~~rust\r\n  alpha beta\r\n  gamma\r\n~~~",
                "~~~rust\r\n  alpha beta".len(),
                false,
                "~~~rust\r\n  alpha \r\n  gamma\r\n~~~",
            ),
        ] {
            let mut editor = Editor::new(raw.into());
            editor.set_selection(Selection::caret(caret)).unwrap();
            let visual = VisualDocument::new(&editor, ParseOptions::default());
            let changed = visual.delete_word(&mut editor, forward).unwrap();
            assert_eq!(editor.source(), expected, "{raw:?}");
            assert_eq!(changed, raw != expected, "{raw:?}");
            if changed {
                assert!(editor.undo());
                assert!(!editor.can_undo());
                assert_eq!(editor.source(), raw);
            }
        }

        let raw = "first [protected](https://example.test) last";
        let mut editor = Editor::new(raw.into());
        editor.set_selection(Selection::caret(5)).unwrap();
        let visual = VisualDocument::new(&editor, ParseOptions::default());
        assert!(!visual.delete_word(&mut editor, true).unwrap_or(false));
        assert_eq!(editor.source(), raw);
    }
}
