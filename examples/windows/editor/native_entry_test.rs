//! A real hidden Windows HWND, Skia/GDI surface and the app event handler.
//! Input events here do not move the desktop cursor or test an installed IME's candidate UI.
use super::*;
use crate::view::Button;
use jade_markdown::skia::Rect;
use std::ops::Range;
use winit::event::Ime;
use winit::{
    dpi::PhysicalPosition, event::DeviceId, platform::windows::EventLoopBuilderExtWindows,
};

#[test]
fn native_entry_uses_one_renderer_for_source_preview_and_visual() {
    let original = "\u{feff}# 本机验证\r\n\r\n普通😀 **粗体**。\n\n|a|b|\n|-|-|\n|1|2|  \n\n"
        .to_owned()
        + &"另外一段 Markdown。\n\n".repeat(90)
        + "\t缩进和尾空格  \r\n\r\n";
    let el = EventLoop::<Wake>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut test = Test {
        app: App::new(Editor::new(original.clone()), None, el.create_proxy()),
        original,
        finished: false,
    };
    el.run_app(&mut test).unwrap();
    assert!(test.finished);
}

struct Test {
    app: App,
    original: String,
    finished: bool,
}

fn event(root: &mut App, el: &ActiveEventLoop, event: WindowEvent) {
    let id = root.window.as_ref().unwrap().id();
    root.window_event(el, id, event);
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
        root.draw().unwrap();

        let mut native = root.native_caret.take().unwrap();
        native.test_win32_caret(|| root.surface.as_mut().unwrap().present());
        root.native_caret = Some(native);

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
        let cls: Vec<u16> = "RICHEDIT50W".encode_utf16().chain(Some(0)).collect();
        assert!(unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW(
                root.hwnd as _,
                std::ptr::null_mut(),
                cls.as_ptr(),
                std::ptr::null(),
            )
        }
        .is_null());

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
        assert!(root.rich_scroll > 50.);
        assert_eq!(root.source_scroll, 0.);
        root.rich_scroll = 0.;
        root.draw().unwrap();

        // Source and preview selection copy different projections, while the preview cannot mutate.
        let s = Selection {
            anchor: self.original.find("**粗体**").unwrap(),
            focus: self.original.find("**粗体**").unwrap() + "**粗体**".len(),
        };
        root.editor.set_selection(s).unwrap();
        assert_eq!(root.copy_value().as_deref(), Some("**粗体**"));
        click(root, el, preview_emoji.center_x(), preview_emoji.center_y());
        assert_eq!(root.active, Target::Rich);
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
        event(
            root,
            el,
            WindowEvent::Ime(Ime::Preedit("テ".into(), Some((0, "テ".len())))),
        );
        root.draw().unwrap();
        assert_eq!(root.editor.source(), before);
        event(root, el, WindowEvent::Ime(Ime::Disabled));
        assert_eq!(root.editor.source(), before);
        event(root, el, WindowEvent::Ime(Ime::Commit("👩‍💻🇨🇳".into())));
        assert!(root.editor.source().contains("😀👩‍💻🇨🇳"));
        root.delete(false);
        assert!(root.editor.source().contains("😀👩‍💻 **"));
        root.history(false);
        assert!(root.editor.source().contains("👩‍💻🇨🇳"));
        root.history(false);
        assert_eq!(root.editor.source(), before);

        root.switch(Mode::Visual);
        root.draw().unwrap();
        assert!(root.source_page.is_none());
        let visual_emoji = glyph(root, Target::Rich, span.clone());
        assert!(colors(root, visual_emoji) > 5);
        let first = root.editor.source().find("粗体").unwrap();
        let second = first + "粗".len();
        let bold = glyph(root, Target::Rich, first..second);
        click(root, el, bold.right - 0.5, bold.center_y());
        assert_eq!(root.editor.selection(), Selection::caret(second));
        event(root, el, WindowEvent::Ime(Ime::Commit("中👩🏽‍💻".into())));
        assert!(root.editor.source().contains("**粗中👩🏽‍💻体**"));
        root.delete(false);
        assert!(root.editor.source().contains("**粗中体**"));
        root.history(false);
        root.history(false);
        assert_eq!(root.editor.source(), before);

        root.draw().unwrap();
        let table = root.editor.source().find("|a|b|").unwrap();
        let page = root.page.as_ref().unwrap();
        let block = page.projection.block_at_source(table).unwrap();
        let positions = page.layout().unwrap().block_bounds(block).unwrap();
        let area = root.viewport().unwrap().area;
        click(
            root,
            el,
            area.left + 50.,
            area.top + positions.start + 8. - root.rich_scroll,
        );
        assert_eq!(root.blocked, Some(table));
        root.button(Button::SourceAt);
        root.draw().unwrap();
        assert_eq!(root.mode, Mode::Source);
        assert!(root.page.is_none());
        assert_eq!(
            root.viewport().unwrap().source.unwrap().width(),
            root.viewport().unwrap().width
        );
        let source_color = glyph(root, Target::Source, span.clone());
        assert!(colors(root, source_color) > 5);
        assert_eq!(root.editor.selection(), Selection::caret(table));

        let dir = std::env::current_dir()
            .unwrap()
            .join("target/editor-evidence");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("canvas-editor-probe-{}.md", std::process::id()));
        files::save(&path, &before).unwrap();
        root.insert("原文  ");
        assert!(root.editor.source().contains("原文  |a|b|"));
        files::save(&path, root.editor.source()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), root.editor.source().as_bytes());
        assert!(root
            .editor
            .source()
            .starts_with("\u{feff}# 本机验证\r\n\r\n"));
        assert!(root.editor.source().ends_with("\t缩进和尾空格  \r\n\r\n"));
        // The real HWND owns the normal UIA provider; simulate a client request
        // without invoking or changing the user's installed screen reader.
        root.accessibility_event(Request::Initialize);
        root.draw().unwrap();
        let input_id = root
            .accessibility
            .as_ref()
            .unwrap()
            .source_input_id()
            .unwrap();
        let saved = root.editor.source().to_owned();
        let replace = || {
            Request::Action(accesskit::ActionRequest {
                action: accesskit::Action::SetValue,
                target_tree: accesskit::TreeId::ROOT,
                target_node: input_id,
                data: Some(accesskit::ActionData::Value("无障碍😀\n".into())),
            })
        };
        root.accessibility_event(replace());
        assert_eq!(root.editor.source(), "\u{feff}无障碍😀\n");
        root.history(false);
        assert_eq!(root.editor.source(), saved);
        root.switch(Mode::ReadOnly);
        root.draw().unwrap();
        assert!(root.source_page.is_none());
        assert!(root.page.is_some());
        assert!(!root.editable());
        assert!(!root.toolbar_state().enabled(Button::Save));
        root.insert("不能在只读编辑");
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
        assert!(root
            .accessibility
            .as_ref()
            .unwrap()
            .source_input_id()
            .is_none());
        root.accessibility_event(replace());
        assert_eq!(root.editor.source(), saved);
        root.switch(Mode::Split);
        root.draw().unwrap();
        assert!(root.page.is_some() && root.source_page.is_some());
        assert_eq!(root.editor.source(), saved);
        self.finished = true;
        el.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}
