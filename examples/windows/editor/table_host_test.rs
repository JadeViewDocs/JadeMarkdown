//! Windows table cells use actual committed Skia hit/selection geometry.
use super::*;
use jade_markdown::{
    search::{SearchHit, SearchRegion},
    AccessibilityRole,
};
use winit::keyboard::{Key, ModifiersState, NamedKey};

const DOCUMENT: &str = "\u{feff}Before table.\r\n\r\n| Name | Value | Status |\r\n| :--- | ---: | --- |\r\n| alpha😀 |  beta  | Done |\r\n| Last | [protected](https://example.invalid) |  |\r\n\r\nAfter table.\r\n";

fn pane_point(app: &App, x: f32, y: f32) -> (f32, f32) {
    let v = app.viewport().unwrap();
    (v.area.left + x, v.area.top + y - app.rich_scroll)
}

fn click_cell(app: &mut App, el: &ActiveEventLoop, byte: usize) -> Rect {
    let page = app.page.as_ref().unwrap();
    let at = page
        .projection
        .table_position_at(&app.editor, byte)
        .unwrap();
    let r = page.layout().unwrap().editor_table_cell_bounds(at).unwrap();
    let (x, y) = pane_point(app, r.center_x(), r.center_y());
    click(app, el, x, y);
    r
}

fn key(app: &mut App, key: NamedKey, mods: ModifiersState) {
    app.mods = mods;
    app.key_pressed(Key::Named(key), None);
    app.mods = ModifiersState::empty();
}

fn text(app: &mut App, text: &str) {
    app.key_pressed(Key::Character(text.into()), Some(text));
}

fn undo(app: &mut App) {
    app.mods = ModifiersState::CONTROL;
    app.key_pressed(Key::Character("z".into()), None);
    app.mods = ModifiersState::empty();
}

pub(super) fn exercise(el: &ActiveEventLoop, proxy: EventLoopProxy<Wake>) {
    let mut app = App::new(Editor::new(DOCUMENT.into()), None, proxy);
    app.initialize(el, false).unwrap();
    app.switch(Mode::Visual);
    settle(&mut app);
    app.table_context_regression(DOCUMENT.find("Name").unwrap(), DOCUMENT.find("alpha").unwrap());
    settle(&mut app);

    let alpha = DOCUMENT.find("alpha😀").unwrap();
    let beta = DOCUMENT.find("beta").unwrap();
    let alpha_rect = click_cell(&mut app, el, alpha);
    assert!(app.editable());
    let first = app
        .page
        .as_ref()
        .unwrap()
        .projection
        .table_position_at(&app.editor, app.editor.selection().focus)
        .unwrap();
    assert_eq!(first.region(), 3);
    let caret = app.rich_caret(app.editor.selection().focus).unwrap();
    assert!(caret.top >= alpha_rect.top && caret.bottom <= alpha_rect.bottom);

    key(&mut app, NamedKey::Tab, ModifiersState::empty());
    assert_eq!(app.editor.selection().range(), beta..beta + 4);
    assert_eq!(app.copy_value().as_deref(), Some("beta"));
    let (a, b) = app.rich_selection().unwrap();
    assert_eq!(
        (a.region(), b.region(), a.utf16_offset(), b.utf16_offset()),
        (4, 4, 0, 4)
    );
    let page = app.page.as_ref().unwrap();
    let reader = page.projection.reader();
    let mut id = reader.accessibility_edge(true);
    let mut cell = None;
    while let Some(source) = id {
        if reader.accessibility_read(source).is_some_and(|node| {
            matches!(
                node.role,
                AccessibilityRole::TableCell {
                    row: 1,
                    column: 1,
                    ..
                }
            )
        }) {
            cell = Some(source);
            break;
        }
        id = reader.accessibility_neighbor(source, true);
    }
    let cell = cell.expect("data cell retains its TableCell semantics");
    assert_eq!(reader.accessibility_text_position(cell, 0), Some(a));
    assert_eq!(reader.accessibility_text_position(cell, 4), Some(b));

    text(&mut app, "新👩‍💻");
    assert_eq!(
        app.editor.source(),
        DOCUMENT.replacen("  beta  ", "  新👩‍💻  ", 1)
    );
    undo(&mut app);
    assert_eq!(app.editor.source(), DOCUMENT);
    assert_eq!(app.editor.selection().range(), beta..beta + 4);
    key(&mut app, NamedKey::Tab, ModifiersState::SHIFT);
    assert_eq!(
        app.editor.selection().range(),
        alpha..alpha + "alpha😀".len()
    );
    settle(&mut app);
    assert_eq!(app.copy_value().as_deref(), Some("alpha😀"));
    key(&mut app, NamedKey::End, ModifiersState::empty());
    assert_eq!(
        app.editor.selection(),
        Selection::caret(alpha + "alpha😀".len())
    );
    key(&mut app, NamedKey::Backspace, ModifiersState::empty());
    assert_eq!(
        app.editor.source(),
        DOCUMENT.replacen("alpha😀", "alpha", 1)
    );
    undo(&mut app);
    settle(&mut app);
    assert_eq!(app.editor.source(), DOCUMENT);

    let empty = DOCUMENT.rfind("  |\r\n").unwrap() + 2;
    let empty_rect = click_cell(&mut app, el, empty);
    assert_eq!(app.editor.selection(), Selection::caret(empty));
    let caret = app.rich_caret(empty).unwrap();
    assert!(
        caret.bottom > caret.top
            && caret.top >= empty_rect.top
            && caret.bottom <= empty_rect.bottom
    );
    key(&mut app, NamedKey::Enter, ModifiersState::empty());
    assert_eq!(
        app.editor.source(),
        DOCUMENT,
        "Enter cannot manufacture a table row"
    );
    text(&mut app, "新😀");
    assert_eq!(
        app.editor.source(),
        DOCUMENT.replacen("|  |\r\n", "|  新😀|\r\n", 1)
    );
    undo(&mut app);
    settle(&mut app);
    key(&mut app, NamedKey::Tab, ModifiersState::empty());
    assert_eq!(
        app.editor.selection(),
        Selection::caret(DOCUMENT.find("After table.").unwrap())
    );
    assert_eq!(
        app.editor.source(),
        DOCUMENT,
        "Tab exits rather than adding a row"
    );

    // Positions for a formatted protected cell come from painted glyphs, not raw guesses.
    let page = app.page.as_ref().unwrap();
    let block = page
        .projection
        .table_position_at(&app.editor, alpha)
        .unwrap()
        .block();
    let hit = SearchHit {
        block,
        region: SearchRegion::TableCell { row: 2, column: 1 },
        start: 0,
        end: 9,
    };
    let label = page.layout().unwrap().document_match_rects(hit, 0).unwrap()[0];
    let (x, y) = pane_point(&app, label.center_x(), label.center_y());
    click(&mut app, el, x, y);
    text(&mut app, "不能改");
    assert_eq!(app.editor.source(), DOCUMENT);

    app.set_read_only(true);
    settle(&mut app);
    click_cell(&mut app, el, beta);
    text(&mut app, "不能改");
    assert_eq!(app.editor.source(), DOCUMENT);
    app.set_read_only(false);
    app.switch(Mode::Split);
    settle(&mut app);
    click_cell(&mut app, el, beta);
    assert_eq!(app.active, Target::Rich);
    text(&mut app, "不能改");
    key(&mut app, NamedKey::Tab, ModifiersState::empty());
    assert_eq!(app.editor.source(), DOCUMENT);
}
