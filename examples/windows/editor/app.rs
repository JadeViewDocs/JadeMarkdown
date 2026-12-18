use super::{
    files,
    surface::Surface,
    view::{self, Page, Viewport},
};
use jade_markdown::{
    accessibility::windows::Request,
    editor::{Editor, EditorPresentation, Selection, SourceDocument, VisualDocument},
    platform::windows::caret::NativeCaret,
    skia::{Font, FontMgr, FontStyle},
    ParseOptions, Renderer, TextPosition, Theme,
};
use std::{error::Error, fs, path::PathBuf, sync::Arc};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_YESNO,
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
#[path = "frame.rs"]
mod frame;
#[path = "input.rs"]
mod input;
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
    // Drop the UIA subclass and window resources before destroying the HWND.
    accessibility: Option<accessibility::Bridge>,
    native_caret: Option<NativeCaret>,
    surface: Option<Surface>,
    window: Option<Arc<Window>>,
    proxy: EventLoopProxy<Wake>,
    hwnd: isize,
    file: Option<PathBuf>,
    file_snapshot: Option<files::FileVersion>,
    editor: Editor,
    renderer: Renderer,
    presentation: EditorPresentation,
    page: Option<Page<VisualDocument>>,
    source_page: Option<Page<SourceDocument>>,
    displayed: Option<Presented>,
    generation: u64,
    mode: Mode,
    active: Target,
    // Restore a caret inside source-only syntax if a mode round trip did not edit or move it.
    mode_anchor: Option<(u64, Selection, Selection)>,
    rich_scroll: f32,
    source_scroll: f32,
    reveal: Option<usize>,
    pointer: [f32; 2],
    mods: ModifiersState,
    drag: Option<Drag>,
    pressed_button: Option<view::Button>,
    toolbar_hover: Option<view::Button>,
    toolbar_focus: Option<view::Button>,
    open_menu: Option<view::Button>,
    #[cfg(feature = "editor-toolbar")]
    format_buttons: std::cell::Cell<Option<(input::FormatStamp, input::FormatButtons)>>,
    drag_after_scroll: bool,
    scroll_drag: Option<split_scroll::ScrollDrag>,
    scroll_sync: Option<split_scroll::ScrollSync>,
    scroll_to_end: Option<Target>,
    last_scroll_leader: Target,
    split_ratio: f32,
    divider_drag: Option<f32>,
    preview_selection: Option<(TextPosition, TextPosition)>,
    blocked: Option<usize>,
    preedit: Option<String>,
    render_press: Option<render_actions::PressedRenderAction>,
    copy_hover: Option<usize>,
    #[cfg(test)]
    render_evidence: Vec<jade_markdown::Event>,
    font: Font,
    notice: String,
    error: Option<String>,
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let file = std::env::args_os().nth(1).map(PathBuf::from);
    let editor = match &file {
        Some(path) => Editor::from_utf8(fs::read(path)?)?,
        None => Editor::new(SAMPLE.into()),
    };
    if editor.source().contains('\0') {
        return Err("The editor cannot open files containing NUL.".into());
    }
    let file_snapshot = file
        .as_ref()
        .map(|_| files::FileVersion::from_bytes(editor.source().as_bytes()))
        .transpose()?;
    let event_loop = EventLoop::<Wake>::with_user_event().build()?;
    let mut app = App::new(editor, file, event_loop.create_proxy());
    app.file_snapshot = file_snapshot;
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
            accessibility: None,
            native_caret: None,
            surface: None,
            window: None,
            proxy,
            hwnd: 0,
            file,
            file_snapshot: None,
            editor,
            renderer,
            presentation,
            page: None,
            source_page: None,
            displayed: None,
            generation: 0,
            mode: Mode::Split,
            active: Target::Source,
            mode_anchor: None,
            rich_scroll: 0.,
            source_scroll: 0.,
            reveal: None,
            pointer: [0., 0.],
            mods: ModifiersState::empty(),
            drag: None,
            pressed_button: None,
            toolbar_hover: None,
            toolbar_focus: None,
            open_menu: None,
            #[cfg(feature = "editor-toolbar")]
            format_buttons: std::cell::Cell::new(None),
            drag_after_scroll: false,
            scroll_drag: None,
            scroll_sync: None,
            scroll_to_end: None,
            last_scroll_leader: Target::Source,
            split_ratio: 0.49,
            divider_drag: None,
            preview_selection: None,
            blocked: None,
            preedit: None,
            render_press: None,
            copy_hover: None,
            #[cfg(test)]
            render_evidence: Vec::new(),
            font: ui_font(),
            notice: String::new(),
            error: None,
        }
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
        window.set_ime_allowed(true);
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
            self.active = target;
            self.clear_caret();
            if let Some(w) = &self.window {
                w.set_ime_allowed(self.editable());
            }
        }
    }

    fn clear_caret(&mut self) {
        if let Some(caret) = &mut self.native_caret {
            caret.clear();
        }
    }

    fn editing_source(&self) -> bool {
        self.mode.has_source() && self.active == Target::Source
    }

    fn editable(&self) -> bool {
        self.editing_source() || (self.mode == Mode::Visual && self.blocked.is_none())
    }

    fn changed(&mut self) {
        self.reveal = self.editable().then_some(self.editor.selection().focus);
        self.preview_selection = None;
        self.displayed = None;
        self.blocked = None;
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
            let fresh;
            let projection = if let Some(page) = self
                .page
                .as_ref()
                .filter(|p| p.projection.revision() == self.editor.revision())
            {
                &page.projection
            } else {
                fresh = self.presentation.visual_document(&self.editor);
                &fresh
            };
            let resolve = |at| {
                projection
                    .position_at(at)
                    .map(|_| at)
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
        if let Some(w) = &self.window {
            w.set_ime_allowed(self.editable());
        }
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

    fn confirm_discard(&self) -> bool {
        if self.preedit.is_some() {
            return false;
        }
        if !self.editor.is_dirty() {
            return true;
        }
        unsafe {
            MessageBoxW(
                self.hwnd as _,
                wide("Discard unsaved changes?").as_ptr(),
                wide("JadeMarkdown Editor").as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            ) == IDYES
        }
    }

    fn open(&mut self) {
        if !self.confirm_discard() {
            return;
        }
        let Some(path) = files::open_dialog() else {
            return;
        };
        let loaded = fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                let version = files::FileVersion::from_bytes(&bytes).map_err(|e| e.to_string())?;
                let editor = Editor::from_utf8(bytes).map_err(|e| e.to_string())?;
                Ok((editor, version))
            });
        match loaded {
            Ok((editor, version)) if !editor.source().contains('\0') => {
                self.file = Some(path);
                self.file_snapshot = Some(version);
                self.editor = editor;
                #[cfg(feature = "editor-toolbar")]
                self.format_buttons.set(None);
                self.mode_anchor = None;
                self.page = None;
                self.source_page = None;
                self.rich_scroll = 0.;
                self.source_scroll = 0.;
                self.preedit = None;
                self.changed();
            }
            Ok(_) => self.notice = "This file contains NUL and was not opened.".into(),
            Err(error) => self.notice = error,
        }
        self.redraw();
    }

    fn save(&mut self, choose: bool) {
        if self.mode == Mode::ReadOnly || self.preedit.is_some() {
            return;
        }
        if !choose && self.file.is_some() && !self.editor.is_dirty() {
            return;
        }
        let selected = if choose || self.file.is_none() {
            files::save_dialog(self.file.as_deref())
        } else {
            self.file.clone()
        };
        if let Some(path) = selected {
            let same_file = self.file.as_deref() == Some(path.as_path());
            let expected = if same_file {
                let Some(version) = self.file_snapshot else {
                    self.notice = "无法确认原文件版本。请另存为其他文件。".into();
                    self.redraw();
                    return;
                };
                Some(version)
            } else {
                None
            };
            match files::save_checked(&path, self.editor.source(), expected) {
                Ok(version) => {
                    if !same_file {
                        self.page = None;
                        self.displayed = None;
                        self.file = Some(path);
                    }
                    self.file_snapshot = Some(version);
                    self.editor.mark_saved();
                    self.notice = "Saved.".into();
                    self.update_title();
                }
                Err(error) => self.notice = error.to_string(),
            }
        }
        self.redraw();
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
            #[cfg(test)]
            Wake::Probe(_) => unreachable!("probe events are owned by the native test harness"),
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.window.as_ref().is_none_or(|w| w.id() != id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested if self.confirm_discard() => el.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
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
                if !focused {
                    self.clear_caret();
                    self.end_drag();
                    self.preedit = None;
                }
                self.redraw();
            }
            WindowEvent::CursorMoved { position, .. } => self.moving([position.x, position.y]),
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            } => self.click(),
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Released,
                ..
            } => self.release(),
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
#[path = "native_entry_test.rs"]
mod native_entry_test;
#[cfg(test)]
#[path = "native_uia_test.rs"]
mod native_uia_test;
