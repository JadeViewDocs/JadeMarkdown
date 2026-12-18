use skia_safe::{
    images,
    textlayout::{
        Paragraph, ParagraphBuilder, PlaceholderAlignment, PlaceholderStyle, RectHeightStyle,
        RectWidthStyle, TextBaseline, TextStyle,
    },
    AlphaType, Canvas, ColorType, Data, ImageInfo, Paint, QuickReject, Rect,
};
use std::ops::Range;

extern "C" {
    fn jade_host_emoji_metrics(ptr: *const u8, len: usize, size: f32, output: *mut f32) -> i32;
    fn jade_host_emoji_tile(
        ptr: *const u8,
        len: usize,
        size: f32,
        scale: f32,
        x: f32,
        y: f32,
        w: usize,
        h: usize,
        output: *mut u8,
    ) -> i32;
}

#[derive(Default)]
struct Axis(Vec<(Range<usize>, Range<usize>)>);
impl Axis {
    fn add(&mut self, source: Range<usize>, shaped_len: usize) -> usize {
        let start = self
            .0
            .last()
            .map_or(source.start, |(a, b)| b.end + (source.start - a.end));
        self.0.push((source, start..start + shaped_len));
        start
    }

    fn map(&self, index: usize, after: bool, reverse: bool) -> usize {
        // End boundaries of nonempty spans are consumed; an insertion at the
        // same coordinate only belongs to the trailing side of a boundary.
        let previous = self.0.partition_point(|(source, shaped)| {
            let range = if reverse { shaped } else { source };
            range.end < index || (range.end == index && (after || !range.is_empty()))
        });
        if let Some((source, shaped)) = self.0.get(previous) {
            let (from, to) = if reverse {
                (shaped, source)
            } else {
                (source, shaped)
            };
            if from.contains(&index) || (from.is_empty() && index == from.start) {
                return if index == from.start || !after {
                    to.start
                } else {
                    to.end
                };
            }
        }
        self.0
            .get(previous.wrapping_sub(1))
            .map_or(index, |(a, b)| {
                let (from, to) = if reverse { (b, a) } else { (a, b) };
                to.end + (index - from.end)
            })
    }
}

#[derive(Default)]
pub(super) struct Offsets {
    units: Axis,
    bytes: Axis,
    glyphs: Vec<Glyph>,
}

struct Glyph {
    shaped: usize,
    text: Box<str>,
    size: f32,
    // Physical bearings are aligned to actual device pixels when painting.
    left: f32,
    right: f32,
    ascent: f32,
    descent: f32,
}

impl Offsets {
    pub(super) fn reserve(
        &mut self,
        builder: &mut ParagraphBuilder,
        style: &TextStyle,
        source: (usize, usize),
        leading: bool,
    ) {
        self.units.add(source.0..source.0, 2);
        self.bytes.add(source.1..source.1, 6);
        let pad = PlaceholderStyle {
            width: 3.,
            ..Default::default()
        };
        builder.push_style(style);
        if leading {
            builder.add_placeholder(&pad).add_text("\u{2060}");
        } else {
            builder.add_text("\u{2060}").add_placeholder(&pad);
        }
        builder.pop();
    }

    pub(super) fn replace_glyph(
        &mut self,
        builder: &mut ParagraphBuilder,
        style: &TextStyle,
        source: (usize, usize),
        text: &str,
    ) -> bool {
        let size = style.font_size();
        if !(1.0..=80.).contains(&size) || text.len() > 128 {
            return false;
        }
        let mut measured = [0.; 5];
        if unsafe {
            jade_host_emoji_metrics(text.as_ptr(), text.len(), size, measured.as_mut_ptr())
        } == 0
        {
            return false;
        }
        let [advance, left, right, ascent, descent] = measured;
        if !measured.iter().all(|m| m.is_finite() && m.abs() <= 512.)
            || advance <= 0.
            || left + right <= 0.
            || ascent <= 0.
            || descent < 0.
        {
            return false;
        }
        let units = text.encode_utf16().count();
        let shaped = self.units.add(source.0..source.0 + units, 1);
        self.bytes.add(source.1..source.1 + text.len(), 3);
        self.glyphs.push(Glyph {
            shaped,
            text: text.into(),
            size,
            left,
            right,
            ascent,
            descent,
        });
        builder.push_style(style);
        builder.add_placeholder(&PlaceholderStyle {
            width: advance,
            height: ascent + descent,
            alignment: PlaceholderAlignment::Baseline,
            baseline: TextBaseline::Alphabetic,
            baseline_offset: ascent,
        });
        builder.pop();
        true
    }

    pub(super) fn has_glyphs(&self) -> bool {
        !self.glyphs.is_empty()
    }
    pub(super) fn into_map(self) -> Option<Box<Self>> {
        (!self.units.0.is_empty()).then(|| Box::new(self))
    }
    pub(super) fn to_shaped(&self, index: usize, after: bool) -> usize {
        self.units.map(index, after, false)
    }
    pub(super) fn to_source(&self, index: usize) -> usize {
        self.units.map(index, false, true)
    }
    pub(super) fn byte_range(&self, index: Range<usize>) -> Range<usize> {
        self.bytes.map(index.start, false, true)..self.bytes.map(index.end, true, true)
    }
    pub(super) fn paint(&self, paragraph: &Paragraph, canvas: &Canvas, x: f32, y: f32) {
        if self.glyphs.is_empty() {
            return;
        }
        let transform = canvas.local_to_device_as_3x3();
        let scale = transform.scale_x();
        for glyph in &self.glyphs {
            let Some(slot) = paragraph
                .get_rects_for_range(
                    glyph.shaped..glyph.shaped + 1,
                    RectHeightStyle::Tight,
                    RectWidthStyle::Tight,
                )
                .first()
                .map(|b| b.rect)
            else {
                continue;
            };
            let origin = x + slot.left;
            let baseline = y + slot.top + glyph.ascent;
            let left = ((origin - glyph.left) * scale).floor() - 1.;
            let right = ((origin + glyph.right) * scale).ceil() + 1.;
            let top = ((baseline - glyph.ascent) * scale).floor() - 1.;
            let bottom = ((baseline + glyph.descent) * scale).ceil() + 1.;
            let (w, h) = ((right - left) as usize, (bottom - top) as usize);
            if w == 0 || h == 0 || w.saturating_mul(h) > 1024 * 1024 {
                continue;
            }
            let dest = Rect::from_ltrb(left / scale, top / scale, right / scale, bottom / scale);
            if canvas.quick_reject(&dest) {
                continue;
            }
            let mut tile = vec![0; 4 * w * h];
            let ok = unsafe {
                jade_host_emoji_tile(
                    glyph.text.as_ptr(),
                    glyph.text.len(),
                    glyph.size,
                    scale,
                    origin * scale - left,
                    baseline * scale - top,
                    w,
                    h,
                    tile.as_mut_ptr(),
                )
            };
            if ok == 0 {
                continue;
            }
            let info = ImageInfo::new(
                (w as i32, h as i32),
                ColorType::RGBA8888,
                AlphaType::Unpremul,
                None,
            );
            if let Some(image) = images::raster_from_data(&info, Data::new_copy(&tile), 4 * w) {
                canvas.draw_image_rect(image, None, dest, &Paint::default());
            }
        }
    }
}
