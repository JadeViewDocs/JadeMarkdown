//! Virtual paragraph at the measured EOF: host intent, shared exact source patch.
use super::*;

fn whitespace(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
}

fn boundaries(s: &str) -> usize {
    let mut count = 0usize;
    let mut rest = s;
    while count < 2 {
        let Some(i) = rest.find(['\r', '\n']) else { break };
        rest = &rest[i..];
        rest = rest.strip_prefix("\r\n").unwrap_or(&rest[1..]);
        count += 1;
    }
    count
}

impl VisualDocument {
    fn top_level_text(&self, index: usize) -> bool {
        matches!(self.doc.nodes.get(index), Some(ReaderBlock::Basic(block))
            if matches!(block.kind, Kind::Paragraph | Kind::Heading(_))
                && block.depth == 0 && block.quotes == 0 && block.marker.is_none())
    }

    /// Source byte of the virtual paragraph below the last visual block.
    /// Clicks here are distinct from placing a caret at the last glyph.
    pub fn visual_trailing_paragraph(&self, editor: &Editor) -> Option<usize> {
        self.check(editor).ok()?;
        if editor.is_read_only() { return None; }
        let source = editor.source();
        let Some(last) = self.blocks.last() else {
            return whitespace(source.get(editor.editable_start()..)?).then_some(source.len());
        };
        if !self.top_level_text(self.blocks.len() - 1) { return None; }
        whitespace(source.get(last.origin.end..)?).then_some(source.len())
    }

    /// Type literal characters into a virtual paragraph at EOF in one undo
    /// transaction. Existing BOM, line endings and closing markers are kept.
    pub fn insert_visual_trailing_paragraph(
        &self,
        editor: &mut Editor,
        text: &str,
    ) -> Result<bool, EditError> {
        self.check(editor)?;
        if editor.is_read_only() { return Err(EditError::ReadOnly); }
        let at = self.visual_trailing_paragraph(editor).ok_or(EditError::Unsupported)?;
        if editor.selection() != Selection::caret(at) || text.contains('\0') {
            return Err(EditError::Unsupported);
        }
        if text.is_empty() {
            return Ok(false);
        }
        let source = editor.source();
        let eol = preferred_eol(source, at);
        let mut prefix = self.blocks.last().map_or(0, |last| {
            let end = last.content_end(source).unwrap_or(at);
            2 - boundaries(&source[end..at])
        });
        if prefix == 0 && !source[editor.editable_start()..at].rsplit(['\r','\n']).next().unwrap_or_default().is_empty() {
            prefix = 1;
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let inserted = format!("{}{}", eol.repeat(prefix), literal(&normalized, "", eol));
        editor.replace(self.revision, at..at, &inserted, Selection::caret(at + inserted.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_eof_uses_local_breaks_and_leaves_closing_delimiters_verbatim() {
        for (raw, expected) in [
            ("**Alpha**", "**Alpha**\n\nNew"),
            ("\u{feff}# Alpha ##\r\n", "\u{feff}# Alpha ##\r\n\r\nNew"),
            ("Alpha\r\n\r\n", "Alpha\r\n\r\nNew"),
            ("\u{feff}", "\u{feff}New"),
        ] {
            let mut editor = Editor::new(raw.into());
            let view = VisualDocument::new(&editor, ParseOptions::default());
            let at = view.visual_trailing_paragraph(&editor).unwrap();
            editor.set_selection(Selection::caret(at)).unwrap();
            assert_eq!(view.insert_visual_trailing_paragraph(&mut editor, "New"), Ok(true));
            assert_eq!(editor.source(), expected);
            assert_eq!(view.insert_visual_trailing_paragraph(&mut editor, "again"), Err(EditError::Stale));
            assert!(editor.undo());
            assert_eq!(editor.source(), raw);
        }
        let editor = Editor::new("```\nowned".into());
        let view = VisualDocument::new(&editor, ParseOptions::default());
        assert_eq!(view.visual_trailing_paragraph(&editor), None);
    }
}
