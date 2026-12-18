#![cfg(feature = "editor")]

use jade_markdown::editor::{ClipboardSurface, EditError, Editor, EditorEditKind, Selection};
use std::{sync::mpsc, time::Duration};

const HISTORY_BYTES: usize = 4 * 1024 * 1024;

fn type_at(editor: &mut Editor, text: &str, ms: u64) {
    assert_eq!(
        editor.type_source(text, Duration::from_millis(ms)),
        Ok(true)
    );
}

#[test]
fn oversized_operations_do_not_mutate_or_discard_existing_undo_redo() {
    let original = "x".repeat(HISTORY_BYTES + 1);
    let mut editor = Editor::new(original.clone());
    editor.insert_source("A").unwrap();
    editor.insert_source("B").unwrap();
    assert!(editor.undo());
    editor
        .set_selection(Selection {
            anchor: editor.source().len(),
            focus: 0,
        })
        .unwrap();
    let before = editor.state();
    assert!(before.can_undo && before.can_redo);
    let (send, events) = mpsc::channel();
    editor.set_event_observer(Some(Box::new(move |event, _| {
        send.send(event.clone()).unwrap();
    })));

    assert_eq!(
        editor.delete_source(true),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert!(matches!(
        editor.prepare_cut(ClipboardSurface::Source),
        Err(EditError::HistoryBudgetExceeded)
    ));
    assert_eq!(
        editor.paste_text(ClipboardSurface::Source, "原字节"),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert_eq!(editor.state(), before);
    assert_eq!(&editor.source()[1..], original);
    assert_eq!(editor.source().as_bytes()[0], b'A');
    assert!(events.try_recv().is_err());
    assert!(editor.redo());
    assert!(editor.source().starts_with("AB"));
    assert!(editor.undo());
    assert!(editor.undo());
    assert_eq!(editor.source(), original);
}

#[test]
fn oversized_insert_and_crlf_expansion_are_rejected_before_write() {
    let original = "\u{feff}甲\r\n乙";
    let mut editor = Editor::new(original.into());
    let before = editor.state();
    let oversized = "e".repeat(HISTORY_BYTES + 1);
    assert_eq!(
        editor.insert_source(&oversized),
        Err(EditError::HistoryBudgetExceeded)
    );
    let line_breaks = "\n".repeat(HISTORY_BYTES / 2 + 1);
    assert_eq!(
        editor.paste_text(ClipboardSurface::Source, &line_breaks),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert_eq!(editor.source(), original);
    assert_eq!(editor.state(), before);
}

#[test]
fn combined_budget_rejection_preserves_current_typing_group() {
    let mut editor = Editor::new(String::new());
    type_at(&mut editor, "a", 0);
    let before = editor.state();
    let large = "㐀".repeat(HISTORY_BYTES / 6 + 1);
    assert!(large.len() < HISTORY_BYTES);
    let mut selected = Editor::new(large.clone());
    selected.select_all().unwrap();
    let selected_before = selected.state();
    assert_eq!(
        selected.paste_text(ClipboardSurface::Source, &"b".repeat(large.len())),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert_eq!(selected.source(), large);
    assert_eq!(selected.state(), selected_before);
    assert_eq!(
        editor.paste_text(ClipboardSurface::Source, &"b".repeat(HISTORY_BYTES + 1)),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert_eq!(editor.state(), before);
    type_at(&mut editor, "b", 40);
    assert!(editor.undo());
    assert_eq!(editor.source(), "");
}

#[test]
fn budget_exact_boundary_retains_newest_and_never_coalesces_past_it() {
    let mut editor = Editor::new(String::new());
    type_at(&mut editor, &"x".repeat(HISTORY_BYTES), 0);
    type_at(&mut editor, "y", 30);
    assert!(editor.undo());
    assert_eq!(editor.source().len(), HISTORY_BYTES);
    assert!(
        !editor.can_undo(),
        "only the older full-capacity entry was evicted"
    );
    assert!(editor.redo());
    assert!(editor.source().ends_with('y'));

    // Exact-capacity edits are still undoable when earlier entries are evicted.
    editor.select_all().unwrap();
    assert_eq!(
        editor.delete_source(false),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert!(editor.undo());
    editor.select_all().unwrap();
    assert_eq!(editor.delete_source(false), Ok(true));
    assert_eq!(editor.source(), "");
    assert!(editor.undo());
    assert_eq!(editor.source().len(), HISTORY_BYTES);
}

#[test]
fn adjacent_input_groups_only_the_undo_delta_and_restores_directed_selection() {
    let original = "\u{feff}初\r\n保持";
    let mut editor = Editor::new(original.into());
    let selected = Selection {
        anchor: 6,
        focus: 3,
    };
    editor.set_selection(selected).unwrap();
    let (send, events) = mpsc::channel();
    editor.set_event_observer(Some(Box::new(move |event, _| {
        send.send(event.edit.clone().unwrap()).unwrap();
    })));

    type_at(&mut editor, "a", 0);
    type_at(&mut editor, "中", 20);
    type_at(&mut editor, "👩‍💻", 40);
    let edited = "\u{feff}a中👩‍💻\r\n保持";
    assert_eq!(editor.source(), edited);
    assert_eq!(editor.revision(), 3);
    let edits: Vec<_> = events.try_iter().collect();
    assert_eq!(edits.len(), 3);
    assert!(edits.iter().all(|e| e.kind == EditorEditKind::Replace));
    assert!(editor.undo());
    assert_eq!(editor.source(), original);
    assert_eq!(editor.selection(), selected);
    assert!(!editor.can_undo());
    assert!(!editor.is_dirty());
    let delta = events.try_recv().unwrap();
    assert_eq!(delta.kind, EditorEditKind::Undo);
    assert_eq!(&edited[delta.before_range], "a中👩‍💻");
    assert_eq!(&original[delta.after_range], "初");
    assert!(editor.redo());
    assert_eq!(editor.source(), edited);
    assert_eq!(editor.selection(), Selection::caret(3 + "a中👩‍💻".len()));
}

#[test]
fn paste_ime_cursor_and_pause_separate_keyboard_groups() {
    let mut editor = Editor::new(String::new());
    type_at(&mut editor, "a", 0);
    type_at(&mut editor, "b", 30);
    // The host sends committed IME input through the atomic insertion API.
    editor.insert_source("中").unwrap();
    type_at(&mut editor, "x", 60);
    editor.paste_text(ClipboardSurface::Source, "贴").unwrap();
    type_at(&mut editor, "y", 80);
    editor.set_selection(editor.selection()).unwrap();
    type_at(&mut editor, "z", 90);
    type_at(&mut editor, "q", 591);
    for expected in [
        "ab中x贴yz",
        "ab中x贴y",
        "ab中x贴",
        "ab中x",
        "ab中",
        "ab",
        "",
    ] {
        assert!(editor.undo());
        assert_eq!(editor.source(), expected);
    }
}

#[test]
fn saves_lock_changes_and_explicit_focus_boundary_end_groups() {
    let mut editor = Editor::new(String::new());
    type_at(&mut editor, "a", 0);
    editor.mark_saved();
    type_at(&mut editor, "b", 20);
    editor.set_read_only(true);
    assert!(!editor.can_undo());
    editor.set_read_only(false);
    type_at(&mut editor, "c", 30);
    editor.end_typing_group();
    type_at(&mut editor, "d", 40);
    for expected in ["abc", "ab", "a"] {
        assert!(editor.undo());
        assert_eq!(editor.source(), expected);
    }
    assert!(!editor.is_dirty());
    assert!(editor.undo());
    assert_eq!(editor.source(), "");
    assert!(editor.is_dirty());
}
