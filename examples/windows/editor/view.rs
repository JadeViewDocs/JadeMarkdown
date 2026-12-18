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
    pub toolbar_height: f32,
    pub area: Rect,
    pub source: Option<Rect>,
}
impl Viewport {
    pub fn new(
        mode: Mode,
        width: u32,
        height: u32,
        scale: f32,
        split: f32,
        toolbar_height: f32,
    ) -> Self {
        let width = width as f32 / scale;
        let height = height as f32 / scale;
        let left = if mode == Mode::Split {
            Self::divider_x(width, width * split)
        } else {
            0.
        };
        let top = toolbar_height + if mode == Mode::Split { 26. } else { 0. };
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
            toolbar_height,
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
            && y >= self.toolbar_height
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

#[cfg(feature = "editor-toolbar")]
pub use jade_markdown::editor::toolbar::{Button, ToolbarItemId as ControlId, ToolbarState};

#[cfg(not(feature = "editor-toolbar"))]
pub type ControlId = Button;

pub fn builtin(button: Button) -> ControlId {
    #[cfg(feature = "editor-toolbar")]
    return ControlId::Builtin(button);
    #[cfg(not(feature = "editor-toolbar"))]
    button
}

pub fn as_builtin(control: ControlId) -> Option<Button> {
    #[cfg(feature = "editor-toolbar")]
    return match control {
        ControlId::Builtin(button) => Some(button),
        ControlId::Custom(_) => None,
    };
    #[cfg(not(feature = "editor-toolbar"))]
    Some(control)
}

#[cfg(not(feature = "editor-toolbar"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Button {
    View = 1,
    Open,
    Save,
    SourceAt,
    ReadOnly,
}

#[cfg(not(feature = "editor-toolbar"))]
impl Button {
    pub fn label(self, _: jade_markdown::editor::EditorLanguage) -> &'static str {
        match self {
            Self::View => "视图",
            Self::Open => "打开",
            Self::Save => "保存",
            Self::SourceAt => "编辑源码",
            Self::ReadOnly => "只读",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::View => "Alt+V",
            Self::Open => "Ctrl+O",
            Self::Save => "Ctrl+S",
            Self::SourceAt => "",
            Self::ReadOnly => "Ctrl+Shift+L",
        }
    }
}

#[cfg(not(feature = "editor-toolbar"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ToolbarState {
    pub mode: Mode,
    pub read_only: bool,
    pub blocked: bool,
    pub hovered: Option<Button>,
    pub pressed: Option<Button>,
    pub focused: Option<Button>,
}

#[cfg(not(feature = "editor-toolbar"))]
impl ToolbarState {
    pub fn enabled(self, button: Button) -> bool {
        match button {
            Button::View | Button::Open | Button::ReadOnly => true,
            Button::Save => !self.read_only,
            Button::SourceAt => self.blocked,
        }
    }
}

#[cfg(not(feature = "editor-toolbar"))]
pub fn buttons(_: f32, state: ToolbarState) -> Vec<(Button, Rect)> {
    // Minimal example shell controls; no compiled editor toolbar is required.
    let mut items = vec![
        (Button::View, Rect::from_xywh(14., 8., 126., 30.)),
        (Button::Open, Rect::from_xywh(156., 8., 60., 30.)),
        (Button::Save, Rect::from_xywh(218., 8., 59., 30.)),
        (Button::ReadOnly, Rect::from_xywh(281., 8., 60., 30.)),
    ];
    if state.blocked {
        items.push((Button::SourceAt, Rect::from_xywh(345., 8., 74., 30.)));
    }
    items
}

#[cfg(not(feature = "editor-toolbar"))]
pub fn button_at(at: [f32; 2], width: f32, state: ToolbarState) -> Option<Button> {
    buttons(width, state)
        .into_iter()
        .find(|(_, r)| r.contains(Point::new(at[0], at[1])))
        .map(|(b, _)| b)
}

#[cfg(not(feature = "editor-toolbar"))]
pub fn view_menu_bounds(width: f32, state: ToolbarState) -> Rect {
    buttons(width, state)[0].1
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
    pub code_toolbar: Option<(&'a Font, [f32; 2], Option<usize>)>,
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
    #[cfg(feature = "editor-toolbar")]
    pub toolbar_config: &'a jade_markdown::editor::toolbar::ToolbarConfig,
    #[cfg(feature = "editor-toolbar")]
    pub toolbar_interaction: jade_markdown::editor::toolbar::ToolbarInteraction,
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

fn paint_toolbar(canvas: &Canvas, frame: &PaintFrame<'_>) {
    #[cfg(feature = "editor-toolbar")]
    {
        let layout = jade_markdown::editor::toolbar::layout_configured_toolbar(
            frame.viewport.width,
            frame.toolbar,
            frame.toolbar_config,
        );
        jade_markdown::editor::toolbar::paint_configured_toolbar(
            canvas,
            frame.viewport.width,
            &layout,
            frame.toolbar_interaction,
            frame.font,
            Default::default(),
        );
    }
    #[cfg(not(feature = "editor-toolbar"))]
    {
        use super::app::UI_LANGUAGE;
        let state = frame.toolbar;
        let ink = Color::from_rgb(67, 81, 95);
        let muted = Color::from_rgb(134, 145, 156);
        for (button, rect) in buttons(frame.viewport.width, state) {
            let text = if button == Button::View {
                format!("视图    {}", state.mode.label(UI_LANGUAGE))
            } else {
                button.label(UI_LANGUAGE).to_owned()
            };
            let enabled = state.enabled(button);
            if enabled
                && (button == Button::ReadOnly && state.read_only
                    || [state.hovered, state.pressed, state.focused].contains(&Some(button)))
            {
                canvas.draw_round_rect(rect, 5., 5., &solid(Color::from_rgb(227, 237, 248)));
            }
            label(
                canvas,
                frame.font,
                &text,
                (rect.left + 10., rect.top + 20.),
                if enabled { ink } else { muted },
            );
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
        if v.toolbar_height > 0. {
            c.draw_rect(
                Rect::from_wh(v.width, v.toolbar_height),
                &solid(Color::from_rgb(247, 249, 252)),
            );
            c.draw_rect(
                Rect::from_xywh(0., v.toolbar_height - 1., v.width, 1.),
                &line,
            );
            paint_toolbar(c, &frame);
        }
        if frame.mode == Mode::Split {
            c.draw_rect(
                Rect::from_xywh(0., v.toolbar_height, v.width, 26.),
                &solid(Color::from_rgb(249, 251, 253)),
            );
            c.draw_rect(
                Rect::from_xywh(
                    v.area.left - 1.,
                    v.toolbar_height,
                    1.,
                    (v.height - v.toolbar_height - 27.).max(1.),
                ),
                &line,
            );
            label(
                c,
                frame.font,
                "Markdown 源码",
                (12., v.toolbar_height + 18.),
                if frame.editing_source { blue } else { hint },
            );
            label(
                c,
                frame.font,
                "只读预览",
                (v.area.left + 12., v.toolbar_height + 18.),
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
    c.draw_rect(view, &solid(pane.theme.background));
    c.translate((view.left, view.top - pane.scroll));
    let visible = pane.scroll..pane.scroll + view.height();
    if let Some(layout) = pane.layout {
        layout.paint_overlays(c, visible.clone(), pane.theme, &[]);
        if let Some((font, pointer, pressed)) = pane.code_toolbar {
            layout.paint_code_copy(c, visible.clone(), pointer, pressed, pane.theme, font);
        }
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
            let left = Viewport::new(Mode::Split, width, 600, scale, 0., 46.);
            let right = Viewport::new(Mode::Split, width, 600, scale, 1., 46.);
            assert_eq!(left.source.unwrap().width(), MIN_PANE_WIDTH);
            assert_eq!(right.area.width(), MIN_PANE_WIDTH);
            assert!(left.divider_hit([left.area.left - 4., 70.]));
            assert!(!left.divider_hit([left.area.left + 6., 70.]));
            assert!(!left.divider_hit([left.area.left, 20.]));
        }
        let changed = Viewport::new(Mode::Split, 1120, 760, 1., 0.60, 46.);
        let resized = Viewport::new(
            Mode::Split,
            1000,
            760,
            1.,
            changed.divider_ratio(changed.area.left),
            46.,
        );
        assert_eq!(resized.area.left, 600.);
        assert!(!Viewport::new(Mode::Visual, 1120, 760, 1., 0.60, 46.).divider_hit([672., 80.]));
    }

    #[cfg(not(feature = "editor-toolbar"))]
    #[test]
    fn only_shell_controls_exist_without_the_toolbar_feature() {
        let state = ToolbarState {
            mode: Mode::Split,
            read_only: false,
            blocked: false,
            hovered: None,
            pressed: None,
            focused: None,
        };
        let items = buttons(530., state);
        assert_eq!(
            items.iter().map(|item| item.0).collect::<Vec<_>>(),
            [Button::View, Button::Open, Button::Save, Button::ReadOnly]
        );
        for (button, bounds) in items {
            assert_eq!(
                button_at([bounds.center_x(), bounds.center_y()], 530., state),
                Some(button)
            );
        }
    }
}
