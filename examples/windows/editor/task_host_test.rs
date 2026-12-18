//! Hidden HWND tests go through the same pointer events as the demo window.
use super::*;

fn checkbox_point(root: &App) -> (f32, f32) {
    let v = root.viewport().unwrap();
    let layout = root.page.as_ref().unwrap().layout().unwrap();
    let scroll = root.rich_scroll;
    for y in 0..240 {
        for x in 0..120 {
            let at = [x as f32 + 0.5, y as f32 + 0.5 + scroll];
            if layout.task_checkbox_at(at).is_some() {
                return (v.area.left + at[0], v.area.top + at[1] - scroll);
            }
        }
    }
    panic!("no painted checkbox");
}

pub(super) fn pointer(root: &mut App, el: &ActiveEventLoop) {
    let original = "\u{feff}- [ ] Click target  \r\n- [x] Another task \r\n";
    let old_mode = root.mode;
    let old_active = root.active;
    let old_editor = std::mem::replace(&mut root.editor, Editor::new(original.into()));
    root.switch(Mode::Visual);
    root.rich_scroll = 0.;
    root.changed();
    let selection = Selection::caret(original.find("Another").unwrap());
    root.editor.set_selection(selection).unwrap();
    settle(root);

    let (x, y) = checkbox_point(root);
    point(root, el, x + 35., y);
    mouse(root, el, ElementState::Pressed);
    mouse(root, el, ElementState::Released);
    assert_eq!(root.editor.source(), original, "label is not a toggle");

    root.editor.set_selection(selection).unwrap();
    settle(root);
    let (x, y) = checkbox_point(root);
    point(root, el, x, y);
    mouse(root, el, ElementState::Pressed);
    assert_eq!(root.editor.source(), original, "toggle on release only");
    mouse(root, el, ElementState::Released);
    assert_eq!(root.editor.source(), original.replacen("[ ]", "[x]", 1));
    assert_eq!(root.editor.selection(), selection);
    root.history(false);
    assert_eq!(root.editor.source(), original);
    assert!(!root.editor.can_undo());

    root.set_read_only(true);
    settle(root);
    let (x, y) = checkbox_point(root);
    point(root, el, x, y);
    mouse(root, el, ElementState::Pressed);
    mouse(root, el, ElementState::Released);
    assert_eq!(root.editor.source(), original);
    root.set_read_only(false);
    root.switch(Mode::Split);
    settle(root);
    let (x, y) = checkbox_point(root);
    point(root, el, x, y);
    mouse(root, el, ElementState::Pressed);
    mouse(root, el, ElementState::Released);
    assert_eq!(root.editor.source(), original);

    root.switch(old_mode);
    root.set_active(old_active);
    root.editor = old_editor;
    root.rich_scroll = 0.;
    root.source_scroll = 0.;
    root.changed();
}
