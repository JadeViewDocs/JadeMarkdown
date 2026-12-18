//! A native viewport composing the shared parser, layout, interaction and UIA modules.
use jade_markdown::{
    accessibility::windows::{
        AccessibilityFrame, Effect, Mailbox, PresentedView, Projection, Request, State,
    },
    skia::{surfaces, AlphaType, ColorType, Font, FontMgr, FontStyle, ImageInfo, Surface},
    windows::clipboard,
    AccessibilityAction, Event, HeadingId, Layout, LayoutJob, ReaderDocument, ReaderSelection, Renderer,
    TextPosition, TextSelection, Theme, ViewportAnchor,
};
use std::{mem, path::PathBuf, sync::Arc, time::Duration};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, GDI_ERROR, HDC,
        SRCCOPY,
    },
    UI::{Controls::SetScrollInfo, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

enum Press {
    Copy(usize),
    Text {
        origin: [f32; 2],
        anchor: Option<TextPosition>,
        dragging: bool,
    },
}

enum Reveal {
    Source(ViewportAnchor, bool),
    End,
}

pub(crate) struct View {
    renderer: Renderer,
    document: Arc<ReaderDocument>,
    root: Option<PathBuf>,
    theme: Theme,
    dark: bool,
    font: Font,
    revision: u64,
    layout_revision: u64,
    job: Option<LayoutJob>,
    complete: Option<Layout>,
    width: f32,
    factor: f32,
    extent: [f32; 2],
    scroll: f32,
    reveal: Option<Reveal>,
    raster: Option<Surface>,
    pointer: Option<[f32; 2]>,
    press: Option<Press>,
    selection: ReaderSelection,
    accessibility: State,
    mailbox: Arc<Mailbox>,
}

impl View {
    pub(crate) fn new() -> Self {
        let fonts = FontMgr::new();
        let normal = FontStyle::normal();
        let typeface = fonts
            .match_family_style("Microsoft YaHei UI", normal)
            .or_else(|| fonts.match_family_style("Segoe UI", normal));
        let mut font = typeface.map_or_else(Font::default, |face| Font::new(face, 12.0));
        font.set_size(12.0);
        let mailbox = Arc::new(Mailbox::default());
        Self {
            renderer: Renderer::default(),
            document: Arc::new(ReaderDocument::parse("")),
            root: None,
            theme: Theme::light(),
            dark: false,
            font,
            revision: 1,
            layout_revision: 0,
            job: None,
            complete: None,
            width: 0.0,
            factor: 1.0,
            extent: [0.0; 2],
            scroll: 0.0,
            reveal: None,
            raster: None,
            pointer: None,
            press: None,
            selection: ReaderSelection::default(),
            accessibility: State::new(mailbox.clone()),
            mailbox,
        }
    }

    fn layout(&self) -> Option<&Layout> {
        self.complete
            .as_ref()
            .or_else(|| self.job.as_ref()?.measured())
    }

    fn reset_layout(&mut self) {
        self.complete = None;
        self.job = None;
        self.layout_revision = self.layout_revision.wrapping_add(1);
    }

    pub(crate) fn document(&mut self, markdown: &str, root: Option<PathBuf>) {
        self.document = Arc::new(ReaderDocument::parse(markdown));
        self.root = root;
        self.revision = self.revision.wrapping_add(1);
        self.selection.clear();
        self.scroll = 0.0;
        self.reveal = None;
        self.press = None;
        self.accessibility.focus_document();
        self.reset_layout();
    }

    pub(crate) fn outline_snapshot(&self) -> (u64, Arc<ReaderDocument>) {
        (self.revision, Arc::clone(&self.document))
    }

    pub(crate) fn accepts_outline_revision(&self, revision: u64) -> bool {
        self.revision == revision
    }

    /// Schedule a host-owned scroll. A far target is accepted before geometry
    /// exists and applied by the normal progressive layout timer.
    pub(crate) fn reveal_heading(&mut self, id: HeadingId) -> Option<bool> {
        self.reveal = Some(Reveal::Source(self.document.heading_anchor(id)?, true));
        Some(self.apply_reveal())
    }

    pub(crate) fn set_dark(&mut self, dark: bool) {
        if self.dark != dark {
            if self.reveal.is_none() {
                self.reveal = self
                    .layout()
                    .and_then(|layout| layout.viewport_anchor(self.scroll))
                    .map(|anchor| Reveal::Source(anchor, true));
            }
            self.dark = dark;
            self.theme = if dark { Theme::dark() } else { Theme::light() };
            self.reset_layout();
        }
    }

    fn init_layout(&mut self, width: f32) {
        self.width = width;
        self.reset_layout();
        self.job = Some(self.renderer.start_layout_job(
            self.document.clone(),
            self.root.clone(),
            width,
            self.theme.clone(),
        ));
        // Complete only the initial visible part before returning to the host's pump.
        if let Some(job) = self.job.as_mut() {
            if let Some(layout) = self.renderer.layout_job_through(job, self.extent[1]) {
                self.job = None;
                self.complete = Some(layout);
            }
        }
    }

    pub(crate) fn index_pending(&self) -> bool {
        self.job.is_some()
    }

    pub(crate) fn step(&mut self) -> bool {
        let Some(job) = self.job.as_mut() else {
            return false;
        };
        let complete = self
            .renderer
            .advance_layout_job(job, Duration::from_millis(3));
        let finished = complete.is_some();
        if let Some(layout) = complete {
            self.job = None;
            self.complete = Some(layout);
        }
        self.apply_reveal() || finished
    }

    fn document_height(&self) -> f32 {
        self.layout().map_or(0.0, |layout| layout.size()[1])
    }

    fn scroll_max(&self) -> f32 {
        (self.document_height() - self.extent[1]).max(0.0)
    }

    fn apply_reveal(&mut self) -> bool {
        let desired = match &self.reveal {
            Some(Reveal::Source(anchor, top)) => self
                .layout()
                .and_then(|layout| layout.measured_viewport_offset(*anchor))
                .map(|y| {
                    if *top {
                        y
                    } else {
                        y - (self.extent[1] - self.theme.body.size).max(0.0)
                    }
                }),
            Some(Reveal::End) if !self.index_pending() => Some(self.scroll_max()),
            _ => None,
        };
        if let Some(y) = desired.filter(|&y| !self.index_pending() || y <= self.scroll_max()) {
            self.reveal = None;
            self.scroll = y.clamp(0.0, self.scroll_max());
            return true;
        }
        false
    }

    pub(crate) fn scroll_to(&mut self, y: f32) {
        self.reveal = None;
        self.scroll = y.clamp(0.0, self.scroll_max());
        if let Some(point) = self.pointer {
            self.move_pointer(point);
        }
    }

    pub(crate) fn end(&mut self) {
        self.reveal = Some(Reveal::End);
        self.apply_reveal();
    }

    pub(crate) fn scroll_by(&mut self, amount: f32) {
        self.scroll_to(self.scroll + amount);
    }
    pub(crate) fn page(&self) -> f32 {
        self.extent[1] * 0.9
    }
    pub(crate) fn line(&self) -> f32 {
        self.theme.body.line
    }
    pub(crate) fn thumb(&mut self, pixels: i32) {
        self.scroll_to(pixels as f32 / self.factor);
    }

    pub(crate) fn scrollbar(&self, hwnd: HWND) {
        let pixels = |v: f32| (v * self.factor).round() as i32;
        let info = SCROLLINFO {
            cbSize: mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_POS | SIF_PAGE | SIF_DISABLENOSCROLL,
            nMin: 0,
            nMax: pixels(self.document_height()).saturating_sub(1).max(0),
            nPage: pixels(self.extent[1]).max(1) as u32,
            nPos: pixels(self.scroll),
            nTrackPos: 0,
        };
        unsafe { SetScrollInfo(hwnd, SB_VERT, &info, 1) };
    }

    pub(crate) fn paint(&mut self, hwnd: HWND, dc: HDC) -> bool {
        let mut rect = RECT::default();
        if dc.is_null()
            || unsafe { GetClientRect(hwnd, &mut rect) } == 0
            || rect.right <= 0
            || rect.bottom <= 0
        {
            return false;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        self.factor = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let pixels = (rect.right, rect.bottom);
        self.extent = [pixels.0 as f32 / self.factor, pixels.1 as f32 / self.factor];
        if self.layout().is_none() || self.width != self.extent[0] {
            if self.reveal.is_none() {
                self.reveal = self
                    .layout()
                    .and_then(|layout| layout.viewport_anchor(self.scroll))
                    .map(|anchor| Reveal::Source(anchor, true));
            }
            self.init_layout(self.extent[0]);
        } else if self.scroll + self.extent[1] > self.document_height() {
            if let Some(job) = self.job.as_mut() {
                if let Some(layout) = self
                    .renderer
                    .layout_job_through(job, self.scroll + self.extent[1])
                {
                    self.job = None;
                    self.complete = Some(layout);
                }
            }
        }
        self.apply_reveal();
        self.scroll = self.scroll.clamp(0.0, self.scroll_max());

        if self
            .raster
            .as_ref()
            .is_none_or(|surface| surface.width() != pixels.0 || surface.height() != pixels.1)
        {
            let info = ImageInfo::new(pixels, ColorType::BGRA8888, AlphaType::Opaque, None);
            self.raster = surfaces::raster(&info, pixels.0 as usize * 4, None);
        }
        let Some(mut raster) = self.raster.take() else {
            return false;
        };
        let canvas = raster.canvas();
        canvas.clear(self.theme.background);
        canvas.save();
        canvas.scale((self.factor, self.factor));
        canvas.translate((0.0, -self.scroll));
        if let Some(layout) = self.layout() {
            let visible = self.scroll..self.scroll + self.extent[1];
            layout.paint(canvas, visible.clone(), &self.theme);
            if let Some(selection) = self.selection.range() {
                layout.paint_selection(
                    canvas,
                    selection.anchor,
                    selection.focus,
                    visible.clone(),
                    self.theme.selection,
                );
            }
            let point = self
                .pointer
                .map_or([f32::NEG_INFINITY; 2], |p| self.point(p));
            let pressed = match self.press {
                Some(Press::Copy(index)) => Some(index),
                _ => None,
            };
            layout.paint_code_copy(canvas, visible, point, pressed, &self.theme, &self.font);
        }
        canvas.restore();
        let presented = raster.peek_pixels().is_some_and(|bitmap| {
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: pixels.0,
                biHeight: -pixels.1,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            };
            let count = unsafe {
                StretchDIBits(
                    dc,
                    0,
                    0,
                    pixels.0,
                    pixels.1,
                    0,
                    0,
                    pixels.0,
                    pixels.1,
                    bitmap.addr(),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                )
            };
            count != 0 && count != GDI_ERROR
        });
        self.raster = Some(raster);
        presented
    }

    fn point(&self, p: [f32; 2]) -> [f32; 2] {
        [p[0] / self.factor, p[1] / self.factor + self.scroll]
    }

    pub(crate) fn down(&mut self, at: [f32; 2], double: bool) {
        self.pointer = Some(at);
        let point = self.point(at);
        let Some(layout) = self.layout() else { return };
        let bounds_at = layout.hit(point);
        if self.accessibility.needed() {
            self.accessibility
                .focus_pointer(self.revision, at.map(f64::from), bounds_at);
        }
        if let Some(copy) = self
            .layout()
            .and_then(|layout| layout.code_copy_at(point, &self.theme, &self.font))
        {
            self.press = Some(Press::Copy(copy.index));
            return;
        }
        if double {
            let range = self
                .layout()
                .and_then(|layout| layout.word_at(point))
                .map(|(a, b)| TextSelection::new(a, b));
            self.selection.set(range);
        } else {
            self.selection.clear();
        }
        self.press = Some(Press::Text {
            origin: at,
            anchor: bounds_at,
            dragging: double,
        });
    }

    fn hovered_copy(&self) -> Option<usize> {
        let point = self.point(self.pointer?);
        self.layout()?
            .code_copy_at(point, &self.theme, &self.font)
            .map(|copy| copy.index)
    }

    pub(crate) fn move_pointer(&mut self, at: [f32; 2]) -> bool {
        let before = self.hovered_copy();
        self.pointer = Some(at);
        let text_dragging = matches!(
            self.press,
            Some(Press::Text {
                anchor: Some(_),
                ..
            })
        );
        let hit = text_dragging
            .then(|| self.layout()?.hit(self.point(at)))
            .flatten();
        let mut selection_changed = false;
        if let Some(Press::Text {
            origin,
            anchor: Some(anchor),
            dragging,
        }) = &mut self.press
        {
            let moved =
                (origin[0] - at[0]).abs().max((origin[1] - at[1]).abs()) >= 4.0 * self.factor;
            if moved {
                *dragging = true;
                if let Some(focus) = hit {
                    selection_changed =
                        self.selection.set(Some(TextSelection::new(*anchor, focus)));
                }
            }
        }
        selection_changed || before != self.hovered_copy()
    }

    pub(crate) fn leave(&mut self) -> bool {
        let repaint = self.hovered_copy().is_some();
        self.pointer = None;
        repaint
    }
    pub(crate) fn release_capture(&mut self) {
        self.press = None;
    }

    pub(crate) fn up(&mut self, at: [f32; 2]) -> Option<Event> {
        let press = self.press.take()?;
        self.pointer = Some(at);
        let point = self.point(at);
        let layout = self.layout()?;
        let event = match press {
            Press::Copy(index) => layout
                .code_copy_at(point, &self.theme, &self.font)
                .filter(|block| block.index == index)
                .map(|block| block.copy_event()),
            Press::Text {
                dragging: false, ..
            } => layout.click(point),
            Press::Text { .. } => None,
        };
        if let Some(Event::ImageClick { index, .. }) = &event {
            self.accessibility.focus_picture(self.revision, *index);
        }
        event
    }

    pub(crate) fn select_all(&mut self) {
        self.selection.select_all(&self.document);
    }
    pub(crate) fn selected_text(&self) -> String {
        self.selection.selected_text(&self.document)
    }
    pub(crate) fn copy(&self, hwnd: HWND) -> std::io::Result<bool> {
        self.selection.copy_selection(&self.document, |text| {
            clipboard::copy_text(hwnd as isize, text)
        })
    }

    fn presented(&self) -> Option<PresentedView<'_>> {
        Some(PresentedView {
            layout: self.layout()?,
            document: &self.document,
            theme: &self.theme,
            first_block: 0,
            projection: Projection {
                offset: [0.0, self.scroll],
                origin: [0.0; 2],
                extent: self.extent,
                factor: self.factor,
                scroll_max: self.scroll_max(),
            },
            copy_font: Some(&self.font),
        })
    }

    pub(crate) fn ui_request(&mut self, request: Request) -> (bool, Option<Event>) {
        match self.accessibility.receive(request, self.revision) {
            Effect::None => {}
            Effect::FocusWindow => return (true, None),
            Effect::Page(by) => self.scroll_by(by * self.extent[1]),
            Effect::ScrollTo(y) => self.scroll_to(y),
            Effect::RevealSource(anchor, top) => {
                self.reveal = Some(Reveal::Source(anchor, top));
                self.apply_reveal();
            }
            Effect::SelectText(a, b) => {
                let position = |point: jade_markdown::accessibility::windows::SourcePoint| {
                    self.document
                        .accessibility_text_position(point.owner, point.utf16)
                };
                self.selection.set(
                    position(a)
                        .zip(position(b))
                        .map(|(a, b)| TextSelection::new(a, b)),
                );
            }
            Effect::Execute(id, action) => {
                if action != AccessibilityAction::Copy
                    || self.presented().is_some_and(|view| view.can_copy(id))
                {
                    return (
                        false,
                        self.document
                            .accessibility_action_with_theme(id, action, &self.theme),
                    );
                }
            }
        }
        (false, None)
    }

    pub(crate) fn frame(&mut self) -> Option<AccessibilityFrame> {
        if !self.accessibility.needed() {
            return None;
        }
        let mut state = mem::take(&mut self.accessibility);
        state.bind_document_source(self.revision, self.document.clone(), &self.theme);
        if let Some(presented) = self.presented() {
            let selection = self
                .selection
                .range()
                .map(|selection| (selection.anchor, selection.focus));
            if let Some(tree) = state.present(
                presented,
                self.revision,
                self.layout_revision,
                "Markdown",
                selection,
            ) {
                state.send(tree);
            }
        }
        self.accessibility = state;
        self.mailbox.take_frame()
    }
}
