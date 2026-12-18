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
    let mut x = 14.;
    let mut list = Vec::new();
    let mut push = |button, text, width, gap| {
        list.push((button, Rect::from_xywh(x, 10., width, 26.), text));
        x += width + gap;
    };
    push(Button::Split, "Split", 70., 2.);
    push(Button::Visual, "Visual", 70., 16.);
    push(Button::Open, "Open", 58., 4.);
    push(Button::Save, "Save", 56., 16.);
    #[cfg(feature = "editor-toolbar")]
    for command in jade_markdown::editor::toolbar::COMMANDS {
        use jade_markdown::editor::toolbar::Command;
        let (button, gap) = match command {
            Command::Undo => (Button::Undo, 2.),
            Command::Redo => (Button::Redo, 8.),
            Command::Bold => (Button::Bold, 2.),
            Command::Italic => (Button::Italic, 12.),
        };
        push(button, command.label(), 28., gap);
    }
    if blocked {
        push(Button::SourceAt, "Edit source", 80., 0.);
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

fn center_label(canvas: &Canvas, font: &Font, text: &str, rect: Rect, color: Color) {
    let width = font.measure_str(text, None).0;
    label(
        canvas,
        font,
        text,
        (rect.center_x() - width / 2., rect.top + 17.),
        color,
    );
}

fn toolbar_icon(canvas: &Canvas, button: Button, x: f32, y: f32, color: Color) {
    let mut pen = solid(color);
    pen.set_stroke_width(1.35);
    pen.set_stroke_cap(jade_markdown::skia::PaintCap::Round);
    let line = |a: (f32, f32), b: (f32, f32)| {
        canvas.draw_line((x + a.0, y + a.1), (x + b.0, y + b.1), &pen);
    };
    let chain = |p: &[(f32, f32)]| {
        for edge in p.windows(2) {
            line(edge[0], edge[1]);
        }
    };
    match button {
        Button::Open => {
            chain(&[
                (1., 4.),
                (1., 12.),
                (12., 12.),
                (14., 6.),
                (4., 6.),
                (2., 11.),
            ]);
            chain(&[(1., 4.), (5., 4.), (7., 6.)]);
        }
        Button::Save => {
            chain(&[
                (2., 2.),
                (11., 2.),
                (13., 4.),
                (13., 13.),
                (2., 13.),
                (2., 2.),
            ]);
            chain(&[(5., 2.), (5., 6.), (10., 6.), (10., 2.)]);
            chain(&[(5., 13.), (5., 9.), (10., 9.), (10., 13.)]);
        }
        #[cfg(feature = "editor-toolbar")]
        Button::Undo | Button::Redo => {
            let mirror = |(x, y): (f32, f32)| {
                if button == Button::Redo {
                    (14. - x, y)
                } else {
                    (x, y)
                }
            };
            let mut path = jade_markdown::skia::PathBuilder::new();
            let start = mirror((2., 6.));
            let end = mirror((13., 11.));
            path.move_to((x + start.0, y + start.1));
            let c1 = mirror((11.5, 3.));
            let c2 = mirror((13.5, 5.));
            path.cubic_to(
                (x + c1.0, y + c1.1),
                (x + c2.0, y + c2.1),
                (x + end.0, y + end.1),
            );
            let mut stroke = pen.clone();
            stroke.set_style(jade_markdown::skia::PaintStyle::Stroke);
            canvas.draw_path(&path.detach(), &stroke);
            line(mirror((2., 6.)), mirror((5., 2.8)));
            line(mirror((2., 6.)), mirror((5.8, 8.)));
        }
        #[cfg(feature = "editor-toolbar")]
        Button::Bold => {
            let mut p = jade_markdown::skia::PathBuilder::new();
            p.move_to((x + 4., y + 12.));
            p.line_to((x + 4., y + 2.));
            p.line_to((x + 7.8, y + 2.));
            p.cubic_to((x + 12., y + 2.), (x + 12., y + 7.), (x + 7.8, y + 7.));
            p.line_to((x + 4., y + 7.));
            p.move_to((x + 7.8, y + 7.));
            p.cubic_to((x + 12.7, y + 7.), (x + 12.7, y + 12.), (x + 7.8, y + 12.));
            p.line_to((x + 4., y + 12.));
            let mut stroke = pen.clone();
            stroke.set_style(jade_markdown::skia::PaintStyle::Stroke);
            stroke.set_stroke_width(1.7);
            canvas.draw_path(&p.detach(), &stroke);
        }
        #[cfg(feature = "editor-toolbar")]
        Button::Italic => {
            line((9., 2.5), (5., 12.));
            line((6.5, 2.5), (11.3, 2.5));
            line((2.7, 12.), (7.6, 12.));
        }
        _ => {}
    }
}

fn paint_toolbar(canvas: &Canvas, frame: &PaintFrame<'_>) {
    let buttons = buttons(frame.blocked);
    let dark = Color::from_rgb(34, 43, 54);
    let soft = Color::from_rgb(79, 91, 106);
    let accent = Color::from_rgb(25, 75, 151);
    let split = buttons[0].1;
    let visual = buttons[1].1;
    let tray = Rect::from_ltrb(
        split.left - 2.,
        split.top - 2.,
        visual.right + 2.,
        visual.bottom + 2.,
    );
    canvas.draw_round_rect(tray, 8., 8., &solid(Color::from_rgb(231, 235, 242)));

    for (button, rect, title) in buttons {
        match button {
            Button::Split | Button::Visual => {
                let active = matches!(
                    (frame.mode, button),
                    (Mode::Split, Button::Split) | (Mode::Visual, Button::Visual)
                );
                if active {
                    canvas.draw_round_rect(rect, 6., 6., &solid(Color::WHITE));
                }
                center_label(
                    canvas,
                    frame.font,
                    title,
                    rect,
                    if active { accent } else { soft },
                );
            }
            Button::Open | Button::Save => {
                if button == Button::Open {
                    canvas.draw_rect(
                        Rect::from_xywh(rect.left - 8., 15., 1., 16.),
                        &solid(Color::from_rgb(216, 223, 233)),
                    );
                }
                toolbar_icon(canvas, button, rect.left + 5., rect.top + 6., soft);
                label(
                    canvas,
                    frame.font,
                    title,
                    (rect.left + 23., rect.top + 17.),
                    dark,
                );
            }
            #[cfg(feature = "editor-toolbar")]
            Button::Undo | Button::Redo | Button::Bold | Button::Italic => {
                if button == Button::Undo || button == Button::Bold {
                    let gap = if button == Button::Undo { 8. } else { 4. };
                    canvas.draw_rect(
                        Rect::from_xywh(rect.left - gap, 15., 1., 16.),
                        &solid(Color::from_rgb(216, 223, 233)),
                    );
                }
                toolbar_icon(canvas, button, rect.left + 7., rect.top + 5.5, dark);
            }
            Button::SourceAt => {
                canvas.draw_round_rect(rect, 5., 5., &solid(Color::from_rgb(233, 240, 251)));
                center_label(canvas, frame.font, title, rect, accent);
            }
        }
    }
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
        paint_toolbar(c, &frame);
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

#[cfg(test)]
mod toolbar_tests {
    use super::*;

    #[test]
    fn toolbar_fits_minimum_width_and_uses_painted_hit_regions() {
        let items = buttons(true);
        assert_eq!(items[0].0, Button::Split);
        assert_eq!(items[1].0, Button::Visual);
        assert_eq!(items.last().unwrap().0, Button::SourceAt);
        assert!(items.last().unwrap().1.right <= 530. - 8.);
        for &(button, bounds, _) in &items {
            assert_eq!(
                button_at([bounds.center_x(), bounds.center_y()], true),
                Some(button)
            );
        }
        for pair in items.windows(2) {
            let left = pair[0].1;
            let right = pair[1].1;
            assert!(left.right < right.left);
            assert_eq!(
                button_at([(left.right + right.left) / 2., left.center_y()], true),
                None
            );
        }
        let source_at = items.last().unwrap().1;
        assert_eq!(
            button_at([source_at.center_x(), source_at.center_y()], false),
            None
        );
    }
}
