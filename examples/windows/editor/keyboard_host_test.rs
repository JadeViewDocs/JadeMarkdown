//! Daily keyboard and mouse paths on the same hidden native editor HWND.
use super::*;
use winit::keyboard::{Key, ModifiersState, NamedKey};

fn key(root: &mut App, key: NamedKey, mods: ModifiersState) {
    root.mods = mods;
    root.key_pressed(Key::Named(key), None);
    root.mods = ModifiersState::empty();
}

pub(super) fn native_keys(root: &mut App, el: &ActiveEventLoop) {
    let original = std::mem::replace(&mut root.editor, Editor::new(String::new()));
    let (mode, active) = (root.mode, root.active);

    let raw = "# 很大的标题 Heading\n\nnext paragraph";
    install_visual_fixture(root, raw);
    let at = raw.find("Heading").unwrap();
    root.editor.set_selection(Selection::caret(at)).unwrap();
    settle(root);
    key(root, NamedKey::ArrowDown, ModifiersState::empty());
    let next = root.editor.selection().focus;
    assert!(
        next >= raw.find("next").unwrap(),
        "Down must move off the actual heading row"
    );
    assert_eq!(root.editor.source(), raw);
    settle(root);
    key(root, NamedKey::ArrowUp, ModifiersState::empty());
    assert!(root.editor.selection().focus < raw.find("next").unwrap());

    let raw = "Alpha beta gamma\r\n\r\nParagraph";
    install_visual_fixture(root, raw);
    root.editor
        .set_selection(Selection::caret("Alpha beta".len()))
        .unwrap();
    key(root, NamedKey::Backspace, ModifiersState::CONTROL);
    assert_eq!(root.editor.source(), "Alpha  gamma\r\n\r\nParagraph");
    root.history(false);
    assert_eq!(root.editor.source(), raw);
    assert!(!root.editor.can_undo());
    root.editor
        .set_selection(Selection::caret("Alpha ".len()))
        .unwrap();
    key(root, NamedKey::Delete, ModifiersState::CONTROL);
    assert_eq!(root.editor.source(), "Alpha  gamma\r\n\r\nParagraph");

    let raw = "Alpha beta 👩🏽‍💻 text.";
    install_visual_fixture(root, raw);
    let at = raw.find("beta").unwrap();
    let rect = glyph(root, Target::Rich, at + 1..at + 2);
    click(root, el, rect.center_x(), rect.center_y());
    assert!(root.editor.selection().range().is_empty());
    click(root, el, rect.center_x(), rect.center_y());
    assert_eq!(root.editor.selection().range(), at..at + "beta".len());
    click(root, el, rect.center_x(), rect.center_y());
    assert_eq!(root.editor.selection().range(), 0..raw.len());
    assert_eq!(root.editor.source(), raw);

    let raw = "~~~rust\r\nlet top = 1;\r\nlet target = 9;\r\nlet bottom = 2;\r\n~~~";
    install_visual_fixture(root, raw);
    let at = raw.find("target").unwrap();
    let layout = root.page.as_ref().unwrap().layout().unwrap();
    let hit = root.rich_position_at(at + 2).unwrap();
    let p = layout.selection_caret_line(hit, false).unwrap();
    let v = root.viewport().unwrap();
    let x = v.area.left + p.left + 1.;
    let y = v.area.top + p.center_y() - root.rich_scroll;
    for _ in 0..3 {
        click(root, el, x, y);
    }
    assert_eq!(&raw[root.editor.selection().range()], "let target = 9;");
    assert_eq!(root.editor.source(), raw);

    install_visual_fixture(root, "\u{feff}    source\r\n");
    root.switch(Mode::Split);
    root.editor
        .set_selection(Selection::caret("\u{feff}    s".len()))
        .unwrap();
    settle(root);
    key(root, NamedKey::Tab, ModifiersState::SHIFT);
    assert_eq!(root.editor.source(), "\u{feff}source\r\n");
    assert_eq!(
        root.active,
        Target::Source,
        "Shift+Tab must not switch panes"
    );
    key(root, NamedKey::Tab, ModifiersState::CONTROL);
    assert_eq!(root.active, Target::Rich);
    assert_eq!(root.editor.source(), "\u{feff}source\r\n");
    key(root, NamedKey::Tab, ModifiersState::CONTROL);
    assert_eq!(root.active, Target::Source);

    install_visual_fixture(root, "- item");
    root.editor.set_selection(Selection::caret(3)).unwrap();
    key(root, NamedKey::Tab, ModifiersState::SHIFT);
    assert_eq!(root.editor.source(), "item");
    root.history(false);
    assert_eq!(root.editor.source(), "- item");

    root.editor = original;
    root.mode = mode;
    root.active = active;
    root.document_serial += 1;
    root.page = None;
    root.source_page = None;
    root.outline = None;
    root.displayed = None;
    root.reveal = None;
    root.rich_scroll = 0.;
    root.source_scroll = 0.;
    root.click_sequence.clear();
    root.set_toolbar_focus(None);
    settle(root);
}
