//! Windows reference host. The library never creates a window or moves a scroll position.
mod accessibility;
mod cache;
mod cache_worker;
mod clipboard;
mod code_copy;
mod document;
#[cfg(feature = "reader-d3d12")]
mod d3d12;
mod initial_view;
mod input;
mod navigation;
mod navigation_probe;
mod perf;
mod presenter;
mod probe;
mod session;
mod picture;
mod sidebar;
mod surface;
mod threaded;
mod view;

use jade_markdown::{
    accessibility::windows::{Mailbox, State as AccessibilityState},
    Event, Layout, Match, NoticeStatus, ParseOptions, ReaderDocument, TextPosition,
    Theme,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use winit::{
    dpi::PhysicalPosition,
    event::{Ime, WindowEvent},
    keyboard::ModifiersState,
    window::Window,
};

const INTRO: &str = include_str!("../../../README.md");

pub(super) struct WindowState {
    window: Arc<Window>,
    hwnd: isize,
    buffer: presenter::Presenter,
    size: (u32, u32),
    font: skia_safe::Font,
    code_font: skia_safe::Font,
}

pub(super) struct Reader {
    native: Option<WindowState>,
    events: Arc<Mutex<Vec<Event>>>,
    doc: Option<Arc<ReaderDocument>>,
    accessibility: AccessibilityState,
    revision: document::Revision,
    source: Arc<String>,
    cache: Option<cache::Session>,
    jump: navigation::Jump,
    jump_probe: Option<navigation_probe::Probe>,
    options: ParseOptions,
    file: Option<PathBuf>,
    layout: Option<Layout>,
    layout_width: f32,
    layout_final: bool,
    end_when_ready: bool,
    reflow: Option<session::Reflow>,
    fresh_layout: bool,
    resize_view: Option<session::ResizeView>,
    #[cfg(feature = "syntax")]
    highlight_prefetch: jade_markdown::HighlightPrefetch,
    presented: Option<view::Presented>,
    first_painted: bool,
    pending_input: Option<std::time::Instant>,
    probe_stage: Option<probe::Stage>,
    theme: Theme,
    zoom: f32,
    scroll: [f32; 2],
    scroll_target: Option<f32>,
    pointer: PhysicalPosition<f64>,
    pressed: Option<input::Press>,
    last_click: Option<(std::time::Instant, PhysicalPosition<f64>)>,
    modifiers: ModifiersState,
    selection: Option<(TextPosition, TextPosition)>,
    active_word: Option<input::ArmedWord>,
    pressed_copy: Option<usize>,
    scroll_drag: Option<input::ScrollDrag>,
    picture_selection: Option<usize>,
    search: Option<String>,
    matches: Vec<Match>,
    active_match: usize,
    status: String,
    tools_open: bool,
    zoom_edit: Option<String>,
}

pub use threaded::run;

fn reader(events: Arc<Mutex<Vec<Event>>>, accessibility: Arc<Mailbox>) -> Reader {
    Reader {
        native: None,
        events,
        doc: Some(Arc::new(ReaderDocument::parse(INTRO))),
        accessibility: AccessibilityState::new(accessibility),
        revision: document::Revision::default(),
        source: Arc::new(INTRO.to_owned()),
        cache: None,
        jump: navigation::Jump::default(),
        jump_probe: None,
        options: ParseOptions::default(),
        file: None,
        layout: None,
        layout_width: 0.0,
        layout_final: false,
        end_when_ready: false,
        reflow: None,
        fresh_layout: false,
        resize_view: None,
        #[cfg(feature = "syntax")]
        highlight_prefetch: Default::default(),
        presented: None,
        first_painted: false,
        pending_input: None,
        probe_stage: None,
        theme: sidebar::default_theme(),
        zoom: 1.0,
        scroll: [0.0; 2],
        scroll_target: None,
        pointer: PhysicalPosition::new(0.0, 0.0),
        pressed: None,
        last_click: None,
        modifiers: ModifiersState::empty(),
        selection: None,
        active_word: None,
        pressed_copy: None,
        scroll_drag: None,
        picture_selection: None,
        search: None,
        matches: Vec::new(),
        active_match: 0,
        status: String::new(),
        tools_open: true,
        zoom_edit: None,
    }
}

impl Reader {
    pub(super) fn notify(&mut self, status: NoticeStatus, message: impl Into<String>) {
        if let Some(layout) = self.index_layout() {
            layout.notify(status, message);
        } else {
            self.status = notice_text(status, message.into());
        }
    }

    pub(super) fn drain_events(&mut self) {
        let mut success = None;
        let mut failure = None;
        loop {
            let events = {
                let mut queue = match self.events.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                std::mem::take(&mut *queue)
            };
            if events.is_empty() {
                break;
            }
            for event in events {
                match event {
                    Event::LinkClick { url, .. } => {
                        self.selection = None;
                        self.active_word = None;
                        self.last_click = None;
                        match input::open_http(&url) {
                            Ok(()) => self.notify(NoticeStatus::Success, "Opened link"),
                            Err(error) => self.notify(NoticeStatus::Failure, error),
                        }
                    }
                    Event::ImageClick { index, .. } => {
                        self.picture_selection = self.theme.selection.enabled.then_some(index);
                        if self.picture_selection.is_some() {
                            self.status.clear();
                        }
                    }
                    Event::CodeCopy { text, .. } => match self.copy_text(&text) {
                        Ok(()) => self.notify(NoticeStatus::Success, "Copied code block"),
                        Err(error) => self.notify(
                            NoticeStatus::Failure,
                            format!("Could not copy code block: {error}"),
                        ),
                    },
                    Event::TaskClick { .. } => {
                        self.notify(NoticeStatus::Failure, "Task list is read-only")
                    }
                    Event::RenderStarted { .. } => {}
                    Event::Rendered { width, height } => {
                        success = Some(format!("✓ Rendered {}×{}", width.ceil(), height.ceil()));
                    }
                    Event::ImageLoaded { dest } => {
                        success = Some(format!("✓ Image loaded: {dest}"));
                    }
                    Event::ImageLoadFailed { dest } => {
                        failure = Some(format!("! Image failed: {dest}"));
                    }
                    Event::RenderFailed { message } => failure = Some(format!("! {message}")),
                    Event::RenderError { message } => failure = Some(format!("✕ {message}")),
                    Event::HighlightUpdated { .. } => {}
                    Event::Notice { status, message } => {
                        let text = notice_text(status, message);
                        if status == NoticeStatus::Success {
                            success = Some(text);
                        } else {
                            failure = Some(text);
                        }
                    }
                }
            }
        }
        if let Some(message) = failure.or(success) {
            self.status = message;
        }
    }

    fn invalidate(&mut self) {
        if let Some(cache) = &mut self.cache { cache.cancel(); }
        self.jump = navigation::Jump::default();
        self.revision.layout = self.revision.layout.wrapping_add(1);
        self.layout = None;
        self.fresh_layout = false;
        self.layout_final = false;
        self.end_when_ready = false;
        self.reflow = None;
        self.resize_view = None;
        #[cfg(feature = "syntax")]
        {
            self.highlight_prefetch = Default::default();
        }
        self.presented = None;
        self.picture_selection = None;
        self.pressed_copy = None;
        self.selection = None;
        self.active_word = None;
        self.pressed = None;
        self.last_click = None;
    }

    fn update_title(&self) {
        if let Some(native) = &self.native {
            let name = self
                .file
                .as_deref()
                .and_then(Path::file_name)
                .map(|f| f.to_string_lossy())
                .unwrap_or_else(|| "README".into());
            native
                .window
                .set_title(&format!("Jade Markdown Reader · {name}"));
        }
    }
}

fn notice_text(status: NoticeStatus, message: String) -> String {
    let prefix = match status {
        NoticeStatus::Success => "✓",
        NoticeStatus::Failure => "!",
        NoticeStatus::Error => "✕",
    };
    format!("{prefix} {message}")
}

impl Reader {
    fn attach(
        &mut self,
        window: Arc<Window>,
        hwnd: isize,
        target: Result<Option<presenter::Target>, String>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let setup = perf::start();
        let buffer = presenter::Presenter::new(window.clone(), hwnd, target)?;
        let fonts = skia_safe::FontMgr::new();
        let normal = skia_safe::FontStyle::normal();
        let ui_font = fonts
            .match_family_style("Segoe UI", normal)
            .ok_or("Windows UI font not available")?;
        let code_font = fonts
            .match_family_style("Microsoft YaHei UI", normal)
            .unwrap_or_else(|| ui_font.clone());
        self.native = Some(WindowState {
            window,
            hwnd,
            buffer,
            size: (0, 0),
            font: skia_safe::Font::new(ui_font, 13.0),
            code_font: skia_safe::Font::new(code_font, 12.0),
        });
        perf::duration("window_setup", setup);
        Ok(())
    }

    fn input(&mut self, event: WindowEvent, at: std::time::Instant) {
        match event {
            WindowEvent::Focused(true) => self.accessibility.window_activated(),
            WindowEvent::Focused(false) => {
                self.zoom_edit = None;
                self.active_word = None;
                self.pressed_copy = None;
                self.scroll_drag = None;
                self.pressed = None;
                self.last_click = None;
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::Ime(Ime::Commit(text)) => self.search_add(&text),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                let was_editing = self.search.is_some() || self.zoom_edit.is_some();
                self.key(&event);
                if self.search.is_some() || self.zoom_edit.is_some() {
                    self.accessibility.focus_chrome();
                } else if was_editing {
                    self.accessibility.focus_document();
                }
            }
            WindowEvent::DroppedFile(path) => {
                if let Err(error) = self.load(&path) {
                    self.status = error.to_string();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            WindowEvent::CursorMoved { position, .. } => self.move_pointer(position),
            WindowEvent::MouseInput {
                state,
                button: winit::event::MouseButton::Left,
                ..
            } => {
                let down = state.is_pressed();
                let chrome = down && (self.on_toolbar() || self.on_sidebar());
                let document = down && !chrome && self.presented_point().is_some();
                self.left_click(down, at);
                if down && (chrome || self.search.is_some() || self.zoom_edit.is_some()) {
                    self.accessibility.focus_chrome();
                } else if document && (self.pressed_copy.is_some()
                    || self.pressed.is_some_and(|press| !press.defer_document_focus))
                {
                    self.accessibility.focus_pointer(
                        self.revision.document, [self.pointer.x, self.pointer.y],
                        self.pressed.and_then(|press| press.anchor),
                    );
                }
            }
            _ => {}
        }
    }
}
