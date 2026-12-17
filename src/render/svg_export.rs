//! Optional SVG writer. This does not enable Markdown SVG image decoding.
use super::layout::Layout;
use super::event::Event;
use super::paragraph;
use crate::Theme;
use skia_safe::{surfaces, svg, Canvas, Color, Data, Paint, Rect, SamplingOptions};
use std::fmt;

#[derive(Clone, Copy, Debug)]
pub struct SvgExportOptions {
    /// Emit outlines so the reader of the SVG does not need the same fonts.
    pub text_as_paths: bool,
}

impl Default for SvgExportOptions {
    fn default() -> Self {
        Self {
            text_as_paths: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SvgExportError {
    InvalidSize,
    ColorGlyphRaster,
}

impl fmt::Display for SvgExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSize => "SVG export requires positive finite layout dimensions",
            Self::ColorGlyphRaster => {
                "SVG export could not preserve the colors of an emoji paragraph"
            }
        })
    }
}

impl std::error::Error for SvgExportError {}

impl Layout {
    /// Export the already-computed document layout. Host controls and selections are omitted.
    pub fn export_svg(
        &self,
        theme: &Theme,
        options: SvgExportOptions,
    ) -> Result<Data, SvgExportError> {
        let [width, height] = self.size();
        if ![width, height]
            .into_iter()
            .all(|n| n.is_finite() && n > 0.0 && n < i32::MAX as f32)
        {
            let error = SvgExportError::InvalidSize;
            self.emit(Event::RenderError {
                message: format!("SVG export failed: {error}"),
            });
            return Err(error);
        }
        let mut flags = svg::canvas::Flags::NO_PRETTY_XML;
        if options.text_as_paths {
            flags |= svg::canvas::Flags::CONVERT_TEXT_TO_PATHS;
        }
        let bounds = Rect::from_wh(width.ceil(), height.ceil());
        let canvas = svg::Canvas::new(bounds, flags);
        let mut fill = Paint::default();
        fill.set_color(self.background());
        canvas.draw_rect(bounds, &fill);
        let mut failed = false;
        self.prepare_all_sync(theme);
        self.paint_with(
            &canvas,
            0.0..height,
            theme,
            &[],
            &mut |content, canvas, x, y| {
                if content.plain.chars().any(may_be_color_glyph) {
                    // Skia's vector writer cannot emit COLR/CBDT glyphs as outlines. Preserve the
                    // whole shaped paragraph (including mixed-script order) as a transparent tile.
                    failed |= !paint_color_glyph_tile(content, canvas, x, y, width, height);
                } else {
                    paragraph::paint(content, canvas, x, y);
                }
            },
        );
        if failed {
            let error = SvgExportError::ColorGlyphRaster;
            self.emit(Event::RenderError {
                message: format!("SVG export failed: {error}"),
            });
            Err(error)
        } else {
            Ok(canvas.end())
        }
    }
}

fn may_be_color_glyph(c: char) -> bool {
    matches!(c as u32, 0x1f000..=0x1faff | 0x2300..=0x23ff | 0x2600..=0x27ff
        | 0x2b00..=0x2bff | 0xfe0f | 0x20e3)
}

fn paint_color_glyph_tile(
    text: &paragraph::Content,
    document: &Canvas,
    x: f32,
    y: f32,
    document_width: f32,
    document_height: f32,
) -> bool {
    let left = (x - 2.0).floor().max(0.0);
    let top = (y - 2.0).floor().max(0.0);
    let right = (x + text.width() + 2.0).ceil().min(document_width);
    let bottom = (y + text.height() + 2.0).ceil().min(document_height);
    let width = right - left;
    let height = bottom - top;
    if width <= 0.0 || height <= 0.0 {
        return true;
    }
    let scale = if width * height <= 4_000_000.0 {
        2.0
    } else {
        1.0
    };
    if width * height > 16_000_000.0 {
        return false;
    }
    let Some(mut surface) = surfaces::raster_n32_premul((
        (width * scale).ceil() as i32,
        (height * scale).ceil() as i32,
    )) else {
        return false;
    };
    let raster = surface.canvas();
    raster.clear(Color::TRANSPARENT);
    raster.scale((scale, scale));
    paragraph::paint(text, raster, x - left, y - top);
    document.draw_image_rect_with_sampling_options(
        surface.image_snapshot(),
        None,
        Rect::from_ltrb(left, top, right, bottom),
        SamplingOptions::default(),
        &Paint::default(),
    );
    true
}
