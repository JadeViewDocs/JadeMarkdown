//! Backend-independent Skia toolbar drawing from the same layout used for input.
use super::{Button, ConfiguredToolbarLayout, ToolbarInteraction, ToolbarLayout, ToolbarState};
use crate::skia::{Canvas, Color, Font, Paint, PaintStyle, Rect};

#[derive(Clone, Copy)]
pub struct ToolbarPalette {
    pub surface: Color,
    pub ink: Color,
    pub muted: Color,
    pub hover: Color,
    pub selected: Color,
    pub accent: Color,
    pub outline: Color,
}

impl Default for ToolbarPalette {
    fn default() -> Self {
        Self {
            surface: Color::WHITE,
            ink: Color::from_rgb(76, 87, 98),
            muted: Color::from_rgb(163, 170, 178),
            hover: Color::from_rgb(242, 245, 246),
            selected: Color::from_rgb(227, 240, 236),
            accent: Color::from_rgb(29, 107, 92),
            outline: Color::from_rgb(227, 231, 234),
        }
    }
}

fn fill(color: Color) -> Paint {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.set_anti_alias(true);
    paint
}

fn stroke(color: Color, width: f32) -> Paint {
    let mut paint = fill(color);
    paint.set_style(PaintStyle::Stroke);
    paint.set_stroke_width(width);
    paint
}

/// Paint the default toolbar in logical pixels using the host's UI font.
pub fn paint_toolbar(
    canvas: &Canvas,
    width: f32,
    layout: &ToolbarLayout,
    state: ToolbarState,
    font: &Font,
    palette: ToolbarPalette,
) {
    paint_bar(
        canvas,
        width,
        super::TOOLBAR_HEIGHT,
        Some(layout.view_anchor),
        palette,
    );
    for item in &layout.items {
        paint_item(
            canvas,
            item.bounds,
            item.enabled,
            item.selected == Some(true),
            (
                state.hovered == Some(item.button),
                state.pressed == Some(item.button),
                state.focused == Some(item.button),
            ),
            Some(item.button),
            "",
            font,
            palette,
        );
    }
}

/// Paint the same descriptors provided to keyboard and accessibility adapters.
pub fn paint_configured_toolbar(
    canvas: &Canvas,
    width: f32,
    layout: &ConfiguredToolbarLayout<'_>,
    interaction: ToolbarInteraction,
    font: &Font,
    palette: ToolbarPalette,
) {
    if layout.height() == 0. {
        return;
    }
    paint_bar(canvas, width, layout.height(), layout.view_anchor, palette);
    for item in &layout.items {
        paint_item(
            canvas,
            item.bounds,
            item.enabled,
            item.selected == Some(true),
            (
                interaction.hovered == Some(item.id),
                interaction.pressed == Some(item.id),
                interaction.focused == Some(item.id),
            ),
            item.icon,
            item.label,
            font,
            palette,
        );
    }
}

fn paint_bar(
    canvas: &Canvas,
    width: f32,
    height: f32,
    view: Option<Rect>,
    palette: ToolbarPalette,
) {
    canvas.draw_rect(Rect::from_wh(width, height - 1.), &fill(palette.surface));
    canvas.draw_rect(
        Rect::from_xywh(0., height - 1., width, 1.),
        &fill(palette.outline),
    );
    if let Some(rect) = view.filter(|rect| rect.width() > 0.) {
        let rect = rect.with_outset((2., 2.));
        canvas.draw_round_rect(rect, 5., 5., &fill(palette.hover));
        canvas.draw_round_rect(rect, 5., 5., &stroke(palette.outline, 1.));
    }
}

fn paint_item(
    canvas: &Canvas,
    bounds: Rect,
    enabled: bool,
    selected: bool,
    (hovered, pressed, focused): (bool, bool, bool),
    glyph: Option<Button>,
    label: &str,
    font: &Font,
    palette: ToolbarPalette,
) {
    let rect = bounds.with_inset((1., 1.));
    if selected || (enabled && (pressed || hovered)) {
        let color = if (enabled && pressed) || selected {
            palette.selected
        } else {
            palette.hover
        };
        canvas.draw_round_rect(rect, 4., 4., &fill(color));
    }
    if enabled && focused {
        canvas.draw_round_rect(rect, 4., 4., &stroke(palette.accent, 1.2));
    }
    let color = if !enabled {
        palette.muted
    } else if selected {
        palette.accent
    } else {
        palette.ink
    };
    match glyph {
        Some(button) => icon(
            canvas,
            button,
            rect.center_x(),
            rect.center_y(),
            font,
            color,
            selected,
        ),
        None => {
            let width = font.measure_str(label, None).0;
            canvas.save();
            canvas.clip_rect(rect.with_inset((2., 0.)), None, true);
            canvas.draw_str(
                label,
                (
                    (rect.center_x() - width * 0.5).max(rect.left + 3.),
                    rect.center_y() + 4.5,
                ),
                font,
                &fill(color),
            );
            canvas.restore();
        }
    }
}

fn icon(canvas: &Canvas, button: Button, x: f32, y: f32, font: &Font, color: Color, locked: bool) {
    let pen = stroke(color, 1.45);
    let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
        canvas.draw_line((x + x1, y + y1), (x + x2, y + y2), &pen);
    };
    let rect = |dx: f32, dy: f32, w: f32, h: f32, radius: f32| {
        canvas.draw_round_rect(Rect::from_xywh(x + dx, y + dy, w, h), radius, radius, &pen);
    };
    let dot = |dx: f32, dy: f32, radius: f32| {
        canvas.draw_circle((x + dx, y + dy), radius, &fill(color));
    };
    let text = |s: &str, dx: f32, baseline: f32| {
        let width = font.measure_str(s, None).0;
        canvas.draw_str(s, (x + dx - width * 0.5, y + baseline), font, &fill(color));
    };
    match button {
        Button::Open => {
            line(-7., -4., -3., -4.);
            line(-3., -4., -1., -2.);
            line(-1., -2., 7., -2.);
            line(7., -2., 6., 5.);
            line(6., 5., -7., 5.);
            line(-7., 5., -7., -4.);
        }
        Button::Save => {
            rect(-6., -6., 12., 12., 2.);
            line(-3., -5., -3., -1.);
            line(-3., -1., 3., -1.);
            line(3., -1., 3., -5.);
            rect(-3., 2., 6., 4., 0.7);
        }
        Button::Undo | Button::Redo => {
            let dx = if button == Button::Undo { 1. } else { -1. };
            line(-6. * dx, -1., 2. * dx, -1.);
            line(-6. * dx, -1., -2. * dx, -5.);
            line(-6. * dx, -1., -2. * dx, 3.);
            line(2. * dx, -1., 6. * dx, 2.);
            line(6. * dx, 2., 6. * dx, 5.);
        }
        Button::Heading => text("H1", 0., 4.5),
        Button::HeadingTwo => text("H2", 0., 4.5),
        Button::HeadingThree => text("H3", 0., 4.5),
        Button::Bold => {
            line(-3.5, -6., -3.5, 6.);
            rect(-3.7, -6., 7.5, 6., 2.2);
            rect(-3.7, 0., 8.3, 6., 2.2);
        }
        Button::Italic => {
            line(-1.5, -6., 5., -6.);
            line(-2.6, 6., 3., -6.);
            line(-5., 6., 1.5, 6.);
        }
        Button::Link => {
            canvas.save();
            canvas.translate((x, y));
            canvas.rotate(-42., None);
            canvas.draw_round_rect(Rect::from_xywh(-8., -3., 8., 6.), 2.5, 2.5, &pen);
            canvas.draw_round_rect(Rect::from_xywh(0., -3., 8., 6.), 2.5, 2.5, &pen);
            canvas.restore();
        }
        Button::Quote => {
            rect(-7., -5., 5., 5., 1.3);
            rect(2., -5., 5., 5., 1.3);
            line(-2., 0., -2., 3.);
            line(-2., 3., -4.5, 5.);
            line(7., 0., 7., 3.);
            line(7., 3., 4.5, 5.);
        }
        Button::BulletList | Button::OrderedList => {
            for row in [-5., 0., 5.] {
                line(-2., row, 7., row);
            }
            if button == Button::BulletList {
                for row in [-5., 0., 5.] {
                    dot(-6., row, 0.95);
                }
            } else {
                for row in [-5., 0., 5.] {
                    line(-7., row + 1.4, -5., row + 1.4);
                }
                line(-6., -7., -6., -3.5);
                line(-6., -2., -5., -1.);
                line(-5., -1., -7., 1.3);
                line(-7., 3.3, -5., 3.3);
            }
        }
        Button::InlineCode => {
            line(-3., -4., -7., 0.);
            line(-7., 0., -3., 4.);
            line(3., -4., 7., 0.);
            line(7., 0., 3., 4.);
            line(-1.5, 5.5, 1.5, -5.5);
        }
        Button::SourceAt => {
            line(-3.5, -4.8, -7., 0.);
            line(-7., 0., -3.5, 4.8);
            line(3.5, -4.8, 7., 0.);
            line(7., 0., 3.5, 4.8);
            line(0., -4., 0., 4.);
        }
        Button::Outline => {
            for (start, end, y) in [(-4., 6., -5.), (-1., 6., 0.), (-4., 6., 5.)] {
                line(start, y, end, y);
                dot(start - 3., y, 0.9);
            }
        }
        Button::Overflow | Button::View => {
            line(-4.5, -2., 0., 2.);
            line(0., 2., 4.5, -2.);
        }
        Button::ReadOnly => {
            rect(-6., -1., 12., 8., 1.5);
            if locked {
                rect(-3.5, -6.5, 7., 5.5, 2.);
            } else {
                line(-3.5, -1., -3.5, -4.5);
                line(-3.5, -4.5, -1.5, -6.5);
                line(-1.5, -6.5, 1.5, -6.5);
                line(1.5, -6.5, 3.5, -4.5);
            }
            dot(0., 3., 0.85);
        }
        Button::ViewSource | Button::ViewSplit | Button::ViewVisual => {
            rect(-7., -6., 14., 12., 1.8);
            match button {
                Button::ViewSource => {
                    line(-2., -2., -4., 0.);
                    line(-4., 0., -2., 2.);
                    line(2., -2., 4., 0.);
                    line(4., 0., 2., 2.);
                }
                Button::ViewSplit => line(0., -5.5, 0., 5.5),
                _ => {
                    line(-4., -2.5, 2., -2.5);
                    line(-4., 0.8, -0.5, 0.8);
                    line(1., 2.5, 5., -1.5);
                }
            }
        }
    }
}
