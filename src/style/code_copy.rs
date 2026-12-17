//! Paint-only toolbar button. Window input, focus and clipboard are the host's responsibility.
use skia_safe::{Canvas, Color, Color4f, Font, Paint, Rect};

pub(crate) const DEFAULT_COPY_LABEL: &str = "Copy";

#[derive(Clone, Copy, Debug)]
pub struct CopyButtonPalette {
    pub fill: Color,
    pub outline: Color,
    pub ink: Color,
}

#[derive(Clone, Debug)]
pub struct CodeCopyStyle {
    pub enabled: bool,
    pub label: String,
    pub show_icon: bool,
    pub height: f32,
    pub inset: f32,
    pub radius: f32,
    pub padding: f32,
    pub font_size: f32,
    pub icon_size: f32,
    pub icon_gap: f32,
    pub border_width: f32,
    pub normal: CopyButtonPalette,
    pub hovered: CopyButtonPalette,
    pub pressed: CopyButtonPalette,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyButtonState {
    Normal,
    Hovered,
    Pressed,
}

impl Default for CodeCopyStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            label: DEFAULT_COPY_LABEL.into(),
            show_icon: true,
            height: 25.0,
            inset: 6.0,
            radius: 6.0,
            padding: 8.0,
            font_size: 12.0,
            icon_size: 12.0,
            icon_gap: 5.0,
            border_width: 1.0,
            normal: palette(0x262b33, 0x3b424d, 0x9aa4b2),
            hovered: palette(0x2f3540, 0x566170, 0xf0f4fa),
            pressed: palette(0x2c405a, 0x6ea0d8, 0xeaf3ff),
        }
    }
}

impl CodeCopyStyle {
    pub fn header_height(&self) -> f32 {
        if self.enabled {
            (self.height + self.inset).max(0.0)
        } else {
            0.0
        }
    }

    pub(crate) fn accessibility_label(&self) -> Option<&str> {
        (self.header_height() > 0.0
            && self.height > 0.0
            && (!self.label.is_empty() || self.show_icon))
            .then_some(if self.label.is_empty() { DEFAULT_COPY_LABEL } else { &self.label })
    }

    /// Uses the host's chosen typeface. The size comes from this style.
    pub fn bounds(&self, block: Rect, host_font: &Font) -> Option<Rect> {
        if !self.enabled || self.height <= 0.0 || (self.label.is_empty() && !self.show_icon) {
            return None;
        }
        let font = self.font(host_font);
        let (label, _) = font.measure_str(&self.label, None);
        let width = label + self.icon_space() + 2.0 * self.padding.max(0.0);
        let inset = self.inset.max(0.0);
        (width > 0.0 && width + 2.0 * inset <= block.width()).then(|| {
            Rect::from_xywh(
                block.right - inset - width,
                block.top + inset,
                width,
                self.height,
            )
        })
    }

    pub fn paint(&self, canvas: &Canvas, bounds: Rect, host_font: &Font, state: CopyButtonState) {
        let palette = match state {
            CopyButtonState::Normal => self.normal,
            CopyButtonState::Hovered => self.hovered,
            CopyButtonState::Pressed => self.pressed,
        };
        let radius = self.radius.max(0.0).min(bounds.height() / 2.0);
        let mut paint = Paint::new(Color4f::from(palette.fill), None);
        paint.set_anti_alias(true);
        canvas.draw_round_rect(bounds, radius, radius, &paint);
        if self.border_width > 0.0 {
            let stroke = self.border_width.min(bounds.height() / 3.0);
            paint
                .set_color(palette.outline)
                .set_stroke(true)
                .set_stroke_width(stroke);
            let inner = bounds.with_inset((stroke / 2.0, stroke / 2.0));
            canvas.draw_round_rect(inner, radius, radius, &paint);
        }
        paint.set_color(palette.ink);
        let left = bounds.left + self.padding.max(0.0);
        if self.show_icon && self.icon_size > 0.0 {
            let size = self.icon_size.min(bounds.height() - 2.0).max(0.0);
            if size > 0.0 {
                let y = bounds.center_y() - size / 2.0;
                let offset = size * 0.23;
                let tile = size - offset;
                paint.set_stroke(true).set_stroke_width(1.1);
                canvas.draw_round_rect(
                    Rect::from_xywh(left + offset, y, tile, tile),
                    1.8,
                    1.8,
                    &paint,
                );
                paint.set_stroke(false).set_color(palette.fill);
                let front = Rect::from_xywh(left, y + offset, tile, tile);
                canvas.draw_round_rect(front, 1.8, 1.8, &paint);
                paint.set_color(palette.ink).set_stroke(true);
                canvas.draw_round_rect(front, 1.8, 1.8, &paint);
            }
        }
        paint.set_stroke(false);
        let font = self.font(host_font);
        let (_, m) = font.metrics();
        let baseline = bounds.center_y() - (m.ascent + m.descent) / 2.0;
        canvas.draw_str(
            &self.label,
            (left + self.icon_space(), baseline),
            &font,
            &paint,
        );
    }

    fn font(&self, host_font: &Font) -> Font {
        let mut font = host_font.clone();
        font.set_size(self.font_size.max(1.0));
        font
    }

    fn icon_space(&self) -> f32 {
        if self.show_icon {
            self.icon_size.max(0.0)
                + if self.label.is_empty() {
                    0.0
                } else {
                    self.icon_gap.max(0.0)
                }
        } else {
            0.0
        }
    }
}

fn palette(fill: u32, outline: u32, ink: u32) -> CopyButtonPalette {
    let opaque = |rgb| Color::from(0xff00_0000 | rgb);
    CopyButtonPalette {
        fill: opaque(fill),
        outline: opaque(outline),
        ink: opaque(ink),
    }
}
