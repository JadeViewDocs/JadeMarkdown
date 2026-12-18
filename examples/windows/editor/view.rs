//! The editor uses the reader's layout and paint APIs in all four views.
use super::Mode;
use jade_markdown::{
    skia::{
        surfaces, AlphaType, Canvas, Color, ColorType, Contains, Font, ImageInfo, Paint, Point,
        Rect,
    },
    Layout, LayoutJob, ReaderDocument, Renderer, TextPosition, Theme,
};
use std::{io, num::NonZeroU32, path::PathBuf, sync::Arc, time::Duration};

const MIN_PANE_WIDTH: f32 = 168.;
const DIVIDER_HIT_SLOP: f32 = 5.;

#[derive(Clone, Copy)]
pub struct Viewport {
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    pub area: Rect,
    pub source: Option<Rect>,
}
impl Viewport {
    pub fn new(mode: Mode, width: u32, height: u32, scale: f32, split: f32) -> Self {
        let width = width as f32 / scale;
        let height = height as f32 / scale;
        let left = if mode == Mode::Split {
            Self::divider_x(width, width * split)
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
            source: match mode {
                Mode::Source => Some(area),
                Mode::Split => Some(Rect::from_ltrb(0., top, left - 1., area.bottom)),
                _ => None,
            },
        }
    }

    fn divider_x(width: f32, requested: f32) -> f32 {
        let minimum = MIN_PANE_WIDTH.min((width - 1.).max(0.) * 0.5);
        requested
            .round()
            .clamp(minimum + 1., (width - minimum).max(minimum + 1.))
    }

    pub fn divider_hit(self, [x, y]: [f32; 2]) -> bool {
        self.source.is_some_and(|r| r.right < self.area.left)
            && y >= 46.
            && y < self.area.bottom
            && (x - self.area.left).abs() <= DIVIDER_HIT_SLOP
    }

    pub fn divider_ratio(self, x: f32) -> f32 {
        Self::divider_x(self.width, x) / self.width.max(1.)
    }
}

pub fn document_point(area: Rect, [x, y]: [f32; 2], scroll: f32) -> Option<[f32; 2]> {
    area.contains(Point::new(x, y))
        .then_some([x - area.left, y - area.top + scroll])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Button {
    View = 1,
    Open = 2,
    Save = 3,
    SourceAt = 4,
    #[cfg(feature = "editor-toolbar")]
    Undo = 5,
    #[cfg(feature = "editor-toolbar")]
    Redo = 6,
    #[cfg(feature = "editor-toolbar")]
    Bold = 7,
    #[cfg(feature = "editor-toolbar")]
    Italic = 8,
    #[cfg(feature = "editor-toolbar")]
    Formats = 9,
}

impl Button {
    pub fn label(self) -> &'static str {
        match self {
            Self::View => "视图",
            Self::Open => "打开",
            Self::Save => "保存",
            Self::SourceAt => "编辑源码",
            #[cfg(feature = "editor-toolbar")]
            Self::Undo => "撤销",
            #[cfg(feature = "editor-toolbar")]
            Self::Redo => "重做",
            #[cfg(feature = "editor-toolbar")]
            Self::Bold => "加粗",
            #[cfg(feature = "editor-toolbar")]
            Self::Italic => "斜体",
            #[cfg(feature = "editor-toolbar")]
            Self::Formats => "更多格式",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::View => "Alt+V",
            Self::Open => "Ctrl+O",
            Self::Save => "Ctrl+S",
            Self::SourceAt => "",
            #[cfg(feature = "editor-toolbar")]
            Self::Undo => "Ctrl+Z",
            #[cfg(feature = "editor-toolbar")]
            Self::Redo => "Ctrl+Y",
            #[cfg(feature = "editor-toolbar")]
            Self::Bold => "Ctrl+B",
            #[cfg(feature = "editor-toolbar")]
            Self::Italic => "Ctrl+I",
            #[cfg(feature = "editor-toolbar")]
            Self::Formats => "Alt+M",
        }
    }
}

pub fn view_menu_bounds() -> Rect {
    Rect::from_xywh(14., 8., 126., 30.)
}

pub fn buttons(blocked: bool) -> Vec<(Button, Rect)> {
    let first = view_menu_bounds();
    let mut list = vec![(Button::View, first)];
    let mut x = first.right + 16.;
    let mut push = |button, width, gap| {
        list.push((button, Rect::from_xywh(x, first.top, width, first.height())));
        x += width + gap;
    };
    push(Button::Open, 60., 2.);
    push(Button::Save, 59., 15.);
    #[cfg(feature = "editor-toolbar")]
    for command in jade_markdown::editor::toolbar::COMMANDS {
        use jade_markdown::editor::toolbar::Command;
        let (button, gap) = match command {
            Command::Undo => (Button::Undo, 2.),
            Command::Redo => (Button::Redo, 14.),
            Command::Bold => (Button::Bold, 2.),
            Command::Italic => (Button::Italic, 12.),
        };
        push(button, 31., gap);
    }
    if blocked {
        push(Button::SourceAt, 74., 0.);
    } else {
        #[cfg(feature = "editor-toolbar")]
        push(Button::Formats, 72., 0.);
    }
    list
}

pub fn button_at(at: [f32; 2], blocked: bool) -> Option<Button> {
    buttons(blocked)
        .into_iter()
        .find(|(_, r)| r.contains(Point::new(at[0], at[1])))
        .map(|(b, _)| b)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ToolbarState {
    pub mode: Mode,
    pub blocked: bool,
    pub hovered: Option<Button>,
    pub pressed: Option<Button>,
    pub focused: Option<Button>,
    #[cfg(feature = "editor-toolbar")]
    pub undo: bool,
    #[cfg(feature = "editor-toolbar")]
    pub redo: bool,
    #[cfg(feature = "editor-toolbar")]
    pub bold: bool,
    #[cfg(feature = "editor-toolbar")]
    pub italic: bool,
    #[cfg(feature = "editor-toolbar")]
    pub more_formats: bool,
}

impl ToolbarState {
    pub fn enabled(self, button: Button) -> bool {
        match button {
            Button::View | Button::Open => true,
            Button::Save => self.mode != Mode::ReadOnly,
            Button::SourceAt => self.blocked,
            #[cfg(feature = "editor-toolbar")]
            Button::Undo => self.undo,
            #[cfg(feature = "editor-toolbar")]
            Button::Redo => self.redo,
            #[cfg(feature = "editor-toolbar")]
            Button::Bold => self.bold,
            #[cfg(feature = "editor-toolbar")]
            Button::Italic => self.italic,
            #[cfg(feature = "editor-toolbar")]
            Button::Formats => self.more_formats,
        }
    }
}

pub struct Page<P> {
    pub projection: P,
    pub theme: Theme,
    job: Option<LayoutJob>,
    finished: Option<Layout>,
    pub width: f32,
    pub generation: u64,
}
impl<P> Page<P> {
    pub fn new(
        projection: P,
        document: Arc<ReaderDocument>,
        renderer: &Renderer,
        root: Option<PathBuf>,
        width: f32,
        generation: u64,
        theme: Theme,
    ) -> Self {
        let job = renderer.start_layout_job(document, root, width, theme.clone());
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

#[derive(Clone, Copy)]
pub struct Scrollbar {
    track: Rect,
    pub thumb: Rect,
    max: f32,
}

impl Scrollbar {
    pub fn new(area: Rect, scroll: f32, max: f32) -> Option<Self> {
        if max <= 0. || area.height() < 48. {
            return None;
        }
        // Leave separation from the split divider's own resize hit band.
        let track = Rect::from_ltrb(
            area.right - 17.,
            area.top + 5.,
            area.right - 7.,
            area.bottom - 5.,
        );
        let height = (track.height() * area.height() / (max + area.height()))
            .clamp(24., track.height() - 2.);
        let top = track.top + (track.height() - height) * scroll.clamp(0., max) / max;
        Some(Self {
            track,
            thumb: Rect::from_xywh(track.left + 2., top, 6., height),
            max,
        })
    }

    pub fn hit(self, point: [f32; 2]) -> bool {
        self.track.contains(Point::new(point[0], point[1]))
    }

    pub fn on_thumb(self, point: [f32; 2]) -> bool {
        self.hit(point) && (self.thumb.top..self.thumb.bottom).contains(&point[1])
    }

    pub fn scroll_at(self, thumb_top: f32) -> f32 {
        self.max
            * ((thumb_top - self.track.top) / (self.track.height() - self.thumb.height()))
                .clamp(0., 1.)
    }

    fn paint(self, canvas: &Canvas) {
        canvas.draw_round_rect(self.thumb, 3., 3., &solid(Color::from_rgb(121, 143, 165)));
    }
}

pub struct Pane<'a> {
    pub area: Rect,
    pub layout: Option<&'a Layout>,
    pub theme: &'a Theme,
    pub scroll: f32,
    pub scrollbar: Option<Scrollbar>,
    pub selection: Option<(TextPosition, TextPosition)>,
    pub preedit: Option<([f32; 2], &'a Layout, f32)>,
}

pub struct PaintFrame<'a> {
    pub viewport: Viewport,
    pub mode: Mode,
    pub rich: Option<Pane<'a>>,
    pub source: Option<Pane<'a>>,
    pub editing_source: bool,
    pub status: &'a str,
    pub toolbar: ToolbarState,
    pub font: &'a Font,
}

pub fn source_theme() -> Theme {
    let mut theme = Theme::light();
    theme.margin = 14.;
    theme.paragraph_gap = 0.;
    theme.fonts.body = theme.fonts.code.clone();
    theme.body.line = 22.;
    theme.code_toolbar_enabled = false;
    theme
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
        Button::View => {
            chain(&[(1., 2.5), (14., 2.5), (14., 12.5), (1., 12.5), (1., 2.5)]);
            line((5.5, 2.5), (5.5, 12.5));
        }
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
    let toolbar = frame.toolbar;
    let ink = Color::from_rgb(43, 51, 62);
    let muted = Color::from_rgb(94, 107, 125);
    let disabled = Color::from_rgb(154, 163, 176);
    let line = solid(Color::from_rgb(224, 229, 236));
    for (button, rect) in buttons(toolbar.blocked) {
        let enabled = toolbar.enabled(button);
        let color = if enabled { ink } else { disabled };
        let hover = enabled && toolbar.hovered == Some(button);
        let pressed = enabled && toolbar.pressed == Some(button);
        if enabled && toolbar.focused == Some(button) {
            let ring = rect.with_outset((1., 1.));
            canvas.draw_round_rect(ring, 6., 6., &solid(Color::from_rgb(62, 111, 181)));
            canvas.draw_round_rect(rect, 5., 5., &solid(Color::from_rgb(247, 249, 252)));
        }
        if button == Button::View {
            canvas.draw_round_rect(rect, 6., 6., &line);
            let inner = rect.with_inset((1., 1.));
            let fill = if pressed {
                Color::from_rgb(230, 236, 244)
            } else if hover {
                Color::from_rgb(241, 245, 250)
            } else {
                Color::WHITE
            };
            canvas.draw_round_rect(inner, 5., 5., &solid(fill));
            toolbar_icon(canvas, button, rect.left + 11., rect.top + 7.5, ink);
            label(
                canvas,
                frame.font,
                "视图",
                (rect.left + 34., rect.top + 19.5),
                ink,
            );
            label(
                canvas,
                frame.font,
                frame.mode.label(),
                (rect.left + 66., rect.top + 19.5),
                muted,
            );
            let pen = solid(muted);
            let (x, y) = (rect.right - 12., rect.center_y());
            canvas.draw_line((x - 3., y - 1.), (x, y + 2.), &pen);
            canvas.draw_line((x, y + 2.), (x + 3., y - 1.), &pen);
            continue;
        }
        let group_gap = match button {
            Button::Open => Some(8.),
            #[cfg(feature = "editor-toolbar")]
            Button::Undo | Button::Bold => Some(7.),
            _ => None,
        };
        if let Some(gap) = group_gap {
            canvas.draw_rect(Rect::from_xywh(rect.left - gap, 14., 1., 18.), &line);
        }
        if hover || pressed {
            let fill = if pressed {
                Color::from_rgb(230, 236, 244)
            } else {
                Color::from_rgb(238, 242, 247)
            };
            canvas.draw_round_rect(rect, 5., 5., &solid(fill));
        }
        match button {
            Button::Open | Button::Save => {
                toolbar_icon(canvas, button, rect.left + 8., rect.top + 8., color);
                label(
                    canvas,
                    frame.font,
                    button.label(),
                    (rect.left + 27., rect.top + 20.),
                    color,
                );
            }
            Button::SourceAt => center_label(
                canvas,
                frame.font,
                button.label(),
                rect,
                Color::from_rgb(34, 94, 157),
            ),
            #[cfg(feature = "editor-toolbar")]
            Button::Undo | Button::Redo | Button::Bold | Button::Italic => {
                toolbar_icon(canvas, button, rect.center_x() - 7., rect.top + 8., color);
            }
            #[cfg(feature = "editor-toolbar")]
            Button::Formats => {
                label(
                    canvas,
                    frame.font,
                    "格式",
                    (rect.left + 12., rect.top + 20.),
                    color,
                );
                let pen = solid(color);
                let (x, y) = (rect.right - 14., rect.center_y());
                canvas.draw_line((x - 3., y - 1.), (x, y + 2.), &pen);
                canvas.draw_line((x, y + 2.), (x + 3., y - 1.), &pen);
            }
            Button::View => unreachable!(),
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
        let hint = Color::from_rgb(77, 93, 111);
        let blue = Color::from_rgb(29, 91, 175);
        let line = solid(Color::from_rgb(218, 224, 231));
        c.clear(Color::WHITE);
        c.scale((v.scale, v.scale));
        c.draw_rect(
            Rect::from_wh(v.width, 46.),
            &solid(Color::from_rgb(247, 249, 252)),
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
            label(
                c,
                frame.font,
                "Markdown 源码",
                (12., 64.),
                if frame.editing_source { blue } else { hint },
            );
            label(
                c,
                frame.font,
                "只读预览",
                (v.area.left + 12., 64.),
                if frame.editing_source { hint } else { blue },
            );
        }
        if let Some(source) = &frame.source {
            paint_pane(c, source, blue);
        }
        if let Some(rich) = &frame.rich {
            paint_pane(c, rich, blue);
        }
        c.draw_rect(
            Rect::from_xywh(0., v.height - 27., v.width, 27.),
            &solid(Color::from_rgb(244, 247, 251)),
        );
        c.draw_rect(Rect::from_xywh(0., v.height - 27., v.width, 1.), &line);
        label(c, frame.font, frame.status, (12., v.height - 9.), hint);
    }
    surface.present()
}

fn paint_pane(c: &Canvas, pane: &Pane<'_>, blue: Color) {
    let view = pane.area;
    c.save();
    c.clip_rect(view, None, false);
    c.translate((view.left, view.top - pane.scroll));
    let visible = pane.scroll..pane.scroll + view.height();
    if let Some(layout) = pane.layout {
        layout.paint_overlays(c, visible.clone(), pane.theme, &[]);
        if let Some((a, b)) = pane.selection.filter(|(a, b)| a != b) {
            layout.paint_selection(c, a, b, visible, pane.theme.selection);
        }
    }
    if let Some(([x, top], preedit, width)) = pane.preedit {
        let height = preedit.content_bottom().max(19.);
        c.draw_rect(
            Rect::from_xywh(x + 2., top, width + 6., height + 2.),
            &solid(Color::from_rgb(231, 241, 253)),
        );
        c.save();
        c.translate((x + 5., top));
        preedit.paint_overlays(c, 0. ..height, pane.theme, &[]);
        c.restore();
        c.draw_line(
            (x + 3., top + height + 1.),
            (x + width + 6., top + height + 1.),
            &solid(blue),
        );
    }
    c.restore();
    if let Some(bar) = pane.scrollbar {
        bar.paint(c);
    }
}

#[cfg(test)]
mod toolbar_tests {
    use super::*;

    #[test]
    fn divider_respects_both_minimums_and_logical_width() {
        for scale in [1., 1.25, 2.] {
            let width = (532. * scale) as u32;
            let left = Viewport::new(Mode::Split, width, 600, scale, 0.);
            let right = Viewport::new(Mode::Split, width, 600, scale, 1.);
            assert_eq!(left.source.unwrap().width(), MIN_PANE_WIDTH);
            assert_eq!(right.area.width(), MIN_PANE_WIDTH);
            assert!(left.divider_hit([left.area.left - 4., 70.]));
            assert!(!left.divider_hit([left.area.left + 6., 70.]));
            assert!(!left.divider_hit([left.area.left, 20.]));
        }
        let changed = Viewport::new(Mode::Split, 1120, 760, 1., 0.60);
        let resized = Viewport::new(
            Mode::Split,
            1000,
            760,
            1.,
            changed.divider_ratio(changed.area.left),
        );
        assert_eq!(resized.area.left, 600.);
        assert!(!Viewport::new(Mode::Visual, 1120, 760, 1., 0.60).divider_hit([672., 80.]));
    }

    #[test]
    fn toolbar_fits_minimum_width_and_uses_painted_hit_regions() {
        let items = buttons(true);
        assert_eq!(items[0].0, Button::View);
        assert_eq!(items[1].0, Button::Open);
        assert_eq!(items.last().unwrap().0, Button::SourceAt);
        assert!(items.last().unwrap().1.right <= 530. - 8.);
        for &(button, bounds) in &items {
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
        #[cfg(feature = "editor-toolbar")]
        {
            let (button, bounds) = *buttons(false).last().unwrap();
            assert_eq!(button, Button::Formats);
            assert!(bounds.right <= 530. - 8.);
            assert_eq!(
                button_at([bounds.center_x(), bounds.center_y()], false),
                Some(button)
            );
        }
        let source_at = items.last().unwrap().1;
        let alternate = if cfg!(feature = "editor-toolbar") {
            buttons(false).last().map(|(button, _)| *button)
        } else {
            None
        };
        assert_eq!(
            button_at([source_at.center_x(), source_at.center_y()], false),
            alternate
        );
    }
}
