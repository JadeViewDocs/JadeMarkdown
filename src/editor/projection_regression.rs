use super::*;

fn project(editor: &Editor) -> VisualDocument {
    VisualDocument::new(editor, ParseOptions::default())
}

fn caret(editor: &mut Editor, at: usize) {
    editor.set_selection(Selection::caret(at)).unwrap();
}

#[test]
fn escaped_punctuation_is_removed_as_a_whole_from_both_directions() {
    for (typed, raw, after, glyph) in [
        ("*a", "\\*a", "a", 0),
        ("[中😀", "\\[中😀", "中😀", 0),
        ("1. A", "1\\. A", "1 A", 1),
        ("\\*x", "\\\\\\*x", "\\\\x", 1),
    ] {
        for forward in [false, true] {
            let mut editor = Editor::new(String::new());
            assert_eq!(project(&editor).insert(&mut editor, typed), Ok(true));
            assert_eq!(editor.source(), raw, "{typed}");
            let projection = project(&editor);
            let position = VisualPosition {
                block: 0,
                utf16: glyph + usize::from(!forward),
            };
            let at = projection
                .editable_source_hit(position, forward)
                .expect("editable escape edge");
            caret(&mut editor, at);
            assert_eq!(projection.delete(&mut editor, forward), Ok(true), "{typed}");
            assert_eq!(editor.source(), after, "{typed}");
            assert!(editor.undo());
            assert_eq!(editor.source(), raw);

            editor
                .set_selection(Selection {
                    anchor: 0,
                    focus: raw.len(),
                })
                .unwrap();
            assert_eq!(project(&editor).delete(&mut editor, false), Ok(true));
            assert_eq!(editor.source(), "");
        }
    }
}

#[test]
fn trailing_spaces_keep_a_reversible_caret_without_changing_rendered_text() {
    let mut editor = Editor::new("中😀".into());
    let end = editor.source().len();
    caret(&mut editor, end);
    assert_eq!(project(&editor).insert(&mut editor, "  "), Ok(true));
    let p = project(&editor);
    let post = editor.source().len();
    assert_eq!(
        p.position_at(post),
        Some(VisualPosition { block: 0, utf16: 3 })
    );
    assert!(p.accepts_text(&editor));
    assert_eq!(p.delete(&mut editor, false), Ok(true));
    assert_eq!(editor.source(), "中😀 ");
    assert_eq!(project(&editor).delete(&mut editor, false), Ok(true));
    assert_eq!(editor.source(), "中😀");
}

#[test]
fn read_only_eof_needs_an_actual_blank_line_before_typing() {
    for content in [
        "![alt](img.png)",
        "| A | B |\n|---|---|\n| 甲 | 乙 |",
        "```\ncode\n```",
    ] {
        for suffix in ["", "\r\n", "\r\n "] {
            let original = format!("{content}{suffix}");
            let mut editor = Editor::new(original.clone());
            caret(&mut editor, original.len());
            let p = project(&editor);
            assert!(!p.accepts_text(&editor), "{original:?}");
            assert_eq!(p.trailing_blank_slot(&editor, original.len()), None);
            assert_eq!(p.insert(&mut editor, "X"), Err(EditError::Unsupported));
            assert_eq!(
                p.apply_visual_input(&mut editor, VisualInput::Enter),
                Err(EditError::Unsupported)
            );
            assert_eq!(editor.source(), original);
            assert!(!editor.can_undo());
        }
        let original = format!("{content}\r\n \r\n");
        let mut editor = Editor::new(original.clone());
        caret(&mut editor, original.len());
        let p = project(&editor);
        assert!(p.accepts_text(&editor));
        assert!(p.trailing_blank_slot(&editor, original.len()).is_some());
        assert_eq!(p.insert(&mut editor, "新段落"), Ok(true));
        assert_eq!(editor.source(), format!("{original}新段落"));
    }

    for original in [
        "```\ncode\n\n",
        "```\r\ncode\r\n\r\n  ",
        "<script>\ncode\n\n",
        "Earlier text\n\n<script>\ncode\n\n",
    ] {
        let mut editor = Editor::new(original.into());
        caret(&mut editor, original.len());
        let p = project(&editor);
        assert!(!p.accepts_text(&editor), "{original:?}");
        assert_eq!(p.insert(&mut editor, "X"), Err(EditError::Unsupported));
        assert_eq!(editor.source(), original);
    }
}

#[test]
fn enter_before_an_existing_hard_break_does_not_strand_its_marker() {
    for raw in ["a  \nb", "a\\\r\nb"] {
        let mut editor = Editor::new(raw.into());
        caret(&mut editor, 1);
        assert_eq!(
            project(&editor).apply_visual_input(&mut editor, VisualInput::Enter),
            Err(EditError::Unsupported)
        );
        assert_eq!(
            project(&editor).apply_visual_input(&mut editor, VisualInput::SoftBreak),
            Err(EditError::Unsupported)
        );
        assert_eq!(editor.source(), raw);
        assert_eq!(editor.selection(), Selection::caret(1));
        assert!(!editor.can_undo());
    }
}

#[test]
fn bom_does_not_change_literal_first_line_syntax() {
    for (typed, escaped) in [
        ("# 标题", "\\# 标题"),
        ("- 项", "\\- 项"),
        ("1. 项", "1\\. 项"),
    ] {
        for bom in ["", "\u{feff}"] {
            let mut editor = Editor::new(bom.into());
            assert_eq!(project(&editor).insert(&mut editor, typed), Ok(true));
            assert_eq!(editor.source(), format!("{bom}{escaped}"));
            let p = project(&editor);
            assert!(p.reader().outline().next().is_none());
            assert_eq!(
                p.apply_visual_input(&mut editor, VisualInput::Enter),
                Ok(true)
            );
            assert_eq!(editor.source(), format!("{bom}{escaped}\n\n"));
        }
    }
}

#[test]
fn terminal_appearance_uses_outer_caret_not_hidden_format_delimiters() {
    let original = "前**粗体**";
    let mut editor = Editor::new(original.into());
    let p = project(&editor);
    let display_end = VisualPosition { block: 0, utf16: 3 };
    assert_eq!(
        p.editable_source_hit(display_end, false),
        Some(original.len())
    );
    assert_eq!(p.document_edge(true), Some(original.len()));
    assert_eq!(p.source_at(display_end, true), Some(original.len()));
    assert_eq!(p.position_at(original.len()), Some(display_end));
    caret(&mut editor, original.len());
    assert_eq!(p.insert(&mut editor, "x"), Ok(true));
    assert_eq!(editor.source(), format!("{original}x"));
    assert!(editor.undo());
    let p = project(&editor);
    caret(&mut editor, original.len());
    assert_eq!(
        p.apply_visual_input(&mut editor, VisualInput::Enter),
        Ok(true)
    );
    assert_eq!(editor.source(), format!("{original}\n\n"));
}

#[test]
fn terminal_break_and_space_do_not_enter_the_closing_delimiter() {
    for (inserted, expected) in [(" ", "**bold** "), ("\n", "**bold**\n\n")] {
        let mut editor = Editor::new("**bold**".into());
        caret(&mut editor, 6);
        assert_eq!(project(&editor).insert(&mut editor, inserted), Ok(true));
        assert_eq!(editor.source(), expected);
        assert_eq!(editor.selection(), Selection::caret(expected.len()));
        assert!(editor.undo());
        assert_eq!(editor.source(), "**bold**");
        assert_eq!(editor.selection(), Selection::caret(6));
    }
}

#[test]
fn reject_outer_insert_if_markdown_would_unstyle_the_preceding_text() {
    let mut editor = Editor::new("__bold__".into());
    caret(&mut editor, 8);
    let p = project(&editor);
    assert_eq!(p.insert(&mut editor, "x"), Err(EditError::Unsupported));
    assert_eq!(editor.source(), "__bold__");
    assert!(!editor.can_undo());
    assert_eq!(p.insert(&mut editor, " x"), Ok(true));
    assert_eq!(editor.source(), "__bold__ x");
}

#[test]
fn explicit_select_all_replaces_or_deletes_complex_document_in_one_undo() {
    use crate::editor::ClipboardSurface;
    let raw = "\u{feff}# Title\r\n\r\n| a | b |\r\n|---|---|\r\n| c | d |\r\n\r\n```\r\ncode\r\n```\r\n\r\n![alt](image.png)";
    let mut editor = Editor::new(raw.into());
    let p = project(&editor);
    editor.select_all().unwrap();
    let all = editor.selection();
    assert_eq!(
        p.apply_visual_input(&mut editor, VisualInput::Backspace),
        Ok(true)
    );
    assert_eq!(editor.source(), "\u{feff}");
    assert_eq!(editor.selection(), Selection::caret(3));
    assert!(editor.undo());
    assert_eq!(editor.source(), raw);
    assert_eq!(editor.selection(), all);
    assert!(!editor.can_undo());

    let p = project(&editor);
    assert!(p.accepts_text(&editor));
    assert_eq!(
        editor.paste_text(ClipboardSurface::Visual(&p), "# literal\n中😀"),
        Ok(true)
    );
    assert_eq!(editor.source(), "\u{feff}\\# literal\r\n\r\n中😀");
    assert!(editor.undo());
    assert_eq!(editor.source(), raw);
    let p = project(&editor);
    editor
        .set_selection(Selection {
            anchor: raw.len(),
            focus: 3,
        })
        .unwrap();
    assert_eq!(p.delete(&mut editor, true), Ok(true));
    assert_eq!(editor.source(), "\u{feff}");
}

#[test]
fn whole_document_exception_cannot_delete_a_protected_partial_or_bypass_limits() {
    let raw = "prefix\n\n![alt](img.png)";
    let mut editor = Editor::new(raw.into());
    let p = project(&editor);
    editor
        .set_selection(Selection {
            anchor: 1,
            focus: raw.len(),
        })
        .unwrap();
    assert_eq!(p.delete(&mut editor, false), Err(EditError::Unsupported));
    assert_eq!(p.insert(&mut editor, "X"), Err(EditError::Unsupported));
    assert_eq!(editor.source(), raw);
    editor.select_all().unwrap();
    editor.set_read_only(true);
    assert_eq!(p.delete(&mut editor, false), Err(EditError::ReadOnly));
    assert_eq!(p.insert(&mut editor, "X"), Err(EditError::ReadOnly));
    assert_eq!(editor.source(), raw);

    let mut oversized = Editor::new(format!("\u{feff}```\n{}\n```", "x".repeat(4 * 1024 * 1024)));
    let p = project(&oversized);
    oversized.select_all().unwrap();
    let prior = oversized.state();
    assert_eq!(
        p.delete(&mut oversized, false),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert_eq!(
        p.insert(&mut oversized, "X"),
        Err(EditError::HistoryBudgetExceeded)
    );
    assert_eq!(oversized.state(), prior);
}

#[test]
fn bold_toggle_at_caret_keeps_both_old_sides_bold_and_types_plain() {
    use crate::editor::{FormatSurface, MarkdownCommand};
    let original = "前 **中文粗体** 后";
    let mut editor = Editor::new(original.into());
    let at = original.find('粗').unwrap();
    caret(&mut editor, at);
    let p = project(&editor);
    assert!(editor.can_format(FormatSurface::Visual(&p), MarkdownCommand::Bold));
    let prior = editor.state();
    assert_eq!(
        editor.format(FormatSurface::Visual(&p), MarkdownCommand::Bold),
        Ok(false)
    );
    assert_eq!(editor.state(), prior);
    assert_eq!(p.insert(&mut editor, "X"), Ok(true));
    let expected = "前 **中文**X**粗体** 后";
    assert_eq!(editor.source(), expected);
    assert_eq!(
        editor.selection(),
        Selection::caret(expected.find('X').unwrap() + 1)
    );
    let p = project(&editor);
    assert_eq!(p.insert(&mut editor, "2"), Ok(true));
    assert_eq!(editor.source(), "前 **中文**X2**粗体** 后");
    assert!(editor.undo());
    assert_eq!(editor.source(), expected);
    assert!(editor.undo());
    assert_eq!(editor.source(), original);
    assert_eq!(editor.selection(), Selection::caret(at));
}

#[test]
fn bold_override_does_not_reinterpret_an_ambiguous_split_or_nested_mark() {
    use crate::editor::{FormatSurface, MarkdownCommand};
    let original = "__abCD__";
    let mut editor = Editor::new(original.into());
    caret(&mut editor, 4);
    let p = project(&editor);
    assert_eq!(
        editor.format(FormatSurface::Visual(&p), MarkdownCommand::Bold),
        Ok(false)
    );
    let before = editor.state();
    assert_eq!(p.insert(&mut editor, "x"), Err(EditError::Unsupported));
    assert_eq!(editor.state(), before);
    assert_eq!(editor.source(), original);
    assert_eq!(p.insert(&mut editor, " x "), Ok(true));
    assert_eq!(editor.source(), "__ab__ x __CD__");

    let mut nested = Editor::new("***mixed***".into());
    caret(&mut nested, 5);
    let p = project(&nested);
    assert_eq!(
        nested.format(FormatSurface::Visual(&p), MarkdownCommand::Bold),
        Err(EditError::Unsupported)
    );
    assert_eq!(nested.source(), "***mixed***");
    assert!(!nested.can_undo());
}

#[test]
fn cancelling_pending_bold_override_does_not_edit_or_unstyle() {
    let mut editor = Editor::new("**bold**".into());
    caret(&mut editor, 4);
    let p = project(&editor);
    assert_eq!(p.toggle(&mut editor, Format::Bold), Ok(false));
    assert_eq!(p.toggle(&mut editor, Format::Bold), Ok(false));
    assert_eq!(editor.source(), "**bold**");
    assert!(!editor.can_undo());
    assert_eq!(p.insert(&mut editor, "X"), Ok(true));
    assert_eq!(editor.source(), "**boXld**");
}

#[test]
fn deleting_the_plain_gap_between_two_bold_halves_does_not_show_delimiters() {
    let mut editor = Editor::new("**ab**X**CD**".into());
    caret(&mut editor, 7);
    let result = project(&editor).delete(&mut editor, false);
    assert_eq!(result, Ok(true));
    assert_eq!(editor.source(), "**abCD**");
    assert!(editor.undo());
    assert_eq!(editor.source(), "**ab**X**CD**");
}
