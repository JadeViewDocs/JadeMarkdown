use super::{
    files,
    surface::Surface,
    view::{self, Page, Viewport},
};
use jade_markdown::{
    ParseOptions, Renderer, TextPosition, Theme,
    accessibility::windows::Request,
    editor::{
        Editor, EditorPresentation, EditorScrollbarStyle, EditorViewUpdates, Selection,
        SourceDocument, VisualDocument,
    },
    platform::windows::caret::NativeCaret,
    skia::{Font, FontMgr, FontStyle},
};
use std::{error::Error, path::PathBuf, sync::Arc};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDNO, IDYES, MB_DEFBUTTON3, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNOCANCEL, MessageBoxW,
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    keyboard::ModifiersState,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowId},
};

#[path = "accessibility.rs"]
mod accessibility;
#[path = "context_menu.rs"]
mod context_menu;
#[path = "find_native.rs"]
mod find_native;
#[path = "find_panel.rs"]
mod find_panel;
#[path = "frame.rs"]
mod frame;
#[path = "ime.rs"]
mod ime;
#[path = "input.rs"]
mod input;
#[path = "key_gestures.rs"]
mod key_gestures;
#[path = "object_properties.rs"]
mod object_properties;
#[path = "outline.rs"]
mod outline;
#[path = "render_actions.rs"]
mod render_actions;
#[path = "split_scroll.rs"]
mod split_scroll;
#[path = "view_menu.rs"]
mod view_menu;
use frame::positions;

const SAMPLE: &str = include_str!("sample.md");

pub use jade_markdown::editor::EditorView as Mode;
pub(super) const UI_LANGUAGE: jade_markdown::editor::EditorLanguage =
    jade_markdown::editor::EditorLanguage::SimplifiedChinese;

pub enum Wake {
    Accessibility(Request),
    Find(find_panel::FindAction),
    #[cfg(test)]
    Probe(native_uia_test::Probe),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Target {
    Source,
    Rich,
}

enum Drag {
    Preview(TextPosition),
    Edit(Target, usize),
}

#[derive(Clone, Copy)]
struct Presented {
    projection: Viewport,
    revision: u64,
    rich: Option<(u64, f32)>,
    source: Option<(u64, f32)>,
}

struct App {
    find: find_panel::FindUi,
    // Drop the UIA subclass and window resources before destroying the HWND.
    accessibility: Option<accessibility::Bridge>,
    native_caret: Option<NativeCaret>,
    surface: Option<Surface>,
    window: Option<Arc<Window>>,
    proxy: EventLoopProxy<Wake>,
    #[cfg(test)]
    typing_test_time: Option<std::time::Duration>,
    hwnd: isize,
    file: Option<PathBuf>,
    file_snapshot: Option<files::FileSnapshot>,
    editor: Editor,
    renderer: Renderer,
    presentation: EditorPresentation,
    page: Option<Page<Arc<VisualDocument>>>,
    outline: Option<outline::OutlineSnapshot>,
    outline_jump: Option<outline::HeadingJump>,
    document_serial: u64,
    source_page: Option<Page<SourceDocument>>,
    displayed: Option<Presented>,
    generation: u64,
    mode: Mode,
    view_updates: EditorViewUpdates,
    context_epoch: u64,
    context_menus: jade_markdown::editor::context_menu::ContextMenuRequests,
    active: Target,
    // Restore a caret inside source-only syntax if a mode round trip did not edit or move it.
    mode_anchor: Option<(u64, Selection, Selection)>,
    rich_scroll: f32,
    source_scroll: f32,
    reveal: Option<usize>,
    pointer: [f32; 2],
    click_sequence: key_gestures::ClickSequence,
    mods: ModifiersState,
    drag: Option<Drag>,
    pressed_button: Option<view::ControlId>,
    toolbar_hover: Option<view::ControlId>,
    toolbar_focus: Option<view::ControlId>,
    open_menu: Option<view::ControlId>,
    #[cfg(feature = "editor-toolbar")]
    toolbar_config: jade_markdown::editor::toolbar::ToolbarConfig,
    #[cfg(not(feature = "editor-toolbar"))]
    shell_toolbar: bool,
    #[cfg(all(test, feature = "editor-toolbar"))]
    custom_dispatch: Vec<jade_markdown::editor::toolbar::CustomButtonId>,
    #[cfg(feature = "editor-toolbar")]
    format_buttons: std::cell::Cell<Option<(input::FormatStamp, input::FormatButtons)>>,
    drag_after_scroll: bool,
    scrollbar_style: EditorScrollbarStyle,
    scroll_drag: Option<split_scroll::ScrollDrag>,
    scroll_sync: Option<split_scroll::ScrollSync>,
    scroll_to_end: Option<Target>,
    last_scroll_leader: Target,
    split_ratio: f32,
    divider_drag: Option<f32>,
    preview_selection: Option<(TextPosition, TextPosition)>,
    blocked: Option<usize>,
    preedit: ime::Session,
    render_press: Option<render_actions::PressedRenderAction>,
    copy_hover: Option<usize>,
    #[cfg(test)]
    render_evidence: Vec<jade_markdown::Event>,
    #[cfg(test)]
    context_menu_probe: Option<context_menu::PendingContextMenu>,
    #[cfg(test)]
    context_link_evidence: Vec<String>,
    font: Font,
    notice: String,
    error: Option<String>,
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let mut hide_toolbar = false;
    let mut hide_scrollbar = false;
    let file = std::env::args_os()
        .skip(1)
        .filter(|arg| {
            if arg == "--no-toolbar" {
                hide_toolbar = true;
                false
            } else if arg == "--no-scrollbar" {
                hide_scrollbar = true;
                false
            } else {
                true
            }
        })
        .map(PathBuf::from)
        .collect::<Vec<_>>()
        .into_iter()
        .next();
    let (editor, file_snapshot) = match &file {
        Some(path) => {
            let (bytes, snapshot) = files::FileSnapshot::read(path)?;
            (Editor::from_utf8(bytes)?, Some(snapshot))
        }
        None => (Editor::new(SAMPLE.into()), None),
    };
    if editor.source().contains('\0') {
        return Err("The editor cannot open files containing NUL.".into());
    }
    let event_loop = EventLoop::<Wake>::with_user_event().build()?;
    let mut app = App::new(editor, file, event_loop.create_proxy());
    app.file_snapshot = file_snapshot;
    if hide_toolbar {
        #[cfg(feature = "editor-toolbar")]
        app.set_toolbar_config(jade_markdown::editor::toolbar::ToolbarConfig::new(
            Vec::new(),
        )?);
        #[cfg(not(feature = "editor-toolbar"))]
        {
            app.shell_toolbar = false;
        }
    }
    if hide_scrollbar {
        app.set_scrollbar_style(EditorScrollbarStyle::hidden());
    }
    event_loop.run_app(&mut app)?;
    if let Some(error) = app.error {
        return Err(error.into());
    }
    Ok(())
}

fn ui_font() -> Font {
    let mgr = FontMgr::default();
    mgr.match_family_style("Microsoft YaHei UI", FontStyle::normal())
        .or_else(|| mgr.match_family_style("Segoe UI", FontStyle::normal()))
        .map_or_else(Font::default, |face| Font::new(face, 13.))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn fatal(message: &str) {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(message).as_ptr(),
            wide("JadeMarkdown Editor").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

impl App {
    fn new(editor: Editor, file: Option<PathBuf>, proxy: EventLoopProxy<Wake>) -> Self {
        // The host can supply the very same configured Renderer and reader Theme.
        let mut theme = Theme::light();
        theme.code_title.enabled = true;
        theme.code_copy.enabled = true;
        Self::with_rendering(
            editor,
            file,
            proxy,
            Renderer::default(),
            EditorPresentation::new(theme, ParseOptions::default()),
        )
    }

    fn with_rendering(
        editor: Editor,
        file: Option<PathBuf>,
        proxy: EventLoopProxy<Wake>,
        renderer: Renderer,
        presentation: EditorPresentation,
    ) -> Self {
        Self {
            find: Default::default(),
            accessibility: None,
            native_caret: None,
            surface: None,
            window: None,
            proxy,
            #[cfg(test)]
            typing_test_time: None,
            hwnd: 0,
            file,
            file_snapshot: None,
            editor,
            renderer,
            presentation,
            page: None,
            outline: None,
            outline_jump: None,
            document_serial: 0,
            source_page: None,
            displayed: None,
            generation: 0,
            mode: Mode::Split,
            view_updates: EditorViewUpdates::default(),
            context_epoch: 0,
            context_menus: Default::default(),
            active: Target::Source,
            mode_anchor: None,
            rich_scroll: 0.,
            source_scroll: 0.,
            reveal: None,
            pointer: [0., 0.],
            click_sequence: key_gestures::ClickSequence::default(),
            mods: ModifiersState::empty(),
            drag: None,
            pressed_button: None,
            toolbar_hover: None,
            toolbar_focus: None,
            open_menu: None,
            #[cfg(feature = "editor-toolbar")]
            toolbar_config: Default::default(),
            #[cfg(not(feature = "editor-toolbar"))]
            shell_toolbar: true,
            #[cfg(all(test, feature = "editor-toolbar"))]
            custom_dispatch: Vec::new(),
            #[cfg(feature = "editor-toolbar")]
            format_buttons: std::cell::Cell::new(None),
            drag_after_scroll: false,
            scrollbar_style: EditorScrollbarStyle::default(),
            scroll_drag: None,
            scroll_sync: None,
            scroll_to_end: None,
            last_scroll_leader: Target::Source,
            split_ratio: 0.49,
            divider_drag: None,
            preview_selection: None,
            blocked: None,
            preedit: ime::Session::default(),
            render_press: None,
            copy_hover: None,
            #[cfg(test)]
            render_evidence: Vec::new(),
            #[cfg(test)]
            context_menu_probe: None,
            #[cfg(test)]
            context_link_evidence: Vec::new(),
            font: ui_font(),
            notice: String::new(),
            error: None,
        }
    }

    fn set_scrollbar_style(&mut self, style: EditorScrollbarStyle) {
        self.scrollbar_style = style;
        self.scroll_drag = None;
        self.update_cursor();
        self.redraw();
    }

    fn initialize(&mut self, el: &ActiveEventLoop, visible: bool) -> Result<(), Box<dyn Error>> {
        let window = Arc::new(
            el.create_window(
                Window::default_attributes()
                    .with_title("JadeMarkdown Editor")
                    .with_inner_size(LogicalSize::new(1120., 760.))
                    .with_min_inner_size(LogicalSize::new(530., 360.))
                    .with_visible(false),
            )?,
        );
        let RawWindowHandle::Win32(handle) = window.window_handle()?.as_raw() else {
            return Err("A Win32 window is required".into());
        };
        self.hwnd = handle.hwnd.get();
        // The app owns this HWND and drops the adapter before the window.
        self.native_caret = Some(unsafe { NativeCaret::new(handle.hwnd) });
        self.accessibility = Some(accessibility::Bridge::new(handle.hwnd, self.proxy.clone()));
        self.surface = Some(Surface::new(window.clone(), self.hwnd)?);
        self.window = Some(window.clone());
        window.set_ime_allowed(false);
        self.update_title();
        if visible {
            window.set_visible(true);
        }
        window.request_redraw();
        Ok(())
    }

    fn viewport(&self) -> Option<Viewport> {
        let window = self.window.as_ref()?;
        let s = window.inner_size();
        Some(Viewport::new(
            self.mode,
            s.width,
            s.height,
            window.scale_factor() as f32,
            self.split_ratio,
            self.toolbar_height(),
        ))
    }

    fn update_title(&self) {
        if let Some(window) = &self.window {
            let name = self
                .file
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("Untitled");
            let mark = if self.editor.is_dirty() { " *" } else { "" };
            window.set_title(&format!(
                "JadeMarkdown Editor | {name}{mark} | {}",
                self.mode.label(UI_LANGUAGE)
            ));
        }
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn set_active(&mut self, target: Target) {
        if self.active != target {
            self.editor.end_typing_group();
            self.context_epoch = self.context_epoch.wrapping_add(1);
            self.active = target;
            self.clear_caret();
            self.sync_ime();
        }
    }

    fn clear_caret(&mut self) {
        if let Some(caret) = &mut self.native_caret {
            caret.clear();
        }
    }

    fn source_focused(&self) -> bool {
        self.mode.has_source() && self.active == Target::Source
    }

    fn editing_source(&self) -> bool {
        !self.editor.is_read_only() && self.source_focused()
    }

    fn rendered_read_only(&self) -> bool {
        self.editor.is_read_only() || self.mode.rich_read_only()
    }

    fn editable(&self) -> bool {
        !self.editor.is_read_only()
            && (self.source_focused() || (self.mode == Mode::Visual && self.blocked.is_none()))
    }

    fn set_read_only(&mut self, value: bool) {
        if self.editor.is_read_only() == value {
            return;
        }
        self.context_epoch = self.context_epoch.wrapping_add(1);
        self.editor.set_read_only(value);
        self.clear_caret();
        self.sync_ime();
        self.update_title();
        self.redraw();
    }

    fn toolbar_height(&self) -> f32 {
        #[cfg(feature = "editor-toolbar")]
        return self.toolbar_config.height();
        #[cfg(not(feature = "editor-toolbar"))]
        if self.shell_toolbar { 46. } else { 0. }
    }

    #[cfg(feature = "editor-toolbar")]
    pub(super) fn set_toolbar_config(
        &mut self,
        config: jade_markdown::editor::toolbar::ToolbarConfig,
    ) {
        self.prepare_scroll_reflow();
        self.set_toolbar_focus(None);
        self.toolbar_hover = None;
        self.pressed_button = None;
        self.open_menu = None;
        self.toolbar_config = config;
        if let Some(bridge) = &mut self.accessibility {
            bridge.invalidate_toolbar();
        }
        self.displayed = None;
        self.redraw();
    }

    fn changed(&mut self) {
        self.reveal = self.editable().then_some(self.editor.selection().focus);
        self.preview_selection = None;
        self.outline = None;
        self.outline_jump = None;
        self.displayed = None;
        self.blocked = None;
        self.sync_ime();
        self.notice.clear();
        self.update_title();
        self.redraw();
    }

    fn switch(&mut self, mode: Mode) {
        if mode == self.mode {
            return;
        }
        if self.preedit.is_some() {
            self.notice = "请先完成输入法选词。".into();
            self.redraw();
            return;
        }
        self.clear_caret();
        self.context_epoch = self.context_epoch.wrapping_add(1);
        self.editor.end_typing_group();
        self.editor.clear_visual_typing();
        self.toolbar_focus = None;
        let previous = self.mode;
        let blocked = self.blocked.take();
        let jump = if mode.has_source() { blocked } else { None };
        let viewport_anchor = if jump.is_none() {
            self.committed_scroll_waypoint()
        } else {
            None
        };
        self.mode = mode;
        if mode.has_source() {
            let anchor = self.mode_anchor.take();
            if let Some(at) = jump {
                let _ = self.editor.set_selection(Selection::caret(at));
            } else if let Some((revision, original, projected)) = anchor {
                if self.editor.revision() == revision && self.editor.selection() == projected {
                    let _ = self.editor.set_selection(original);
                }
            }
            self.set_active(Target::Source);
        } else if mode == Mode::Visual {
            let original = self.editor.selection();
            let projection = self.ensure_visual_projection();
            let resolve = |at| {
                (projection.table_position_at(&self.editor, at).is_some()
                    || projection.code_position_at(&self.editor, at).is_some()
                    || projection.position_at(at).is_some()).then_some(at)
                    .or_else(|| {
                        projection
                            .nearest_position(at)
                            .and_then(|p| projection.source_at(p, false))
                    })
                    .unwrap_or(at)
            };
            let mapped = Selection {
                anchor: resolve(original.anchor),
                focus: resolve(original.focus),
            };
            if self.editor.set_selection(mapped).is_ok() {
                self.mode_anchor = Some((self.editor.revision(), original, mapped));
            }
            self.set_active(Target::Rich);
        } else {
            self.set_active(Target::Rich);
        }
        self.sync_ime();
        self.reveal =
            (viewport_anchor.is_none() && self.editable()).then_some(self.editor.selection().focus);
        if !(previous.rich_read_only() && mode.rich_read_only()) {
            self.preview_selection = None;
        }
        self.displayed = None;
        self.drag = None;
        self.render_press = None;
        self.drag_after_scroll = false;
        self.divider_drag = None;
        self.scroll_drag = None;
        self.scroll_to_end = None;
        self.outline_jump = None;
        self.scroll_sync = viewport_anchor.map(|point| split_scroll::ScrollSync::Reflow {
            revision: self.editor.revision(),
            point,
        });
        if mode == Mode::Split && self.scroll_sync.is_none() {
            self.request_scroll_sync(if previous.has_source() {
                Target::Source
            } else {
                Target::Rich
            });
        }
        self.update_cursor();
        self.update_title();
        self.redraw();
    }

    fn confirm_leaving_document(&mut self) -> bool {
        if self.preedit.is_some() {
            return false;
        }
        if !self.editor.is_dirty() {
            return true;
        }
        let button = unsafe {
            MessageBoxW(
                self.hwnd as _,
                wide(
                    "文档有未保存的更改。\n\n是：保存后继续\n否：不保存并继续\n取消：留在当前文档",
                )
                .as_ptr(),
                wide("JadeMarkdown Editor").as_ptr(),
                MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON3,
            )
        };
        let decision = match button {
            IDYES => files::UnsavedChoice::Save,
            IDNO => files::UnsavedChoice::Discard,
            _ => files::UnsavedChoice::Cancel,
        };
        // This is an explicit request to persist edits made before locking.
        decision.may_leave(|| self.persist_document(false))
    }

    fn open(&mut self) {
        if self.preedit.is_some() {
            return;
        }
        let Some(path) = files::open_dialog(self.window.as_deref()) else {
            return;
        };
        if !self.confirm_leaving_document() {
            return;
        }
        let loaded = files::FileSnapshot::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|(bytes, snapshot)| {
                let editor = Editor::from_utf8(bytes).map_err(|e| e.to_string())?;
                Ok((editor, snapshot))
            });
        match loaded {
            Ok((mut editor, snapshot)) if !editor.source().contains('\0') => {
                editor.set_read_only(self.editor.is_read_only());
                self.file = Some(path);
                self.file_snapshot = Some(snapshot);
                self.editor = editor;
                self.document_serial = self.document_serial.wrapping_add(1);
                self.outline = None;
                self.outline_jump = None;
                #[cfg(feature = "editor-toolbar")]
                self.format_buttons.set(None);
                self.mode_anchor = None;
                self.page = None;
                self.source_page = None;
                self.rich_scroll = 0.;
                self.source_scroll = 0.;
                self.changed();
            }
            Ok(_) => self.notice = "This file contains NUL and was not opened.".into(),
            Err(error) => self.notice = error,
        }
        self.redraw();
    }

    fn save(&mut self, choose: bool) {
        if !self.editor.is_read_only() {
            self.persist_document(choose);
        }
    }

    fn persist_document(&mut self, choose: bool) -> bool {
        if self.preedit.is_some() {
            return false;
        }
        if !choose && self.file.is_some() && !self.editor.is_dirty() {
            return false;
        }
        let selected = if choose || self.file.is_none() {
            files::save_dialog(self.window.as_deref(), self.file.as_deref())
        } else {
            self.file.clone()
        };
        let Some(path) = selected else {
            return false;
        };
        self.persist_selected(path)
    }

    fn persist_selected(&mut self, path: PathBuf) -> bool {
        let current = if let Some(current) = self.file.as_deref() {
            let Some(snapshot) = self.file_snapshot else {
                self.notice = "无法确认原文件版本。请另存为其他文件。".into();
                self.redraw();
                return false;
            };
            Some((current, snapshot))
        } else {
            None
        };
        let saved = match files::save_document(&mut self.editor, &path, current) {
            Ok(version) => {
                if self.file.as_deref() != Some(path.as_path()) {
                    self.page = None;
                    self.displayed = None;
                    self.file = Some(path);
                }
                self.file_snapshot = Some(version);
                self.notice = "Saved.".into();
                self.update_title();
                true
            }
            Err(error) => {
                self.notice = error.to_string();
                false
            }
        };
        self.redraw();
        saved
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_none() {
            if let Err(error) = self.initialize(el, true) {
                self.error = Some(error.to_string());
                el.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Wake) {
        match event {
            Wake::Accessibility(request) => self.accessibility_event(request),
            Wake::Find(action) => self.find_action(action),
            #[cfg(test)]
            Wake::Probe(_) => unreachable!("probe events are owned by the native test harness"),
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.window.as_ref().is_none_or(|w| w.id() != id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                if self.confirm_leaving_document() {
                    el.exit();
                }
            }
            WindowEvent::Moved(_) => self.place_find(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.place_find();
                self.prepare_scroll_reflow();
                self.scroll_drag = None;
                self.displayed = None;
                self.redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error.to_string());
                    el.exit();
                } else if std::mem::take(&mut self.drag_after_scroll) {
                    self.update_drag();
                }
            }
            WindowEvent::Focused(focused) => {
                self.ime_focus(focused);
                if !focused {
                    self.click_sequence.clear();
                    self.editor.end_typing_group();
                    self.clear_caret();
                    self.end_drag();
                }
                self.redraw();
            }
            WindowEvent::CursorMoved { position, .. } => self.moving([position.x, position.y]),
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            } => {
                self.click();
                self.sync_ime();
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Released,
                ..
            } => self.release(),
            WindowEvent::MouseInput {
                button: MouseButton::Right,
                state: ElementState::Released,
                ..
            } => self.show_context_menu(
                jade_markdown::editor::context_menu::ContextMenuTrigger::Pointer,
            ),
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(v) = self.viewport() {
                    let target = self.area_at(v).unwrap_or(self.active);
                    let delta = match delta {
                        MouseScrollDelta::LineDelta(_, y) => 38. * y,
                        MouseScrollDelta::PixelDelta(p) => p.y as f32 / v.scale,
                    };
                    self.scroll_by(target, -delta);
                }
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } => self.keyboard(event),
            WindowEvent::Ime(event) => self.ime(event),
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "history_host_test.rs"]
mod history_host_test;
#[cfg(test)]
#[path = "native_entry_test.rs"]
mod native_entry_test;
#[cfg(test)]
#[path = "native_uia_test.rs"]
mod native_uia_test;
