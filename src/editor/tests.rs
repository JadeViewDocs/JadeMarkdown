use super::*;

#[test]
fn source_edit_preserves_mixed_endings_bom_and_marks_saved_when_undone() {
    let original = "\u{feff}中😀\r\na\nsecond\rlast  ";
    let mut editor = Editor::new(original.into());
    let old = normalized_source(original).into_owned();
    let new = old.replacen('a', "a测试\nb", 1);
    assert!(editor
        .apply_source_view(0, &old, &new, Selection::caret(new.len()))
        .unwrap());
    assert_eq!(
        editor.source(),
        "\u{feff}中😀\r\na测试\r\nb\nsecond\rlast  "
    );
    assert!(editor.is_dirty());
    assert!(editor.undo());
    assert_eq!(editor.source(), original);
    assert!(!editor.is_dirty());
    assert!(editor.redo());
    assert_eq!(
        editor.apply_source_view(0, &old, &new, Selection::caret(new.len())),
        Err(EditError::Stale)
    );
}

#[test]
fn refuses_half_a_surrogate_and_crlf() {
    assert_eq!(utf16_to_byte("中😀a", 2), None);
    assert_eq!(utf16_to_byte("中😀a", 3), Some(7));
    assert_eq!(adjacent_grapheme("A👩‍💻\r\nB", 1, true), Some("A👩‍💻".len()));
    assert_eq!(
        adjacent_grapheme("A👩‍💻\r\nB", "A👩‍💻".len(), true),
        Some("A👩‍💻\r\n".len())
    );
    let mut e = Editor::new("x\r\ny".into());
    assert_eq!(
        e.replace(0, 2..3, "", Selection::caret(2)),
        Err(EditError::InvalidBoundary)
    );
    assert_eq!(e.source(), "x\r\ny");
}

#[test]
fn same_visible_text_uses_separate_source_blocks_and_preserves_inline_marks() {
    let mut e = Editor::new("# 重复\n\n重复 **重复😀** 与 *斜体*。\n\n重复\n".into());
    let v = VisualDocument::new(&e, crate::ParseOptions::default());
    assert_eq!(
        v.source_at(VisualPosition { block: 0, utf16: 0 }, true),
        Some(2)
    );
    let p = v
        .source_at(VisualPosition { block: 1, utf16: 4 }, false)
        .unwrap();
    assert_eq!(&e.source()[p..p + "复".len()], "复");
    e.set_selection(Selection::caret(p)).unwrap();
    assert!(v.insert(&mut e, "、").unwrap());
    assert!(e.source().contains("**重、复😀**"));
    assert_eq!(v.insert(&mut e, "旧"), Err(EditError::Stale));
    let v = VisualDocument::new(&e, crate::ParseOptions::default());
    let a = e.source().find("斜体").unwrap();
    e.set_selection(Selection {
        anchor: a + "斜体".len(),
        focus: a,
    })
    .unwrap();
    assert!(v.toggle(&mut e, Format::Italic).unwrap());
    assert!(e.source().contains(" 与 斜体。"));
    assert!(e.selection().anchor > e.selection().focus);
    assert!(e.undo());
    assert!(e.source().contains("*斜体*"));
}

#[test]
fn literal_click_edit_does_not_expose_markdown_and_escape_remains_addressable() {
    let mut e = Editor::new("原文\n".into());
    e.set_selection(Selection::caret("原文".len())).unwrap();
    let v = VisualDocument::new(&e, crate::ParseOptions::default());
    assert!(v.insert(&mut e, "*😀").unwrap());
    assert_eq!(e.source(), "原文\\*😀\n");
    let v = VisualDocument::new(&e, crate::ParseOptions::default());
    assert!(v.editable(0));
    assert!(v.delete(&mut e, false).unwrap());
    let v = VisualDocument::new(&e, crate::ParseOptions::default());
    assert!(v.delete(&mut e, false).unwrap());
    assert_eq!(e.source(), "原文\n");
}

#[test]
fn complex_block_is_readable_and_locatable_but_not_silently_edited() {
    let mut e = Editor::new("开头\n\n| A | B |\n|---|---|\n| 甲 | 乙 |\n\n[引用][target]\n\n[target]: https://example.com\n\n结尾\n".into());
    let v = VisualDocument::new(&e, crate::ParseOptions::default());
    let table = v.source_range(1).unwrap();
    assert!(e.source()[table.clone()].starts_with("| A"));
    assert!(!v.editable(1));
    let at = e.source().find("引用").unwrap();
    e.set_selection(Selection::caret(at)).unwrap();
    assert_eq!(v.insert(&mut e, "不能写"), Err(EditError::Unsupported));
    assert!(v.editable(v.block_at_source(e.source().find("结尾").unwrap()).unwrap()));
}

#[test]
fn snapshot_cannot_mutate_another_document_at_same_revision() {
    let editor = Editor::new("first".into());
    let current = VisualDocument::new(&editor, Default::default());
    let mut other = Editor::new("another".into());
    assert_eq!(current.insert(&mut other, "oops"), Err(EditError::Stale));
    assert_eq!(other.source(), "another");
}

#[test]
fn formatted_empty_span_and_simple_paragraph_merge_are_reversible() {
    let mut e = Editor::new("first\n\nsecond **中**\n\nthird".into());
    let at = e.source().find('中').unwrap();
    e.set_selection(Selection {
        anchor: at,
        focus: at + '中'.len_utf8(),
    })
    .unwrap();
    let frame = VisualDocument::new(&e, Default::default());
    assert!(frame.delete(&mut e, false).unwrap());
    assert_eq!(e.source(), "first\n\nsecond \n\nthird");
    let at = e.source().find("third").unwrap();
    e.set_selection(Selection::caret(at)).unwrap();
    let frame = VisualDocument::new(&e, Default::default());
    assert!(frame.delete(&mut e, false).unwrap());
    assert_eq!(e.source(), "first\n\nsecondthird");
    assert!(e.undo());
    assert_eq!(e.source(), "first\n\nsecond \n\nthird");
    assert!(e.undo());
    assert_eq!(e.source(), "first\n\nsecond **中**\n\nthird");
}

#[test]
fn enter_creates_an_editable_trailing_paragraph_and_never_saves_preedit_text() {
    let mut e = Editor::new("# Heading".into());
    e.set_selection(Selection::caret(e.source().len())).unwrap();
    let frame = VisualDocument::new(&e, Default::default());
    assert!(frame.insert(&mut e, "\n").unwrap());
    let fresh = VisualDocument::new(&e, Default::default());
    assert!(fresh.accepts_text(&e));
    assert!(fresh.insert(&mut e, "下一段").unwrap());
    assert_eq!(e.source(), "# Heading\n\n下一段");
}

#[test]
fn source_projection_keeps_literal_syntax_tabs_whitespace_and_each_blank_line() {
    let text = "\u{feff}\t# **raw**  \r\n\r\n  <b>😀</b>\t \n\n\n";
    let mut e = Editor::new(text.into());
    let source = SourceDocument::new(&e);
    let lines = ["\t# **raw**  ", "", "  <b>😀</b>\t ", "", "", ""];
    for (i, line) in lines.into_iter().enumerate() {
        let bytes = source.line_range(i).unwrap();
        assert_eq!(&e.source()[bytes.clone()], line);
        assert_eq!(
            source.position_at(bytes.start).unwrap(),
            VisualPosition { block: i, utf16: 0 }
        );
        let p = source.position_at(bytes.end).unwrap();
        assert_eq!(p.utf16, line.encode_utf16().count());
        assert_eq!(source.source_at(p, false), Some(bytes.end));
    }
    assert!(source.line_range(lines.len()).is_none());
    let section = e.source().find("\r\n").unwrap();
    assert!(source.position_at(section + 1).is_none());
    e.set_selection(Selection::caret(section)).unwrap();
    assert!(e.delete_source(true).unwrap());
    assert_eq!(e.source(), text.replacen("\r\n", "", 1));
    assert!(e.undo());
    assert_eq!(e.source(), text);
    assert!(e.insert_source("\n\t").unwrap());
    assert!(e.source().contains("  \r\n\t\r\n"));
}

#[test]
fn source_and_visual_delete_entire_emoji_sequences_then_restore_them() {
    for cluster in [
        "😀",
        "❤️",
        "👩🏽‍💻",
        "🇨🇳",
        "#️⃣",
        "\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
        "e\u{301}",
    ] {
        for forward in [false, true] {
            let text = format!("A{cluster}Z");
            let mut e = Editor::new(text.clone());
            let at = if forward { 1 } else { 1 + cluster.len() };
            e.set_selection(Selection::caret(at)).unwrap();
            assert!(e.delete_source(forward).unwrap());
            assert_eq!(e.source(), "AZ", "{cluster:?}");
            assert!(e.undo());
            assert_eq!(e.source(), text);
            let visual = VisualDocument::new(&e, Default::default());
            assert!(visual.delete(&mut e, forward).unwrap(), "{cluster:?}");
            assert_eq!(e.source(), "AZ", "{cluster:?}");
            assert!(e.undo());
            assert_eq!(e.source(), text);
        }
    }
    let e = Editor::new("A😀🇨🇳Z".into());
    let source = SourceDocument::new(&e);
    let visual = VisualDocument::new(&e, Default::default());
    let half = VisualPosition { block: 0, utf16: 2 };
    for (trailing, expected) in [(false, 1), (true, "A😀".len())] {
        assert_eq!(source.source_at(half, trailing), Some(expected));
        assert_eq!(visual.source_at(half, trailing), Some(expected));
    }
    let internal = "A😀🇨".len();
    assert_eq!(visual.position_at(internal), None);
    assert_eq!(visual.nearest_position(internal).unwrap().utf16, 3);
}
