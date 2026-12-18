//! Apple host ABI. Layout, painting and logical AX identities stay in JadeMarkdown.
mod accessibility;

use jade_markdown::{
    skia::{surfaces, AlphaType, ColorType, Font, FontMgr, FontStyle, ImageInfo, Point},
    CopyButtonState, Event, ReaderDocument, Renderer, Theme, ViewportAnchor, WindowLayout,
};
use accessibility::JadeKey;
use std::{ffi::{c_char, CStr}, path::PathBuf, slice, sync::Arc};

const BLOCK_LOOKBEHIND: usize = 8;
const WINDOW_REBASE_BLOCKS: usize = 24;
const WINDOW_REBASE_POINTS: f32 = 5_000.0;

pub struct Reader {
    doc: Arc<ReaderDocument>,
    renderer: Renderer,
    theme: Theme,
    root: Option<PathBuf>,
    window: Option<WindowLayout>,
    first: usize,
    width: f32,
    height: f32,
    top: f32,
    toolbar: Option<Font>,
    focus: Option<JadeKey>,
}

impl Reader {
    fn anchor(&self, top: f32) -> Option<ViewportAnchor> {
        self.window.as_ref()?.measured().viewport_anchor(top)?.with_block_base(self.first)
    }

    fn rebase(&mut self, anchor: Option<ViewportAnchor>, first: usize) {
        self.first = first;
        let mut window = self.renderer.start_window_layout(
            self.doc.clone(), self.root.clone(), self.width, self.theme.clone(), first,
        );
        self.top = self.renderer.measure_window(&mut window, anchor, self.height);
        self.window = Some(window);
    }

    fn toolbar_buttons(&self, top: f32, bottom: f32) -> impl Iterator<Item=(usize, jade_markdown::skia::Rect)> + '_ {
        self.window.iter().filter_map(move |w| self.toolbar.as_ref().map(|f| (w, f)))
            .filter(move |_| self.theme.code_toolbar_enabled)
            .flat_map(move |(w, font)| w.measured().code_blocks(top..bottom)
                .filter_map(move |block| self.theme.code_copy.bounds(block.bounds, font)
                    .map(|r| (self.first + block.index, r))))
    }
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_create(markdown: *const c_char, root: *const c_char) -> *mut Reader {
    if markdown.is_null() { return std::ptr::null_mut(); }
    let Ok(source) = CStr::from_ptr(markdown).to_str() else { return std::ptr::null_mut(); };
    let root = (!root.is_null()).then(|| CStr::from_ptr(root).to_str().ok().map(PathBuf::from)).flatten();
    let toolbar = FontMgr::new().legacy_make_typeface(None, FontStyle::normal()).map(|face| Font::new(face, 12.0));
    let mut theme = Theme::light();
    theme.code_title.enabled = true;
    theme.code_copy.enabled = toolbar.is_some();
    Box::into_raw(Box::new(Reader {
        doc: Arc::new(ReaderDocument::parse(source)), renderer: Renderer::default(),
        theme, root, window: None, first: 0, width: 0.0, height: 0.0,
        top: 0.0, toolbar, focus: None,
    }))
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_destroy(reader: *mut Reader) {
    if !reader.is_null() { drop(Box::from_raw(reader)); }
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_draw(
    reader: *mut Reader, width: f32, height: f32, scale: f32, pw: i32, ph: i32,
    pixels: *mut u8, len: usize,
) -> bool {
    let Some(r) = reader.as_mut() else { return false; };
    if ![width, height, scale].iter().all(|x| x.is_finite() && *x > 0.0)
        || pw <= 0 || ph <= 0 || pixels.is_null() { return false; }
    let stride = pw as usize * 4;
    if stride.checked_mul(ph as usize).is_none_or(|bytes| bytes > len || bytes > isize::MAX as usize) {
        return false;
    }
    let info = ImageInfo::new((pw, ph), ColorType::BGRA8888, AlphaType::Premul, None);
    let Some(mut surface) = surfaces::wrap_pixels(&info, slice::from_raw_parts_mut(pixels, len), stride, None) else {
        return false;
    };
    let resized = width != r.width || height != r.height;
    if resized || r.window.is_none() {
        let anchor = r.anchor(r.top);
        r.width = width;
        r.height = height;
        r.rebase(anchor, r.first);
    }
    let Some(window) = r.window.as_ref() else { return false; };
    let canvas = surface.canvas();
    canvas.clear(r.theme.background);
    canvas.scale((scale, scale));
    canvas.translate((0.0, -r.top));
    let visible = r.top..r.top + height;
    window.measured().paint(canvas, visible.clone(), &r.theme);
    if let Some(font) = r.toolbar.as_ref() {
        for (_, rect) in r.toolbar_buttons(visible.start, visible.end) {
            r.theme.code_copy.paint(canvas, rect, font, CopyButtonState::Normal);
        }
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_scroll(reader: *mut Reader, dy: f32) -> bool {
    let Some(r) = reader.as_mut() else { return false; };
    if !dy.is_finite() || r.height <= 0.0 { return false; }
    let Some(window) = r.window.as_mut() else { return false; };
    let dy = dy.clamp(-r.height, r.height);
    let wanted = r.top + dy;
    if wanted < 0.0 && r.first > 0 {
        let prior = r.first.saturating_sub(BLOCK_LOOKBEHIND);
        let anchor = r.anchor(r.top);
        r.rebase(anchor, prior);
        return jade_apple_scroll(reader, dy);
    }
    r.renderer.measure_window(window, None, wanted.max(0.0) + r.height);
    let next = wanted.clamp(0.0, (window.measured().content_bottom() - r.height).max(0.0));
    if next == r.top { return false; }
    r.top = next;
    r.focus = None;
    if let Some(anchor) = r.anchor(next) {
        if next > WINDOW_REBASE_POINTS && anchor.block() > r.first + WINDOW_REBASE_BLOCKS {
            r.rebase(Some(anchor), anchor.block().saturating_sub(BLOCK_LOOKBEHIND));
        }
    }
    true
}

fn send_event(event: Event, context: *mut std::ffi::c_void, sink: accessibility::ActionSink) -> bool {
    let (kind, payload) = match event {
        Event::LinkClick { url, .. } => (1, url),
        Event::CodeCopy { text, .. } => (2, text),
        Event::ImageClick { dest, .. } => (3, dest),
        _ => return false,
    };
    unsafe { sink(context, kind, payload.as_ptr(), payload.len()) }
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_click(
    reader: *mut Reader, x: f32, y: f32, context: *mut std::ffi::c_void,
    sink: Option<accessibility::ActionSink>,
) -> bool {
    let (Some(r), Some(sink)) = (reader.as_ref(), sink) else { return false; };
    let document_y = y + r.top;
    if let Some(key) = r.toolbar_buttons(document_y, document_y + 1.0)
        .find(|(_, rect)| {
            let p = Point::new(x, document_y);
            p.x >= rect.left && p.x < rect.right && p.y >= rect.top && p.y < rect.bottom
        }).map(|(block, _)| block) {
        if let Some(text) = r.doc.code_source(key) {
            return send_event(Event::CodeCopy { index: key, language: None, text: text.into_owned() }, context, sink);
        }
    }
    r.window.as_ref().and_then(|w| w.measured().click_with_block_base([x, document_y], r.first))
        .is_some_and(|e| send_event(e, context, sink))
}
