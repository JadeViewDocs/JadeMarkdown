//! Thin Web-only bridge. All Markdown layout and drawing uses JadeMarkdown.
use jade_markdown::{
    editor::{Editor, VisualDocument},
    skia::{surfaces, AlphaType, ColorType, ImageInfo},
    FontConfig, FontRule, FontSource, Layout, ParseOptions, Renderer, Theme,
};
use std::cell::RefCell;

mod scroll;
mod editor_bridge;

#[cfg(all(target_os = "emscripten", feature = "host-glyph-gate"))]
mod host_glyph_gate;

const MAX_INPUT: usize = 24 * 1024 * 1024;
const MAX_FRAME_PIXELS: usize = 8 * 1024 * 1024;

struct State {
    input: Vec<u8>,
    latin: Option<FontSource>,
    chinese: Option<FontSource>,
    emoji: Option<FontSource>,
    renderer: Renderer,
    theme: Theme,
    document: Option<(Editor, VisualDocument)>,
    layout: Option<Layout>,
    pixels: Vec<u8>,
    outline: Vec<u8>,
    source_anchor: scroll::SourceAnchor,
    editor_input: editor_bridge::InputState,
}
impl State {
    fn new() -> Self {
        Self {
            input: Vec::new(),
            latin: None,
            chinese: None,
            emoji: None,
            renderer: Renderer::default(),
            theme: Theme::light(),
            document: None,
            layout: None,
            pixels: Vec::new(),
            outline: Vec::new(),
            source_anchor: scroll::SourceAnchor::default(),
            editor_input: editor_bridge::InputState::default(),
        }
    }

    fn configure_font(&mut self, role: u32) -> bool {
        #[cfg(all(target_os = "emscripten", feature = "host-glyph-gate"))]
        if role == 0 {
            host_glyph_gate::run(&self.input);
        }
        let font = FontSource::bytes(self.input.clone());
        let (mut latin, mut chinese, mut emoji) =
            (self.latin.clone(), self.chinese.clone(), self.emoji.clone());
        match role {
            0 => latin = Some(font),
            1 => chinese = Some(font),
            2 => emoji = Some(font),
            _ => return false,
        };
        let config = FontConfig {
            // Neutral characters can inherit the Latin lane in mixed text.
            // Keep CJK punctuation available when the Latin face lacks it.
            latin: latin.clone().into_iter().chain(chinese.clone()).collect(),
            // Neutral digits after a Han glyph inherit its lane, but the
            // web CJK face does not contain ASCII. Reuse the loaded Latin
            // face for missing glyphs without changing Han face priority.
            chinese: chinese.clone().into_iter().chain(latin.clone()).collect(),
            emoji: emoji.clone().into_iter().collect(),
            code: latin.clone().into_iter().chain(chinese.clone()).collect(),
            // There is no installed system fallback on this target. Common
            // punctuation (e.g. U+3001) is not a Han/Latin script character.
            rules: vec![FontRule::script(
                "Zyyy",
                latin.clone().into_iter().chain(chinese.clone()).collect(),
            )],
            ..FontConfig::default()
        };
        if self.renderer.set_font_config(&config).is_err() {
            return false;
        }
        (self.latin, self.chinese, self.emoji) = (latin, chinese, emoji);
        self.layout = None;
        true
    }
}

thread_local! { static STATE: RefCell<State> = RefCell::new(State::new()); }

#[no_mangle]
pub extern "C" fn jade_input(size: usize) -> *mut u8 {
    if size > MAX_INPUT {
        return std::ptr::null_mut();
    }
    STATE.with_borrow_mut(|state| {
        state.input.resize(size.max(1), 0);
        state.input.as_mut_ptr()
    })
}

#[no_mangle]
pub extern "C" fn jade_font(role: u32) -> u32 {
    STATE.with_borrow_mut(|state| state.configure_font(role) as u32)
}

#[no_mangle]
pub extern "C" fn jade_set_document(len: usize, allow_html: u32) -> u32 {
    STATE.with_borrow_mut(|state| {
        let Some(text) = state
            .input
            .get(..len)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
        else {
            return 0;
        };
        let mut source = Editor::new(text.to_owned());
        source.set_read_only(state.editor_input.read_only());
        let options = ParseOptions { html: allow_html != 0 };
        let projection = VisualDocument::new(&source, options);
        state.editor_input.open(options);
        state.document = Some((source, projection));
        state.layout = None;
        1
    })
}

#[no_mangle]
pub extern "C" fn jade_layout(width: u32) -> f32 {
    if !(32..=4096).contains(&width) {
        return 0.;
    }
    STATE.with_borrow_mut(|state| {
        let Some((_, projection)) = &state.document else { return 0.; };
        let doc = projection.reader();
        let layout = state.renderer.layout_reader(doc, None, width as f32, &state.theme);
        let headings = doc.outline().map(|heading| {
            let y = doc.heading_anchor(heading.id).and_then(|target| layout.measured_viewport_offset(target));
            serde_json::json!({"block": heading.id.block(), "text": heading.text, "level": heading.level, "y": y})
        }).collect::<Vec<_>>();
        state.outline = serde_json::to_vec(&headings).unwrap_or_default();
        let height = layout.content_bottom().max(1.);
        state.layout = Some(layout);
        height
    })
}

#[no_mangle]
pub extern "C" fn jade_paint(width: u32, height: u32, y: f32, scale: f32) -> *const u8 {
    let count = (width as usize).saturating_mul(height as usize);
    if count == 0
        || count > MAX_FRAME_PIXELS
        || !y.is_finite()
        || !scale.is_finite()
        || !(0.25..=8.0).contains(&scale)
    {
        return std::ptr::null();
    }
    STATE.with_borrow_mut(|state| {
        let Some(layout) = &state.layout else {
            return std::ptr::null();
        };
        state.pixels.resize(count * 4, 0);
        let info = ImageInfo::new(
            (width as i32, height as i32),
            ColorType::RGBA8888,
            AlphaType::Opaque,
            None,
        );
        let Some(mut surface) =
            surfaces::wrap_pixels(&info, &mut state.pixels, 4 * width as usize, None)
        else {
            return std::ptr::null();
        };
        let canvas = surface.canvas();
        canvas.clear(state.theme.background);
        canvas.scale((scale, scale));
        canvas.translate((0., -y));
        let visible = y..y + height as f32 / scale;
        layout.paint(canvas, visible.clone(), &state.theme);
        if let Some(range) = state.editor_input.painted_selection() {
            layout.paint_selection(canvas, range.anchor, range.focus, visible, state.theme.selection);
        }
        drop(surface);
        state.pixels.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn jade_source_anchor(y: f32) -> *const u8 {
    if !y.is_finite() || y < 0. {
        return std::ptr::null();
    }
    STATE.with_borrow_mut(|state| {
        let Some((source, projection)) = &state.document else { return std::ptr::null(); };
        let Some(layout) = &state.layout else { return std::ptr::null(); };
        let Some(anchor) = scroll::source_anchor(layout, projection, source.source(), y) else {
            return std::ptr::null();
        };
        state.source_anchor = anchor;
        std::ptr::from_ref(&state.source_anchor).cast()
    })
}

#[no_mangle]
pub extern "C" fn jade_scroll_offset(byte: usize, inset: f32) -> f32 {
    if !inset.is_finite() {
        return -1.;
    }
    STATE.with_borrow(|state| {
        let Some((source, projection)) = &state.document else { return -1.; };
        let Some(layout) = &state.layout else { return -1.; };
        if !source.source().is_char_boundary(byte) {
            return -1.;
        }
        scroll::scroll_offset(layout, projection, byte, inset).unwrap_or(-1.)
    })
}

#[no_mangle]
pub extern "C" fn jade_outline() -> *const u8 {
    STATE.with_borrow(|state| state.outline.as_ptr())
}

#[no_mangle]
pub extern "C" fn jade_outline_len() -> usize {
    STATE.with_borrow(|state| state.outline.len())
}

/// Diagnostic smoke check independent of browser screenshot comparison.
#[no_mangle]
pub extern "C" fn jade_ink_count() -> usize {
    STATE.with_borrow(|state| {
        state
            .pixels
            .chunks_exact(4)
            .filter(|p| p[0] < 100 && p[1] < 100 && p[2] < 100)
            .count()
    })
}

fn main() {}
