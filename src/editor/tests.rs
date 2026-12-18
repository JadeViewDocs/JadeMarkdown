use super::*;
use crate::ParseOptions;

#[test]
fn pending_visual_block_format_is_one_lossless_ime_typing_transaction() {
    use MarkdownCommand::*;
    for initial in ["", "\u{feff}原文\r\n\r\n", "- 既有条目\n\n"] {
        for (command, prefix) in [
            (Heading(1), "# "),
            (UnorderedList, "- "),
            (OrderedList, "1. "),
            (Quote, "> "),
        ] {
            let mut editor = Editor::new(initial.into());
            let caret = Selection::caret(initial.len());
            editor.set_selection(caret).unwrap();
            let p = VisualDocument::new(&editor, ParseOptions::default());
            for tool in [command, Bold, Italic] {
                assert!(
                    editor.can_format(FormatSurface::Visual(&p), tool),
                    "{initial:?} {tool:?}"
                );
                assert!(!editor.format(FormatSurface::Visual(&p), tool).unwrap());
                assert!(editor.visual_typing().contains(tool));
            }
            assert_eq!(
                (editor.source(), editor.revision(), editor.selection()),
                (initial, 0, caret)
            );
            assert!(!editor.is_dirty() && !editor.can_undo());

            let text = "中文👩🏽‍💻";
            let written = format!("{initial}{prefix}***{text}***");
            assert!(p.insert(&mut editor, text).unwrap());
            assert_eq!(editor.source(), written);
            assert_eq!(editor.selection(), Selection::caret(written.len() - 3));
            assert!(editor.visual_typing().is_empty());
            let next = VisualDocument::new(&editor, ParseOptions::default());
            let caret_position = next.position_at(editor.selection().focus).unwrap();
            assert!(next.editable(caret_position.block));
            assert!(next.insert(&mut editor, "续").unwrap());
            assert_eq!(editor.source(), format!("{initial}{prefix}***{text}续***"));
            assert!(editor.undo());
            assert_eq!(editor.source(), written);
            assert!(editor.undo());
            assert_eq!((editor.source(), editor.selection()), (initial, caret));
            assert!(!editor.is_dirty());
        }
    }
}

#[test]
fn visual_single_level_lists_quotes_and_caret_marks_do_not_expose_syntax() {
    use MarkdownCommand::*;
    let mut editor = Editor::new("首段正文\n\n末段".into());
    let focus = "首段".len();
    editor.set_selection(Selection::caret(focus)).unwrap();
    let p = VisualDocument::new(&editor, ParseOptions::default());
    assert!(editor.can_format(FormatSurface::Visual(&p), Italic));
    assert!(!editor.format(FormatSurface::Visual(&p), Italic).unwrap());
    assert!(p.insert(&mut editor, "插入😀").unwrap());
    assert_eq!(editor.source(), "首段*插入*😀正文\n\n末段");
    assert!(editor.undo());
    assert_eq!(editor.selection(), Selection::caret(focus));
    let p = VisualDocument::new(&editor, ParseOptions::default());
    assert!(editor.format(FormatSurface::Visual(&p), Quote).unwrap());
    assert_eq!(editor.source(), "> 首段正文\n\n末段");
    let p = VisualDocument::new(&editor, ParseOptions::default());
    assert!(p.position_at(editor.selection().focus).is_some());
    assert!(editor.format(FormatSurface::Visual(&p), Quote).unwrap());
    assert_eq!(editor.source(), "首段正文\n\n末段");

    let mut editor = Editor::new("- 既有条目\r\n".into());
    editor
        .set_selection(Selection::caret(editor.source().len()))
        .unwrap();
    for _ in 0..3 {
        let p = VisualDocument::new(&editor, ParseOptions::default());
        assert!(p.insert(&mut editor, "\n").unwrap());
    }
    let p = VisualDocument::new(&editor, ParseOptions::default());
    assert!(editor.can_format(FormatSurface::Visual(&p), OrderedList));
    assert!(
        !editor
            .format(FormatSurface::Visual(&p), OrderedList)
            .unwrap()
    );
    editor.set_read_only(true);
    assert!(editor.visual_typing().is_empty());
    assert_eq!(p.insert(&mut editor, "锁定"), Err(EditError::ReadOnly));
    editor.set_read_only(false);
    assert!(editor.visual_typing().is_empty());
}

#[test]
fn ambiguous_visual_punctuation_does_not_show_raw_emphasis_markers() {
    let mut editor = Editor::new("beforeafter".into());
    editor
        .set_selection(Selection::caret("before".len()))
        .unwrap();
    let p = VisualDocument::new(&editor, ParseOptions::default());
    assert!(
        !editor
            .format(FormatSurface::Visual(&p), MarkdownCommand::Bold)
            .unwrap()
    );
    assert!(p.insert(&mut editor, ".").unwrap());
    assert_eq!(editor.source(), "before.after");
    assert!(editor.visual_typing().contains(MarkdownCommand::Bold));
    let p = VisualDocument::new(&editor, ParseOptions::default());
    assert!(p.insert(&mut editor, "字").unwrap());
    assert_eq!(editor.source(), "before.**字**after");
}

#[test]
fn source_edit_preserves_mixed_endings_bom_and_marks_saved_when_undone() {
    let original = "\u{feff}中😀\r\na\nsecond\rlast  ";
    let mut editor = Editor::new(original.into());
    let old = normalized_source(original).into_owned();
    let new = old.replacen('a', "a测试\nb", 1);
    assert!(
        editor
            .apply_source_view(0, &old, &new, Selection::caret(new.len()))
            .unwrap()
    );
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

#[test]
fn source_emphasis_is_atomic_across_lines_and_keeps_bom_crlf_whitespace_and_selection_direction() {
    let base = "\u{feff}  甲😀  \r\n\r\n\t乙👩🏽‍💻\rlast\n";
    for (command, marker) in [
        (MarkdownCommand::Bold, "**"),
        (MarkdownCommand::Italic, "*"),
    ] {
        let mut e = Editor::new(base.into());
        let one = e.source().find('甲').unwrap();
        let two = e.source().find("\rlast").unwrap();
        let selection = Selection {
            anchor: two,
            focus: one,
        };
        e.set_selection(selection).unwrap();
        assert!(e.can_format(FormatSurface::Source, command));
        assert!(e.format(FormatSurface::Source, command).unwrap());
        assert_eq!(
            e.source(),
            format!("\u{feff}  {marker}甲😀{marker}  \r\n\r\n\t{marker}乙👩🏽‍💻{marker}\rlast\n")
        );
        let formatted = e.source().to_owned();
        assert!(e.selection().anchor > e.selection().focus);
        assert!(e.format(FormatSurface::Source, command).unwrap());
        assert_eq!(e.source(), base);
        assert!(e.undo());
        assert_eq!(e.source(), formatted);
        assert!(e.undo());
        assert_eq!(e.source(), base);
        assert_eq!(e.selection(), selection);
    }
}

#[test]
fn source_block_commands_preserve_mixed_line_endings_blank_rows_and_last_unselected_line() {
    let raw = "\u{feff}  甲😀  \r\n\r\n乙\n尾巴";
    for (command, expected) in [
        (
            MarkdownCommand::Heading(2),
            "\u{feff}  ## 甲😀  \r\n\r\n## 乙\n尾巴",
        ),
        (
            MarkdownCommand::UnorderedList,
            "\u{feff}  - 甲😀  \r\n\r\n- 乙\n尾巴",
        ),
        (
            MarkdownCommand::OrderedList,
            "\u{feff}  1. 甲😀  \r\n\r\n2. 乙\n尾巴",
        ),
        (
            MarkdownCommand::Quote,
            "\u{feff}  > 甲😀  \r\n\r\n> 乙\n尾巴",
        ),
    ] {
        let mut e = Editor::new(raw.into());
        let selection = Selection {
            anchor: raw.find("尾巴").unwrap(),
            focus: e.editable_start(),
        };
        e.set_selection(selection).unwrap();
        assert!(e.can_format(FormatSurface::Source, command), "{command:?}");
        assert!(e.format(FormatSurface::Source, command).unwrap());
        assert_eq!(e.source(), expected, "{command:?}");
        assert!(e.selection().anchor > e.selection().focus);
        assert!(e.format(FormatSurface::Source, command).unwrap());
        assert_eq!(e.source(), raw, "toggle {command:?}");
        assert!(e.undo());
        assert_eq!(e.source(), expected);
        assert!(e.undo());
        assert_eq!(e.source(), raw);
        assert_eq!(e.selection(), selection);
    }
    let mut e = Editor::new("#    原文".into());
    assert!(
        e.format(FormatSurface::Source, MarkdownCommand::Heading(2))
            .unwrap()
    );
    assert_eq!(e.source(), "##    原文");
    assert!(
        e.format(FormatSurface::Source, MarkdownCommand::Quote)
            .unwrap()
    );
    assert_eq!(e.source(), "> ##    原文");
    let mut blank = Editor::new("一行\r\n".into());
    blank
        .set_selection(Selection::caret(blank.source().len()))
        .unwrap();
    assert!(
        blank
            .format(FormatSurface::Source, MarkdownCommand::Heading(2))
            .unwrap()
    );
    assert_eq!(blank.source(), "一行\r\n## ");
}

#[test]
fn code_and_link_are_literals_with_a_safe_editable_destination() {
    let raw = "\u{feff}a \x60引号\x60 😀\r\n";
    let range = "\u{feff}".len()..raw.find('\r').unwrap();
    let picked = Selection {
        anchor: range.end,
        focus: range.start,
    };
    let mut e = Editor::new(raw.into());
    e.set_selection(picked).unwrap();
    assert!(
        e.format(FormatSurface::Source, MarkdownCommand::InlineCode)
            .unwrap()
    );
    assert_eq!(e.source(), "\u{feff}\x60\x60a \x60引号\x60 😀\x60\x60\r\n");
    assert!(e.undo());
    assert_eq!(e.selection(), picked);
    assert!(
        e.format(FormatSurface::Source, MarkdownCommand::Link)
            .unwrap()
    );
    assert_eq!(e.source(), "\u{feff}[a \x60引号\x60 😀](https://)\r\n");
    assert_eq!(&e.source()[e.selection().range()], "https://");
    e.insert_source("https://example.invalid/page").unwrap();
    assert_eq!(
        e.source(),
        "\u{feff}[a \x60引号\x60 😀](https://example.invalid/page)\r\n"
    );
    assert!(e.undo());
    assert!(e.undo());
    assert_eq!(e.source(), raw);
}

#[test]
fn visual_planner_formats_safe_headings_and_rejects_ambiguous_ranges() {
    let mut e = Editor::new("甲😀 **乙**\n\n| a | b |\n|---|---|\n| c | d |\n".into());
    let p = VisualDocument::new(&e, Default::default());
    assert!(e.can_format(FormatSurface::Visual(&p), MarkdownCommand::Heading(2)));
    assert!(
        e.format(FormatSurface::Visual(&p), MarkdownCommand::Heading(2))
            .unwrap()
    );
    assert!(e.source().starts_with("## 甲😀 **乙**"));
    assert_eq!(
        e.format(FormatSurface::Visual(&p), MarkdownCommand::Heading(2)),
        Err(EditError::Stale)
    );
    let p = VisualDocument::new(&e, Default::default());
    let table = e.source().find("| a").unwrap();
    e.set_selection(Selection::caret(table + 2)).unwrap();
    assert!(!e.can_format(FormatSurface::Visual(&p), MarkdownCommand::Heading(2)));
    let phrase = e.source().find("甲😀").unwrap();
    e.set_selection(Selection {
        anchor: phrase,
        focus: phrase + "甲😀".len(),
    })
    .unwrap();
    assert!(!e.can_format(FormatSurface::Visual(&p), MarkdownCommand::Link));
    assert!(e.can_format(FormatSurface::Visual(&p), MarkdownCommand::Bold));
    let mut complex = Editor::new("## 标题 ###\n".into());
    let p = VisualDocument::new(&complex, Default::default());
    complex
        .set_selection(Selection::caret("## ".len()))
        .unwrap();
    assert!(!complex.can_format(FormatSurface::Visual(&p), MarkdownCommand::Heading(2)));
    let mut grapheme = Editor::new("a👩🏽‍💻b".into());
    grapheme
        .set_selection(Selection {
            anchor: 1,
            focus: "a👩".len(),
        })
        .unwrap();
    assert_eq!(
        grapheme.format(FormatSurface::Source, MarkdownCommand::Bold),
        Err(EditError::InvalidBoundary)
    );
}

#[test]
fn readonly_is_a_core_lock_and_does_not_consume_history_or_positions() {
    let mut editor = Editor::new(String::new());
    editor.insert_source("正文😀").unwrap();
    editor
        .set_selection(Selection {
            anchor: 0,
            focus: editor.source().len(),
        })
        .unwrap();
    let state = editor.state();
    let visual = VisualDocument::new(&editor, Default::default());
    editor.set_read_only(true);
    assert!(editor.is_read_only());
    assert_eq!(
        editor.state(),
        EditorState {
            can_undo: false,
            can_redo: false,
            ..state
        }
    );
    assert_eq!(editor.insert_source("不能写入"), Err(EditError::ReadOnly));
    assert_eq!(editor.delete_source(false), Err(EditError::ReadOnly));
    assert_eq!(
        editor.replace(editor.revision(), 0..0, "x", Selection::caret(1)),
        Err(EditError::ReadOnly)
    );
    assert!(!editor.can_format(FormatSurface::Source, MarkdownCommand::Bold));
    assert_eq!(
        editor.format(FormatSurface::Source, MarkdownCommand::Bold),
        Err(EditError::ReadOnly)
    );
    assert_eq!(visual.insert(&mut editor, "x"), Err(EditError::ReadOnly));
    assert!(!editor.undo() && !editor.redo());
    assert_eq!(editor.source(), "正文😀");
    editor.set_read_only(false);
    assert_eq!(editor.state(), state);
    assert!(editor.undo());
    assert!(editor.source().is_empty());
}
