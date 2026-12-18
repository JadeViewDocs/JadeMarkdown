use super::{
    files,
    source_control::SourceControl,
    surface::Surface,
    view::{self, Button, Page, PaintFrame, Viewport},
};
use jade_markdown::{
    editor::{normalized_source, source_to_view, Editor, Format, Selection, VisualPosition},
    platform::windows::clipboard,
    skia::{Font, FontMgr, FontStyle},
    Renderer, TextPosition,
};
use std::{error::Error, ffi::c_void, fs, path::PathBuf, sync::Arc};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, MessageBoxW, SetWindowLongW, GWL_STYLE, IDYES, MB_ICONERROR, MB_ICONQUESTION,
    MB_OK, MB_YESNO, WS_CLIPCHILDREN,
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize},
    event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState, NamedKey},
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowId},
};

const SAMPLE: &str = include_str!("sample.md");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Split,
    Visual,
}

pub enum Wake {
    SourceChanged,
    SwitchMode,
    History(bool),
    Open,
    Save(bool),
}

enum Drag {
    Preview(TextPosition),
    Edit(usize),
}

#[derive(Clone, Copy)]
struct Presented {
    projection: Viewport,
    scroll: f32,
    generation: u64,
    revision: u64,
}

struct App {
    source_control: Option<SourceControl>,
    surface: Option<Surface>,
    window: Option<Arc<Window>>,
    proxy: EventLoopProxy<Wake>,
    hwnd: isize,
    file: Option<PathBuf>,
    editor: Editor,
    renderer: Renderer,
    page: Option<Page>,
    displayed: Option<Presented>,
    generation: u64,
    mode: Mode,
    // Restore a caret inside source-only syntax if a mode round trip did not edit or move it.
    mode_anchor: Option<(u64, Selection, Selection)>,
    view_text: String,
    scroll: f32,
    reveal: Option<usize>,
    pointer: [f32; 2],
    mods: ModifiersState,
    drag: Option<Drag>,
    preview_selection: Option<(TextPosition, TextPosition)>,
    blocked: Option<usize>,
    preedit: Option<String>,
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
    let event_loop = EventLoop::<Wake>::with_user_event().build()?;
    let mut app = App::new(editor, file, event_loop.create_proxy());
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
        Self {
            source_control: None,
            surface: None,
            window: None,
            proxy,
            hwnd: 0,
            file,
            editor,
            renderer: Renderer::default(),
            page: None,
            displayed: None,
            generation: 0,
            mode: Mode::Split,
            mode_anchor: None,
            view_text: String::new(),
            scroll: 0.,
            reveal: None,
            pointer: [0., 0.],
            mods: ModifiersState::empty(),
            drag: None,
            preview_selection: None,
            blocked: None,
            preedit: None,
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
        unsafe {
            let hwnd = self.hwnd as *mut c_void;
            SetWindowLongW(
                hwnd,
                GWL_STYLE,
                GetWindowLongW(hwnd, GWL_STYLE) | WS_CLIPCHILDREN as i32,
            );
        }
        self.surface = Some(Surface::new(window.clone(), self.hwnd)?);
        self.source_control = Some(SourceControl::new(self.hwnd as _, self.proxy.clone())?);
        self.window = Some(window.clone());
        self.reset_source_control()?;
        self.arrange();
        self.update_title();
        if visible {
            window.set_visible(true);
            if let Some(source) = &self.source_control {
                source.focus();
            }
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
        ))
    }

    fn arrange(&self) {
        if let (Some(source), Some(view)) = (&self.source_control, self.viewport()) {
            let scale = view.scale;
            source.arrange(
                (view.area.top * scale).round() as i32,
                (view.area.left * scale).round() as i32 - 1,
                (view.area.height() * scale).round() as i32,
                self.mode == Mode::Split,
            );
        }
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
            let mode = if self.mode == Mode::Split {
                "Source / Preview"
            } else {
                "Visual"
            };
            window.set_title(&format!("JadeMarkdown Editor | {name}{mark} | {mode}"));
        }
    }

    fn reset_source_control(&mut self) -> Result<(), Box<dyn Error>> {
        let source = self.editor.source();
        self.view_text = normalized_source(source).into_owned();
        let s = self.editor.selection();
        let sel = Selection {
            anchor: source_to_view(source, s.anchor).unwrap_or(0),
            focus: source_to_view(source, s.focus).unwrap_or(0),
        };
        if let Some(control) = &self.source_control {
            control.set(&self.view_text, sel)?;
        }
        Ok(())
    }

    fn sync_source(&mut self) -> bool {
        let Some(control) = &self.source_control else {
            return true;
        };
        if self.mode != Mode::Split {
            return true;
        }
        if control.composing() {
            self.notice = "Finish the active input method composition first.".into();
            self.redraw();
            return false;
        }
        let result = control.read().and_then(|(text, sel)| {
            let changed = self
                .editor
                .apply_source_view(self.editor.revision(), &self.view_text, &text, sel)
                .map_err(std::io::Error::other)?;
            self.view_text = text;
            Ok(changed)
        });
        match result {
            Ok(changed) => {
                if changed {
                    self.changed(false);
                }
                true
            }
            Err(err) => {
                self.notice = err.to_string();
                self.redraw();
                false
            }
        }
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn changed(&mut self, follow: bool) {
        if follow {
            self.reveal = Some(self.editor.selection().focus);
        }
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
        if !self.sync_source() || self.preedit.is_some() {
            self.notice = "Finish the active input method composition first.".into();
            self.redraw();
            return;
        }
        let jump = self.blocked.take();
        self.mode = mode;
        if mode == Mode::Split {
            let anchor = self.mode_anchor.take();
            if let Some(at) = jump {
                let _ = self.editor.set_selection(Selection::caret(at));
            } else if let Some((revision, original, projected)) = anchor {
                if self.editor.revision() == revision && self.editor.selection() == projected {
                    let _ = self.editor.set_selection(original);
                }
            }
            if let Err(error) = self.reset_source_control() {
                self.notice = error.to_string();
            }
        } else {
            let original = self.editor.selection();
            let fresh;
            let projection = if let Some(page) = self
                .page
                .as_ref()
                .filter(|p| p.projection.revision() == self.editor.revision())
            {
                &page.projection
            } else {
                fresh =
                    jade_markdown::editor::VisualDocument::new(&self.editor, Default::default());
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
        }
        self.reveal = Some(self.editor.selection().focus);
        self.preview_selection = None;
        self.displayed = None;
        self.drag = None;
        self.arrange();
        if let Some(w) = &self.window {
            w.set_ime_allowed(mode == Mode::Visual);
            if w.is_visible().unwrap_or(false) {
                if mode == Mode::Visual {
                    unsafe {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(self.hwnd as _);
                    }
                } else if let Some(s) = &self.source_control {
                    s.focus();
                }
            }
        }
        self.update_title();
        self.redraw();
    }

    fn confirm_discard(&mut self) -> bool {
        if !self.sync_source() {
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
            .and_then(|bytes| Editor::from_utf8(bytes).map_err(|e| e.to_string()));
        match loaded {
            Ok(editor) if !editor.source().contains('\0') => {
                self.file = Some(path);
                self.editor = editor;
                self.mode_anchor = None;
                self.page = None;
                self.scroll = 0.;
                self.reveal = None;
                self.preedit = None;
                if let Err(error) = self.reset_source_control() {
                    self.notice = error.to_string();
                }
                self.changed(false);
            }
            Ok(_) => self.notice = "This file contains NUL and was not opened.".into(),
            Err(error) => self.notice = error,
        }
        self.redraw();
    }

    fn save(&mut self, choose: bool) {
        if !self.sync_source() || self.preedit.is_some() {
            return;
        }
        let selected = if choose || self.file.is_none() {
            files::save_dialog(self.file.as_deref())
        } else {
            self.file.clone()
        };
        if let Some(path) = selected {
            match files::save(&path, self.editor.source()) {
                Ok(()) => {
                    if self.file.as_deref() != Some(path.as_path()) {
                        self.page = None;
                        self.displayed = None;
                    }
                    self.file = Some(path);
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

impl App {
    fn draw(&mut self) -> std::io::Result<()> {
        let Some(v) = self.viewport() else {
            return Ok(());
        };
        let w = self.window.as_ref().unwrap();
        let size = w.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        if self.page.as_ref().is_none_or(|p| {
            p.projection.revision() != self.editor.revision() || p.width != v.area.width()
        }) {
            self.generation = self.generation.wrapping_add(1);
            let root = self
                .file
                .as_deref()
                .and_then(std::path::Path::parent)
                .map(|p| p.to_owned());
            self.page = Some(Page::new(
                &self.editor,
                &self.renderer,
                root,
                v.area.width(),
                self.generation,
            ));
            self.displayed = None;
        }
        let page = self.page.as_mut().unwrap();
        let desired = self.scroll + v.area.height() + 24.;
        let early = self.editor.source().len() < 64 * 1024
            && page.layout().is_none_or(|l| l.content_bottom() < desired);
        if !page.ready() {
            page.advance(&self.renderer, desired, early);
        }
        let content = page.layout().map_or(0., |l| l.content_bottom());
        if let Some(at) = self.reveal {
            let found = page
                .projection
                .block_at_source(at)
                .and_then(|block| page.layout()?.block_bounds(block));
            if let Some(bounds) = found {
                let y = page
                    .projection
                    .position_at(at)
                    .and_then(|p| page.layout()?.selection_caret(p.reader_position(0)?, false))
                    .map_or(bounds.start + 14., |p| p[1]);
                if y < self.scroll + 22. {
                    self.scroll = (y - 32.).max(0.);
                }
                if y > self.scroll + v.area.height() - 24. {
                    self.scroll = (y - v.area.height() + 32.).max(0.);
                }
                self.reveal = None;
            } else if page.ready() {
                self.reveal = None;
            }
        }
        self.scroll = self
            .scroll
            .clamp(0., (content + 32. - v.area.height()).max(0.));
        let selected = if self.mode == Mode::Split {
            self.preview_selection
        } else {
            let s = self.editor.selection();
            page.projection
                .position_at(s.anchor)
                .zip(page.projection.position_at(s.focus))
                .and_then(|(a, b)| a.reader_position(0).zip(b.reader_position(0)))
        };
        let caret = if self.mode != Mode::Visual || self.blocked.is_some() {
            None
        } else {
            let byte = self.editor.selection().focus;
            page.projection
                .position_at(byte)
                .and_then(|p| page.layout()?.selection_caret(p.reader_position(0)?, false))
                .or_else(|| {
                    let eligible = page.projection.accepts_text(&self.editor);
                    (eligible && page.ready() && byte == self.editor.source().len())
                        .then_some([16., (content + 18.).max(28.)])
                })
        };
        let status = if !self.notice.is_empty() {
            self.notice.as_str()
        } else if self.mode == Mode::Split {
            "F6: Visual   •   Ctrl+O: Open   •   Ctrl+S: Save   •   Preview: select and copy"
        } else {
            "F6: Source / Preview   •   Ctrl+B / Ctrl+I: Format selected text   •   Ctrl+Z / Ctrl+Y: Undo / Redo"
        };
        view::paint(
            self.surface.as_mut().unwrap(),
            size.width,
            size.height,
            PaintFrame {
                viewport: v,
                mode: self.mode,
                page,
                scroll: self.scroll,
                selection: selected,
                caret,
                preedit: self.preedit.as_deref(),
                status,
                blocked: self.blocked.is_some(),
                font: &self.font,
            },
        )?;
        self.displayed = Some(Presented {
            projection: v,
            scroll: self.scroll,
            generation: page.generation,
            revision: self.editor.revision(),
        });
        if self.mode == Mode::Visual {
            if let Some([x, y]) = caret {
                w.set_ime_cursor_area(
                    LogicalPosition::new(v.area.left + x, v.area.top + y - self.scroll - 16.),
                    LogicalSize::new(2., 19.),
                );
            }
        }
        if !page.ready() {
            w.request_redraw();
        }
        Ok(())
    }

    fn hit(&self) -> Option<([f32; 2], TextPosition)> {
        let shown = self.displayed?;
        let page = self.page.as_ref()?;
        if shown.revision != self.editor.revision() || shown.generation != page.generation {
            return None;
        }
        let point = shown
            .projection
            .document_point(self.pointer, shown.scroll)?;
        let layout = page.layout()?;
        let block = layout.block_at(point[1]);
        if !layout.block_bounds(block)?.contains(&point[1]) {
            return None;
        }
        let hit = layout.hit(point)?;
        (hit.block() == block).then_some((point, hit))
    }

    fn moving(&mut self, [x, y]: [f64; 2]) {
        let Some(view) = self.viewport() else {
            return;
        };
        self.pointer = [x as f32 / view.scale, y as f32 / view.scale];
        if let Some((_, hit)) = self.hit() {
            match self.drag {
                Some(Drag::Preview(anchor)) => self.preview_selection = Some((anchor, hit)),
                Some(Drag::Edit(anchor)) => {
                    let focus = VisualPosition::from_reader(hit, 0)
                        .and_then(|p| self.page.as_ref()?.projection.source_at(p, false));
                    if let Some(focus) = focus {
                        let _ = self.editor.set_selection(Selection { anchor, focus });
                    }
                }
                None => return,
            }
            self.redraw();
        }
    }

    fn click(&mut self) {
        if self.preedit.is_some() {
            return;
        }
        if let Some(button) = view::button_at(self.pointer, self.blocked.is_some()) {
            self.button(button);
            return;
        }
        let Some(v) = self.viewport() else {
            return;
        };
        if v.document_point(self.pointer, self.scroll).is_none() {
            return;
        }
        let Some((_, p)) = self.hit() else {
            if self.mode == Mode::Visual
                && self
                    .displayed
                    .is_some_and(|f| f.revision == self.editor.revision())
            {
                let end = self.editor.source().len();
                let saved = self.editor.selection();
                if self.editor.set_selection(Selection::caret(end)).is_ok() {
                    if self
                        .page
                        .as_ref()
                        .is_some_and(|p| p.projection.accepts_text(&self.editor))
                    {
                        self.blocked = None;
                    } else {
                        let _ = self.editor.set_selection(saved);
                    }
                }
                self.redraw();
            }
            return;
        };
        if self.mode == Mode::Split {
            // Move keyboard focus from the native source child so Ctrl+C copies
            // the read-only preview selection, not the left-hand source.
            unsafe {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(self.hwnd as _);
            }
            self.preview_selection = Some((p, p));
            self.drag = Some(Drag::Preview(p));
        } else {
            let Some(page) = self.page.as_ref() else {
                return;
            };
            if let Some(source) =
                VisualPosition::from_reader(p, 0).and_then(|p| page.projection.source_at(p, false))
            {
                let _ = self.editor.set_selection(Selection::caret(source));
                self.drag = Some(Drag::Edit(source));
                self.blocked = None;
                self.notice.clear();
            } else {
                self.blocked = page.projection.source_range(p.block()).map(|r| r.start);
                self.notice =
                    "This block is read-only here. Choose Edit this block in Source.".into();
            }
        }
        self.redraw();
    }

    fn button(&mut self, button: Button) {
        match button {
            Button::Split | Button::SourceAt => self.switch(Mode::Split),
            Button::Visual => self.switch(Mode::Visual),
            Button::Open => self.open(),
            Button::Save => self.save(false),
            #[cfg(feature = "editor-toolbar")]
            Button::Undo => self.history(false),
            #[cfg(feature = "editor-toolbar")]
            Button::Redo => self.history(true),
            #[cfg(feature = "editor-toolbar")]
            Button::Bold => self.format(Format::Bold),
            #[cfg(feature = "editor-toolbar")]
            Button::Italic => self.format(Format::Italic),
        }
    }

    fn history(&mut self, redo: bool) {
        if !self.sync_source() || self.preedit.is_some() {
            return;
        }
        let changed = if redo {
            self.editor.redo()
        } else {
            self.editor.undo()
        };
        if !changed {
            return;
        }
        if self.mode == Mode::Split {
            if let Err(error) = self.reset_source_control() {
                self.notice = error.to_string();
            }
        }
        self.changed(self.mode == Mode::Visual);
    }

    fn perform(
        &mut self,
        action: impl FnOnce(
            &jade_markdown::editor::VisualDocument,
            &mut Editor,
        ) -> Result<bool, jade_markdown::editor::EditError>,
    ) {
        if self.mode != Mode::Visual || self.blocked.is_some() {
            return;
        }
        // Keyboard/IME can arrive sooner than paint. Reparse only if the prior insertion
        // made the source stale; pointer hit testing still uses the displayed generation.
        let latest;
        let proj = if let Some(page) = self
            .page
            .as_ref()
            .filter(|p| p.projection.revision() == self.editor.revision())
        {
            &page.projection
        } else {
            latest = jade_markdown::editor::VisualDocument::new(&self.editor, Default::default());
            &latest
        };
        match action(proj, &mut self.editor) {
            Ok(true) => self.changed(true),
            Ok(false) => {}
            Err(error) => {
                self.notice = error.to_string();
                self.redraw();
            }
        }
    }

    fn format(&mut self, kind: Format) {
        if self.preedit.is_none() {
            self.perform(|project, e| project.toggle(e, kind));
        }
    }

    fn copy(&mut self) -> bool {
        let Some(page) = self
            .page
            .as_ref()
            .filter(|p| p.projection.revision() == self.editor.revision())
        else {
            return false;
        };
        let pair = if self.mode == Mode::Split {
            self.preview_selection
        } else {
            let s = self.editor.selection();
            page.projection
                .position_at(s.anchor)
                .zip(page.projection.position_at(s.focus))
                .and_then(|(a, b)| a.reader_position(0).zip(b.reader_position(0)))
        };
        let Some((a, b)) = pair.filter(|(a, b)| a != b) else {
            return false;
        };
        let text = page
            .projection
            .reader()
            .selected_text(jade_markdown::TextSelection::new(a, b));
        if text.is_empty() {
            return false;
        }
        match clipboard::copy_text(self.hwnd, &text) {
            Ok(()) => {
                self.notice = "Copied selection.".into();
                self.redraw();
                true
            }
            Err(error) => {
                self.notice = error.to_string();
                self.redraw();
                false
            }
        }
    }

    fn keyboard(&mut self, key: KeyEvent) {
        if key.state != ElementState::Pressed {
            return;
        }
        if key.logical_key == Key::Named(NamedKey::F6) {
            self.switch(if self.mode == Mode::Split {
                Mode::Visual
            } else {
                Mode::Split
            });
            return;
        }
        if self.preedit.is_some() {
            return;
        }
        if self.mods.control_key() && !self.mods.alt_key() {
            if let Key::Character(ch) = &key.logical_key {
                match ch.to_ascii_lowercase().as_str() {
                    "s" => self.save(self.mods.shift_key()),
                    "o" => self.open(),
                    "z" => self.history(self.mods.shift_key()),
                    "y" => self.history(true),
                    "c" => {
                        self.copy();
                    }
                    "x" if self.mode == Mode::Visual => {
                        if self
                            .page
                            .as_ref()
                            .is_some_and(|p| p.projection.accepts_text(&self.editor))
                            && self.copy()
                        {
                            self.perform(|p, e| p.delete(e, false));
                        }
                    }
                    "v" if self.mode == Mode::Visual && self.blocked.is_none() => {
                        match clipboard::paste_text(self.hwnd) {
                            Ok(text) => self.perform(|p, e| p.insert(e, &text)),
                            Err(error) => {
                                self.notice = error.to_string();
                                self.redraw();
                            }
                        }
                    }
                    "b" => self.format(Format::Bold),
                    "i" => self.format(Format::Italic),
                    "a" if self.mode == Mode::Split => {
                        self.preview_selection = self
                            .page
                            .as_ref()
                            .and_then(|p| p.projection.reader().full_selection())
                            .map(|r| (r.anchor, r.focus));
                        self.redraw();
                    }
                    _ => {}
                }
            }
            return;
        }
        if self.mode != Mode::Visual || self.blocked.is_some() {
            return;
        }
        match key.logical_key {
            Key::Named(NamedKey::Backspace) => self.perform(|p, e| p.delete(e, false)),
            Key::Named(NamedKey::Delete) => self.perform(|p, e| p.delete(e, true)),
            Key::Named(NamedKey::Enter) => self.perform(|p, e| p.insert(e, "\n")),
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                let forward = key.logical_key == Key::Named(NamedKey::ArrowRight);
                let s = self.editor.selection();
                let range = s.range();
                let extend = self.mods.shift_key();
                let next = if !extend && !range.is_empty() {
                    Some(if forward { range.end } else { range.start })
                } else {
                    self.page
                        .as_ref()
                        .filter(|p| p.projection.revision() == self.editor.revision())
                        .and_then(|p| p.projection.step(s.focus, forward))
                };
                if let Some(focus) = next {
                    let anchor = if extend { s.anchor } else { focus };
                    let _ = self.editor.set_selection(Selection { anchor, focus });
                    self.reveal = Some(focus);
                    self.redraw();
                }
            }
            _ => {
                if let Some(text) = key
                    .text
                    .filter(|s| !s.is_empty() && s.chars().all(|c| !c.is_control()))
                {
                    self.perform(|p, e| p.insert(e, &text));
                }
            }
        }
    }

    fn ime(&mut self, event: Ime) {
        if self.mode != Mode::Visual || self.blocked.is_some() {
            return;
        }
        match event {
            Ime::Preedit(marked, _) => {
                // Windows emits an empty Preedit before Commit. Never amend the source here.
                self.preedit = (!marked.is_empty()).then_some(marked);
                self.redraw();
            }
            Ime::Commit(text) => {
                self.preedit = None;
                if !text.is_empty() {
                    self.perform(|p, e| p.insert(e, &text));
                }
            }
            Ime::Disabled => {
                self.preedit = None;
                self.redraw();
            }
            Ime::Enabled => {}
        }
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
            Wake::SourceChanged => {
                self.sync_source();
            }
            Wake::SwitchMode => self.switch(if self.mode == Mode::Split {
                Mode::Visual
            } else {
                Mode::Split
            }),
            Wake::History(redo) => self.history(redo),
            Wake::Open => self.open(),
            Wake::Save(choose) => self.save(choose),
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.window.as_ref().is_none_or(|w| w.id() != id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested if self.confirm_discard() => el.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.displayed = None;
                self.arrange();
                self.redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error.to_string());
                    el.exit();
                }
            }
            WindowEvent::Focused(false) => {
                self.drag = None;
                self.preedit = None;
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
            } => {
                self.drag = None;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = self.viewport().map_or(1., |v| v.scale);
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, y) => 38. * y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / scale,
                };
                self.scroll = (self.scroll - delta).max(0.);
                self.redraw();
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
