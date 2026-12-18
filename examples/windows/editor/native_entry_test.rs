//! Real hidden HWND + Rich Edit + GDI/Skia frame. IME events are injected into the
//! application path; this does not claim an installed IME's candidate window was tested.
use super::*;
use winit::platform::windows::EventLoopBuilderExtWindows;

#[test]
fn native_entry_preserves_source_while_switching_and_composing() {
    let original = "\u{feff}# 本机验证\r\n\r\n普通😀 **粗体**。\n\n|a|b|\n|-|-|\n|1|2|  \n";
    let el = EventLoop::<Wake>::with_user_event()
        .with_any_thread(true)
        .build()
        .unwrap();
    let mut test = Test {
        app: App::new(Editor::new(original.into()), None, el.create_proxy()),
        finished: false,
    };
    el.run_app(&mut test).unwrap();
    assert!(test.finished);
}

struct Test {
    app: App,
    finished: bool,
}

impl ApplicationHandler<Wake> for Test {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        let root = &mut self.app;
        root.initialize(el, false).unwrap();
        root.draw().unwrap();
        let control = root.source_control.as_ref().unwrap();
        assert!(control.shown());
        let (text, _) = control.read().unwrap();
        assert_eq!(text, normalized_source(root.editor.source()).as_ref());
        let new = text.replacen("本机验证", "分栏验证", 1);
        let index = new.find("\n").unwrap();
        control.set(&new, Selection::caret(index)).unwrap();
        assert!(root.sync_source());
        assert!(root
            .editor
            .source()
            .starts_with("\u{feff}# 分栏验证\r\n\r\n"));
        root.draw().unwrap();
        assert!(
            root.page
                .as_ref()
                .unwrap()
                .layout()
                .unwrap()
                .content_bottom()
                > 40.
        );
        root.switch(Mode::Visual);
        assert!(!root.source_control.as_ref().unwrap().shown());
        root.draw().unwrap();
        let first = root.editor.source().find("粗体").unwrap();
        let second = first + "粗".len();
        let page = root.page.as_ref().unwrap();
        let plain = page.projection.reader();
        let preview = plain.selected_text(plain.full_selection().unwrap());
        assert!(
            preview.contains("分栏验证") && preview.contains("粗体") && !preview.contains("**")
        );
        let a = page
            .projection
            .position_at(first)
            .unwrap()
            .reader_position(0)
            .unwrap();
        let b = page
            .projection
            .position_at(second)
            .unwrap()
            .reader_position(0)
            .unwrap();
        let box_ = page
            .layout()
            .unwrap()
            .selection_rects(a, b)
            .into_iter()
            .next()
            .unwrap();
        let bounds = root.viewport().unwrap().area;
        root.pointer = [
            bounds.left + box_.center_x() + box_.width() * 0.25,
            bounds.top + box_.center_y() - root.scroll,
        ];
        root.click();
        assert_eq!(root.editor.selection(), Selection::caret(second));
        let before = root.editor.source().to_owned();
        root.ime(Ime::Preedit("テ".into(), Some((0, "テ".len()))));
        root.draw().unwrap();
        assert_eq!(root.editor.source(), before);
        root.ime(Ime::Disabled);
        assert_eq!(root.editor.source(), before);
        root.ime(Ime::Preedit("中".into(), None));
        root.ime(Ime::Commit("中".into()));
        assert!(root.editor.source().contains("**粗中体**"));
        root.history(false);
        assert_eq!(root.editor.source(), before);
        root.history(true);
        assert!(root.editor.source().contains("**粗中体**"));
        root.draw().unwrap();
        let table = root.editor.source().find("|a|b|").unwrap();
        let page = root.page.as_ref().unwrap();
        let block = page.projection.block_at_source(table).unwrap();
        assert!(!page.projection.editable(block));
        let r = page.layout().unwrap().block_bounds(block).unwrap();
        let bounds = root.viewport().unwrap().area;
        root.pointer = [bounds.left + 50., bounds.top + r.start + 8. - root.scroll];
        root.click();
        assert_eq!(root.blocked, Some(table));
        assert!(!root.source_control.as_ref().unwrap().shown());
        root.button(Button::SourceAt);
        assert!(root.source_control.as_ref().unwrap().shown());
        assert_eq!(root.editor.selection(), Selection::caret(table));
        let (text, _) = root.source_control.as_ref().unwrap().read().unwrap();
        assert!(text.contains("**粗中体**"));
        let dir = std::env::current_dir()
            .unwrap()
            .join("target/editor-evidence");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("native-probe-{}.md", std::process::id()));
        // Verify both fresh save and replacing the already existing destination.
        files::save(&path, &before).unwrap();
        files::save(&path, root.editor.source()).unwrap();
        assert_eq!(fs::read(&path).unwrap(), root.editor.source().as_bytes());
        assert!(fs::read_to_string(&path)
            .unwrap()
            .starts_with("\u{feff}# 分栏验证\r\n\r\n"));
        self.finished = true;
        el.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}
