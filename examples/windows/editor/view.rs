//! Both modes share the same parsed document and the reader's layout and paint APIs.
use super::Mode;
use jade_markdown::{
    editor::{Editor, VisualDocument},
    skia::{
        surfaces, AlphaType, Canvas, Color, ColorType, Contains, Font, ImageInfo, Paint, Point,
        Rect,
    },
    Layout, LayoutJob, ParseOptions, Renderer, TextPosition, Theme,
};
use std::{io, num::NonZeroU32, path::PathBuf, time::Duration};

#[derive(Clone, Copy)]
pub struct Viewport {
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    pub area: Rect,
}
impl Viewport {
    pub fn new(mode: Mode, width: u32, height: u32, scale: f32) -> Self {
        let width = width as f32 / scale;
        let height = height as f32 / scale;
        let left = if mode == Mode::Split {
            (width * 0.49).floor()
        } else {
            0.
        };
        let top = if mode == Mode::Split { 72. } else { 46. };
        let area = Rect::from_ltrb(
            left,
            top,
            width.max(left + 1.),
            (height - 27.).max(top + 1.),
        );
        Self {
            scale,
            width,
            height,
            area,
        }
    }
    pub fn document_point(self, pointer: [f32; 2], scroll: f32) -> Option<[f32; 2]> {
        let [x, y] = pointer;
        if !self.area.contains(Point::new(x, y)) {
            return None;
        }
        Some([x - self.area.left, y - self.area.top + scroll])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Split,
    Visual,
    Open,
    Save,
    SourceAt,
    #[cfg(feature = "editor-toolbar")]
    Undo,
    #[cfg(feature = "editor-toolbar")]
    Redo,
    #[cfg(feature = "editor-toolbar")]
    Bold,
    #[cfg(feature = "editor-toolbar")]
    Italic,
}

fn buttons(blocked: bool) -> Vec<(Button, Rect, &'static str)> {
    let mut x = 12.;
    let mut list = Vec::new();
    let mut push = |button, text, w| {
        list.push((button, Rect::from_xywh(x, 8., w, 29.), text));
        x += w + 7.;
    };
    push(Button::Split, "Source / Preview", 115.);
    push(Button::Visual, "Visual", 62.);
    push(Button::Open, "Open", 56.);
    push(Button::Save, "Save", 56.);
    #[cfg(feature = "editor-toolbar")]
    for command in jade_markdown::editor::toolbar::COMMANDS {
        use jade_markdown::editor::toolbar::Command;
        push(
            match command {
                Command::Undo => Button::Undo,
                Command::Redo => Button::Redo,
                Command::Bold => Button::Bold,
                Command::Italic => Button::Italic,
            },
            command.label(),
            56.,
        );
    }
    if blocked {
        push(Button::SourceAt, "Edit this block in Source", 152.);
    }
    list
}

pub fn button_at(at: [f32; 2], blocked: bool) -> Option<Button> {
    buttons(blocked)
        .into_iter()
        .find(|(_, r, _)| r.contains(Point::new(at[0], at[1])))
        .map(|(b, _, _)| b)
}

pub struct Page {
    pub projection: VisualDocument,
    pub theme: Theme,
    job: Option<LayoutJob>,
    finished: Option<Layout>,
    pub width: f32,
    pub generation: u64,
}
impl Page {
    pub fn new(
        editor: &Editor,
        renderer: &Renderer,
        root: Option<PathBuf>,
        width: f32,
        generation: u64,
    ) -> Self {
        let projection = VisualDocument::new(editor, ParseOptions::default());
        let theme = Theme::light();
        let job =
            renderer.start_layout_job(projection.reader().clone(), root, width, theme.clone());
        Self {
            projection,
            theme,
            job: Some(job),
            finished: None,
            width,
            generation,
        }
    }

    pub fn ready(&self) -> bool {
        self.finished.is_some()
    }
    pub fn layout(&self) -> Option<&Layout> {
        self.finished
            .as_ref()
            .or_else(|| self.job.as_ref()?.measured())
    }

    pub fn advance(&mut self, renderer: &Renderer, below: f32, early: bool) {
        let Some(job) = &mut self.job else {
            return;
        };
        if early {
            self.finished = renderer.layout_job_through(job, below);
        } else {
            self.finished = renderer.advance_layout_job(job, Duration::from_millis(4));
        }
        if self.finished.is_some() {
            self.job = None;
        }
    }
}

pub struct PaintFrame<'a> {
    pub viewport: Viewport,
    pub mode: Mode,
    pub page: &'a Page,
    pub scroll: f32,
    pub selection: Option<(TextPosition, TextPosition)>,
    pub caret: Option<[f32; 2]>,
    pub preedit: Option<&'a str>,
    pub status: &'a str,
    pub blocked: bool,
    pub font: &'a Font,
}

pub fn solid(color: Color) -> Paint {
    let mut p = Paint::default();
    p.set_color(color);
    p.set_anti_alias(true);
    p
}
fn label(canvas: &Canvas, font: &Font, text: &str, p: (f32, f32), color: Color) {
    canvas.draw_str(text, p, font, &solid(color));
}

pub fn paint(
    surface: &mut super::surface::Surface,
    w: u32,
    h: u32,
    frame: PaintFrame<'_>,
) -> io::Result<()> {
    let (Some(width), Some(height)) = (NonZeroU32::new(w), NonZeroU32::new(h)) else {
        return Ok(());
    };
    surface.resize(width, height)?;
    {
        let image = ImageInfo::new(
            (w as i32, h as i32),
            ColorType::BGRA8888,
            AlphaType::Opaque,
            None,
        );
        let mut raster = surfaces::wrap_pixels(&image, surface.pixels_mut()?, w as usize * 4, None)
            .ok_or_else(|| io::Error::other("Unable to wrap the editor surface"))?;
        let c = raster.canvas();
        let v = frame.viewport;
        let dark = Color::from_rgb(24, 36, 51);
        let hint = Color::from_rgb(77, 93, 111);
        let blue = Color::from_rgb(29, 91, 175);
        let line = solid(Color::from_rgb(218, 224, 231));
        c.clear(Color::WHITE);
        c.scale((v.scale, v.scale));
        c.draw_rect(
            Rect::from_wh(v.width, 46.),
            &solid(Color::from_rgb(244, 247, 251)),
        );
        c.draw_rect(Rect::from_xywh(0., 45., v.width, 1.), &line);
        for (b, r, title) in buttons(frame.blocked) {
            let active = matches!(
                (frame.mode, b),
                (Mode::Split, Button::Split) | (Mode::Visual, Button::Visual)
            );
            c.draw_round_rect(r, 5., 5., &solid(if active { blue } else { Color::WHITE }));
            label(
                c,
                frame.font,
                title,
                (r.left + 8., r.top + 19.),
                if active { Color::WHITE } else { dark },
            );
        }
        if frame.mode == Mode::Split {
            c.draw_rect(
                Rect::from_xywh(0., 46., v.width, 26.),
                &solid(Color::from_rgb(249, 251, 253)),
            );
            c.draw_rect(
                Rect::from_xywh(v.area.left - 1., 46., 1., (v.height - 73.).max(1.)),
                &line,
            );
            label(c, frame.font, "Markdown source", (12., 64.), hint);
            label(
                c,
                frame.font,
                "Read-only preview",
                (v.area.left + 12., 64.),
                hint,
            );
        }
        let view = v.area;
        c.save();
        c.clip_rect(view, None, false);
        c.translate((view.left, view.top - frame.scroll));
        let visible = frame.scroll..frame.scroll + view.height();
        if let Some(layout) = frame.page.layout() {
            c.draw_rect(
                Rect::from_xywh(0., frame.scroll, view.width(), view.height()),
                &solid(layout.background()),
            );
            layout.paint_overlays(c, visible.clone(), &frame.page.theme, &[]);
            if let Some((a, b)) = frame.selection.filter(|(a, b)| a != b) {
                layout.paint_selection(c, a, b, visible.clone(), frame.page.theme.selection);
            }
        }
        if let Some([x, y]) = frame.caret {
            c.draw_rect(Rect::from_xywh(x, y - 17., 1.4, 19.), &solid(blue));
            if let Some(preedit) = frame.preedit {
                let width = frame.font.measure_str(preedit, None).0.max(12.);
                c.draw_rect(
                    Rect::from_xywh(x + 2., y - 18., width + 6., 21.),
                    &solid(Color::from_rgb(231, 241, 253)),
                );
                label(c, frame.font, preedit, (x + 4., y - 2.), dark);
                c.draw_line((x + 3., y + 1.), (x + width + 6., y + 1.), &solid(blue));
            }
        }
        c.restore();
        c.draw_rect(
            Rect::from_xywh(0., v.height - 27., v.width, 27.),
            &solid(Color::from_rgb(244, 247, 251)),
        );
        c.draw_rect(Rect::from_xywh(0., v.height - 27., v.width, 1.), &line);
        label(c, frame.font, frame.status, (12., v.height - 9.), hint);
    }
    surface.present()
}
