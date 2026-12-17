//! A moving window of real JadeMarkdown blocks. No bitmap or JNI objects live here.
use crate::style::Style;
use jade_markdown::{
    skia::{Canvas, Contains, Font, FontMgr, FontStyle, Point, Rect},
    CopyButtonState, Event, ReaderDocument, Renderer, Theme, ViewportAnchor, WindowLayout,
};
use std::{path::PathBuf, sync::Arc};

const OVERSCAN: f32 = 96.0;
const KEEP_BEHIND: usize = 4;
const SHIFT_AFTER: usize = 32;

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Code(String),
    Word(String),
    Link(String),
    Image(String),
    Task(usize, bool),
}

pub(crate) struct Reader {
    engine: Renderer,
    document: Arc<ReaderDocument>,
    root: Option<PathBuf>,
    button_font: Font,
    view: Option<View>,
    resume: Option<ViewportAnchor>,
}

struct View {
    style: Style,
    theme: Theme,
    width: f32,
    height: f32,
    density: f32,
    first: usize,
    window: WindowLayout,
    scroll: f32,
}

impl View {
    fn anchor(&self) -> Option<ViewportAnchor> {
        if self.first == 0 && self.scroll == 0.0 {
            return None;
        }
        self.window
            .measured()
            .viewport_anchor(self.scroll)?
            .with_block_base(self.first)
    }

    fn buttons(&self) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.window
            .measured()
            .code_blocks(self.scroll..self.scroll + self.height)
            .map(|block| (self.first + block.index, block.bounds))
    }

    fn extend(&mut self, engine: &Renderer, y: f32) {
        engine.measure_window(&mut self.window, None, y + self.height + OVERSCAN);
        let end = (self.window.measured().size()[1] - self.height).max(0.0);
        self.scroll = y.clamp(0.0, end);
    }
}

impl Reader {
    pub fn new(source: &str, root: Option<PathBuf>) -> Result<Self, &'static str> {
        let mgr = FontMgr::new();
        let face = mgr
            .match_family_style("sans-serif", FontStyle::normal())
            .or_else(|| mgr.legacy_make_typeface(None, FontStyle::normal()))
            .ok_or("No system font")?;
        Ok(Self {
            engine: Renderer::default(),
            document: Arc::new(ReaderDocument::parse(source)),
            root,
            button_font: Font::new(face, 12.0),
            view: None,
            resume: None,
        })
    }

    fn window(&self, width: f32, height: f32, density: f32, style: Style, lead: usize) -> View {
        let theme = style.theme();
        let anchor = self.view.as_ref().and_then(View::anchor).or(self.resume);
        let first = anchor.map_or(0, |a| a.block().saturating_sub(lead));
        let mut window = self.engine.start_window_layout(
            self.document.clone(),
            self.root.clone(),
            width,
            theme.clone(),
            first,
        );
        let scroll = self
            .engine
            .measure_window(&mut window, anchor, height + OVERSCAN);
        View {
            style,
            theme,
            width,
            height,
            density,
            first,
            window,
            scroll,
        }
    }

    /// Coordinates passed by Android are physical pixels. Set the canvas transform once;
    /// layout, clipping, hit testing and anchor offsets are all in the same logical units.
    pub fn fit(
        &mut self,
        size: [u32; 2],
        density: f32,
        style: Style,
        delta_px: f32,
    ) -> Result<(), &'static str> {
        if size.contains(&0)
            || !(0.5..=12.0).contains(&density)
            || !(0.25..=6.0).contains(&style.text_scale)
            || !delta_px.is_finite()
        {
            return Err("Invalid Android viewport");
        }
        let width = (size[0] as f32 / density).clamp(96.0, 8192.0);
        let height = size[1] as f32 / density;
        let delta = (delta_px / density).clamp(-height * 2.0, height * 2.0);
        let current = self.view.as_ref();
        let new_style = current.is_none_or(|v| v.width != width || v.style != style);
        let backwards = current.is_some_and(|v| v.first > 0 && v.scroll + delta < 0.0);
        let too_far =
            current.is_some_and(|v| v.window.measured().block_at(v.scroll) >= SHIFT_AFTER);
        if new_style || backwards || too_far {
            let lead = if backwards {
                // Include preceding blocks only when scrolling out of the retained window.
                ((height - delta) / 12.0).ceil().clamp(8.0, 160.0) as usize
            } else {
                KEEP_BEHIND
            };
            self.view = Some(self.window(width, height, density, style, lead));
            self.resume = None;
        }
        let view = self.view.as_mut().unwrap();
        view.height = height;
        view.density = density;
        view.extend(&self.engine, view.scroll + delta);
        // A wide or tall reflow near EOF can expose a gap above a short tail.
        if view.first > 0 && view.window.measured().size()[1] < height {
            let lead = (height / 8.0).ceil().clamp(8.0, 256.0) as usize;
            let mut tail = self.window(width, height, density, style, lead);
            tail.extend(&self.engine, tail.scroll);
            self.view = Some(tail);
        }
        Ok(())
    }

    pub fn suspend(&mut self) {
        if let Some(view) = self.view.take() {
            self.resume = view.anchor();
        }
    }

    /// Bit 0 means there is content above; bit 1 means below. Stop flings at edges.
    pub fn directions(&self) -> i32 {
        let Some(v) = &self.view else { return 0 };
        let up = v.first > 0 || v.scroll > 0.0;
        let down = v.scroll + v.height + 0.5 < v.window.measured().size()[1];
        i32::from(up) | (i32::from(down) << 1)
    }

    pub fn paint(&self, canvas: &Canvas) -> Result<(), &'static str> {
        let v = self.view.as_ref().ok_or("No Android layout")?;
        canvas.clear(v.theme.background);
        canvas.save();
        canvas.scale((v.density, v.density));
        canvas.translate((0.0, -v.scroll));
        v.window
            .measured()
            .paint(canvas, v.scroll..v.scroll + v.height, &v.theme);
        for (_, block) in v.buttons() {
            if let Some(bounds) = v.theme.code_copy.bounds(block, &self.button_font) {
                v.theme
                    .code_copy
                    .paint(canvas, bounds, &self.button_font, CopyButtonState::Normal);
            }
        }
        canvas.restore();
        Ok(())
    }

    pub fn hit(&self, x: f32, y: f32, long_press: bool) -> Option<Action> {
        let v = self.view.as_ref()?;
        let p = [x / v.density, y / v.density + v.scroll];
        if !(0.0..v.width).contains(&p[0]) || !(v.scroll..v.scroll + v.height).contains(&p[1]) {
            return None;
        }
        let layout = v.window.measured();
        if long_press {
            let (a, b) = layout.word_at(p)?;
            return Some(Action::Word(layout.selected_text(a, b)));
        }
        for (index, block) in v.buttons() {
            if let Some(bounds) = v.theme.code_copy.bounds(block, &self.button_font) {
                // Increase the touch target to 48dp without enlarging the painted control.
                let pad = (48.0 - bounds.height()).max(0.0) / 2.0;
                if bounds
                    .with_outset((4.0, pad))
                    .contains(Point::from((p[0], p[1])))
                {
                    return Some(Action::Code(self.document.code_source(index)?.into_owned()));
                }
            }
        }
        match layout.click_with_block_base(p, v.first)? {
            Event::LinkClick { url, .. } => Some(Action::Link(url)),
            Event::ImageClick { dest, .. } => Some(Action::Image(dest)),
            Event::TaskClick { index, checked, .. } => Some(Action::Task(index, checked)),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn position(&self) -> (usize, usize, f32) {
        let v = self.view.as_ref().unwrap();
        (
            v.first,
            v.first + v.window.measured().block_at(v.scroll),
            v.scroll,
        )
    }

    #[cfg(test)]
    pub fn button(&self) -> Option<(f32, f32)> {
        let v = self.view.as_ref()?;
        let (_, block) = v.buttons().find(|(_, block)| block.top >= v.scroll)?;
        let b = v.theme.code_copy.bounds(block, &self.button_font)?;
        Some((
            b.center_x() * v.density,
            (b.center_y() - v.scroll) * v.density,
        ))
    }
}
