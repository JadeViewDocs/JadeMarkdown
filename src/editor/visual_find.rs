//! Safe, exact-range replacements in the rendered text of ordinary paragraphs.
use super::*;
use crate::{
    editor::{SourceFindError, find::remap_selection, history::check_budget},
    search::{SearchHit, SearchRegion},
};

/// Keep validation bounded even when a single HTML/Markdown paragraph is large.
const MAX_BLOCK_BYTES: usize = 16 * 1024;

struct Edit {
    block: usize,
    raw: Range<usize>,
    displayed: Range<usize>,
    replacement: String,
}

impl VisualDocument {
    /// Test whether a rendered hit points at one exact editable text run.
    /// Applying a replacement additionally verifies the reparsed paragraph.
    pub fn visual_match_has_exact_range(
        &self,
        editor: &Editor,
        reader: &ReaderDocument,
        hit: SearchHit,
    ) -> bool {
        self.check(editor).is_ok()
            && std::ptr::eq(self.doc.as_ref(), reader)
            && self.exact_match(editor, hit).is_some()
    }

    /// Replace verified rendered hits as a single edit. A protected, stale or
    /// ambiguous hit rejects the whole operation instead of skipping it.
    pub fn replace_visual_matches(
        &self,
        editor: &mut Editor,
        reader: &ReaderDocument,
        hits: &[SearchHit],
        truncated: bool,
        replacement: &str,
    ) -> Result<usize, SourceFindError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly.into());
        }
        self.check(editor)?;
        if !std::ptr::eq(self.doc.as_ref(), reader) {
            return Err(EditError::Stale.into());
        }
        if truncated {
            return Err(SourceFindError::Truncated);
        }
        if replacement.contains('\0') {
            return Err(SourceFindError::InvalidReplacement);
        }
        if replacement.contains(['\r', '\n']) || replacement.starts_with('\u{feff}') {
            return Err(EditError::Unsupported.into());
        }
        if hits.len() > crate::editor::MAX_SOURCE_FIND_MATCHES {
            return Err(SourceFindError::Truncated);
        }
        let source = editor.source();
        let mut edits: Vec<Edit> = Vec::new();
        let mut previous_end = 0;
        let mut changed_bytes = 0usize;
        for &hit in hits {
            let (raw, displayed) = self
                .exact_match(editor, hit)
                .ok_or(EditError::Unsupported)?;
            if raw.start < previous_end {
                return Err(EditError::Unsupported.into());
            }
            previous_end = raw.end;
            if source[raw.clone()] == *replacement {
                continue;
            }
            let left = &source[self.blocks[hit.block].origin.start..raw.start];
            // Escape a literal replacement in this source context. Reparse
            // below, checking the exact visible outcome and marks.
            if replacement.len() > MAX_BLOCK_BYTES {
                return Err(SourceFindError::ReplacementTooLarge);
            }
            let replacement = literal(replacement, left, "\n");
            changed_bytes += replacement.len();
            check_budget(raw.len(), changed_bytes)
                .map_err(|_| SourceFindError::ReplacementTooLarge)?;
            edits.push(Edit {
                block: hit.block,
                raw,
                displayed,
                replacement,
            });
        }
        let (Some(first), Some(last)) = (edits.first(), edits.last()) else {
            return Ok(0);
        };
        let range = first.raw.start..last.raw.end;
        let size = range.len() - edits.iter().map(|e| e.raw.len()).sum::<usize>() + changed_bytes;
        check_budget(range.len(), size).map_err(|_| SourceFindError::ReplacementTooLarge)?;
        for block in edits.chunk_by(|a, b| a.block == b.block) {
            if !self.check_trial(source, block, replacement) {
                return Err(EditError::Unsupported.into());
            }
        }
        let mut output = String::with_capacity(size);
        let mut next = range.start;
        for edit in &edits {
            output.push_str(&source[next..edit.raw.start]);
            output.push_str(&edit.replacement);
            next = edit.raw.end;
        }
        let selection = remap_selection(
            editor.selection(),
            edits.iter().map(|edit| (&edit.raw, edit.replacement.len())),
        );
        editor.commit_source_replacement(range, &output, Some(selection))?;
        Ok(edits.len())
    }

    fn exact_match(&self, editor: &Editor, hit: SearchHit) -> Option<(Range<usize>, Range<usize>)> {
        if hit.region != SearchRegion::Text || hit.start >= hit.end || !self.disjoint_origins {
            return None;
        }
        let block = self.blocks.get(hit.block)?;
        let ReaderBlock::Basic(body) = self.doc.nodes.get(hit.block)? else {
            return None;
        };
        if !matches!(body.kind, Kind::Paragraph)
            || body.depth != 0
            || body.quotes != 0
            || body.marker.is_some()
        {
            return None;
        }
        let source = editor.source();
        let raw_block = source.get(block.origin.clone())?;
        // Global reference definitions must never reinterpret a previously
        // unlinked bracket expression after a local trial parse.
        if raw_block.len() > MAX_BLOCK_BYTES
            || raw_block
                .trim_end_matches(['\r', '\n'])
                .contains(['\r', '\n', '[', ']', '<', '>'])
        {
            return None;
        }
        let map = block.map.as_ref()?;
        let start = utf16_to_byte(&map.text, hit.start)?;
        let end = utf16_to_byte(&map.text, hit.end)?;
        if snap_grapheme(&map.text, start, false)? != start
            || snap_grapheme(&map.text, end, false)? != end
        {
            return None;
        }
        let piece = map.pieces.iter().find(|p| {
            p.exact && !p.protected && p.displayed.start <= start && end <= p.displayed.end
        })?;
        let raw_start = piece.raw.start + start - piece.displayed.start;
        let raw_end = piece.raw.start + end - piece.displayed.start;
        let raw = raw_start..raw_end;
        (source.get(raw.clone())? == map.text.get(start..end)?).then_some((raw, start..end))
    }

    fn check_trial(&self, source: &str, edits: &[Edit], visible_replacement: &str) -> bool {
        let Some(first) = edits.first() else {
            return false;
        };
        let block = &self.blocks[first.block];
        let Some(map) = &block.map else { return false };
        let mut raw = source[block.origin.clone()].to_owned();
        let mut displayed = map.text.to_string();
        let new_len = raw.len() - edits.iter().map(|e| e.raw.len()).sum::<usize>()
            + edits.iter().map(|e| e.replacement.len()).sum::<usize>();
        if new_len > MAX_BLOCK_BYTES {
            return false;
        }
        for edit in edits.iter().rev() {
            raw.replace_range(
                edit.raw.start - block.origin.start..edit.raw.end - block.origin.start,
                &edit.replacement,
            );
            displayed.replace_range(edit.displayed.clone(), visible_replacement);
        }
        let (doc, _) = ReaderDocument::parse_with_origins(&raw, self.doc.options);
        let [ReaderBlock::Basic(candidate)] = doc.nodes.as_slice() else {
            return false;
        };
        if !matches!(candidate.kind, Kind::Paragraph)
            || candidate.depth != 0
            || candidate.marker.is_some()
            || candidate.quotes != 0
            || candidate.display_text().as_ref() != displayed
        {
            return false;
        }
        let Some(trial) = Map::new(&raw, 0..raw.len(), Arc::from(displayed)) else {
            return false;
        };
        let shift = |at: usize| {
            let own = at - block.origin.start;
            edits
                .iter()
                .filter(|e| e.raw.end <= at)
                .fold(own, |p, edit| p - edit.raw.len() + edit.replacement.len())
        };
        map.marks.len() == trial.marks.len()
            && map.marks.iter().all(|mark| {
                trial.marks.iter().any(|new| {
                    new.kind == mark.kind
                        && new.raw == (shift(mark.raw.start)..shift(mark.raw.end))
                        && new.inner == (shift(mark.inner.start)..shift(mark.inner.end))
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_visual_batch_preserves_format_and_source_selection() {
        let source = "\u{feff}\u{1f642} **needle** and needle.\r\n\r\nanother needle!\r\n";
        let mut editor = Editor::new(source.into());
        let before = Selection {
            anchor: source.len(),
            focus: 3,
        };
        editor.set_selection(before).unwrap();
        let doc = VisualDocument::new(&editor, ParseOptions::default());
        let reader = doc.reader();
        let matches = reader.find_text("needle", || false).unwrap();
        assert_eq!(matches.hits.len(), 3);
        assert!(
            matches
                .hits
                .iter()
                .all(|hit| doc.visual_match_has_exact_range(&editor, reader, *hit))
        );
        assert_eq!(
            doc.replace_visual_matches(&mut editor, reader, &matches.hits, false, "\u{732b}"),
            Ok(3),
        );
        assert_eq!(
            editor.source(),
            "\u{feff}\u{1f642} **\u{732b}** and \u{732b}.\r\n\r\nanother \u{732b}!\r\n"
        );
        assert_eq!(
            editor.selection(),
            Selection {
                anchor: editor.source().len(),
                focus: 3
            }
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), source);
        assert_eq!(editor.selection(), before);
        assert!(!editor.can_undo());
        assert_eq!(
            doc.replace_visual_matches(&mut editor, reader, &matches.hits, false, "cat"),
            Err(EditError::Stale.into())
        );
    }

    #[test]
    fn protected_or_structural_visual_hit_aborts_the_entire_batch() {
        let source = "first **needle**.\n\n\u{60}needle\u{60}\n\nx **styled**.\n\nxx. word\n";
        let mut editor = Editor::new(source.into());
        let doc = VisualDocument::new(&editor, ParseOptions::default());
        let reader = doc.reader();
        let found = reader.find_text("needle", || false).unwrap();
        assert_eq!(found.hits.len(), 2);
        assert!(doc.visual_match_has_exact_range(&editor, reader, found.hits[0]));
        assert!(!doc.visual_match_has_exact_range(&editor, reader, found.hits[1]));
        assert_eq!(
            doc.replace_visual_matches(&mut editor, reader, &found.hits, false, "yes"),
            Err(EditError::Unsupported.into())
        );
        for (needle, replacement) in [("x styled", "fragile"), ("xx", "1")] {
            let hit = reader.find_text(needle, || false).unwrap();
            assert_eq!(
                doc.replace_visual_matches(&mut editor, reader, &hit.hits, false, replacement),
                Err(EditError::Unsupported.into())
            );
        }
        assert_eq!(
            doc.replace_visual_matches(&mut editor, reader, &found.hits[..1], true, "yes"),
            Err(SourceFindError::Truncated)
        );
        editor.set_read_only(true);
        assert_eq!(
            doc.replace_visual_matches(&mut editor, reader, &found.hits[..1], false, "yes"),
            Err(EditError::ReadOnly.into())
        );
        assert_eq!(editor.source(), source);
        assert!(!editor.is_dirty());
    }
}
