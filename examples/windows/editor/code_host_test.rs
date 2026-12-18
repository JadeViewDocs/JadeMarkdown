//! Code and plain inline objects use the native Visual input, not a source overlay.
use super::*;
use winit::keyboard::{Key, ModifiersState, NamedKey};

const DOCUMENT: &str = "\u{feff}Before.\r\n\r\n```rust\r\nlet alpha = \"😀\";\r\n\r\nnext();\r\n```\r\n\r\nInline `codeword` and [linkname](https://example.invalid).\r\n\r\n![OldAlt](jade-missing-object-a.png \"old title\")\r\n";

fn named(app: &mut App, key: NamedKey) {
    app.key_pressed(Key::Named(key), None);
}

fn text(app: &mut App, value: &str) {
    app.key_pressed(Key::Character(value.into()), Some(value));
}

fn undo(app: &mut App) {
    app.mods = ModifiersState::CONTROL;
    app.key_pressed(Key::Character("z".into()), None);
    app.mods = ModifiersState::empty();
}

fn click_document(app: &mut App, el: &ActiveEventLoop, x: f32, y: f32) {
    let v = app.viewport().unwrap();
    click(app, el, v.area.left + x, v.area.top + y - app.rich_scroll);
}

fn click_label(app: &mut App, el: &ActiveEventLoop, label: &str) {
    let layout = app.page.as_ref().unwrap().layout().unwrap();
    let entry = layout.find(label).remove(0);
    let r = layout.match_rects(&entry)[0];
    click_document(app, el, r.center_x(), r.center_y());
}

pub(super) fn exercise(el: &ActiveEventLoop, proxy: EventLoopProxy<Wake>) {
    let mut app = App::new(Editor::new(DOCUMENT.into()), None, proxy.clone());
    app.initialize(el, false).unwrap();
    app.switch(Mode::Visual);
    settle(&mut app);
    app.property_context_regression("linkname");
    settle(&mut app);
    app.property_context_regression("next();");
    settle(&mut app);
    app.property_context_regression("OldAlt");
    settle(&mut app);

    let body_start = DOCUMENT.find("let alpha").unwrap();
    let next = DOCUMENT.find("next();").unwrap();
    click_label(&mut app, el, "next");
    named(&mut app, NamedKey::Home);
    assert_eq!(app.editor.selection(), Selection::caret(next));
    named(&mut app, NamedKey::Tab);
    assert_eq!(
        app.editor.source(),
        DOCUMENT.replacen("next();", "\tnext();", 1)
    );
    undo(&mut app);
    settle(&mut app);
    named(&mut app, NamedKey::Enter);
    assert_eq!(
        app.editor.source(),
        DOCUMENT.replacen("next();", "\r\nnext();", 1)
    );
    undo(&mut app);
    settle(&mut app);

    let blank = DOCUMENT.find("\r\n\r\nnext").unwrap() + 2;
    let first_line = app.rich_caret(body_start).unwrap();
    let blank_line = app.rich_caret(blank).unwrap();
    let next_line = app.rich_caret(next).unwrap();
    assert!(
        first_line.center_y() < blank_line.center_y()
            && blank_line.center_y() < next_line.center_y()
    );
    click_document(&mut app, el, blank_line.left + 1., blank_line.center_y());
    assert_eq!(app.editor.selection(), Selection::caret(blank));
    text(&mut app, "中");
    assert_eq!(
        app.editor.source(),
        DOCUMENT.replacen("\r\n\r\nnext", "\r\n中\r\nnext", 1)
    );
    undo(&mut app);
    settle(&mut app);

    // A code-title click must never place the insertion caret in the body.
    let body = app
        .page
        .as_ref()
        .unwrap()
        .layout()
        .unwrap()
        .editor_code_body_bounds(app.rich_position_at(body_start).unwrap())
        .unwrap();
    click_document(&mut app, el, body.left + 13., body.top - 3.);
    text(&mut app, "不能改标题");
    assert_eq!(app.editor.source(), DOCUMENT);
    app.switch(Mode::Source);
    assert_eq!(
        app.editor.selection(),
        Selection::caret(DOCUMENT.find("```rust").unwrap())
    );
    app.switch(Mode::Visual);
    settle(&mut app);

    for label in ["codeword", "linkname"] {
        click_label(&mut app, el, label);
        let start = DOCUMENT.find(label).unwrap();
        let caret = app.editor.selection().focus;
        assert!(
            (start + 1..start + label.len()).contains(&caret),
            "not inside {label}"
        );
        let mut expected = DOCUMENT.to_owned();
        expected.insert_str(caret, "新");
        text(&mut app, "新");
        assert_eq!(
            app.editor.source(),
            expected,
            "only the object body/label changes"
        );
        undo(&mut app);
        settle(&mut app);
        assert_eq!(app.editor.source(), DOCUMENT);
    }

    app.switch(Mode::Split);
    settle(&mut app);
    click_label(&mut app, el, "next");
    assert_eq!(app.active, Target::Rich);
    text(&mut app, "只读");
    assert_eq!(app.editor.source(), DOCUMENT);
    drop(app);

    let source = "Before.\r\n\r\n<table>\r\n<tr><th>Head</th></tr>\r\n<tr><td>CellBefore</td></tr>\r\n</table>\r\n\r\nAfter.";
    let mut app = App::new(Editor::new(source.into()), None, proxy);
    app.initialize(el, false).unwrap();
    app.switch(Mode::Visual);
    settle(&mut app);
    app.property_context_regression("CellBefore");
}
