//! A real hidden Windows HWND, Skia/GDI surface and the app event handler.
//! Input events here do not move the desktop cursor or test an installed IME's candidate UI.
use super::{
    native_uia_test::{self, Probe},
    *,
};
use crate::view::Button;
use jade_markdown::{editor::MarkdownCommand, skia::Rect};
use std::{fs, ops::Range};
#[path = "task_host_test.rs"]
mod task_host_test;
#[path = "keyboard_host_test.rs"]
mod keyboard_host_test;
#[path = "table_host_test.rs"]
mod table_host_test;
#[path = "code_host_test.rs"]
mod code_host_test;
use winit::event::Ime;
use winit::{
    dpi::PhysicalPosition, event::DeviceId, platform::windows::EventLoopBuilderExtWindows,
};

#[test]
fn native_entry_uses_one_renderer_for_source_preview_and_visual() {
    let original = "\u{feff}# 本机验证\r\n\r\n普通😀 **粗体**。\n\n|a|b|\n|-|-|\n|1|2|  \n\n"
        .to_owned()
        + "[测试链接](https://example.com/jade-editor)\n\n```rust\nlet value = 42;\n```\n\n"
        + &"前置内容，用来把同步夹具放到下一屏。\n\n".repeat(28)
        + "## 滚动同步标题\n\n"
        + &"长行在左右不同宽度时独立折行，仍用原始文本定位。".repeat(50)
        + "\n\n| 标题 | 值 |\n|---|---|\n| 首行值 | a |\n| 目标行 | b |\n| 尾行值 | c |\n\n"
        + &"另外一段 Markdown。\n\n".repeat(58)
        + "### 仅源码大纲跳转目标\n\n"
        + &"尾部段落和保持滚动空间。\n\n".repeat(32)
        + "\t缩进和尾空格  \r\n\r\n";
    let el = EventLoop::<Wake>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut test = Test {
        app: App::new(Editor::new(original.clone()), None, el.create_proxy()),
        original,
        finished: false,
        uia: None,
        find_test: None,
    };
    el.run_app(&mut test).unwrap();
    assert!(test.finished);
}

struct Test {
    app: App,
    original: String,
    finished: bool,
    uia: Option<std::thread::JoinHandle<()>>,
    find_test: Option<super::find_panel::tests::FindTest>,
}

fn event(root: &mut App, el: &ActiveEventLoop, event: WindowEvent) {
    let id = root.window.as_ref().unwrap().id();
    root.window_event(el, id, event);
}

fn finish_ime(root: &mut App, el: &ActiveEventLoop, text: &str) {
    event(root, el, WindowEvent::Ime(Ime::Preedit(String::new(), None)));
    event(root, el, WindowEvent::Ime(Ime::Commit(text.into())));
    event(root, el, WindowEvent::Ime(Ime::Disabled));
}

fn commit_ime(root: &mut App, el: &ActiveEventLoop, text: &str) {
    event(root, el, WindowEvent::Ime(Ime::Enabled));
    finish_ime(root, el, text);
}

fn point(root: &mut App, el: &ActiveEventLoop, x: f32, y: f32) {
    let scale = root.viewport().unwrap().scale;
    event(
        root,
        el,
        WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new((x * scale).into(), (y * scale).into()),
        },
    );
}

fn mouse(root: &mut App, el: &ActiveEventLoop, state: ElementState) {
    event(
        root,
        el,
        WindowEvent::MouseInput {
            button: MouseButton::Left,
            state,
            device_id: DeviceId::dummy(),
        },
    );
}

fn click(root: &mut App, el: &ActiveEventLoop, x: f32, y: f32) {
    point(root, el, x, y);
    mouse(root, el, ElementState::Pressed);
    mouse(root, el, ElementState::Released);
}

fn glyph(root: &App, target: Target, bytes: Range<usize>) -> Rect {
    let v = root.viewport().unwrap();
    let (area, scroll, layout, a, b) = if target == Target::Source {
        let p = root.source_page.as_ref().unwrap();
        (
            v.source.unwrap(),
            root.source_scroll,
            p.layout().unwrap(),
            p.projection.position_at(bytes.start),
            p.projection.position_at(bytes.end),
        )
    } else {
        let p = root.page.as_ref().unwrap();
        (
            v.area,
            root.rich_scroll,
            p.layout().unwrap(),
            p.projection.position_at(bytes.start),
            p.projection.position_at(bytes.end),
        )
    };
    let a = a.unwrap().reader_position(0).unwrap();
    let b = b.unwrap().reader_position(0).unwrap();
    layout
        .selection_rects(a, b)
        .into_iter()
        .next()
        .unwrap()
        .with_offset((area.left, area.top - scroll))
}

fn settle(root: &mut App) {
    for _ in 0..96 {
        root.draw().unwrap();
        if root.page.as_ref().is_none_or(|p| p.ready())
            && root.source_page.as_ref().is_none_or(|p| p.ready())
            && root.scroll_sync.is_none()
            && root.scroll_to_end.is_none()
            && root.outline_jump.is_none()
        {
            return;
        }
    }
    panic!("after 96 redraws the test fixture is not fully measured and synchronized");
}

fn wheel(root: &mut App, el: &ActiveEventLoop, pane: Target, wanted: f32) {
    let v = root.viewport().unwrap();
    let area = if pane == Target::Source {
        v.source.unwrap()
    } else {
        v.area
    };
    point(root, el, area.center_x(), area.top + 90.);
    let diff = (root.pane_scroll(pane) - wanted) * v.scale;
    event(
        root,
        el,
        WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(0., diff.into())),
            phase: winit::event::TouchPhase::Moved,
        },
    );
    settle(root);
}

fn visual_caret_formats(root: &mut App, el: &ActiveEventLoop) {
    use winit::keyboard::{Key, ModifiersState, NamedKey};
    let original = std::mem::replace(&mut root.editor, Editor::new(String::new()));
    let original_mode = root.mode;
    let original_active = root.active;

    let install = |root: &mut App, editor: Editor, mode: Mode, active: Target| {
        root.editor = editor;
        root.mode = mode;
        root.active = active;
        root.document_serial += 1;
        root.page = None;
        root.source_page = None;
        root.outline = None;
        root.outline_jump = None;
        root.displayed = None;
        root.reveal = None;
        root.rich_scroll = 0.;
        root.source_scroll = 0.;
        root.blocked = None;
        root.notice.clear();
        #[cfg(feature = "editor-toolbar")]
        root.format_buttons.set(None);
        settle(root);
    };

    for (fixture, enters, command, prefix) in [
        ("", 1, MarkdownCommand::Heading(1), "# "),
        ("- 现有列表\r\n", 2, MarkdownCommand::UnorderedList, "- "),
        ("末段正文", 1, MarkdownCommand::Quote, "> "),
    ] {
        install(
            root,
            Editor::new(fixture.into()),
            Mode::Visual,
            Target::Rich,
        );
        let v = root.viewport().unwrap();
        let last = root
            .page
            .as_ref()
            .unwrap()
            .layout()
            .unwrap()
            .content_bottom();
        click(root, el, v.area.left + 65., v.area.top + last + 18.);
        assert_eq!(root.editor.selection(), Selection::caret(fixture.len()));

        for _ in 0..enters {
            root.key_pressed(Key::Named(NamedKey::Enter), None);
            settle(root);
        }
        assert!(root.editor.source().ends_with('\n'));
        assert_eq!(
            root.editor.selection(),
            Selection::caret(root.editor.source().len())
        );
        let before = root.editor.source().to_owned();

        assert!(root.format_available(command));
        #[cfg(feature = "editor-toolbar")]
        {
            let button = match command {
                MarkdownCommand::Heading(1) => Button::Heading,
                MarkdownCommand::UnorderedList => Button::BulletList,
                MarkdownCommand::Quote => Button::Quote,
                _ => unreachable!(),
            };
            let bounds = root
                .configured_toolbar(v.width)
                .item(view::builtin(button))
                .unwrap()
                .bounds;
            click(root, el, bounds.center_x(), bounds.center_y());
            assert_eq!(root.toolbar_state().selected(button), Some(true));
        }
        #[cfg(not(feature = "editor-toolbar"))]
        root.format(command);
        assert!(root.editor.visual_typing().contains(command));

        root.mods = ModifiersState::CONTROL;
        root.key_pressed(Key::Character("i".into()), None);
        root.mods = ModifiersState::empty();
        assert!(
            root.editor
                .visual_typing()
                .contains(MarkdownCommand::Italic)
        );
        assert_eq!(root.editor.source(), before);
        event(root, el, WindowEvent::Ime(Ime::Enabled));
        event(
            root,
            el,
            WindowEvent::Ime(Ime::Preedit("中".into(), Some((0, "中".len())))),
        );
        assert_eq!(root.editor.source(), before);
        finish_ime(root, el, "中文👩‍💻");
        settle(root);
        assert_eq!(root.editor.source(), format!("{before}{prefix}*中文👩‍💻*"));
        assert!(root.rich_caret(root.editor.selection().focus).is_some());
        root.mods = ModifiersState::CONTROL;
        root.key_pressed(Key::Character("z".into()), None);
        root.mods = ModifiersState::empty();
        settle(root);
        assert_eq!(root.editor.source(), before);
        assert_eq!(root.editor.selection(), Selection::caret(before.len()));

        root.set_read_only(true);
        assert!(!root.format_available(command));
        root.format(command);
        assert!(root.editor.visual_typing().is_empty());
        assert_eq!(root.editor.source(), before);
        root.set_read_only(false);
    }
    install(root, original, original_mode, original_active);
}

fn install_visual_fixture(root: &mut App, source: &str) {
    root.editor = Editor::new(source.into());
    root.document_serial += 1;
    root.mode = Mode::Visual;
    root.active = Target::Rich;
    root.page = None;
    root.source_page = None;
    root.outline = None;
    root.outline_jump = None;
    root.displayed = None;
    root.rich_scroll = 0.;
    root.source_scroll = 0.;
    root.reveal = None;
    root.blocked = None;
    root.notice.clear();
    #[cfg(feature = "editor-toolbar")]
    root.format_buttons.set(None);
    settle(root);
}

fn visual_structural_keys(root: &mut App, el: &ActiveEventLoop) {
    use winit::keyboard::{Key, ModifiersState, NamedKey};
    let original = std::mem::replace(&mut root.editor, Editor::new(String::new()));
    let mode = root.mode;
    let active = root.active;
    let enter = |root: &mut App| {
        root.key_pressed(Key::Named(NamedKey::Enter), None);
        settle(root);
    };
    let undo = |root: &mut App| {
        root.mods = ModifiersState::CONTROL;
        root.key_pressed(Key::Character("z".into()), None);
        root.mods = ModifiersState::empty();
        settle(root);
    };
    let tap_tail = |root: &mut App, needle: &str| {
        use unicode_segmentation::UnicodeSegmentation;
        let start = root.editor.source().find(needle).unwrap();
        let (last, grapheme) = needle.grapheme_indices(true).last().unwrap();
        let r = glyph(
            root,
            Target::Rich,
            start + last..start + last + grapheme.len(),
        );
        click(root, el, r.right + 2., r.center_y());
    };

    // Click an ordinary glyph on the exact demo's last line, after inline F10.
    // Then click BELOW that line: these are intentionally distinct paths.
    install_visual_fixture(root, SAMPLE);
    tap_tail(root, "进入工具栏");
    assert!(root.blocked.is_none() && root.rich_caret(root.editor.selection().focus).is_some());
    let at = root.editor.selection().focus;
    commit_ime(root, el, "新😀");
    assert_eq!(
        root.editor.source(),
        format!("{}新😀{}", &SAMPLE[..at], &SAMPLE[at..])
    );
    undo(root);
    assert_eq!(root.editor.source(), SAMPLE);
    let v = root.viewport().unwrap();
    let bottom = root
        .page
        .as_ref()
        .unwrap()
        .layout()
        .unwrap()
        .content_bottom();
    click(root, el, v.area.left + 36., v.area.top + bottom + 9.);
    assert_eq!(root.editor.selection(), Selection::caret(SAMPLE.len()));
    assert!(root.blocked.is_none() && root.notice.is_empty());
    let old_y = root.rich_caret(SAMPLE.len()).unwrap().top;
    enter(root);
    let next_y = root.rich_caret(root.editor.source().len()).unwrap().top;
    assert!((next_y - old_y - root.presentation.rendered_theme.body.line).abs() < 0.5);
    enter(root);
    let again_y = root.rich_caret(root.editor.source().len()).unwrap().top;
    assert!((again_y - next_y - root.presentation.rendered_theme.body.line).abs() < 0.5);
    let before = root.editor.source().to_owned();
    for mods in [ModifiersState::CONTROL, ModifiersState::ALT] {
        root.mods = mods;
        enter(root);
        assert_eq!(root.editor.source(), before);
    }
    root.mods = ModifiersState::empty();
    event(root, el, WindowEvent::Ime(Ime::Enabled));
    event(
        root,
        el,
        WindowEvent::Ime(Ime::Preedit("中".into(), Some((0, "中".len())))),
    );
    enter(root);
    assert_eq!(
        root.editor.source(),
        before,
        "IME gets Enter, not the text transaction"
    );
    finish_ime(root, el, "中文👩‍💻");
    assert_eq!(root.editor.source(), format!("{before}中文👩‍💻"));
    undo(root);
    assert_eq!(root.editor.source(), before);

    // Physical caret reveal after virtual tail rows extend below a full viewport.
    install_visual_fixture(root, "");
    let mut last_y = root.rich_caret(0).unwrap().top;
    for _ in 0..40 {
        enter(root);
        let line = root.rich_caret(root.editor.source().len()).unwrap();
        assert!(line.top > last_y);
        last_y = line.top;
        assert!(line.bottom <= root.rich_scroll + root.viewport().unwrap().area.height());
    }
    assert!(root.rich_scroll > 0.);

    let task = "\u{feff}- [x] 已完成😀";
    install_visual_fixture(root, task);
    tap_tail(root, "已完成😀");
    enter(root);
    assert_eq!(root.editor.source(), format!("{task}\n- [ ] "));
    let empty_item = root.editor.source().to_owned();
    let at = root.editor.selection().focus;
    assert_eq!(at, empty_item.len());
    assert!(
        root.rich_caret(at).is_some(),
        "a true empty checked-list item has insertion geometry"
    );
    enter(root);
    assert_eq!(root.editor.source(), format!("{task}\n\n"));
    undo(root);
    assert_eq!(root.editor.source(), empty_item);

    let heading = "## 标题 ##\n\n段落";
    install_visual_fixture(root, heading);
    tap_tail(root, "标题");
    enter(root);
    assert_eq!(root.editor.source(), "## 标题 ##\n\n\n\n段落");
    assert!(root.rich_caret(root.editor.selection().focus).is_some());
    commit_ime(root, el, "新正文");
    assert_eq!(root.editor.source(), "## 标题 ##\n\n新正文\n\n段落");

    install_visual_fixture(root, "第一句😀第二句");
    tap_tail(root, "第一句😀");
    let at = root.editor.selection().focus;
    root.mods = ModifiersState::SHIFT;
    enter(root);
    root.mods = ModifiersState::empty();
    assert_eq!(
        root.editor.source(),
        format!("{}  \n{}", &"第一句😀第二句"[..at], &"第一句😀第二句"[at..])
    );

    for prefix in ["", "- ", "> "] {
        let mixed = format!("{prefix}**粗体** `代码` [链接](https://example.invalid) 普通文本");
        install_visual_fixture(root, &mixed);
        tap_tail(root, "普通");
        let at = root.editor.selection().focus;
        assert!(at >= mixed.find("普通").unwrap() && root.rich_caret(at).is_some());
        commit_ime(root, el, "改😀");
        assert_eq!(
            root.editor.source(),
            format!("{}改😀{}", &mixed[..at], &mixed[at..])
        );
        undo(root);
        assert_eq!(root.editor.source(), mixed);
        root.set_read_only(true);
        let caret = root.editor.selection();
        enter(root);
        assert_eq!(
            (root.editor.source(), root.editor.selection()),
            (mixed.as_str(), caret)
        );
        root.set_read_only(false);
    }

    install_visual_fixture(root, "");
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
    settle(root);
}

fn visual_blank_clicks(root: &mut App, el: &ActiveEventLoop) {
    use winit::keyboard::{Key, ModifiersState};
    let original = std::mem::replace(&mut root.editor, Editor::new(String::new()));
    let mode = root.mode;
    let active = root.active;
    let fixture = "# Heading\n\n- last list item\n";
    install_visual_fixture(root, fixture);
    let heading_start = fixture.find("Heading").unwrap();
    let v = root.viewport().unwrap();
    let page = root.page.as_ref().unwrap();
    let layout = page.layout().unwrap();
    let x = v.area.left + page.theme.margin + 24.;
    let first_top = layout.block_bounds(0).unwrap().start;
    assert!(first_top > 0.);
    let top = v.area.top + first_top / 2.;
    let below = v.area.top + layout.content_bottom() + 10.;
    assert!(below < v.area.bottom);

    // Real window mouse event path. A leading H1 marker remains intact.
    click(root, el, x, top);
    assert_eq!(root.editor.selection(), Selection::caret(heading_start));
    assert!(root.rich_caret(heading_start).is_some());
    root.key_pressed(Key::Character("X".into()), Some("X"));
    assert!(root.editor.source().starts_with("# XHeading\n"));
    root.mods = ModifiersState::CONTROL;
    root.key_pressed(Key::Character("z".into()), None);
    root.mods = ModifiersState::empty();
    assert_eq!(root.editor.source(), fixture);

    settle(root);
    click(root, el, x, below);
    assert_eq!(root.editor.selection(), Selection::caret(fixture.len()));
    assert!(root.rich_caret(fixture.len()).is_some());
    root.key_pressed(Key::Character("X".into()), Some("X"));
    assert_eq!(root.editor.source(), format!("{fixture}\nX"));
    root.mods = ModifiersState::CONTROL;
    root.key_pressed(Key::Character("z".into()), None);
    root.mods = ModifiersState::empty();
    assert_eq!(root.editor.source(), fixture);

    settle(root);
    let selected = Selection::caret(heading_start + 1);
    root.editor.set_selection(selected).unwrap();
    root.set_read_only(true);
    click(root, el, x, top);
    assert_eq!(root.editor.selection(), selected);
    click(root, el, x, below);
    assert_eq!(root.editor.selection(), selected);

    let between = "First\r\n\r\nSecond";
    install_visual_fixture(root, between);
    let area = root.viewport().unwrap().area;
    let layout = root.page.as_ref().unwrap().layout().unwrap();
    let prev = layout.block_bounds(0).unwrap().end;
    let next = layout.block_top(1).unwrap();
    assert!(next > prev);
    click(root, el, area.left + 55., area.top + (prev + next) * 0.5);
    let byte = "First\r\n".len();
    assert_eq!(root.editor.selection(), Selection::caret(byte));
    assert!(root.rich_caret(byte).is_some());
    root.key_pressed(Key::Character("X".into()), Some("X"));
    assert_eq!(root.editor.source(), "First\r\n\r\nX\r\n\r\nSecond");
    root.mods = ModifiersState::CONTROL;
    root.key_pressed(Key::Character("z".into()), None);
    root.mods = ModifiersState::empty();
    assert_eq!(root.editor.source(), between);

    install_visual_fixture(root, "");
    let area = root.viewport().unwrap().area;
    click(root, el, area.left + 40., area.top + 55.);
    assert_eq!(root.editor.selection(), Selection::caret(0));
    assert!(root.rich_caret(0).is_some());
    root.key_pressed(Key::Character("X".into()), Some("X"));
    assert_eq!(root.editor.source(), "X");
    install_visual_fixture(root, original.source());
    root.editor = original;
    root.mode = mode;
    root.active = active;
    root.page = None;
    root.displayed = None;
    settle(root);
}

fn visual_boundary_keys(root: &mut App, el: &ActiveEventLoop) {
    use winit::keyboard::{Key, ModifiersState, NamedKey};
    let original = std::mem::replace(&mut root.editor, Editor::new(String::new()));
    let (mode, active) = (root.mode, root.active);

    install_visual_fixture(root, "Before **bold**");
    let last = glyph(root, Target::Rich, 12..13);
    click(root, el, last.right + 4., last.center_y());
    assert_eq!(root.editor.selection(), Selection::caret(15));
    root.key_pressed(Key::Character("x".into()), Some("x"));
    settle(root);
    assert_eq!(root.editor.source(), "Before **bold**x");
    root.key_pressed(Key::Named(NamedKey::Space), Some(" "));
    settle(root);
    assert_eq!(root.editor.source(), "Before **bold**x ");
    assert!(root.rich_caret(root.editor.selection().focus).is_some());
    root.key_pressed(Key::Named(NamedKey::Backspace), None);
    settle(root);
    assert_eq!(root.editor.source(), "Before **bold**x");

    install_visual_fixture(root, "\\*a");
    let star = glyph(root, Target::Rich, 0..2);
    click(root, el, star.right - star.width() * 0.12, star.center_y());
    assert_eq!(root.editor.selection(), Selection::caret(2));
    root.key_pressed(Key::Named(NamedKey::Backspace), None);
    settle(root);
    assert_eq!(root.editor.source(), "a");

    for source in [
        "![alt](img.png)",
        "| A | B |\n|---|---|\n| a | b |",
        "```\ncode\n```",
    ] {
        install_visual_fixture(root, source);
        let v = root.viewport().unwrap();
        let bottom = root
            .page
            .as_ref()
            .unwrap()
            .layout()
            .unwrap()
            .content_bottom();
        click(root, el, v.area.left + 65., v.area.top + bottom + 18.);
        root.key_pressed(Key::Character("x".into()), Some("x"));
        root.key_pressed(Key::Named(NamedKey::Enter), None);
        settle(root);
        assert_eq!(root.editor.source(), source);
        assert!(!root.editor.can_undo());
    }

    let complex = "\u{feff}# Title\r\n\r\n| A | B |\r\n|---|---|\r\n| a | b |\r\n\r\n```\r\ncode\r\n```";
    install_visual_fixture(root, complex);
    let ctrl = |root: &mut App, key: &str| {
        root.mods = ModifiersState::CONTROL;
        root.key_pressed(Key::Character(key.into()), None);
        root.mods = ModifiersState::empty();
    };
    ctrl(root, "a");
    assert_eq!(root.editor.selection().range(), 3..complex.len());
    root.key_pressed(Key::Named(NamedKey::Backspace), None);
    settle(root);
    assert_eq!(root.editor.source(), "\u{feff}");
    ctrl(root, "z");
    settle(root);
    assert_eq!(root.editor.source(), complex);
    ctrl(root, "a");
    root.key_pressed(Key::Character("x".into()), Some("x"));
    settle(root);
    assert_eq!(root.editor.source(), "\u{feff}x");

    install_visual_fixture(root, "Before **boldword** after");
    let w = glyph(root, Target::Rich, 13..14);
    click(root, el, w.left + w.width() * 0.12, w.center_y());
    assert_eq!(root.editor.selection(), Selection::caret(13));
    assert!(root.format_available(MarkdownCommand::Bold));
    ctrl(root, "b");
    assert_eq!(root.editor.source(), "Before **boldword** after");
    root.key_pressed(Key::Character("x".into()), Some("x"));
    settle(root);
    root.key_pressed(Key::Character("y".into()), Some("y"));
    settle(root);
    assert_eq!(root.editor.source(), "Before **bold**xy**word** after");
    ctrl(root, "z");
    settle(root);
    assert_eq!(root.editor.source(), "Before **boldword** after");

    install_visual_fixture(root, "");
    root.editor = original;
    root.mode = mode;
    root.active = active;
    root.document_serial += 1;
    root.page = None;
    root.source_page = None;
    root.outline = None;
    root.displayed = None;
    root.reveal = None;
    settle(root);
}

fn source_line(root: &App, raw: usize) -> Rect {
    App::source_caret(root.source_page.as_ref().unwrap(), raw).unwrap()
}

#[cfg(feature = "editor-toolbar")]
fn configured_toolbar_host(root: &mut App, el: &ActiveEventLoop) {
    use jade_markdown::editor::toolbar::{
        CustomButton, CustomButtonId, ToolbarConfig, ToolbarEntry, ToolbarItemId,
    };
    use winit::keyboard::NamedKey;
    let mut custom = CustomButton::new(CustomButtonId(7), "应用统计");
    custom.tooltip = Some("由宿主处理此命令".into());
    let mut checked = CustomButton::new(CustomButtonId(9), "示例标记");
    checked.enabled = false;
    checked.checked = Some(true);
    root.set_read_only(false);
    root.set_toolbar_config(
        ToolbarConfig::new(vec![
            ToolbarEntry::Builtin(Button::ViewVisual),
            ToolbarEntry::Group(vec![
                ToolbarEntry::Custom(custom),
                ToolbarEntry::Custom(checked),
            ]),
            ToolbarEntry::Builtin(Button::ViewSource),
            ToolbarEntry::Builtin(Button::ReadOnly),
        ])
        .unwrap(),
    );
    root.draw().unwrap();
    let id = ToolbarItemId::Custom(CustomButtonId(7));
    let v = root.viewport().unwrap();
    let bounds = root.configured_toolbar(v.width).item(id).unwrap().bounds;
    click(root, el, bounds.center_x(), bounds.center_y());
    assert_eq!(root.custom_dispatch, [CustomButtonId(7)]);
    assert!(root.toolbar_key(NamedKey::F10));
    assert!(root.toolbar_key(NamedKey::ArrowRight));
    assert_eq!(root.toolbar_focus, Some(id));
    assert!(root.toolbar_key(NamedKey::Enter));
    assert_eq!(root.custom_dispatch, [CustomButtonId(7); 2]);
    assert!(root.toolbar_key(NamedKey::Escape));
}

fn outline_navigation(root: &mut App) {
    let before = root.editor.selection();
    root.switch(Mode::Source);
    root.draw().unwrap();
    // Exercise the cold source-only path, not the earlier split preview cache.
    root.outline = None;
    assert!(root.page.is_none());
    let (key, doc) = root.outline_snapshot();
    assert!(
        root.page.is_none(),
        "source outline must not create a rich layout"
    );
    let heading = doc
        .outline()
        .find(|heading| heading.text == "仅源码大纲跳转目标")
        .unwrap();
    assert_eq!(heading.level, 3);
    let byte = root.editor.source().find("### 仅源码大纲跳转目标").unwrap();
    let expected_line = root.editor.source()[..byte].lines().count() + 1;
    assert_eq!(root.outline_line(&doc, heading.id), Some(expected_line));
    assert!(root.request_heading(key, heading.id));
    settle(root);
    // The native host advances until the far raw line is actually known.
    assert!(root.page.is_none() && root.source_scroll > 2_000.);
    assert!((root.source_scroll + 12. - source_line(root, byte).top).abs() < 15.);
    assert_eq!(root.editor.selection(), before);

    root.document_serial += 1;
    assert!(
        !root.request_heading(key, heading.id),
        "same revision, stale document"
    );
    root.document_serial -= 1;
    root.switch(Mode::Visual);
    root.set_read_only(true);
    settle(root);
    let page = root.page.as_ref().unwrap();
    assert!(
        Arc::ptr_eq(page.projection.reader(), &doc),
        "reused Source outline parse"
    );
    let rich_before = root.editor.selection();
    assert!(root.request_heading(key, heading.id));
    settle(root);
    assert!(root.rich_scroll > 1_700. && root.source_page.is_none());
    assert_eq!(root.editor.selection(), rich_before);

    root.set_read_only(false);
    root.switch(Mode::Split);
    settle(root);
    assert!(root.request_heading(key, heading.id));
    settle(root);
    assert!(root.rich_scroll > 1_700. && root.source_scroll > 2_000.);
    assert_eq!(root.editor.selection(), before);
    root.scroll_by(Target::Source, -root.source_scroll);
    settle(root);
}

fn read_only_is_orthogonal(root: &mut App, el: &ActiveEventLoop) {
    let bytes = root.editor.source().to_owned();
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = events.clone();
    root.view_updates.set_observer(Some(Box::new(move |event| {
        sink.lock().unwrap().push(event)
    })));
    for mode in Mode::CHOICES {
        root.switch(mode);
        settle(root);
        let before = (
            root.mode,
            root.source_scroll,
            root.rich_scroll,
            root.editor.selection(),
        );
        root.button(Button::ReadOnly);
        root.draw().unwrap();
        assert!(root.editor.is_read_only() && !root.editable());
        assert_eq!(
            (
                root.mode,
                root.source_scroll,
                root.rich_scroll,
                root.editor.selection()
            ),
            before
        );
        root.insert("no");
        root.delete(false);
        root.history(false);
        root.format(MarkdownCommand::Heading(1));
        event(root, el, WindowEvent::Ime(Ime::Commit("不会写入".into())));
        assert_eq!(root.editor.source(), bytes);
        assert!(!root.toolbar_state().enabled(Button::Save));
        assert_eq!(root.editor.selection(), before.3);
        root.select_everything();
        let copied = root.copy_value().unwrap();
        assert!(copied.contains("本机验证"));
        assert_eq!(copied.contains("# 本机验证"), mode.has_source());
        root.editor.set_selection(before.3).unwrap();
        root.button(Button::ReadOnly);
        root.draw().unwrap();
        assert!(!root.editor.is_read_only());
        assert_eq!(
            (
                root.mode,
                root.source_scroll,
                root.rich_scroll,
                root.editor.selection()
            ),
            before
        );
    }
    assert_eq!(root.mode, Mode::Split);
    root.view_updates.set_observer(None);
    let events = events.lock().unwrap();
    for mode in Mode::CHOICES {
        assert!(events.iter().any(|event| event.previous.is_some_and(
            |previous| !previous.read_only
                && previous.mode == mode
                && event.current.mode == mode
                && previous.source_scroll_y == event.current.source_scroll_y
                && previous.rendered_scroll_y == event.current.rendered_scroll_y
        ) && event.current.read_only));
    }
}

fn preview_commands(root: &mut App, el: &ActiveEventLoop) {
    use jade_markdown::Event;
    let v = root.viewport().unwrap();
    let page = root.page.as_ref().unwrap();
    let layout = page.layout().unwrap();
    let code = layout.code_blocks(0. ..v.area.height()).next().unwrap();
    let button = page
        .theme
        .code_copy
        .bounds(code.bounds, &root.font)
        .unwrap()
        .with_offset((v.area.left, v.area.top - root.rich_scroll));
    let matched = &layout.find("测试链接")[0];
    let link =
        layout.match_rects(matched)[0].with_offset((v.area.left, v.area.top - root.rich_scroll));
    let baseline = root.editor.source().to_owned();
    let previous = root.active;
    click(root, el, button.center_x(), button.center_y());
    assert!(
        matches!(root.render_evidence.last(), Some(Event::CodeCopy { text, .. }) if text == "let value = 42;\n")
    );
    click(root, el, link.center_x(), link.center_y());
    assert!(
        matches!(root.render_evidence.last(), Some(Event::LinkClick { url, .. }) if url == "https://example.com/jade-editor")
    );
    assert_eq!(root.editor.source(), baseline);
    root.set_active(previous);
}

fn native_context_menus(root: &mut App, el: &ActiveEventLoop) {
    use jade_markdown::Event;
    use jade_markdown::editor::context_menu::{
        ContextContent, ContextMenuDecision, ContextMenuTrigger, ContextTarget, EditorAction,
    };
    use winit::{
        event::MouseButton,
        keyboard::{Key, ModifiersState, NamedKey},
    };
    let before = root.editor.selection();
    let active = root.active;
    let right = |root: &mut App, r: Rect| {
        point(root, el, r.center_x(), r.center_y());
        event(
            root,
            el,
            WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state: ElementState::Released,
                button: MouseButton::Right,
            },
        );
        root.context_menu_probe
            .take()
            .expect("right click produces the same native popup request")
    };
    let start = root.editor.source().find("普通😀").unwrap();
    let end = start + "普通😀".len();
    let selected = Selection {
        anchor: end,
        focus: start,
    };
    root.set_active(Target::Source);
    root.editor.set_selection(selected).unwrap();
    root.draw().unwrap();
    let source_glyph = glyph(root, Target::Source, start..end);
    let source = right(root, source_glyph);
    assert_eq!(source.request.content, ContextContent::Source);
    assert_eq!(source.request.trigger, ContextMenuTrigger::Pointer);
    assert!(source.request.editable && !source.request.editor_locked);
    assert!(source.request.edit_flags.can_cut && source.request.edit_flags.can_copy);
    assert!(source.request.selection_bounds.is_some());
    assert_eq!(
        root.editor.selection(),
        selected,
        "context click inside source selection must preserve it"
    );

    root.set_read_only(true);
    root.key_pressed(Key::Named(NamedKey::ContextMenu), None);
    let locked_source = root.context_menu_probe.take().unwrap();
    assert_eq!(locked_source.request.content, ContextContent::Source);
    assert!(!locked_source.request.editable && locked_source.request.editor_locked);
    assert_eq!(
        locked_source
            .request
            .items()
            .map(|item| item.action)
            .collect::<Vec<_>>(),
        [EditorAction::Copy, EditorAction::SelectAll]
    );
    root.set_read_only(false);
    assert!(
        !root.context_command(&source, EditorAction::Delete, false),
        "lock round trip invalidates the popup"
    );
    assert_eq!(root.editor.selection(), selected);

    // The preview side is Visual content, not a third kind, and remains read-only when unlocked.
    root.set_active(Target::Rich);
    root.mods = ModifiersState::SHIFT;
    root.key_pressed(Key::Named(NamedKey::F10), None);
    root.mods = ModifiersState::empty();
    let preview = root.context_menu_probe.take().unwrap();
    assert_eq!(preview.request.content, ContextContent::Visual);
    assert_eq!(preview.request.trigger, ContextMenuTrigger::Keyboard);
    assert!(!preview.request.editable && !preview.request.editor_locked);
    assert!(root.context_command(&preview, EditorAction::SelectAll, false));
    assert_eq!(root.editor.selection(), selected);
    assert!(root.copy_value().unwrap().contains("本机验证"));
    root.preview_selection = None;

    let v = root.viewport().unwrap();
    let p = root.page.as_ref().unwrap();
    let layout = p.layout().unwrap();
    let link = layout.match_rects(&layout.find("测试链接")[0])[0]
        .with_offset((v.area.left, v.area.top - root.rich_scroll));
    let code = layout
        .code_blocks(0. ..500.)
        .next()
        .unwrap()
        .bounds
        .with_offset((v.area.left, v.area.top - root.rich_scroll));
    root.set_active(Target::Source);
    let menu = right(root, link);
    assert_eq!(root.active, Target::Source, "native popup preparation cannot take document focus");
    assert_eq!(root.editor.selection(), selected);
    assert_eq!(menu.request.content, ContextContent::Visual);
    assert!(!menu.request.editable && !menu.request.editor_locked);
    assert_eq!(
        root.editor.selection(),
        selected,
        "right-clicking the preview never edits the left selection"
    );
    assert!(
        matches!(&menu.request.target, ContextTarget::Link { url, can_open: true } if url == "https://example.com/jade-editor")
    );
    assert!(!root.context_command(&menu, EditorAction::Delete, false));
    assert_eq!(root.active, Target::Source);
    assert!(root.context_command(&menu, EditorAction::CopyLink, false));
    assert_eq!(
        root.context_link_evidence.last().unwrap(),
        "https://example.com/jade-editor"
    );
    assert!(root.context_command(&menu, EditorAction::OpenLink, false));
    assert!(
        matches!(root.render_evidence.last(), Some(Event::LinkClick { url, .. }) if url == "https://example.com/jade-editor")
    );
    let preview = right(root, code);
    assert!(root.context_command(&preview, EditorAction::SelectAll, false));
    assert_eq!(root.active, Target::Source, "preview command cannot move editing focus");
    assert_eq!(root.editor.selection(), selected, "preview selection stays separate");
    assert!(root.copy_value_from(Target::Rich).unwrap().contains("本机验证"));
    root.preview_selection = None;
    let menu = right(root, code);
    assert!(matches!(&menu.request.target, ContextTarget::Code { .. }));
    assert!(root.context_command(&menu, EditorAction::CopyCode, false));
    assert!(
        matches!(root.render_evidence.last(), Some(Event::CodeCopy { text, .. }) if text == "let value = 42;\n")
    );

    // Focus round trips invalidate even a menu whose raw selection and document did not change.
    root.set_active(Target::Source);
    root.set_active(Target::Rich);
    assert!(!root.context_command(&menu, EditorAction::CopyCode, false));
    let opened_while_here = right(root, code);
    root.document_serial += 1; // the same identity invalidation as a successful Open
    assert!(!root.context_command(&opened_while_here, EditorAction::CopyCode, false));
    root.switch(Mode::Visual);
    assert!(!root.context_command(&opened_while_here, EditorAction::CopyCode, false));
    settle(root);
    root.editor.set_selection(selected).unwrap();
    let editable_visual = root
        .prepare_context_menu(ContextMenuTrigger::Keyboard, true)
        .unwrap();
    assert_eq!(editable_visual.request.content, ContextContent::Visual);
    assert!(editable_visual.request.editable && editable_visual.request.edit_flags.can_copy);
    root.set_read_only(true);
    let locked_visual = root
        .prepare_context_menu(ContextMenuTrigger::Keyboard, true)
        .unwrap();
    assert_eq!(locked_visual.request.content, ContextContent::Visual);
    assert!(!locked_visual.request.editable && locked_visual.request.editor_locked);
    assert!(!locked_visual.request.edit_flags.can_paste);
    assert_eq!(root.editor.selection(), selected);
    root.set_read_only(false);
    let intercepted = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = intercepted.clone();
    root.context_menus
        .set_handler(Some(Box::new(move |request| {
            assert_eq!(request.content, ContextContent::Visual);
            count.set(count.get() + 1);
            ContextMenuDecision::Handled
        })));
    root.key_pressed(Key::Named(NamedKey::ContextMenu), None);
    assert_eq!(intercepted.get(), 1);
    assert!(
        root.context_menu_probe.is_none(),
        "custom handler suppresses the default"
    );
    root.context_menus.set_handler(None);
    root.switch(Mode::Source);
    settle(root);
    let source_only = root
        .prepare_context_menu(ContextMenuTrigger::Keyboard, true)
        .unwrap();
    assert_eq!(source_only.request.content, ContextContent::Source);
    assert!(source_only.request.editable && source_only.request.edit_flags.can_paste);
    root.set_read_only(true);
    let locked_source_only = root
        .prepare_context_menu(ContextMenuTrigger::Keyboard, true)
        .unwrap();
    assert_eq!(locked_source_only.request.content, ContextContent::Source);
    assert!(
        !locked_source_only.request.editable && !locked_source_only.request.edit_flags.can_paste
    );
    root.set_read_only(false);
    root.switch(Mode::Split);
    settle(root);
    root.set_active(active);
    root.editor.set_selection(before).unwrap();
    root.preview_selection = None;
    root.draw().unwrap();
}

fn synchronized_scroll(root: &mut App, el: &ActiveEventLoop) {
    settle(root);
    let initial = root.editor.selection();
    let marker = root.editor.source().find("## 滚动同步标题").unwrap();
    let rich_heading = |app: &App| {
        let p = app.page.as_ref().unwrap();
        p.layout()
            .unwrap()
            .block_top(p.projection.block_at_source(marker).unwrap())
            .unwrap()
    };
    wheel(
        root,
        el,
        Target::Source,
        source_line(root, marker).top - 10.,
    );
    assert!((root.rich_scroll + 12. - rich_heading(root)).abs() < 26.);
    wheel(root, el, Target::Rich, rich_heading(root) - 10.);
    assert!((root.source_scroll + 12. - source_line(root, marker).top).abs() < 24.);

    // Align within a wrapped paragraph, not its beginning or whole-document percent.
    let raw = root.editor.source().find("长行在").unwrap()
        + "长行在左右不同宽度时独立折行，仍用原始文本定位。".len() * 27;
    let layout_pos = |app: &App, byte| {
        let p = app.page.as_ref().unwrap();
        let pos = p
            .projection
            .position_at(byte)
            .unwrap()
            .reader_position(0)
            .unwrap();
        p.layout()
            .unwrap()
            .selection_caret_line(pos, false)
            .unwrap()
    };
    wheel(root, el, Target::Source, source_line(root, raw).top - 11.);
    assert!((root.rich_scroll + 12. - layout_pos(root, raw).top).abs() < 57.);

    // Measure a real table row and verify it aligns with its Markdown line,
    // not the row delimiter or the block's approximate start.
    let row = root.editor.source().find("| 目标行").unwrap();
    let table_row = |app: &App| {
        let p = app.page.as_ref().unwrap();
        let block = p.projection.block_at_source(row).unwrap();
        assert_eq!(p.projection.table_row_source(block, 2), Some(row));
        p.layout()
            .unwrap()
            .editor_table_row_bounds(block, 2)
            .unwrap()
    };
    wheel(root, el, Target::Source, source_line(root, row).top - 10.);
    assert!((root.rich_scroll + 12. - table_row(root).start).abs() < 20.);
    wheel(root, el, Target::Rich, table_row(root).start - 10.);
    assert!((root.source_scroll + 12. - source_line(root, row).top).abs() < 23.);

    // Width changes re-anchor both layouts from the same source row.
    let v = root.viewport().unwrap();
    point(root, el, v.area.left, v.area.top + 100.);
    mouse(root, el, ElementState::Pressed);
    point(root, el, v.area.left + 135., v.area.top + 100.);
    mouse(root, el, ElementState::Released);
    settle(root);
    let after = root.viewport().unwrap();
    assert!(after.area.left > v.area.left);
    assert!((root.rich_scroll + 12. - table_row(root).start).abs() < 24.);
    assert!((root.source_scroll + 12. - source_line(root, row).top).abs() < 24.);
    // Send actual application mouse down/move/up handling to both painted thumbs.
    for target in [Target::Source, Target::Rich] {
        let old = (root.source_scroll, root.rich_scroll);
        let bar = root
            .pane_scrollbar(root.viewport().unwrap(), target)
            .unwrap();
        let thumb = bar.thumb_bounds();
        point(root, el, thumb.center_x(), thumb.center_y());
        mouse(root, el, ElementState::Pressed);
        assert!(root.scroll_drag.is_some() && root.drag.is_none());
        point(root, el, thumb.center_x(), thumb.center_y() - 51.);
        mouse(root, el, ElementState::Released);
        settle(root);
        assert!(root.source_scroll < old.0 && root.rich_scroll < old.1);
        assert!(root.scroll_drag.is_none());
        wheel(root, el, Target::Rich, table_row(root).start - 10.);
    }
    assert_eq!(root.editor.selection(), initial);

    // Mode switches restore the committed document location rather than
    // jumping back to the previous editing caret, which is still at the top.
    for mode in [Mode::Source, Mode::Visual, Mode::Split] {
        #[cfg(feature = "editor-toolbar")]
        root.button(match mode {
            Mode::Source => Button::ViewSource,
            Mode::Visual => Button::ViewVisual,
            Mode::Split => Button::ViewSplit,
        });
        #[cfg(not(feature = "editor-toolbar"))]
        root.switch(mode);
        settle(root);
        assert_eq!(root.mode, mode);
        if mode.has_source() {
            assert!((root.source_scroll + 12. - source_line(root, row).top).abs() < 25.);
        }
        if mode.has_rich() {
            assert!((root.rich_scroll + 12. - table_row(root).start).abs() < 25.);
        }
    }
    assert_eq!(root.editor.selection(), initial);
    point(root, el, after.area.left, after.area.top + 100.);
    mouse(root, el, ElementState::Pressed);
    point(root, el, v.area.left, v.area.top + 100.);
    mouse(root, el, ElementState::Released);
    wheel(root, el, Target::Source, 0.);
    assert_eq!((root.source_scroll, root.rich_scroll), (0., 0.));
}

fn scrollbar_appearance(root: &mut App, el: &ActiveEventLoop) {
    use jade_markdown::skia::Color;
    use winit::keyboard::NamedKey;

    let viewport = root.viewport().unwrap();
    let generations = (
        root.source_page.as_ref().unwrap().generation,
        root.page.as_ref().unwrap().generation,
    );
    let original = root.editor.selection();
    let active = root.active;
    let color = Color::from_rgb(119, 16, 64);
    root.set_scrollbar_style(EditorScrollbarStyle {
        thumb_width: 4.,
        hit_width: 26.,
        radius: 0.,
        thumb_color: color,
        track_color: Some(Color::CYAN),
        ..EditorScrollbarStyle::default()
    });
    root.draw().unwrap();
    let bar = root.pane_scrollbar(viewport, Target::Source).unwrap();
    let thumb = bar.thumb_bounds();
    assert_eq!(thumb.width(), 4.);
    assert_eq!(bar.hit_bounds().width(), 26.);
    let probe = |root: &mut App| {
        let x = (thumb.center_x() * viewport.scale).round() as usize;
        let y = (thumb.center_y() * viewport.scale).round() as usize;
        let width = root.window.as_ref().unwrap().inner_size().width as usize;
        let channel = (y * width + x) * 4;
        let bytes = root.surface.as_mut().unwrap().pixels_mut().unwrap();
        [bytes[channel], bytes[channel + 1], bytes[channel + 2]]
    };
    assert_eq!(
        probe(root),
        [64, 16, 119],
        "shared painter on actual native surface"
    );
    point(root, el, bar.hit_bounds().left + 1., thumb.center_y());
    assert!(root.pointer[0] < thumb.left);
    mouse(root, el, ElementState::Pressed);
    assert!(
        root.scroll_drag.is_some(),
        "the wider invisible grip receives mouse down"
    );

    root.set_scrollbar_style(EditorScrollbarStyle::hidden());
    assert!(
        root.scroll_drag.is_none(),
        "hiding a pressed thumb releases its grip"
    );
    mouse(root, el, ElementState::Released);
    root.draw().unwrap();
    assert_ne!(probe(root), [64, 16, 119]);
    for target in [Target::Source, Target::Rich] {
        assert!(root.pane_scrollbar(viewport, target).is_none());
    }
    assert!(!root.start_scroll_drag(viewport));
    let unchanged = root.viewport().unwrap();
    assert_eq!(
        (unchanged.source, unchanged.area),
        (viewport.source, viewport.area)
    );
    assert_eq!(
        (
            root.source_page.as_ref().unwrap().generation,
            root.page.as_ref().unwrap().generation
        ),
        generations,
        "overlay configuration must not re-layout either pane",
    );

    wheel(root, el, Target::Source, 325.);
    assert!((root.source_scroll - 325.).abs() < 1. && root.rich_scroll > 0.);
    let scrolled = (root.source_scroll, root.rich_scroll);
    root.set_active(Target::Rich);
    assert!(root.read_navigation(NamedKey::PageDown));
    settle(root);
    assert!(root.rich_scroll > scrolled.1 + 50. && root.source_scroll > scrolled.0);
    assert_eq!(root.editor.selection(), original);
    root.set_active(active);
    wheel(root, el, Target::Source, 0.);

    // The same hidden overlay stays out of all three outline navigation modes.
    outline_navigation(root);
    assert!(
        root.pane_scrollbar(root.viewport().unwrap(), Target::Rich)
            .is_none()
    );
    root.set_scrollbar_style(EditorScrollbarStyle::default());
    root.draw().unwrap();
    assert!(
        root.pane_scrollbar(root.viewport().unwrap(), Target::Rich)
            .is_some()
    );
}

#[cfg(feature = "editor-toolbar")]
fn capture_test_frame(root: &mut App) {
    use jade_markdown::skia::{AlphaType, ColorType, EncodedImageFormat, ImageInfo, surfaces};
    let Some(path) = std::env::var_os("JADE_EDITOR_EVIDENCE_PNG") else {
        return;
    };
    let mut demo = Editor::new(SAMPLE.to_owned());
    let at = demo.source().find("源").unwrap();
    demo.set_selection(Selection {
        anchor: at,
        focus: at + "源码".len(),
    })
    .unwrap();
    let original = std::mem::replace(&mut root.editor, demo);
    root.document_serial = root.document_serial.wrapping_add(1);
    root.outline = None;
    root.outline_jump = None;
    root.page = None;
    root.source_page = None;
    root.format_buttons.set(None);
    root.draw().unwrap();
    assert_eq!(
        root.page
            .as_ref()
            .unwrap()
            .projection
            .reader()
            .outline()
            .next()
            .unwrap()
            .text,
        "JadeMarkdown 编辑器",
    );
    let size = root.window.as_ref().unwrap().inner_size();
    let image = ImageInfo::new(
        (size.width as i32, size.height as i32),
        ColorType::BGRA8888,
        AlphaType::Opaque,
        None,
    );
    let pixels = root.surface.as_mut().unwrap().pixels_mut().unwrap();
    let mut surface = surfaces::wrap_pixels(&image, pixels, size.width as usize * 4, None).unwrap();
    let png = surface
        .image_snapshot()
        .encode(None, EncodedImageFormat::PNG, None)
        .unwrap();
    fs::write(path, png.as_bytes()).unwrap();
    drop(surface);
    root.editor = original;
    root.document_serial = root.document_serial.wrapping_add(1);
    root.outline = None;
    root.outline_jump = None;
    root.page = None;
    root.source_page = None;
    root.format_buttons.set(None);
    root.draw().unwrap();
}

fn colors(root: &mut App, rect: Rect) -> usize {
    let size = root.window.as_ref().unwrap().inner_size();
    let scale = root.viewport().unwrap().scale;
    let x = (rect.left * scale).floor().max(0.) as usize..(rect.right * scale).ceil() as usize;
    let y = (rect.top * scale).floor().max(0.) as usize..(rect.bottom * scale).ceil() as usize;
    assert!(
        x.end <= size.width as usize && y.end <= size.height as usize,
        "{rect:?}"
    );
    let pixels = root.surface.as_mut().unwrap().pixels_mut().unwrap();
    // Emoji's yellow/orange fill, not a one-pixel subpixel text fringe.
    y.flat_map(|y| x.clone().map(move |x| (y * size.width as usize + x) * 4))
        .filter(|&p| {
            let (b, g, r) = (pixels[p] as i16, pixels[p + 1] as i16, pixels[p + 2] as i16);
            r > 180 && g > 90 && r - g > 17 && g - b > 38
        })
        .count()
}

impl ApplicationHandler<Wake> for Test {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        let root = &mut self.app;
        root.initialize(el, false).unwrap();
        event(root, el, WindowEvent::Focused(true));
        save_as_alias_preserves_external_bytes(root);
        task_host_test::pointer(root, el);
        keyboard_host_test::native_keys(root, el);
        table_host_test::exercise(el, root.proxy.clone());
        code_host_test::exercise(el, root.proxy.clone());
        visual_caret_formats(root, el);
        visual_structural_keys(root, el);
        visual_boundary_keys(root, el);
        visual_blank_clicks(root, el);
        super::history_host_test::exercise(el, root.proxy.clone());
        root.draw().unwrap();

        // A known blank source line has insertion geometry but no baked-in caret
        // pixels: all its pixels come from Skia, not the separate HWND caret.
        let source = root.source_page.as_ref().unwrap();
        let blank = source.projection.line_range(1).unwrap().start;
        let line = App::source_caret(source, blank).unwrap();
        let selection = root.editor.selection();
        root.editor.set_selection(Selection::caret(blank)).unwrap();
        root.draw().unwrap();
        let v = root.viewport().unwrap();
        let pane = v.source.unwrap();
        let top = ((pane.top + line.top) * v.scale).ceil() as usize;
        let bottom = ((pane.top + line.bottom) * v.scale).floor() as usize;
        let left = ((pane.left + line.left) * v.scale).round() as usize;
        let width = root.window.as_ref().unwrap().inner_size().width as usize;
        let pixels = root.surface.as_mut().unwrap().pixels_mut().unwrap();
        assert!(bottom > top);
        for y in top..bottom {
            let p = (y * width + left) * 4;
            assert_eq!(&pixels[p..p + 3], &[255, 255, 255]);
        }
        root.editor.set_selection(selection).unwrap();
        root.draw().unwrap();
        assert_eq!(root.mode, Mode::Split);
        assert_eq!(root.active, Target::Source);

        let start = root.editor.source().find("普通😀").unwrap();
        let selected = Selection {
            anchor: start + "普通😀".len(),
            focus: start,
        };
        root.editor.set_selection(selected).unwrap();
        root.draw().unwrap();
        assert!(root.format_available(MarkdownCommand::Bold));
        assert!(root.format_available(MarkdownCommand::Italic));
        #[cfg(feature = "editor-toolbar")]
        capture_test_frame(root);
        #[cfg(feature = "editor-toolbar")]
        {
            assert!(root.toolbar_state().enabled(Button::Bold));
            assert!(root.toolbar_state().enabled(Button::Italic));
            let bounds = root
                .configured_toolbar(root.viewport().unwrap().width)
                .item(view::builtin(Button::Bold))
                .unwrap()
                .bounds;
            click(root, el, bounds.center_x(), bounds.center_y());
        }
        #[cfg(not(feature = "editor-toolbar"))]
        root.format(MarkdownCommand::Bold);
        assert!(root.editor.source().contains("**普通😀** **粗体**"));
        assert!(root.editor.selection().anchor > root.editor.selection().focus);
        root.history(false);
        assert_eq!(root.editor.source(), self.original);
        assert_eq!(root.editor.selection(), selected);
        root.switch(Mode::Source);
        root.draw().unwrap();
        root.format(MarkdownCommand::Italic);
        assert!(root.editor.source().contains("*普通😀* **粗体**"));
        root.history(false);
        #[cfg(feature = "editor-toolbar")]
        assert!(root.toolbar_state().enabled(Button::InlineCode));
        #[cfg(feature = "editor-toolbar")]
        root.button(Button::Link);
        #[cfg(not(feature = "editor-toolbar"))]
        root.format(MarkdownCommand::Link);
        assert!(root.editor.source().contains("[普通😀](https://)"));
        assert_eq!(
            &root.editor.source()[root.editor.selection().range()],
            "https://"
        );
        root.history(false);
        #[cfg(feature = "editor-toolbar")]
        root.button(Button::BulletList);
        #[cfg(not(feature = "editor-toolbar"))]
        root.format(MarkdownCommand::UnorderedList);
        assert!(root.editor.source().contains("- 普通😀 **粗体**"));
        root.history(false);
        root.switch(Mode::Split);
        root.editor
            .set_selection(Selection::caret(root.editor.editable_start()))
            .unwrap();
        root.draw().unwrap();
        let cls: Vec<u16> = "RICHEDIT50W".encode_utf16().chain(Some(0)).collect();
        assert!(
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW(
                    root.hwnd as _,
                    std::ptr::null_mut(),
                    cls.as_ptr(),
                    std::ptr::null(),
                )
            }
            .is_null()
        );

        // Both independently shaped panes use color font pixels for the same grapheme.
        let emoji = self.original.find('😀').unwrap();
        let span = emoji..emoji + '😀'.len_utf8();
        let source_emoji = glyph(root, Target::Source, span.clone());
        let preview_emoji = glyph(root, Target::Rich, span.clone());
        assert!(colors(root, source_emoji) > 5);
        assert!(colors(root, preview_emoji) > 5);
        let v = root.viewport().unwrap();
        let source = root.source_page.as_ref().unwrap();
        let a = source.layout().unwrap().block_top(0).unwrap();
        let blank = source.layout().unwrap().block_top(1).unwrap();
        let next = source.layout().unwrap().block_top(2).unwrap();
        assert!((blank - a - source.theme.body.line).abs() <= 1.5);
        assert!((next - blank - source.theme.body.line).abs() <= 1.5);

        // Actual app mouse path: divider drag changes both layout widths, never text or caret.
        let saved_selection = root.editor.selection();
        point(root, el, v.area.left, 102.);
        mouse(root, el, ElementState::Pressed);
        assert!(root.divider_drag.is_some());
        assert!(root.drag.is_none());
        point(root, el, 80., 102.);
        root.draw().unwrap();
        let min = root.viewport().unwrap();
        assert!(min.source.unwrap().width() < v.source.unwrap().width());
        assert_eq!(
            root.source_page.as_ref().unwrap().width,
            min.source.unwrap().width()
        );
        assert_eq!(root.page.as_ref().unwrap().width, min.area.width());
        point(root, el, v.width + 100., 102.);
        root.draw().unwrap();
        let max = root.viewport().unwrap();
        assert!(max.area.width() < v.area.width());
        assert_eq!(root.editor.selection(), saved_selection);
        assert_eq!(root.editor.source(), self.original);
        event(root, el, WindowEvent::Focused(false));
        assert!(root.divider_drag.is_none());
        event(root, el, WindowEvent::Focused(true));
        let ratio = root.split_ratio;
        point(root, el, v.area.left, 102.);
        assert_eq!(root.split_ratio, ratio);
        // Restore initial divider using the same drag input, then test unchanged offset in the other pane.
        point(root, el, max.area.left, 102.);
        mouse(root, el, ElementState::Pressed);
        point(root, el, v.area.left, 102.);
        mouse(root, el, ElementState::Released);
        root.draw().unwrap();
        let v = root.viewport().unwrap();
        point(root, el, v.area.left + 40., 115.);
        event(
            root,
            el,
            WindowEvent::MouseWheel {
                device_id: DeviceId::dummy(),
                delta: MouseScrollDelta::LineDelta(0., -4.),
                phase: winit::event::TouchPhase::Moved,
            },
        );
        root.draw().unwrap();
        assert!(root.rich_scroll > 50. && root.source_scroll > 50.);
        assert!(root.scroll_sync.is_none());
        synchronized_scroll(root, el);
        scrollbar_appearance(root, el);
        preview_commands(root, el);
        native_context_menus(root, el);
        read_only_is_orthogonal(root, el);

        // Source and preview selection copy different projections, while the preview cannot mutate.
        let s = Selection {
            anchor: self.original.find("**粗体**").unwrap(),
            focus: self.original.find("**粗体**").unwrap() + "**粗体**".len(),
        };
        root.editor.set_selection(s).unwrap();
        assert_eq!(root.copy_value().as_deref(), Some("**粗体**"));
        click(root, el, preview_emoji.center_x(), preview_emoji.center_y());
        assert_eq!(root.active, Target::Rich);
        assert!(!root.format_available(MarkdownCommand::Bold));
        root.format(MarkdownCommand::Bold);
        event(root, el, WindowEvent::Ime(Ime::Commit("不会写入".into())));
        assert_eq!(root.editor.source(), self.original);
        root.select_everything();
        let copied = root.copy_value().unwrap();
        assert!(copied.contains("本机验证") && copied.contains("粗体") && !copied.contains("**"));

        // An emoji is hit in the source, stays atomic when deleted, and its IME commit is undoable.
        let source_emoji = glyph(root, Target::Source, span.clone());
        click(root, el, source_emoji.right - 0.5, source_emoji.center_y());
        assert_eq!(root.active, Target::Source);
        assert_eq!(root.editor.selection(), Selection::caret(span.end));
        root.delete(false);
        assert!(!root.editor.source().contains('😀'));
        root.history(false);
        assert_eq!(root.editor.source(), self.original);
        root.draw().unwrap();
        let before = root.editor.source().to_owned();
        event(root, el, WindowEvent::Ime(Ime::Enabled));
        event(
            root,
            el,
            WindowEvent::Ime(Ime::Preedit("テ".into(), Some((0, "テ".len())))),
        );
        root.draw().unwrap();
        assert_eq!(root.editor.source(), before);
        event(root, el, WindowEvent::Ime(Ime::Disabled));
        assert_eq!(root.editor.source(), before);
        event(root, el, WindowEvent::Ime(Ime::Commit("late".into())));
        assert_eq!(root.editor.source(), before);

        // A real Windows window-event dispatch with a synthetic focus change:
        // losing focus after preedit clears must still retire the pending commit.
        event(root, el, WindowEvent::Ime(Ime::Enabled));
        event(root, el, WindowEvent::Ime(Ime::Preedit(String::new(), None)));
        event(root, el, WindowEvent::Focused(false));
        event(root, el, WindowEvent::Focused(true));
        event(root, el, WindowEvent::Ime(Ime::Commit("late after focus".into())));
        assert_eq!(root.editor.source(), before);
        commit_ime(root, el, "👩‍💻🇨🇳");
        assert!(root.editor.source().contains("😀👩‍💻🇨🇳"));
        root.delete(false);
        assert!(root.editor.source().contains("😀👩‍💻 **"));
        root.history(false);
        assert!(root.editor.source().contains("👩‍💻🇨🇳"));
        root.history(false);
        assert_eq!(root.editor.source(), before);

        root.switch(Mode::Visual);
        root.editor.set_selection(selected).unwrap();
        root.draw().unwrap();
        assert!(root.format_available(MarkdownCommand::Italic));
        assert!(!root.format_available(MarkdownCommand::Link));
        root.format(MarkdownCommand::Italic);
        assert!(root.editor.source().contains("*普通😀* **粗体**"));
        root.history(false);
        root.editor
            .set_selection(Selection::caret(span.end))
            .unwrap();
        root.draw().unwrap();
        assert!(root.source_page.is_none());
        root.select_everything();
        assert!(root.copy_value().unwrap().contains("目标行"));
        root.line_edge(false, true, false);
        assert_eq!(
            root.editor.selection().focus,
            root.editor.source().find("本机验证").unwrap()
        );
        root.editor
            .set_selection(Selection::caret(span.end))
            .unwrap();
        root.line_edge(false, false, false);
        assert_eq!(root.editor.selection().focus, selected.focus);
        root.draw().unwrap();
        let visual_emoji = glyph(root, Target::Rich, span.clone());
        assert!(colors(root, visual_emoji) > 5);
        let first = root.editor.source().find("粗体").unwrap();
        let second = first + "粗".len();
        let bold = glyph(root, Target::Rich, first..second);
        click(root, el, bold.right - 0.5, bold.center_y());
        assert_eq!(root.editor.selection(), Selection::caret(second));
        commit_ime(root, el, "中👩🏽‍💻");
        assert!(root.editor.source().contains("**粗中👩🏽‍💻体**"));
        root.delete(false);
        assert!(root.editor.source().contains("**粗中体**"));
        root.history(false);
        root.history(false);
        assert_eq!(root.editor.source(), before);

        root.draw().unwrap();
        let table = root.editor.source().find("|a|b|").unwrap();
        let cell = root.rich_position_at(table + 1).unwrap();
        let cell_bounds = root
            .page
            .as_ref()
            .unwrap()
            .layout()
            .unwrap()
            .editor_table_cell_bounds(cell)
            .unwrap();
        let area = root.viewport().unwrap().area;
        click(
            root,
            el,
            area.left + cell_bounds.center_x(),
            area.top + cell_bounds.center_y() - root.rich_scroll,
        );
        assert!(root.blocked.is_none(), "plain table cell is editable");
        let picked = root
            .rich_position_at(root.editor.selection().focus)
            .unwrap();
        assert_eq!(
            (picked.block(), picked.region()),
            (cell.block(), cell.region())
        );

        // A genuine protected hit: the painted code header, not the editable body.
        let fence = root.editor.source().find("```rust").unwrap();
        let code = root.editor.source().find("let value = 42;").unwrap();
        let body = root
            .page
            .as_ref()
            .unwrap()
            .layout()
            .unwrap()
            .editor_code_body_bounds(root.rich_position_at(code).unwrap())
            .unwrap();
        click(
            root,
            el,
            area.left + body.left + 13.,
            area.top + body.top - 3. - root.rich_scroll,
        );
        assert_eq!(root.blocked, Some(fence));
        root.insert("标题不能写入");
        assert_eq!(root.editor.source(), before);
        root.button(Button::SourceAt);
        root.draw().unwrap();
        assert_eq!(root.mode, Mode::Source);
        assert!(root.page.is_none());
        assert_eq!(root.editor.selection(), Selection::caret(fence));
        assert_eq!(
            root.viewport().unwrap().source.unwrap().width(),
            root.viewport().unwrap().width
        );
        let source_color = glyph(root, Target::Source, span.clone());
        assert!(colors(root, source_color) > 5);

        // The following save/reopen round trip still edits the raw table prefix.
        root.editor.set_selection(Selection::caret(table)).unwrap();

        let dir = std::env::current_dir()
            .unwrap()
            .join("target/editor-evidence");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("canvas-editor-probe-{}.md", std::process::id()));
        files::save(&path, &before).unwrap();
        root.insert("原文  ");
        assert!(root.editor.source().contains("原文  |a|b|"));
        let inserted = root.editor.source().to_owned();
        let formatted = inserted.find("原文").unwrap();
        root.editor
            .set_selection(Selection {
                anchor: formatted,
                focus: formatted + "原文".len(),
            })
            .unwrap();
        root.format(MarkdownCommand::Bold);
        assert!(root.editor.source().contains("**原文**  |a|b|"));
        root.history(false);
        assert_eq!(root.editor.source(), inserted);
        files::save(&path, root.editor.source()).unwrap();
        let reopened = Editor::from_utf8(fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            reopened.source().as_bytes(),
            root.editor.source().as_bytes()
        );
        fs::remove_file(&path).unwrap();
        assert!(
            root.editor
                .source()
                .starts_with("\u{feff}# 本机验证\r\n\r\n")
        );
        assert!(root.editor.source().ends_with("\t缩进和尾空格  \r\n\r\n"));
        let saved = root.editor.source().to_owned();
        root.switch(Mode::Visual);
        root.set_read_only(true);
        root.draw().unwrap();
        assert!(root.source_page.is_none());
        assert!(root.page.is_some());
        assert!(!root.editable());
        assert!(!root.toolbar_state().enabled(Button::Save));
        assert!(root.read_navigation(winit::keyboard::NamedKey::PageDown));
        settle(root);
        assert!(root.rich_scroll > 100.);
        assert!(root.read_navigation(winit::keyboard::NamedKey::End));
        settle(root);
        let viewport = root.viewport().unwrap();
        let layout = root.page.as_ref().unwrap().layout().unwrap();
        let content = layout.content_bottom();
        let bottom = root
            .visual_tail_caret(root.editor.source().len())
            .map_or(content, |r| r.bottom.max(content));
        assert_eq!(
            root.rich_scroll,
            (bottom + 32. - viewport.area.height()).max(0.)
        );
        assert!(root.read_navigation(winit::keyboard::NamedKey::Home));
        settle(root);
        assert_eq!(root.rich_scroll, 0.);
        #[cfg(feature = "editor-toolbar")]
        assert!(!root.toolbar_state().enabled(Button::InlineCode));
        root.format(MarkdownCommand::Heading(1));
        root.insert("不能在只读编辑");
        assert!(!root.cut_with(|_| panic!("read-only cut must not write to the clipboard")));
        root.paste_value("不能在只读粘贴");
        root.delete(true);
        root.history(false);
        root.history(true);
        event(
            root,
            el,
            WindowEvent::Ime(Ime::Commit("也不能用输入法写入".into())),
        );
        root.select_everything();
        assert!(root.copy_value().unwrap().contains("本机验证"));
        assert_eq!(root.editor.source(), saved);
        root.set_read_only(false);
        root.switch(Mode::Split);
        root.draw().unwrap();
        assert!(root.page.is_some() && root.source_page.is_some());
        assert_eq!(root.editor.source(), saved);

        // Exercise actual editor dispatch without changing the user's system clipboard.
        let name = "本机验证";
        let at = saved.find(name).unwrap();
        root.editor
            .set_selection(Selection {
                anchor: at,
                focus: at + name.len(),
            })
            .unwrap();
        let before_cut = root.editor.state();
        assert!(!root.cut_with(|text| {
            assert_eq!(text, name);
            Err(std::io::Error::other("test writer refused"))
        }));
        assert_eq!(root.editor.state(), before_cut);
        assert_eq!(root.editor.source(), saved);
        assert!(root.cut_with(|text| {
            assert_eq!(text, name);
            Ok(())
        }));
        assert!(!root.editor.source().contains(name));
        root.history(false);
        assert_eq!(root.editor.source(), saved);
        root.paste_value("剪贴 😀\n下一行");
        assert!(root.editor.source().contains("剪贴 😀\r\n下一行"));
        root.history(false);
        assert_eq!(root.editor.source(), saved);

        // Start the client from outside the provider thread, with the UIA
        // adapter still dormant and a known selected grapheme under Skia.
        assert!(root.toolbar_key(winit::keyboard::NamedKey::F10));
        #[cfg(feature = "editor-toolbar")]
        assert_eq!(root.toolbar_focus, Some(view::builtin(Button::Open)));
        #[cfg(not(feature = "editor-toolbar"))]
        assert_eq!(root.toolbar_focus, Some(view::builtin(Button::View)));
        assert!(root.toolbar_key(winit::keyboard::NamedKey::ArrowRight));
        #[cfg(feature = "editor-toolbar")]
        assert_eq!(root.toolbar_focus, Some(view::builtin(Button::Save)));
        #[cfg(not(feature = "editor-toolbar"))]
        assert_eq!(root.toolbar_focus, Some(view::builtin(Button::Open)));
        assert!(root.toolbar_key(winit::keyboard::NamedKey::Escape));
        assert!(root.toolbar_focus.is_none());
        root.source_scroll = 0.;
        root.rich_scroll = 0.;
        root.reveal = None;
        root.editor.set_selection(selected).unwrap();
        root.draw().unwrap();
        self.uia = Some(native_uia_test::start(
            root.hwnd,
            root.proxy.clone(),
            saved[root.editor.editable_start()..].to_owned(),
        ));
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: Wake) {
        match event {
            Wake::Find(action) => {
                if let Some(test) = &mut self.find_test {
                    if test.action(action) {
                        self.finished = true;
                        el.exit();
                    }
                }
            }
            Wake::Accessibility(request) => {
                self.app.accessibility_event(request);
                self.app.draw().unwrap();
            }
            Wake::Probe(Probe::Visual) => {
                assert_eq!(
                    self.app.editor.source(),
                    format!("\u{feff}{}", native_uia_test::EDITED.replace('\n', "\r\n"))
                );
                self.app.switch(Mode::Visual);
                let at = self.app.editor.source().find('😀').unwrap();
                self.app.editor.set_selection(Selection::caret(at)).unwrap();
                self.app.draw().unwrap();
            }
            Wake::Probe(Probe::LongVisual) => {
                self.app.switch(Mode::Visual);
                self.app.draw().unwrap();
            }
            Wake::Probe(Probe::LongSplit) => {
                self.app.switch(Mode::Split);
                self.app.set_active(Target::Source);
                self.app.draw().unwrap();
            }
            #[cfg(feature = "editor-toolbar")]
            Wake::Probe(Probe::Configured) => configured_toolbar_host(&mut self.app, el),
            #[cfg(feature = "editor-toolbar")]
            Wake::Probe(Probe::Empty) => {
                use jade_markdown::editor::toolbar::{
                    CustomButtonId, ToolbarConfig, ToolbarItemId,
                };
                // COM may signal the control before its posted action reaches
                // winit, so activate the empty layout only after dispatch.
                if self.app.custom_dispatch.len() < 3 {
                    let _ = self.app.proxy.send_event(Wake::Probe(Probe::Empty));
                    return;
                }
                assert_eq!(self.app.custom_dispatch, [CustomButtonId(7); 3]);
                self.app
                    .set_toolbar_config(ToolbarConfig::new(vec![]).unwrap());
                self.app.draw().unwrap();
                let v = self.app.viewport().unwrap();
                assert_eq!((v.toolbar_height, v.area.top), (0., 0.));
                assert!(!self.app.toolbar_key(winit::keyboard::NamedKey::F10));
                assert!(self.app.toolbar_focus.is_none());
                self.app
                    .activate_control(ToolbarItemId::Custom(CustomButtonId(7)));
                assert_eq!(self.app.custom_dispatch.len(), 3);
            }
            Wake::Probe(Probe::Finish) => {
                self.uia.take().unwrap().join().unwrap();
                self.find_test = Some(super::find_panel::tests::FindTest::new(el, self.app.proxy.clone()));
            }
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

fn save_as_alias_preserves_external_bytes(root: &mut App) {
    let base = std::env::temp_dir().join(format!(
        "jade-save-as-native-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir(self.0.join("alias"));
            let _ = fs::remove_file(self.0.join("real/jade.md"));
            let _ = fs::remove_file(self.0.join("real/new.md"));
            let _ = fs::remove_file(self.0.join("hard.md"));
            let _ = fs::remove_file(self.0.join("copy.md"));
            let _ = fs::remove_dir(self.0.join("real"));
            let _ = fs::remove_dir(&self.0);
        }
    }
    fs::create_dir(&base).unwrap();
    let _fixture = Fixture(base.clone());
    let real = base.join("real");
    fs::create_dir(&real).unwrap();
    let file = real.join("jade.md");
    let alias = base.join("alias");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&alias)
        .arg(&real)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let original = "first\r\n";
    let external = "other\r\n";
    fs::write(&file, original).unwrap();
    let hard = base.join("hard.md");
    fs::hard_link(&file, &hard).unwrap();
    let old_file = root.file.replace(file.clone());
    let old_snapshot = root
        .file_snapshot
        .replace(files::FileSnapshot::read(&file).unwrap().1);
    let old_editor = std::mem::replace(&mut root.editor, Editor::new(original.into()));
    let old_notice = std::mem::take(&mut root.notice);
    root.editor
        .set_selection(Selection::caret(original.len()))
        .unwrap();
    root.editor.insert_source("dirty").unwrap();
    let selection = root.editor.selection();
    let revision = root.editor.revision();
    let draft = root.editor.source().to_owned();
    fs::write(&file, external).unwrap();
    for path in [alias.join("jade.md"), file.with_file_name("JADE.md"), hard.clone()] {
        assert_eq!(fs::read(&path).unwrap(), external.as_bytes());
        assert!(!root.persist_selected(path.clone()), "overwrote Save As alias {path:?}");
        assert_eq!(fs::read(&file).unwrap(), external.as_bytes());
        assert_eq!(fs::read(&path).unwrap(), external.as_bytes());
        assert_eq!(root.file.as_deref(), Some(file.as_path()));
        assert!(root.editor.is_dirty());
        assert!(root.editor.can_undo());
        assert_eq!(root.editor.selection(), selection);
        assert_eq!(root.editor.revision(), revision);
        assert_eq!(root.editor.source(), draft);
        assert_eq!(fs::read_dir(&real).unwrap().count(), 1, "stray save temp file");
    }
    // A different process can publish a new ID by replacing the original directory entry.
    let new = real.join("new.md");
    fs::write(&new, b"reset\r\n").unwrap();
    fs::rename(&new, &file).unwrap();
    assert!(!root.persist_selected(alias.join("jade.md")));
    assert_eq!(fs::read(&file).unwrap(), b"reset\r\n");
    assert!(!root.persist_selected(hard.clone()));
    assert_eq!(fs::read(&hard).unwrap(), external.as_bytes());

    fs::remove_file(&file).unwrap();
    assert!(!root.persist_selected(alias.join("jade.md")));
    assert!(!file.exists());
    assert!(root.editor.is_dirty());
    assert_eq!(root.editor.source(), draft);

    let copy = base.join("copy.md");
    assert!(root.persist_selected(copy.clone()));
    assert_eq!(fs::read(&copy).unwrap(), draft.as_bytes());
    assert!(!file.exists());
    assert_eq!(fs::read(&hard).unwrap(), external.as_bytes());
    assert!(!root.editor.is_dirty());
    root.editor = old_editor;
    root.file = old_file;
    root.file_snapshot = old_snapshot;
    root.notice = old_notice;
    root.update_title();
}
