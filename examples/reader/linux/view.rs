use super::{cache, host::Input, page::Page, presenter::Presenter, toolbar::Toolbar};
use jade_markdown::{Renderer, TextPosition, Theme};
#[cfg(feature = "linux-accessibility")]
use jade_markdown::{
    accessibility::linux::{Command as AccessibilityCommand, DocumentAccess, Frame, Presented},
    Event,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    window::Window,
};

pub(super) struct Reader {
    window: Arc<Window>,
    presenter: Presenter,
    page: Page,
    cache: Option<cache::Session>,
    title: String,
    theme: Theme,
    toolbar: Option<Toolbar>,
    zoom: f32,
    factor: f32,
    pointer: PhysicalPosition<f64>,
    down: Option<PhysicalPosition<f64>>,
    selection: Option<(TextPosition, TextPosition)>,
    #[cfg(feature = "linux-accessibility")]
    accessibility: DocumentAccess,
    #[cfg(feature = "linux-accessibility")]
    accessibility_frame: Option<Frame>,
}

impl Reader {
    pub(super) fn new(
        window: Arc<Window>,
        initial: Option<PathBuf>,
        cache: cache::Options,
        at_y: Option<f32>,
        cache_ready: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let cache = cache::Session::new(cache, cache_ready)
            .inspect_err(|error| eprintln!("Navigation cache unavailable: {error}"))
            .ok()
            .flatten();
        let (mut page, title) = if let Some(path) = initial {
            let page = Page::open(&path, cache.is_some())
                .map_err(|error| format!("{}: {error}", path.display()))?;
            (page, file_name(&path))
        } else {
            (
                Page::new(include_str!("../../../README.md"), None),
                "README.md".into(),
            )
        };
        page.position_at(at_y);
        let mut theme = Theme::dark();
        theme.code_title.enabled = true;
        let toolbar = Toolbar::new();
        theme.code_copy.enabled = toolbar.is_some();
        let state = Self {
            presenter: Presenter::new(window.clone())?,
            window,
            page,
            cache,
            title,
            theme,
            toolbar,
            zoom: 1.0,
            factor: 1.0,
            pointer: PhysicalPosition::new(0.0, 0.0),
            down: None,
            selection: None,
            #[cfg(feature = "linux-accessibility")]
            accessibility: DocumentAccess::default(),
            #[cfg(feature = "linux-accessibility")]
            accessibility_frame: None,
        };
        state.update_title();
        Ok(state)
    }

    pub(super) fn advance(&mut self, renderer: &Renderer) -> (bool, bool) {
        let progress = self.page.advance(renderer, &self.theme);
        if self.page.settled() {
            if let Some(cache) = &mut self.cache {
                if cache.waiting_for_index() {
                    cache.schedule_write(self.page.navigation_index());
                }
            }
        }
        progress
    }

    pub(super) fn reflow_at(&self) -> Option<Instant> {
        self.page.reflow_at()
    }

    pub(super) fn draw(
        &mut self,
        renderer: &Renderer,
        size: PhysicalSize<u32>,
        dpi: f32,
        inputs: Vec<Input>,
    ) -> Result<(), String> {
        for input in inputs {
            match input {
                Input::Open(path) => match Page::open(&path, self.cache.is_some()) {
                    Ok(page) => {
                        self.page = page;
                        #[cfg(feature = "linux-accessibility")]
                        self.accessibility.replace_document();
                        if let Some(cache) = &mut self.cache {
                            cache.reset();
                        }
                        self.title = file_name(&path);
                        self.selection = None;
                        self.down = None;
                        if let Some(toolbar) = &mut self.toolbar {
                            toolbar.cancel();
                        }
                        self.update_title();
                    }
                    Err(error) => self
                        .window
                        .set_title(&format!("JadeMarkdown: {}: {error}", path.display())),
                },
                Input::Move(point) => {
                    self.pointer = point;
                    if self.down.is_some() {
                        if let (Some((start, _)), Some(end)) = (self.selection, self.hit()) {
                            self.selection = Some((start, end));
                        }
                    }
                }
                Input::Button(true) if self.toolbar_click(true) => {}
                Input::Button(false) if self.toolbar_click(false) => {}
                Input::Button(true) => {
                    self.down = Some(self.pointer);
                    self.selection = self.hit().map(|at| (at, at));
                }
                Input::Button(false) => {
                    if let Some(down) = self.down.take() {
                        if (self.pointer.x - down.x).hypot(self.pointer.y - down.y) < 4.0 {
                            if let Some(view) = self.page.view() {
                                let [x, y] = self.point();
                                if let Some(url) = view.layout.link_at([x, y + view.scroll]) {
                                    open_link(url);
                                }
                            }
                        }
                    }
                }
                Input::Scroll(delta) => {
                    #[cfg(feature = "linux-accessibility")]
                    self.cancel_accessibility_jump();
                    self.page.scroll(delta / self.zoom, renderer, &self.theme);
                }
                Input::Page(delta) => {
                    #[cfg(feature = "linux-accessibility")]
                    self.cancel_accessibility_jump();
                    self.page.scroll(delta * size.height as f32 / self.factor, renderer, &self.theme);
                }
                #[cfg(feature = "linux-accessibility")]
                Input::AccessibilityDemand(demand) => {
                    self.page.cancel_reveal();
                    self.accessibility.set_demand(demand);
                }
                #[cfg(feature = "linux-accessibility")]
                Input::AccessibilityCommand(command) => self.accessibility_command(command),
                Input::Zoom(step) => {
                    self.zoom = if step == 0.0 {
                        1.0
                    } else {
                        (self.zoom + step).clamp(0.5, 3.0)
                    };
                    self.update_title();
                }
                Input::Cancel => {
                    #[cfg(feature = "linux-accessibility")]
                    self.cancel_accessibility_jump();
                    self.selection = None;
                    self.down = None;
                    if let Some(toolbar) = &mut self.toolbar {
                        toolbar.cancel();
                    }
                }
            }
        }
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }

        self.factor = dpi * self.zoom;
        let viewport = [
            size.width as f32 / self.factor,
            size.height as f32 / self.factor,
        ];
        self.page.fit(renderer, &self.theme, viewport);
        let geometry = cache::Geometry {
            width: viewport[0].clamp(96.0, 8192.0),
            dpi,
            zoom: self.zoom,
        };
        if let Some(cache) = &mut self.cache {
            cache.check_geometry(geometry);
            if let Some(hint) = cache.take_hint() {
                self.page.accept_hint(hint, renderer, &self.theme);
            }
        }
        let sync_colors = self.page.sync_resize_colors();
        let view = self.page.view().ok_or("could not lay out the document")?;
        let visible = view.scroll..view.scroll + viewport[1];
        let selection = self
            .selection
            .and_then(|(a, b)| view.layout.local_selection(a, b, view.first));
        let point = self.point();
        self.window.pre_present_notify();
        self.presenter.paint(size, |canvas| {
            canvas.clear(view.layout.background());
            canvas.scale((self.factor, self.factor));
            canvas.translate((0.0, -view.scroll));
            if sync_colors {
                view.layout
                    .paint_overlays_sync(canvas, visible.clone(), &self.theme, &[]);
            } else {
                view.layout
                    .paint_overlays(canvas, visible.clone(), &self.theme, &[]);
            }
            if let Some(toolbar) = &self.toolbar {
                toolbar.paint(canvas, &view, visible.clone(), point, &self.theme);
            }
            if let Some((a, b)) = selection {
                view.layout
                    .paint_selection(canvas, a, b, visible, self.theme.selection);
            }
        })?;
        #[cfg(feature = "linux-accessibility")]
        if self.accessibility.active() {
            self.accessibility_frame = self.accessibility.presented(Presented {
                source: self.page.document(),
                layout: view.layout,
                first_block: view.first,
                scroll: view.scroll,
                viewport,
                factor: self.factor,
                theme: &self.theme,
                copy_font: self.toolbar.as_ref().map(Toolbar::copy_font),
                allow_link,
            });
        }
        #[cfg(feature = "syntax")]
        self.page.prefetch_visible(&self.theme);
        if let Some(cache) = &mut self.cache {
            if self.page.reflow_at().is_none() {
                if let Some(source) = self.page.cache_source() {
                    cache.schedule_read(source, geometry, &self.theme);
                }
            }
        }
        Ok(())
    }

    #[cfg(feature = "linux-accessibility")]
    pub(super) fn take_accessibility_frame(&mut self) -> Option<Frame> {
        self.accessibility_frame.take()
    }

    #[cfg(feature = "linux-accessibility")]
    fn cancel_accessibility_jump(&mut self) {
        self.page.cancel_reveal();
        self.accessibility.cancel_reveal();
    }

    #[cfg(feature = "linux-accessibility")]
    fn accessibility_command(&mut self, command: AccessibilityCommand) {
        if let AccessibilityCommand::Click(generation, id) = command {
            match self.accessibility.click(self.page.document(), &self.theme, generation, id) {
                Some(Event::LinkClick { url, .. }) => open_link(&url),
                Some(Event::CodeCopy { text, .. }) => {
                    if let Some(toolbar) = &self.toolbar {
                        toolbar.copy(text);
                    }
                }
                _ => {}
            }
        } else if let Some(target) = self.accessibility.reveal(self.page.document(), &self.theme, command) {
            self.page.cancel_reveal();
            if let Some(anchor) = target {
                self.page.reveal(anchor);
            }
        }
    }

    fn toolbar_click(&mut self, down: bool) -> bool {
        let point = self.point();
        self.toolbar
            .as_mut()
            .is_some_and(|toolbar| toolbar.click(down, &self.page, point, &self.theme))
    }

    fn point(&self) -> [f32; 2] {
        [
            self.pointer.x as f32 / self.factor,
            self.pointer.y as f32 / self.factor,
        ]
    }

    fn hit(&self) -> Option<TextPosition> {
        let [x, y] = self.point();
        self.page.view()?.hit(x, y)
    }

    fn update_title(&self) {
        self.window.set_title(&format!(
            "JadeMarkdown · {} · {}%",
            self.title,
            (self.zoom * 100.0).round()
        ));
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn allow_link(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn open_link(url: &str) {
    if allow_link(url) {
        let url = url.to_owned();
        let _ = std::thread::Builder::new()
            .name("jade-open-link".into())
            .spawn(move || {
                if let Err(error) = std::process::Command::new("xdg-open").arg(url).status() {
                    eprintln!("Could not open link: {error}");
                }
            });
    }
}
