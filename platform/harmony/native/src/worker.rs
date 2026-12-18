//! One native owner, one latest-size mailbox. ArkTS never handles glyphs or pixels.
use crate::{
    find::{Find, Reply as FindReply, Request as FindRequest},
    input::{self, Input, Pointer, PointerRoute},
    page::{Page, Seek, View},
    selection::Chrome,
    surface::Surface,
};
use jade_markdown::{
    skia::{Canvas, Color, Contains, Font, FontMgr, FontStyle, Point, Rect},
    CopyButtonState, Event, ReaderSelection, Renderer, TextSelection, Theme,
};
#[cfg(feature = "example-preview")]
use jade_markdown::{
    skia::{Data, Image},
    ImageLoader,
};
use std::{
    collections::VecDeque,
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;
use crate::accessibility::{self, Emit, FocusReceipt, Projection, Request};
use jade_markdown::AccessibilityId;

pub(super) type Notify = extern "C" fn(*mut c_void, u32, *const u8, usize);
pub(super) type Release = extern "C" fn(*mut c_void);
pub(super) struct Callback {
    pub data: usize,
    pub notify: Notify,
    pub release: Release,
    pub accessibility: Emit,
}
impl Callback {
    fn send(&self, kind: u32, text: &str) {
        (self.notify)(self.data as *mut c_void, kind, text.as_ptr(), text.len());
    }
}
impl Drop for Callback {
    fn drop(&mut self) {
        (self.release)(self.data as *mut c_void);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub width: u32,
    pub height: u32,
    pub density: f32,
    pub font_scale: f32,
}
impl Metrics {
    pub(super) fn zoom(self) -> f32 {
        self.density * self.font_scale
    }
    fn logical_height(self) -> f32 {
        self.height as f32 / self.zoom()
    }
    fn content_width(self) -> f32 {
        (self.width as f32 / self.zoom()).min(820.0)
    }
    pub(super) fn left_px(self) -> f32 {
        ((self.width as f32 - self.content_width() * self.zoom()) * 0.5)
            .max(0.0)
            .floor()
    }
}
#[derive(Default)]
pub(super) struct Work {
    pub surface: Option<u64>,
    pub metrics: Option<Metrics>,
    pub visible: Option<bool>,
    pub open: Option<(Vec<u8>, bool, u64)>,
    accessibility: VecDeque<Request>,
    accessibility_mode: Option<u64>,
    find: Option<FindRequest>,
    find_step: Option<(u32, i32)>,
    pub(super) find_reply: Option<FindReply>,
    pub dark: Option<bool>,
    pub search_colors: Option<[Option<Color>; 2]>,
    input: VecDeque<Input>,
    pub dirty: bool,
}
impl Work {
    fn idle(&self) -> bool {
        self.surface.is_none()
            && self.metrics.is_none()
            && self.visible.is_none()
            && self.open.is_none()
            && self.find.is_none()
            && self.find_step.is_none()
            && self.find_reply.is_none()
            && self.dark.is_none()
            && self.search_colors.is_none()
            && self.input.is_empty()
            && self.accessibility.is_empty()
            && self.accessibility_mode.is_none()
            && !self.dirty
    }
}

pub(super) struct Inbox {
    work: Mutex<Work>,
    wake: Condvar,
    epoch: AtomicU64,
    lifetime: AtomicU64,
    find_generation: AtomicU64,
    accessibility_subscription: AtomicU64,
    accessibility_reveal: AtomicU64,
    closed: AtomicBool,
}
impl Inbox {
    fn new() -> Self {
        Self {
            work: Mutex::new(Work::default()),
            wake: Condvar::new(),
            epoch: AtomicU64::new(1),
            lifetime: AtomicU64::new(1),
            find_generation: AtomicU64::new(1),
            accessibility_subscription: AtomicU64::new(0),
            accessibility_reveal: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }
    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(|err| err.into_inner())
    }
    pub(super) fn update(&self, invalidates: bool, update: impl FnOnce(&mut Work)) {
        let mut work = self.work();
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        update(&mut work);
        if invalidates {
            self.lifetime.fetch_add(1, Ordering::AcqRel);
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        self.wake.notify_one();
    }
    pub(super) fn accessibility(&self, request: Request) -> bool {
        let mut work = self.work();
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let current = self.accessibility_subscription.load(Ordering::Acquire);
        if matches!(
            request.command,
            accessibility::SNAPSHOT | accessibility::STOP
        ) {
            if request.subscription <= current
                || (request.subscription & 1 != 0) != (request.command == accessibility::SNAPSHOT)
            {
                return false;
            }
            // Subscribe/unsubscribe has its own replaceable slot; it cannot
            // be lost behind a full queue of older AT actions.
            self.accessibility_subscription
                .store(request.subscription, Ordering::Release);
            work.accessibility_mode = Some(request.subscription);
            self.accessibility_reveal.store(0, Ordering::Release);
            work.accessibility.clear();
            self.wake.notify_one();
            return true;
        }
        if request.subscription != current || current & 1 == 0 {
            return false;
        }
        if request.command == accessibility::CANCEL_REVEAL {
            if request.sequence != 0 && self.accessibility_reveal
                .compare_exchange(request.sequence, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                work.accessibility.retain(|queued| queued.sequence != request.sequence);
            }
            return true;
        }
        if work.accessibility.len() >= 8 {
            return false;
        }
        if matches!(request.command, accessibility::REVEAL_BEFORE | accessibility::REVEAL_AFTER) {
            if request.sequence == 0 {
                return false;
            }
            self.accessibility_reveal.store(request.sequence, Ordering::Release);
        }
        if !work.accessibility.contains(&request) {
            work.accessibility.push_back(request);
        }
        self.wake.notify_one();
        true
    }

    pub(super) fn document(&self, bytes: Vec<u8>, bundled: bool, generation: u64) {
        self.update(true, |work| {
            work.open = Some((bytes, bundled, generation));
            work.accessibility.clear();
            work.find = None;
            work.find_step = None;
            work.find_reply = None;
            self.find_generation.fetch_add(1, Ordering::AcqRel);
        });
    }

    pub(super) fn current_find(&self) -> u64 {
        self.find_generation.load(Ordering::Acquire)
    }

    pub(super) fn find(&self, id: u32, query: String) {
        self.update(false, |work| {
            let generation = self.find_generation.fetch_add(1, Ordering::AcqRel) + 1;
            work.find = Some(FindRequest {
                id,
                generation,
                query,
            });
            work.find_step = None;
            work.find_reply = None;
        });
    }

    pub(super) fn find_step(&self, id: u32, direction: i32) {
        self.update(false, |work| {
            let previous = work
                .find_step
                .filter(|&(key, _)| key == id)
                .map_or(0, |(_, n)| n);
            work.find_step = Some((id, (previous + direction).clamp(-2048, 2048)));
        });
    }

    pub(super) fn metrics(&self, value: Metrics) {
        let mut work = self.work();
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        work.metrics = Some(value);
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.wake.notify_one();
    }
    pub(super) fn pointer(&self, value: Pointer) {
        self.update(false, |work| Input::Pointer(value).enqueue(&mut work.input));
    }

    pub(super) fn wheel(&self, delta: [f32; 2]) {
        if delta != [0.0, 0.0] {
            let delta = delta.map(|amount| amount.clamp(-16000.0, 16000.0));
            self.update(false, |work| Input::Wheel(delta).enqueue(&mut work.input));
        }
    }

    pub(super) fn stop(&self) {
        let _guard = self.work();
        self.closed.store(true, Ordering::Release);
        self.find_generation.fetch_add(1, Ordering::AcqRel);
        self.lifetime.fetch_add(1, Ordering::AcqRel);
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.wake.notify_one();
    }
    fn take(&self, work_due: bool, deadline: Option<Instant>) -> Option<(Work, u64, u64)> {
        let mut work = self.work();
        if work.idle() && !self.closed.load(Ordering::Acquire) && !work_due {
            work = if let Some(deadline) = deadline {
                self.wake
                    .wait_timeout(work, deadline.saturating_duration_since(Instant::now()))
                    .unwrap_or_else(|err| err.into_inner())
                    .0
            } else {
                self.wake.wait(work).unwrap_or_else(|err| err.into_inner())
            };
        }
        (!self.closed.load(Ordering::Acquire)).then(|| {
            (
                std::mem::take(&mut *work),
                self.epoch.load(Ordering::Acquire),
                self.lifetime.load(Ordering::Acquire),
            )
        })
    }
}

pub(super) fn spawn(callback: Callback) -> std::io::Result<Arc<Inbox>> {
    let inbox = Arc::new(Inbox::new());
    let native = inbox.clone();
    thread::Builder::new()
        .name("jademarkdown-ohos".into())
        .spawn(move || {
            let mut reader = Reader::new(&native, callback);
            while let Some((work, epoch, lifetime)) = native.take(reader.busy(), reader.deadline())
            {
                reader.tick(&native, work, epoch, lifetime);
            }
        })?;
    Ok(inbox)
}

#[cfg(feature = "example-preview")]
struct FixtureImage;
#[cfg(feature = "example-preview")]
impl ImageLoader for FixtureImage {
    fn load(&self, name: &str) -> Option<Image> {
        (name == "jade-preview.png").then_some(())?;
        Image::from_encoded(Data::new_copy(include_bytes!(
            env!("JADE_HARMONY_PREVIEW_PNG")
        )))
    }
}

type AccessibilityPosition = (usize, u32, u32);

fn accessibility_position(view: &crate::page::View<'_>, x: f32) -> AccessibilityPosition {
    (view.first, view.scroll.to_bits(), x.to_bits())
}

struct Reader {
    renderer: Renderer,
    page: Option<Page>,
    find: Find,
    theme: Theme,
    theme_search_colors: [Color; 2],
    search_colors: [Option<Color>; 2],
    toolbar: Option<Font>,
    metrics: Option<Metrics>,
    surface: Option<Surface>,
    visible: bool,
    pending_draw: bool,
    paint_revision: Option<u64>,
    accessibility_subscription: u64,
    accessibility_document: u64,
    accessibility_focus: Option<FocusReceipt>,
    accessibility_scroll_from: Option<AccessibilityPosition>,
    accessibility_stamp: Option<(u64, usize, [u32; 4])>,
    pointer: Option<[f32; 2]>,
    dragging: bool,
    drag_scrolled: bool,
    armed_mouse_word: Option<(Instant, TextSelection)>,
    pressed_code: Option<usize>,
    selection: ReaderSelection,
    touch_selection: bool,
    chrome: Option<Chrome>,
    scroll_x: f32,
    callback: Callback,
    first_frame: bool,
    retry: Option<Instant>,
    retry_left: u8,
    last_submitted: Option<Instant>,
}

fn theme(dark: bool, toolbar: bool) -> Theme {
    let mut theme = if dark { Theme::dark() } else { Theme::light() };
    theme.fonts.body = ["HarmonyOS Sans", "Noto Sans CJK SC", "sans-serif"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    theme.fonts.code = [
        "HarmonyOS Sans Mono",
        "Noto Sans Mono",
        "monospace",
        "HarmonyOS Sans",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    theme.code_title.enabled = true;
    theme.code_copy.enabled = toolbar;
    theme
}

fn renderer(inbox: &Arc<Inbox>, bundled: bool) -> Renderer {
    let weak = Arc::downgrade(inbox);
    let renderer = Renderer::default().with_event_handler(move |event| {
        if matches!(event, Event::HighlightUpdated { .. }) {
            if let Some(inbox) = weak.upgrade() {
                inbox.update(false, |work| work.dirty = true);
            }
        }
    });
    #[cfg(feature = "example-preview")]
    if bundled {
        return renderer.with_image_loader(Arc::new(FixtureImage));
    }
    #[cfg(not(feature = "example-preview"))]
    let _ = bundled;
    renderer
}

impl Reader {
    fn new(inbox: &Arc<Inbox>, callback: Callback) -> Self {
        let fonts = FontMgr::new();
        let toolbar = fonts
            .match_family_style("HarmonyOS Sans", FontStyle::normal())
            .or_else(|| fonts.legacy_make_typeface(None, FontStyle::normal()))
            .map(|face| Font::new(face, 12.0));
        if fonts.count_families() == 0 {
            callback.send(3, "No system fonts loaded by the Skia font manager.");
        }
        let theme = theme(false, toolbar.is_some());
        Self {
            renderer: renderer(inbox, false),
            page: None,
            find: Find::default(),
            theme_search_colors: [theme.search_highlight, theme.active_search_highlight],
            search_colors: [None; 2],
            theme,
            toolbar,
            metrics: None,
            surface: None,
            visible: false,
            pending_draw: true,
            paint_revision: None,
            accessibility_subscription: 0,
            accessibility_document: 0,
            accessibility_focus: None,
            accessibility_scroll_from: None,
            accessibility_stamp: None,
            pointer: None,
            dragging: false,
            drag_scrolled: false,
            armed_mouse_word: None,
            pressed_code: None,
            selection: ReaderSelection::default(),
            touch_selection: false,
            chrome: None,
            scroll_x: 0.0,
            callback,
            first_frame: true,
            retry: None,
            retry_left: 2,
            last_submitted: None,
        }
    }

    fn ready(&self) -> bool {
        self.visible && self.surface.is_some() && self.metrics.is_some() && self.page.is_some()
    }
    fn busy(&self) -> bool {
        self.ready()
            && self.retry.is_none()
            && self.page.as_ref().is_some_and(|page| {
                page.indexing() || self.find.wants_viewport(page.deadline().is_some())
            })
    }
    fn deadline(&self) -> Option<Instant> {
        if !self.ready() {
            return None;
        }
        self.retry.or_else(|| self.page.as_ref()?.deadline())
    }

    fn tick(&mut self, inbox: &Arc<Inbox>, mut work: Work, epoch: u64, lifetime: u64) {
        let has_input = !work.idle();
        let mut geometry = work.dirty;
        if let Some(visible) = work.visible {
            self.visible = visible;
            if !visible {
                self.accessibility_scroll_from = None;
                self.publish_chrome(None);
            }
            self.cancel_press();
            geometry = true;
        }
        if let Some(id) = work.surface {
            self.accessibility_scroll_from = None;
            self.publish_chrome(None);
            self.surface = None;
            if id != 0 {
                self.surface = Surface::create(id);
                if self.surface.is_none() {
                    self.callback
                        .send(3, "Could not open the HarmonyOS surface.");
                }
            }
            self.cancel_press();
            self.paint_revision = None;
            self.last_submitted = None;
            geometry = true;
        }
        if let Some(metrics) = work.metrics {
            self.metrics = (metrics.width > 0 && metrics.height > 0).then_some(metrics);
            geometry = true;
        }
        if let Some((bytes, bundled, generation)) = work.open.take() {
            self.accessibility_document = generation;
            self.accessibility_focus = None;
            self.accessibility_scroll_from = None;
            self.accessibility_stamp = None;
            self.find.reset();
            if let Some(page) = &mut self.page {
                page.cancel_find_window();
            }
            match std::str::from_utf8(&bytes) {
                Ok(source) => {
                    self.page = Some(Page::open(
                        source.strip_prefix('\u{feff}').unwrap_or(source),
                    ));
                    self.renderer = renderer(inbox, bundled);
                    self.scroll_x = 0.0;
                    self.selection.clear();
                    self.touch_selection = false;
                    self.publish_chrome(None);
                    self.cancel_press();
                    self.first_frame = true;
                    self.paint_revision = None;
                    geometry = true;
                }
                Err(_) => {
                    self.accessibility_document = 0;
                    self.callback.send(3, "Choose a UTF-8 Markdown file.");
                }
            }
        }
        if let Some(subscription) = work.accessibility_mode {
            self.accessibility_subscription = subscription;
            self.accessibility_focus = None;
            self.accessibility_scroll_from = None;
            self.accessibility_stamp = None;
            self.pending_draw |= subscription & 1 != 0;
        }
        for request in work.accessibility.drain(..) {
            let keep = request.sequence == 0 ||
                request.sequence == inbox.accessibility_reveal.load(Ordering::Acquire);
            if keep && request.subscription == inbox.accessibility_subscription.load(Ordering::Acquire) {
                self.accessibility_command(request);
            }
        }
        let mut find_changed = false;
        if let Some(request) = work
            .find
            .take()
            .filter(|request| request.generation == inbox.current_find())
        {
            if let Some(page) = &mut self.page {
                page.cancel_find_window();
            }
            let source = self.page.as_ref().map(Page::source);
            match self.find.start(request, source, inbox) {
                Ok(true) => self.callback.send(9, &self.find.wire()),
                Ok(false) => {}
                Err(_) => {
                    self.callback.send(9, &self.find.wire());
                    self.callback.send(7, "无法启动查找。");
                }
            }
            self.pending_draw = true;
        }
        if let Some(reply) = work.find_reply.take() {
            find_changed = self.find.accept(reply, inbox.current_find());
        }
        if let Some((id, direction)) = work.find_step.take() {
            find_changed |= self.find.step(id, direction, inbox.current_find());
        }
        if find_changed {
            self.callback.send(9, &self.find.wire());
            self.pending_draw = true;
        }
        let style_changed = work.dark.is_some();
        if let Some(dark) = work.dark {
            self.theme = theme(dark, self.toolbar.is_some());
            self.theme_search_colors = [
                self.theme.search_highlight,
                self.theme.active_search_highlight,
            ];
            geometry = true;
        }
        if let Some(overrides) = work.search_colors {
            self.search_colors = overrides;
            self.pending_draw = true;
        }
        if style_changed || work.search_colors.is_some() {
            self.theme.search_highlight =
                self.search_colors[0].unwrap_or(self.theme_search_colors[0]);
            self.theme.active_search_highlight =
                self.search_colors[1].unwrap_or(self.theme_search_colors[1]);
        }
        if !self.ready() {
            self.cancel_press();
            for input in work.input {
                if let Input::Pointer(pointer) = input {
                    self.selection_command(pointer.action);
                }
            }
            self.pending_draw = true;
            self.retry = None;
            return;
        }
        let metrics = self.metrics.unwrap();
        if geometry {
            self.page.as_mut().unwrap().fit(
                &self.renderer,
                &self.theme,
                metrics.content_width(),
                metrics.logical_height(),
                style_changed,
            );
            self.pending_draw = true;
        }
        self.clamp_scroll_x(metrics);
        self.handle_input(work.input, epoch, metrics);
        let mut local_seek = false;
        if self.find.seeking && (find_changed || !has_input) {
            if let Some(hit) = self.find.active(inbox.current_find()) {
                match self
                    .page
                    .as_mut()
                    .unwrap()
                    .seek(&self.renderer, &self.theme, hit)
                {
                    Seek::Visible(x) => {
                        let page = self.page.as_ref().unwrap();
                        let max_x = page.view().map_or(0.0, |v| v.layout.content_width())
                            - metrics.content_width();
                        self.scroll_x = x.min(max_x.max(0.0));
                        self.paint_revision = None;
                        self.cancel_press();
                        self.pending_draw = true;
                        self.find.seeking = false;
                    }
                    Seek::Local => local_seek = true,
                    Seek::Index => self.find.waits_for_index = true,
                    Seek::Missing => self.find.seeking = false,
                }
                if !self.find.seeking {
                    self.callback.send(9, &self.find.wire());
                }
                if local_seek {
                    self.find.waits_for_index = false;
                }
            } else {
                self.find.seeking = false;
                self.find.waits_for_index = false;
                self.page.as_mut().unwrap().cancel_find_window();
            }
        }
        if !has_input
            && !local_seek
            && !self.pending_draw
            && self
                .page
                .as_mut()
                .unwrap()
                .advance(&self.renderer, &self.theme)
        {
            self.pending_draw = true;
        }
        if has_input {
            self.retry_left = 2;
            self.retry = None;
        }
        if self.pending_draw && self.retry.is_none_or(|due| Instant::now() >= due) {
            self.retry = None;
            if self.draw(inbox, epoch, lifetime, metrics) {
                self.pending_draw = false;
                self.last_submitted = Some(Instant::now());
                self.paint_revision =
                    (inbox.epoch.load(Ordering::Acquire) == epoch).then_some(epoch);
                if self.first_frame {
                    self.first_frame = false;
                    self.callback.send(4, "ready");
                }
            } else if self.retry_left > 0 {
                self.retry_left -= 1;
                self.retry = Some(Instant::now() + Duration::from_millis(16));
            } else {
                self.pending_draw = false;
            }
        }
    }

    fn handle_input(&mut self, events: VecDeque<Input>, epoch: u64, metrics: Metrics) {
        let painted = self.paint_revision == Some(epoch);
        let mut scrolled = false;
        for event in events {
            match event {
                Input::Wheel(delta) => {
                    self.scroll_input(delta, metrics, painted);
                    scrolled = true;
                }
                Input::Pointer(pointer) => {
                    if self.selection_command(pointer.action) {
                        continue;
                    }
                    let text_drag = self.dragging && self.pressed_code.is_none()
                        && self.selection.range().is_some();
                    match input::pointer_route(pointer.action, painted, scrolled, text_drag) {
                        PointerRoute::Presented => self.input(pointer, metrics, true),
                        PointerRoute::Drag => self.input(pointer, metrics, false),
                        PointerRoute::Cancel => {
                            self.pending_draw |= self.pressed_code.is_some() || self.pointer.is_some();
                            self.cancel_press();
                        }
                    }
                }
            }
        }
    }

    fn clamp_scroll_x(&mut self, metrics: Metrics) {
        let max = self.page.as_ref().and_then(Page::view)
            .map_or(0.0, |view| view.layout.content_width()) - metrics.content_width();
        self.scroll_x = self.scroll_x.min(max.max(0.0));
    }

    fn accessibility_position(&self) -> Option<AccessibilityPosition> {
        if self.accessibility_subscription & 1 == 0 {
            return None;
        }
        self.page.as_ref().and_then(Page::view)
            .map(|view| accessibility_position(&view, self.scroll_x))
    }

    fn note_accessibility_scroll(&mut self, before: Option<AccessibilityPosition>) {
        if self.accessibility_scroll_from.is_none() {
            if let Some(before) = before {
                if self.accessibility_position().is_some_and(|after| after != before) {
                    self.accessibility_scroll_from = Some(before);
                }
            }
        }
    }

    fn scroll_input(&mut self, delta: [f32; 2], metrics: Metrics, painted: bool) {
        let before = self.accessibility_position();
        self.armed_mouse_word = None;
        if !painted {
            self.cancel_press();
        }
        self.drag_scrolled |= self.dragging;
        let page = self.page.as_mut().unwrap();
        if self.find.seeking {
            self.find.seeking = false;
            self.find.waits_for_index = false;
            page.cancel_find_window();
            self.callback.send(9, &self.find.wire());
        }
        page.scroll(&self.renderer, &self.theme, delta[1] / metrics.zoom());
        let old_scroll_x = self.scroll_x;
        self.scroll_x = (self.scroll_x + delta[0] / metrics.zoom()).max(0.0);
        self.clamp_scroll_x(metrics);
        if let Some(point) = &mut self.pointer {
            point[0] += self.scroll_x - old_scroll_x;
            if self.dragging && self.pressed_code.is_none() {
                if let Some((range, hit)) = self.selection.range().zip(
                    self.page.as_ref().and_then(Page::view).and_then(|view| view.hit(*point)),
                ) {
                    self.selection.set(Some(TextSelection::new(range.anchor, hit)));
                }
            }
        }
        self.note_accessibility_scroll(before);
        self.pending_draw = true;
    }

    fn cancel_press(&mut self) {
        self.armed_mouse_word = None;
        self.dragging = false;
        self.drag_scrolled = false;
        self.pressed_code = None;
        self.pointer = None;
    }

    fn accessibility_command(&mut self, request: Request) {
        if request.document != self.accessibility_document
            || request.subscription != self.accessibility_subscription
            || !self.visible
        {
            return;
        }
        let before = matches!(request.command, accessibility::REVEAL_BEFORE |
            accessibility::REVEAL_AFTER | accessibility::PAGE_UP | accessibility::PAGE_DOWN)
            .then(|| self.accessibility_position()).flatten();
        let Some(page) = self.page.as_mut() else {
            return;
        };
        match request.command {
            accessibility::ACTIVATE | accessibility::COPY => {
                let event = accessibility::action_event(
                    page.document(),
                    request.key.owner,
                    request.command == accessibility::COPY,
                    &self.theme,
                );
                if let Some(Event::CodeCopy { text, .. }) = event {
                    if text.len() <= MAX_BYTES {
                        self.callback.send(8, &text);
                    }
                } else {
                    self.notify_tap(event);
                }
            }
            accessibility::REVEAL_BEFORE | accessibility::REVEAL_AFTER => {
                let ahead = request.command == accessibility::REVEAL_AFTER;
                // Complete even when the target is not yet measurable. Without
                // a receipt the provider can suppress the next swipe forever.
                let mut reply = FocusReceipt {
                    sequence: request.sequence,
                    target: None,
                };
                let document = page.document();
                if let Some((key, anchor)) = accessibility::neighbor(
                    document, request.key, ahead, &self.theme, self.toolbar.is_some(),
                )
                .and_then(|key| Some((key, document.accessibility_reading_anchor(key)?)))
                {
                    if page.reveal_accessibility(&self.renderer, &self.theme, anchor) {
                        reply.target = Some(key);
                    }
                }
                self.accessibility_focus = Some(reply);
                self.paint_revision = None;
                self.pending_draw = true;
            }
            accessibility::PAGE_UP | accessibility::PAGE_DOWN => {
                if let Some(metrics) = self.metrics {
                    let ahead = request.command == accessibility::PAGE_DOWN;
                    page.scroll(
                        &self.renderer,
                        &self.theme,
                        metrics.logical_height() * if ahead { 0.85 } else { -0.85 },
                    );
                    self.paint_revision = None;
                    self.pending_draw = true;
                }
            }
            _ => {}
        }
        self.note_accessibility_scroll(before);
    }

    fn selection_command(&mut self, action: u32) -> bool {
        // Keyboard commands operate on the document, even before a fresh hit map.
        match action {
            6 => {
                if let Some(page) = &self.page {
                    let _ = self.selection.copy_selection(page.document(), |text| {
                        if text.len() <= MAX_BYTES {
                            self.callback.send(1, text);
                        } else {
                            self.callback.send(7, "Selection is too large to copy.");
                        }
                        Ok::<(), std::convert::Infallible>(())
                    });
                }
            }
            12 => {
                self.cancel_press();
                self.pending_draw |= self.touch_selection;
                self.touch_selection = false;
                if let Some(page) = &self.page {
                    self.pending_draw |= self.selection.select_all(page.document());
                }
            }
            13 => {
                self.cancel_press();
                self.touch_selection = false;
                self.selection.clear();
                self.pending_draw = true;
            }
            _ => return false,
        }
        true
    }

    fn input(&mut self, event: Pointer, metrics: Metrics, allow_click: bool) {
        let point = [
            (event.x - metrics.left_px()) / metrics.zoom() + self.scroll_x,
            event.y / metrics.zoom(),
        ];
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let Some(view) = page.view() else { return };
        let hovered = self
            .toolbar
            .as_ref()
            .and_then(|font| code_at(&view, point, &self.theme, font));
        match event.action {
            0 => {
                let previous = self.pointer.and_then(|old| {
                    self.toolbar
                        .as_ref()
                        .and_then(|font| code_at(&view, old, &self.theme, font))
                });
                self.pointer = Some(point);
                if self.dragging && self.pressed_code.is_none() {
                    if let Some((range, hit)) = self.selection.range().zip(view.hit(point)) {
                        self.pending_draw |= self
                            .selection
                            .set(Some(TextSelection::new(range.anchor, hit)));
                    }
                } else if previous != hovered {
                    self.pending_draw = true;
                }
            }
            1 => {
                self.pointer = Some(point);
                self.pressed_code = hovered;
                self.dragging = true;
                self.drag_scrolled = false;
                if hovered.is_none() {
                    self.touch_selection = false;
                    self.selection
                        .set(view.hit(point).map(|hit| TextSelection::new(hit, hit)));
                }
                self.pending_draw = true;
            }
            2 if self.dragging => {
                self.dragging = false;
                let scrolled = std::mem::take(&mut self.drag_scrolled);
                let click = allow_click && !scrolled;
                let armed_word = self.armed_mouse_word.take();
                if let Some(pressed) = self.pressed_code.take() {
                    if let Some(code) = hovered
                        .filter(|h| click && *h == pressed)
                        .and_then(|index| page.code_source(index))
                    {
                        self.callback.send(8, &code);
                    }
                } else {
                    if let Some((range, hit)) = self.selection.range().zip(view.hit(point)) {
                        self.selection
                            .set(Some(TextSelection::new(range.anchor, hit)));
                    }
                    if click && !self
                        .selection
                        .range()
                        .is_some_and(|range| !range.is_empty())
                    {
                        let at = [point[0], point[1] + view.scroll];
                        let action = view.layout.click_with_block_base(at, view.first);
                        let expansion = if action.is_none() {
                            armed_word.and_then(|(when, armed)| {
                                if when.elapsed() > Duration::from_millis(500) {
                                    return None;
                                }
                                let (a, b) = view.layout.word_at(at)?;
                                if a.with_block_base(view.first)? != armed.anchor
                                    || b.with_block_base(view.first)? != armed.focus
                                {
                                    return None;
                                }
                                // Identical expansion to desktop: paragraph in
                                // prose, line in code, falling back to the word.
                                Some(
                                    view.layout.expanded_selection_at(a)
                                        .and_then(|(a, b)| Some(TextSelection::new(
                                            a.with_block_base(view.first)?,
                                            b.with_block_base(view.first)?,
                                        )))
                                        .unwrap_or(armed),
                                )
                            })
                        } else {
                            None
                        };
                        if let Some(expanded) = expansion {
                            self.selection.set(Some(expanded));
                        } else {
                            self.notify_tap(action);
                        }
                    }
                }
                self.pending_draw = true;
            }
            3 => {
                self.armed_mouse_word = None;
                self.dragging = false;
                if hovered.is_none() {
                    self.touch_selection = false;
                    let selected = self
                        .selection
                        .range()
                        .is_some_and(|range| !range.is_empty());
                    self.selection.clear();
                    if !selected {
                        // Dismissing a range consumes the tap, even over a link.
                        self.notify_tap(
                            view.layout.click_with_block_base(
                                [point[0], point[1] + view.scroll],
                                view.first,
                            ),
                        );
                    }
                }
                // Touch code buttons are dispatched only by their down/up pair.
                self.pending_draw = true;
            }
            4 | 14 => {
                // Desktop double click and touch long press share the text hit
                // test, but only the touch gesture should show mobile handles.
                let document_point = [point[0], point[1] + view.scroll];
                if hovered.is_none()
                    && (event.action == 4
                        || !matches!(
                            view.layout.click_with_block_base(document_point, view.first),
                            Some(Event::LinkClick { .. } | Event::ImageClick { .. })
                        ))
                {
                    let range = view
                        .layout
                        .word_at(document_point)
                        .and_then(|(a, b)| {
                            Some(TextSelection::new(
                                a.with_block_base(view.first)?,
                                b.with_block_base(view.first)?,
                            ))
                        });
                    self.armed_mouse_word = if event.action == 14 {
                        range.map(|word| (Instant::now(), word))
                    } else {
                        None
                    };
                    self.selection.set(range);
                    self.touch_selection = event.action == 4 && range.is_some();
                    self.pending_draw = true;
                }
            }
            5 => {
                self.cancel_press();
                self.pending_draw = true;
            }
            7 | 8 => {
                if self.touch_selection {
                    if let Some((range, hit)) = self.selection.range().zip(view.hit(point)) {
                        let (start, end) = range.ordered();
                        let (start, end) = if event.action == 7 && hit < end {
                            (hit, end)
                        } else if event.action == 8 && hit > start {
                            (start, hit)
                        } else {
                            (start, end)
                        };
                        self.selection.set(Some(TextSelection::new(start, end)));
                        self.pending_draw = true;
                    }
                }
            }
            9 => {
                self.pressed_code = hovered;
                self.pointer = hovered.map(|_| point);
                self.pending_draw |= hovered.is_some();
            }
            10 => {
                if self.pressed_code.is_some() && self.pressed_code != hovered {
                    self.cancel_press();
                    self.pending_draw = true;
                }
            }
            11 => {
                if let Some(pressed) = self.pressed_code.take() {
                    self.pointer = None;
                    if let Some(code) = hovered
                        .filter(|h| *h == pressed)
                        .and_then(|index| page.code_source(index))
                    {
                        self.callback.send(8, &code);
                    }
                    self.pending_draw = true;
                }
            }

            _ => {}
        }
    }

    fn notify_tap(&self, event: Option<Event>) {
        match event {
            Some(Event::LinkClick { url, .. }) => self.callback.send(2, &url),
            Some(Event::ImageClick { dest, .. }) => self.callback.send(6, &dest),
            _ => {}
        }
    }

    fn draw(&mut self, inbox: &Inbox, epoch: u64, lifetime: u64, metrics: Metrics) -> bool {
        if inbox.epoch.load(Ordering::Acquire) != epoch || inbox.closed.load(Ordering::Acquire) {
            return false;
        }
        let Some(page) = self.page.as_mut() else {
            return false;
        };
        page.prefetch(&self.theme);
        let Some(view) = page.view() else {
            return false;
        };
        let Some(surface) = self.surface.as_mut() else {
            return false;
        };
        let Ok(mut frame) = surface.begin(metrics.width, metrics.height) else {
            return false;
        };
        let theme = &self.theme;
        let visible = view.scroll..view.scroll + metrics.logical_height();
        let search = self.find.overlay(inbox.current_find(), view.first);
        let rendered = frame.draw(|canvas| {
            canvas.clear(theme.background);
            canvas.save();
            let left = metrics.left_px();
            canvas.clip_rect(
                Rect::from_xywh(
                    left,
                    0.0,
                    metrics.content_width() * metrics.zoom(),
                    metrics.height as f32,
                ),
                None,
                false,
            );
            canvas.translate((left, 0.0));
            canvas.scale((metrics.zoom(), metrics.zoom()));
            canvas.translate((-self.scroll_x, -view.scroll));
            view.layout.paint_document_search(
                canvas,
                visible.clone(),
                theme,
                search,
                page.deadline().is_some(),
            );
            if let Some((a, b)) = self.selection.range().and_then(|range| {
                view.layout
                    .local_selection(range.anchor, range.focus, view.first)
            }) {
                view.layout
                    .paint_selection(canvas, a, b, visible.clone(), theme.selection);
            }
            paint_toolbar(
                canvas,
                &view,
                visible.clone(),
                self.pointer,
                self.pressed_code,
                theme,
                self.toolbar.as_ref(),
            );
            canvas.restore();
        });
        // An input stream faster than drawing must not leave the surface
        // frozen until the user stops dragging. Permit this already measured
        // intermediate *geometry* only if no recent commit and the document,
        // visibility and native surface are all still the same. Its layout
        // cannot become the hit-test map for a different viewport revision.
        let current_geometry = inbox.epoch.load(Ordering::Acquire) == epoch;
        let starved = self
            .last_submitted
            .is_none_or(|last| last.elapsed() >= Duration::from_millis(36));
        let publish = rendered
            && (current_geometry || starved)
            && inbox.lifetime.load(Ordering::Acquire) == lifetime
            && !inbox.closed.load(Ordering::Acquire);
        let chrome = self.selection.range().and_then(|range| {
            Chrome::for_view(
                &view,
                range.ordered(),
                self.scroll_x,
                metrics,
                self.touch_selection,
            )
        });
        let presented = frame.finish(publish) == 0 && publish;
        if presented && current_geometry {
            let subscription = self.accessibility_subscription;
            let receipt = self.accessibility_focus.filter(|reply| {
                reply.sequence == inbox.accessibility_reveal.load(Ordering::Acquire)
            });
            self.accessibility_focus = receipt;
            if subscription & 1 != 0
                && self.accessibility_document != 0
                && subscription == inbox.accessibility_subscription.load(Ordering::Acquire)
            {
                let [width, height] = view.layout.size();
                let stamp = (
                    epoch,
                    view.first,
                    [
                        view.scroll.to_bits(),
                        self.scroll_x.to_bits(),
                        width.to_bits(),
                        height.to_bits(),
                    ],
                );
                // A scroll that returned to its origin before presentation is silent.
                let scrolled = self.accessibility_scroll_from.is_some_and(|from| {
                    from != accessibility_position(&view, self.scroll_x)
                });
                if !scrolled {
                    self.accessibility_scroll_from = None;
                }
                if (self.accessibility_stamp != Some(stamp) || receipt.is_some() || scrolled)
                    && accessibility::publish(
                        page.document(),
                        self.accessibility_document,
                        subscription,
                        &view,
                        &Projection {
                            width: metrics.width as i32,
                            height: metrics.height as i32,
                            left_px: metrics.left_px(),
                            content_width_px: metrics.content_width() * metrics.zoom(),
                            zoom: metrics.zoom(),
                            scroll_x: self.scroll_x,
                            scroll_y: view.scroll,
                        },
                        theme,
                        self.toolbar.as_ref(),
                        receipt,
                        scrolled,
                        self.callback.accessibility,
                        self.callback.data as *mut c_void,
                    )
                {
                    self.accessibility_stamp = Some(stamp);
                    self.accessibility_focus = None;
                    self.accessibility_scroll_from = None;
                    if let Some(reply) = receipt {
                        let _ = inbox.accessibility_reveal.compare_exchange(
                            reply.sequence, 0, Ordering::AcqRel, Ordering::Acquire,
                        );
                    }
                }
            }
            self.publish_chrome(chrome);
        }
        presented
    }

    fn publish_chrome(&mut self, next: Option<Chrome>) {
        if next != self.chrome {
            self.chrome = next;
            self.callback
                .send(5, &next.map_or_else(String::new, Chrome::wire));
        }
    }
}

fn code_at(view: &View<'_>, [x, y]: [f32; 2], theme: &Theme, font: &Font) -> Option<usize> {
    if !theme.code_toolbar_enabled {
        return None;
    }
    let y = y + view.scroll;
    view.layout.code_blocks(y..y + 1.0).find_map(|block| {
        theme
            .code_copy
            .bounds(block.bounds, font)?
            .contains(Point::new(x, y))
            .then_some(view.first + block.index)
    })
}

fn paint_toolbar(
    canvas: &Canvas,
    view: &View<'_>,
    visible: std::ops::Range<f32>,
    pointer: Option<[f32; 2]>,
    pressed: Option<usize>,
    theme: &Theme,
    font: Option<&Font>,
) {
    let Some(font) = font.filter(|_| theme.code_toolbar_enabled) else {
        return;
    };
    for block in view.layout.code_blocks(visible.clone()) {
        let Some(bounds) = theme.code_copy.bounds(block.bounds, font) else {
            continue;
        };
        if bounds.top >= visible.end || bounds.bottom <= visible.start {
            continue;
        }
        let state =
            if pointer.is_some_and(|p| bounds.contains(Point::new(p[0], p[1] + view.scroll))) {
                if pressed == Some(view.first + block.index) {
                    CopyButtonState::Pressed
                } else {
                    CopyButtonState::Hovered
                }
            } else {
                CopyButtonState::Normal
            };
        theme.code_copy.paint(canvas, bounds, font, state);
    }
}
