//! Plain-text clipboard operations. The host owns the clipboard itself.
use super::{
    EditCause, EditError, Editor, EditorInteractionToken, Selection, VisualDocument, bom,
    history::check_budget, valid_offset,
};
use crate::TextSelection;
use std::ops::Range;

/// Whether text is literal Markdown source or the visible content of an editor projection.
#[derive(Clone, Copy)]
pub enum ClipboardSurface<'a> {
    Source,
    Visual(&'a VisualDocument),
}

/// A plain-text payload paired with a checked, pending deletion. Write
/// [`Self::text`] to the clipboard successfully before calling [`Editor::commit_cut`].
/// Drop the snapshot on a failed or cancelled write. It never owns a clipboard.
pub struct PreparedCut {
    ticket: EditorInteractionToken,
    selection: Selection,
    range: Range<usize>,
    before: String,
    displayed: Option<String>,
}

impl PreparedCut {
    pub fn text(&self) -> &str {
        self.displayed.as_deref().unwrap_or(&self.before)
    }

    pub fn revision(&self) -> u64 {
        self.ticket.document.revision()
    }

    /// Original anchor and focus as raw UTF-8 byte offsets, in selection order.
    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// Raw byte range that will be removed; Visual may include hidden delimiters.
    pub fn source_range(&self) -> Range<usize> {
        self.range.clone()
    }
}

impl VisualDocument {
    /// The full selection for a separate rendered pane. This query does not
    /// alter the editor selection, even when both refer to the same document.
    pub fn all_rendered_selection(
        &self,
        editor: &Editor,
    ) -> Result<Option<TextSelection>, EditError> {
        self.check(editor)?;
        Ok(self.reader().full_selection())
    }

    /// Map the editor's selection to whole-document Reader coordinates. With
    /// Select All, include readable blocks that cannot be edited visually.
    /// Read-only preview can instead keep its own [`TextSelection`].
    pub fn rendered_selection(&self, editor: &Editor) -> Result<Option<TextSelection>, EditError> {
        self.check(editor)?;
        let selection = editor.selection();
        let range = selection.range();
        Ok(if range.is_empty() {
            None
        } else if range == (editor.editable_start()..editor.source().len()) {
            self.reader().full_selection()
        } else {
            let at = |byte| {
                self.table_position_at(editor, byte)
                    .or_else(|| self.code_position_at(editor, byte))
                    .or_else(|| self.position_at(byte)?.reader_position(0))
            };
            at(selection.anchor)
                .zip(at(selection.focus))
                .map(|(a, b)| TextSelection::new(a, b))
        })
    }
}

impl Editor {
    /// Select all editable source bytes, excluding the BOM, independently of
    /// whether Source or Visual is active. Returns true only when the selection
    /// changes. This is allowed in read-only mode and does not edit the source.
    /// For a separate Preview pane use [`VisualDocument::all_rendered_selection`].
    pub fn select_all(&mut self) -> Result<bool, EditError> {
        let selection = Selection {
            anchor: self.editable_start(),
            focus: self.source().len(),
        };
        if self.selection() == selection {
            return Ok(false);
        }
        self.set_selection(selection)?;
        Ok(true)
    }

    /// Copy selection as plain text, without editing, an observer event, or a
    /// clipboard write. Source copies raw Markdown; Visual copies what is displayed.
    pub fn copy_selection(
        &self,
        surface: ClipboardSurface<'_>,
    ) -> Result<Option<String>, EditError> {
        match surface {
            ClipboardSurface::Source => {
                let range = self.selection().range();
                Ok((!range.is_empty()).then(|| self.source()[range].to_owned()))
            }
            ClipboardSurface::Visual(projection) => Ok(projection
                .rendered_selection(self)?
                .and_then(|range| display_text(projection, range))),
        }
    }

    /// Copy an independent preview selection without changing the editor's
    /// mutable selection. Coordinates must come from this projection's Reader
    /// layout (including any viewport block offset). No layout is needed to copy.
    pub fn copy_rendered_selection(
        &self,
        projection: &VisualDocument,
        selection: TextSelection,
    ) -> Result<Option<String>, EditError> {
        projection.check(self)?;
        Ok(display_text(projection, selection))
    }

    /// Whether this selection can accept pasted text in principle, without
    /// reading a system clipboard. Actual text is still checked by [`Self::paste_text`].
    pub fn can_paste(&self, surface: ClipboardSurface<'_>) -> bool {
        !self.is_read_only()
            && match surface {
                ClipboardSurface::Source => true,
                ClipboardSurface::Visual(projection) => projection.accepts_text(self),
            }
    }

    /// Paste plain text into the current editor selection. Source preserves
    /// existing bytes and uses local line endings for new lines; Visual uses the
    /// checked literal insertion rules. An empty clipboard never deletes a selection.
    pub fn paste_text(
        &mut self,
        surface: ClipboardSurface<'_>,
        text: &str,
    ) -> Result<bool, EditError> {
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        if let ClipboardSurface::Visual(projection) = surface {
            projection.check(self)?;
        }
        if text.is_empty() {
            return Ok(false);
        }
        self.with_edit_cause(EditCause::Paste, |editor| match surface {
            ClipboardSurface::Source => editor.insert_source(text),
            ClipboardSurface::Visual(projection) => projection.insert(editor, text),
        })
    }
    /// Prepare both payload and deletion before the host touches its clipboard.
    /// Partial complex visual selections cannot be cut. An explicit whole
    /// document selection may be cut atomically, excluding the BOM.
    /// Oversized cuts are rejected rather than create an undo entry that cannot be retained.
    ///
    /// ```
    /// use jade_markdown::editor::{ClipboardSurface, Editor};
    /// let mut editor = Editor::new("Selected text".into());
    /// editor.select_all()?;
    /// if let Some(cut) = editor.prepare_cut(ClipboardSurface::Source)? {
    ///     // This sink stands in for a successful platform clipboard write.
    ///     let copied = cut.text().to_owned();
    ///     editor.commit_cut(cut)?;
    ///     assert_eq!(copied, "Selected text");
    ///     assert_eq!(editor.source(), "");
    /// }
    /// # Ok::<(), jade_markdown::editor::EditError>(())
    /// ```
    pub fn prepare_cut(
        &self,
        surface: ClipboardSurface<'_>,
    ) -> Result<Option<PreparedCut>, EditError> {
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        if let ClipboardSurface::Visual(projection) = surface {
            projection.check(self)?;
        }
        let selection = self.selection();
        let range = selection.range();
        if range.is_empty() {
            return Ok(None);
        }
        let range = match surface {
            ClipboardSurface::Source => range,
            ClipboardSurface::Visual(projection) => {
                projection.selected_delete_range(self, range)?
            }
        };
        let before = checked_cut_range(self.source(), &range)?;
        check_budget(before.len(), 0)?;
        let displayed = match surface {
            ClipboardSurface::Source => None,
            ClipboardSurface::Visual(projection) => Some(
                projection
                    .rendered_selection(self)?
                    .and_then(|range| display_text(projection, range))
                    .ok_or(EditError::Unsupported)?,
            ),
        };
        if displayed.as_deref().unwrap_or(before).contains('\0') {
            return Err(EditError::Unsupported);
        }
        Ok(Some(PreparedCut {
            ticket: self.interaction_token(),
            selection,
            range,
            before: before.to_owned(),
            displayed: displayed.filter(|text| text != before),
        }))
    }

    /// Commit a prepared deletion only after the host reports a successful
    /// clipboard write. A stale selection, document, revision, or edit lock is not deleted;
    /// an already-written clipboard payload cannot be rolled back by the editor.
    /// Hosts must discard pending cuts when switching views or documents.
    pub fn commit_cut(&mut self, cut: PreparedCut) -> Result<bool, EditError> {
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        if !cut.ticket.is_current(self)
            || self.selection() != cut.selection
            || self.source().get(cut.range.clone()) != Some(cut.before.as_str())
        {
            return Err(EditError::Stale);
        }
        let caret = Selection::caret(cut.range.start);
        self.with_edit_cause(EditCause::Cut, |editor| {
            editor.replace(cut.ticket.document.revision(), cut.range, "", caret)
        })
    }
}

fn display_text(projection: &VisualDocument, range: TextSelection) -> Option<String> {
    if range.is_empty() {
        return None;
    }
    let text = projection.reader().selected_text(range);
    (!text.is_empty()).then_some(text)
}

pub(super) fn checked_cut_range<'a>(
    source: &'a str,
    range: &Range<usize>,
) -> Result<&'a str, EditError> {
    let before = source
        .get(range.clone())
        .ok_or(EditError::InvalidBoundary)?;
    let trailing = &source[range.end..];
    // The post-cut caret must not land inside a newly adjacent CRLF or leading BOM.
    if !valid_offset(source, range.start)
        || !valid_offset(source, range.end)
        || (range.start == 0 && bom(trailing) != 0)
        || (source[..range.start].ends_with('\r') && trailing.starts_with('\n'))
    {
        return Err(EditError::InvalidBoundary);
    }
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ParseOptions,
        editor::{EditorEditKind, history::MAX_HISTORY_BYTES},
    };
    use std::sync::{Arc, Mutex};

    fn select(editor: &mut Editor, anchor: usize, focus: usize) {
        editor.set_selection(Selection { anchor, focus }).unwrap();
    }

    #[test]
    fn source_copy_and_failed_clipboard_write_do_not_edit() {
        let original = "\u{feff}**中😀**\r\n尾\r\n";
        let mut editor = Editor::new(original.into());
        let range = 3..original.find('尾').unwrap();
        select(&mut editor, range.end, range.start);
        let before = editor.state();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        editor.set_event_observer(Some(Box::new(move |event, _| {
            sink.lock().unwrap().push(event.clone())
        })));

        let surface = ClipboardSurface::Source;
        assert_eq!(
            editor.copy_selection(surface).unwrap().as_deref(),
            Some("**中😀**\r\n")
        );
        let failed_write = editor.prepare_cut(surface).unwrap().unwrap();
        assert_eq!(failed_write.text(), "**中😀**\r\n");
        assert_eq!(failed_write.selection(), before.selection);
        assert_eq!(failed_write.revision(), before.revision);
        assert_eq!(failed_write.source_range(), range);
        drop(failed_write); // The host could not write to the clipboard; do not commit.
        assert_eq!(editor.state(), before);
        assert!(events.lock().unwrap().is_empty());

        let cut = editor.prepare_cut(surface).unwrap().unwrap();
        assert!(editor.commit_cut(cut).unwrap());
        assert_eq!(editor.source(), "\u{feff}尾\r\n");
        let log = events.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].edit.as_ref().unwrap().kind, EditorEditKind::Replace);
        assert_eq!(log[0].edit.as_ref().unwrap().before_range, range);
        drop(log);
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
        assert_eq!(editor.selection(), before.selection);
        assert!(!editor.is_dirty());
        assert!(!editor.undo());
    }

    #[test]
    fn prepared_cut_does_not_survive_move_away_and_back() {
        let mut editor = Editor::new("abc".into());
        editor.select_all().unwrap();
        let before = editor.selection();
        let cut = editor
            .prepare_cut(ClipboardSurface::Source)
            .unwrap()
            .unwrap();
        editor.set_selection(Selection::caret(0)).unwrap();
        editor.set_selection(before).unwrap();
        assert_eq!(editor.commit_cut(cut), Err(EditError::Stale));
        assert_eq!(editor.source(), "abc");
    }
    #[test]
    fn cut_rejects_stale_identity_direction_revision_and_read_only() {
        let mut editor = Editor::new("正文".into());
        let mut other = Editor::new("正文".into());
        select(&mut editor, 0, 3);
        select(&mut other, 0, 3);
        let surface = ClipboardSurface::Source;
        let foreign = editor.prepare_cut(surface).unwrap().unwrap();
        assert_eq!(other.commit_cut(foreign), Err(EditError::Stale));

        let reversed = editor.prepare_cut(surface).unwrap().unwrap();
        select(&mut editor, 3, 0);
        assert_eq!(editor.commit_cut(reversed), Err(EditError::Stale));

        let locked = editor.prepare_cut(surface).unwrap().unwrap();
        editor.set_read_only(true);
        assert_eq!(editor.commit_cut(locked), Err(EditError::ReadOnly));
        assert_eq!(
            editor.copy_selection(surface).unwrap().as_deref(),
            Some("正")
        );
        assert!(matches!(
            editor.prepare_cut(surface),
            Err(EditError::ReadOnly)
        ));
        assert_eq!(editor.paste_text(surface, "x"), Err(EditError::ReadOnly));
        assert!(!editor.is_dirty());

        editor.set_read_only(false);
        let before_lock = editor.prepare_cut(surface).unwrap().unwrap();
        editor.set_read_only(true);
        editor.set_read_only(false);
        assert_eq!(editor.commit_cut(before_lock), Err(EditError::Stale));
        assert!(!editor.is_dirty());

        let changed = editor.prepare_cut(surface).unwrap().unwrap();
        // A source revision can change while the original selection stays identical.
        assert!(
            editor
                .replace(editor.revision(), 3..6, "字", editor.selection())
                .unwrap()
        );
        assert_eq!(editor.commit_cut(changed), Err(EditError::Stale));
        assert_eq!(editor.source(), "正字");
        assert_eq!(other.source(), "正文");
    }

    #[test]
    fn visual_cut_copies_displayed_text_and_removes_now_empty_markers() {
        let original = "before **中😀** after\r\n";
        let mut editor = Editor::new(original.into());
        let start = original.find('中').unwrap();
        let end = start + "中😀".len();
        select(&mut editor, start, end);
        let projection = VisualDocument::new(&editor, ParseOptions::default());
        let surface = ClipboardSurface::Visual(&projection);
        assert_eq!(
            editor.copy_selection(surface).unwrap().as_deref(),
            Some("中😀")
        );
        let cut = editor.prepare_cut(surface).unwrap().unwrap();
        assert_eq!(cut.text(), "中😀");
        assert_eq!(&original[cut.source_range()], "**中😀**");
        assert!(editor.commit_cut(cut).unwrap());
        assert_eq!(editor.source(), "before  after\r\n");
        assert_eq!(editor.copy_selection(surface), Err(EditError::Stale));
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
        assert!(!editor.undo());
    }

    #[test]
    fn complex_preview_is_copyable_but_only_an_explicit_whole_document_can_be_cut() {
        let original = "| Key | Value |\n| --- | --- |\n| 中文 | 😀 |\n";
        let mut editor = Editor::new(original.into());
        let projection = VisualDocument::new(&editor, ParseOptions::default());
        let preview = projection.all_rendered_selection(&editor).unwrap().unwrap();
        let plain = editor
            .copy_rendered_selection(&projection, preview)
            .unwrap()
            .unwrap();
        assert!(plain.contains("Key") && plain.contains("中文") && plain.contains('😀'));
        assert_eq!(editor.selection(), Selection::caret(0));
        let surface = ClipboardSurface::Visual(&projection);
        assert!(editor.prepare_cut(surface).unwrap().is_none());
        select(&mut editor, 1, original.len());
        assert!(matches!(
            editor.prepare_cut(surface),
            Err(EditError::Unsupported)
        ));
        assert!(!editor.can_paste(surface));
        assert_eq!(
            editor.paste_text(surface, "unsafe here"),
            Err(EditError::Unsupported)
        );
        assert!(editor.select_all().unwrap());
        assert_eq!(editor.copy_selection(surface).unwrap(), Some(plain));
        assert!(editor.can_paste(surface));
        let cut = editor.prepare_cut(surface).unwrap().unwrap();
        assert_eq!(cut.source_range(), 0..original.len());
        assert_eq!(editor.source(), original);
        assert!(!editor.is_dirty());
        assert_eq!(editor.commit_cut(cut), Ok(true));
        assert_eq!(editor.source(), "");
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn paste_preserves_source_endings_and_visual_does_not_inject_markdown() {
        let mut editor = Editor::new("\u{feff}甲\r\n乙\r\n".into());
        select(&mut editor, 3, 6);
        let before = editor.state();
        assert!(!editor.paste_text(ClipboardSurface::Source, "").unwrap());
        assert_eq!(editor.state(), before);
        assert!(
            editor
                .paste_text(ClipboardSurface::Source, "中😀\n文")
                .unwrap()
        );
        assert_eq!(editor.source(), "\u{feff}中😀\r\n文\r\n乙\r\n");
        assert!(editor.undo());
        assert_eq!(editor.source(), "\u{feff}甲\r\n乙\r\n");

        let mut editor = Editor::new("读 😀".into());
        select(&mut editor, "读 ".len(), "读 😀".len());
        let projection = VisualDocument::new(&editor, ParseOptions::default());
        assert!(
            editor
                .paste_text(ClipboardSurface::Visual(&projection), "**中😀**")
                .unwrap()
        );
        assert_ne!(editor.source(), "读 **中😀**");
        let result = VisualDocument::new(&editor, ParseOptions::default());
        let all = result.reader().full_selection().unwrap();
        assert_eq!(
            editor
                .copy_rendered_selection(&result, all)
                .unwrap()
                .as_deref(),
            Some("读 **中😀**")
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), "读 😀");
    }

    #[test]
    fn invalid_post_cut_caret_is_rejected_before_any_clipboard_write() {
        let mut editor = Editor::new("a\rX\nb".into());
        select(&mut editor, 2, 3);
        let surface = ClipboardSurface::Source;
        assert!(matches!(
            editor.prepare_cut(surface),
            Err(EditError::InvalidBoundary)
        ));
        assert_eq!(editor.source(), "a\rX\nb");
        assert!(!editor.is_dirty());
    }

    #[test]
    fn cut_larger_than_history_budget_is_not_prepared() {
        let mut editor = Editor::new("x".repeat(MAX_HISTORY_BYTES + 1));
        assert!(editor.select_all().unwrap());
        assert!(matches!(
            editor.prepare_cut(ClipboardSurface::Source),
            Err(EditError::HistoryBudgetExceeded)
        ));
        assert!(!editor.is_dirty());
    }

    #[test]
    fn select_all_in_read_only_notifies_once_without_editing_or_moving_preview_selection() {
        let original = "\u{feff}# H\r\n正文\r\n";
        let mut editor = Editor::new(original.into());
        let projection = VisualDocument::new(&editor, ParseOptions::default());
        editor.set_read_only(true);
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        editor.set_event_observer(Some(Box::new(move |event, _| {
            sink.lock().unwrap().push(event.clone())
        })));
        let before = editor.state();
        let preview = projection.all_rendered_selection(&editor).unwrap().unwrap();
        assert!(
            editor
                .copy_rendered_selection(&projection, preview)
                .unwrap()
                .is_some()
        );
        assert_eq!(editor.state(), before);
        assert!(events.lock().unwrap().is_empty());

        assert!(editor.select_all().unwrap());
        assert!(!editor.select_all().unwrap());
        assert_eq!(editor.selection().range(), 3..original.len());
        assert_eq!(editor.revision(), before.revision);
        assert!(!editor.is_dirty());
        assert!(!editor.can_undo());
        assert!(!editor.can_redo());
        assert!(!editor.can_paste(ClipboardSurface::Source));
        let log = events.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert!(log[0].edit.is_none());
    }
}
