//! App keyboard routing on a hidden HWND; no system clipboard or candidate UI.
use super::{App, Editor, EventLoopProxy, Mode, Wake};
use std::time::Duration;
use winit::{
    application::ApplicationHandler,
    event::{Ime, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{Key, ModifiersState, NamedKey},
};

pub(super) fn exercise(el: &ActiveEventLoop, proxy: EventLoopProxy<Wake>) {
    let mut app = App::new(Editor::new(String::new()), None, proxy);
    app.initialize(el, false).unwrap();
    let id = app.window.as_ref().unwrap().id();
    // Synthetic keys have no arrival timestamp; font startup and CI scheduling
    // must not turn a deliberately contiguous sequence into a user pause.
    app.typing_test_time = Some(Duration::ZERO);
    for (mode, shortcut) in [(Mode::Source, "2"), (Mode::Visual, "1"), (Mode::Split, "3")] {
        control(&mut app, shortcut);
        assert_eq!(app.mode, mode);
        for text in ["a", "中", "👩‍💻"] {
            type_key(&mut app, text);
        }
        assert_eq!(app.editor.source(), "a中👩‍💻");
        control(&mut app, "z");
        assert_eq!(app.editor.source(), "");
        assert!(!app.editor.can_undo());
        control(&mut app, "y");
        assert_eq!(app.editor.source(), "a中👩‍💻");
        control(&mut app, "z");
    }

    control(&mut app, "1");
    control(&mut app, "b");
    for text in ["a", "b", "中"] {
        type_key(&mut app, text);
    }
    assert_eq!(app.editor.source(), "**ab中**");
    control(&mut app, "z");
    assert_eq!(
        app.editor.source(),
        "",
        "pending format belongs to the typed run"
    );

    control(&mut app, "2");
    type_key(&mut app, "a");
    app.window_event(el, id, WindowEvent::Focused(false));
    app.window_event(el, id, WindowEvent::Focused(true));
    type_key(&mut app, "b");
    app.window_event(el, id, WindowEvent::Ime(Ime::Enabled));
    app.window_event(
        el,
        id,
        WindowEvent::Ime(Ime::Preedit("zhong".into(), Some((0, 5)))),
    );
    assert_eq!(app.editor.source(), "ab", "preedit is not a history edit");
    app.window_event(el, id, WindowEvent::Ime(Ime::Preedit(String::new(), None)));
    app.window_event(el, id, WindowEvent::Ime(Ime::Commit("中".into())));
    assert_eq!(app.editor.source(), "ab中", "a live composition commits once");
    assert!(app.preedit.is_none(), "the IME can remain enabled after commit");
    type_key(&mut app, "c");
    app.paste_value("贴");
    type_key(&mut app, "d");
    for expected in ["ab中c贴", "ab中c", "ab中", "ab", "a", ""] {
        control(&mut app, "z");
        assert_eq!(app.editor.source(), expected);
    }

    // Windows Pinyin may not send Disabled after candidate selection. Both
    // editable surfaces must still accept immediate Undo and further typing.
    for (shortcut, mode) in [("2", Mode::Source), ("1", Mode::Visual)] {
        control(&mut app, shortcut);
        assert_eq!(app.mode, mode);
        assert!(app.editable());
        app.window_event(el, id, WindowEvent::Ime(Ime::Enabled));
        app.window_event(el, id, WindowEvent::Ime(Ime::Preedit(String::new(), None)));
        app.window_event(el, id, WindowEvent::Ime(Ime::Commit("安保部".into())));
        assert_eq!(app.editor.source(), "安保部", "candidate in {mode:?}");
        assert!(app.preedit.is_none() && !app.preedit.may_place_candidate());
        control(&mut app, "z");
        assert_eq!(app.editor.source(), "");
        type_key(&mut app, "x");
        assert_eq!(app.editor.source(), "x");
        control(&mut app, "z");
    }

    // Exercise the real host route with the opposite timing too: the injected
    // clock must not make the production 500 ms grouping policy untestable.
    type_key(&mut app, "a");
    *app.typing_test_time.as_mut().unwrap() += Duration::from_millis(501);
    type_key(&mut app, "b");
    control(&mut app, "z");
    assert_eq!(app.editor.source(), "a", "a real-length pause starts a new undo group");
    control(&mut app, "z");
    assert_eq!(app.editor.source(), "");

    let bytes = 4 * 1024 * 1024 + 1;
    app.editor = Editor::new("x".repeat(bytes));
    control(&mut app, "a");
    let before = app.editor.state();
    app.key_pressed(Key::Named(NamedKey::Delete), None);
    assert_eq!(app.editor.source().len(), bytes);
    assert_eq!(app.editor.state(), before);
    assert!(app.notice.contains("文档未改动"));
    assert!(!app.cut_with(|_| panic!("rejected cut must not write the clipboard")));
    assert_eq!(app.editor.state(), before);
    app.paste_value("替换");
    assert_eq!(app.editor.source().len(), bytes);
    assert_eq!(app.editor.state(), before);
}

fn type_key(app: &mut App, text: &str) {
    *app.typing_test_time.as_mut().unwrap() += Duration::from_millis(80);
    app.key_pressed(Key::Character(text.into()), Some(text));
}

fn control(app: &mut App, key: &str) {
    app.mods = ModifiersState::CONTROL;
    app.key_pressed(Key::Character(key.into()), None);
    app.mods = ModifiersState::empty();
}
