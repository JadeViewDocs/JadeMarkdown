//! Host-facing notifications for committed editor state changes.
use super::Selection;
use std::ops::Range;

/// The renderer-independent state a host may use to refresh its UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorState {
    /// Increments only when source bytes change, including undo and redo.
    pub revision: u64,
    pub selection: Selection,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// The operation that changed the source, not an input device or UI command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorEditKind {
    Replace,
    Undo,
    Redo,
}

/// Half-open byte ranges in the old and new UTF-8 source respectively.
/// An insertion's old range and a deletion's new range are empty. Ranges
/// address the exact stored bytes, including their original line endings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorEdit {
    pub kind: EditorEditKind,
    pub before_range: Range<usize>,
    pub after_range: Range<usize>,
}

/// One committed transition. Selection and history changes caused by an edit
/// are in the same notification; selection-only and save-state transitions have
/// `edit == None`. Rejected operations and unchanged state are not notified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorEvent {
    pub before: EditorState,
    pub after: EditorState,
    pub edit: Option<EditorEdit>,
}

/// One synchronous observer, called with the event and a borrow of the final
/// source. It runs after the editor commits the transition. Copy what you
/// need for asynchronous work; a slow observer also delays the caller.
/// No filesystem IO, window, or input-method events are delivered here.
pub type EditorObserver = Box<dyn FnMut(&EditorEvent, &str) + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{EditError, Editor};
    use std::sync::{Arc, Mutex};

    type Recorded = Arc<Mutex<Vec<(EditorEvent, String)>>>;

    fn observe(editor: &mut Editor) -> Recorded {
        let recorded = Recorded::default();
        let sink = Arc::clone(&recorded);
        editor.set_event_observer(Some(Box::new(move |event, source| {
            sink.lock()
                .unwrap()
                .push((event.clone(), source.to_owned()));
        })));
        recorded
    }

    #[test]
    fn reports_raw_multibyte_deltas_for_replace_undo_and_redo() {
        let mut editor = Editor::new("\u{feff}a🍎\r\nz".into());
        let initial = editor.state();
        let recorded = observe(&mut editor);
        let start = editor.editable_start() + 1;
        let old_end = start + "🍎".len();
        let replacement = "汉字";
        let new_end = start + replacement.len();
        assert_eq!(
            editor.replace(
                initial.revision,
                start..old_end,
                replacement,
                Selection::caret(new_end)
            ),
            Ok(true)
        );
        assert!(editor.undo());
        assert!(editor.redo());

        let events = recorded.lock().unwrap();
        let (first, second, third) = (&events[0], &events[1], &events[2]);
        assert_eq!(events.len(), 3);
        assert_eq!(first.0.before, initial);
        assert_eq!(first.0.after.selection, Selection::caret(new_end));
        assert!(first.0.after.dirty && first.0.after.can_undo);
        assert_eq!(
            first.0.edit,
            Some(EditorEdit {
                kind: EditorEditKind::Replace,
                before_range: start..old_end,
                after_range: start..new_end,
            })
        );
        assert_eq!(&first.1[start..new_end], replacement);
        assert_eq!(second.0.before, first.0.after);
        assert!(!second.0.after.dirty && second.0.after.can_redo);
        assert_eq!(
            second.0.edit,
            Some(EditorEdit {
                kind: EditorEditKind::Undo,
                before_range: start..new_end,
                after_range: start..old_end,
            })
        );
        assert_eq!(&second.1[start..old_end], "🍎");
        assert_eq!(third.0.before, second.0.after);
        assert_eq!(third.0.edit.as_ref().unwrap().kind, EditorEditKind::Redo);
        assert_eq!(third.0.after, editor.state());
        assert_eq!(third.1, first.1);
    }

    #[test]
    fn selection_and_save_only_notify_without_a_source_revision_change() {
        let mut editor = Editor::new("ab".into());
        let initial = editor.state();
        let recorded = observe(&mut editor);
        // A same-text replacement may still change an editor-visible selection.
        assert_eq!(
            editor.replace(initial.revision, 0..1, "a", Selection::caret(1)),
            Ok(false)
        );
        assert_eq!(editor.revision(), initial.revision);
        assert_eq!(editor.insert_source("🍎"), Ok(true));
        let after_edit = editor.state();
        assert!(after_edit.dirty);
        assert_eq!(
            editor.mark_saved_at(initial.revision),
            Err(EditError::Stale)
        );
        assert!(editor.is_dirty());
        assert_eq!(editor.mark_saved_at(after_edit.revision), Ok(()));
        assert_eq!(editor.mark_saved_at(after_edit.revision), Ok(()));
        assert!(!editor.is_dirty());

        let events = recorded.lock().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].0.before, initial);
        assert_eq!(events[0].0.after.selection, Selection::caret(1));
        assert_eq!(events[0].0.after.revision, initial.revision);
        assert!(events[0].0.edit.is_none());
        assert_eq!(events[2].0.before, after_edit);
        assert_eq!(events[2].0.after.revision, after_edit.revision);
        assert!(!events[2].0.after.dirty);
        assert!(events[2].0.edit.is_none());
    }

    #[test]
    fn failed_and_unchanged_commands_are_silent_and_observer_can_be_removed() {
        let mut editor = Editor::new("🍎b\r\n".into());
        let recorded = observe(&mut editor);
        let rev = editor.revision();
        assert_eq!(editor.set_selection(Selection::caret(0)), Ok(()));
        assert_eq!(
            editor.set_selection(Selection::caret(1)),
            Err(EditError::InvalidBoundary)
        );
        assert_eq!(
            editor.replace(rev + 1, 0..0, "x", Selection::caret(1)),
            Err(EditError::Stale)
        );
        assert_eq!(
            editor.replace(rev, 0..0, "x", Selection::caret(2)),
            Err(EditError::InvalidBoundary)
        );
        assert_eq!(
            editor.replace(rev, 0..0, "", Selection::caret(0)),
            Ok(false)
        );
        editor.mark_saved();
        assert!(!editor.undo() && !editor.redo());
        assert_eq!(editor.source(), "🍎b\r\n");
        assert!(recorded.lock().unwrap().is_empty());
        editor.set_event_observer(None);
        assert_eq!(editor.insert_source("z"), Ok(true));
        assert!(recorded.lock().unwrap().is_empty());
    }
}
