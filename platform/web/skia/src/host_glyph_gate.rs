use jade_markdown::skia::{
    textlayout::{
        FontCollection, ParagraphBuilder, ParagraphStyle, PlaceholderAlignment, PlaceholderStyle,
        TextBaseline, TextDirection, TextStyle, TypefaceFontProvider,
    },
    FontMgr,
};
use std::ops::Range;

// Monotonic, disjoint rewrite points; empty spans represent synthetic code pads.
struct Axis(Vec<(Range<usize>, Range<usize>)>);
impl Axis {
    fn add(&mut self, original: Range<usize>, shaped_len: usize) {
        let start = self
            .0
            .last()
            .map_or(original.start, |(a, b)| b.end + (original.start - a.end));
        self.0.push((original, start..start + shaped_len));
    }
    fn map(&self, at: usize, after: bool, reverse: bool) -> usize {
        let (mut end, mut other_end) = (0, 0);
        for (a, b) in &self.0 {
            let (from, to) = if reverse { (b, a) } else { (a, b) };
            if at < from.start {
                break;
            }
            if from.is_empty() && at == from.start && !after {
                return to.start;
            }
            if at < from.end {
                return if at == from.start || !after {
                    to.start
                } else {
                    to.end
                };
            }
            (end, other_end) = (from.end, to.end);
        }
        other_end + (at - end)
    }
}

pub fn run(bytes: &[u8]) {
    // 🧑‍💻 in bytes and UTF-16 respectively, surrounded by inline-code padding.
    for (len, slot, pad) in [(11, 3, 6), (5, 1, 2)] {
        let mut m = Axis(Vec::new());
        m.add(4..4, pad);
        m.add(4..4 + len, slot);
        m.add(4 + len..4 + len, pad);
        let left = 4 + pad;
        let right = left + slot;
        assert_eq!(m.map(4, false, false), 4);
        assert_eq!(m.map(4, true, false), left);
        assert_eq!(m.map(4 + len, false, false), right);
        assert_eq!(m.map(4 + len, true, false), right + pad);
        assert_eq!(m.map(left, false, true), 4);
        assert_eq!(m.map(right, true, true), 4 + len);
        for i in 5..4 + len {
            assert_eq!(m.map(i, false, false), left);
            assert_eq!(m.map(i, true, false), right);
        }
        for i in left + 1..right {
            assert_eq!(m.map(i, false, true), 4);
            assert_eq!(m.map(i, true, true), 4 + len);
        }
        assert_eq!(m.map(right + pad + 1, false, true), 5 + len);
    }
    let mut provider = TypefaceFontProvider::new();
    provider.register_typeface(
        FontMgr::new()
            .new_from_data(jade_markdown::skia::Data::new_copy(bytes), Some(0))
            .expect("font"),
        Some("gate"),
    );
    for direction in [TextDirection::LTR, TextDirection::RTL] {
        let mut fonts = FontCollection::new();
        fonts.set_asset_font_manager(Some(provider.clone().into()));
        let mut style = TextStyle::new();
        style.set_font_families(&["gate"]).set_font_size(18.);
        let mut config = ParagraphStyle::new();
        config.set_text_style(&style).set_text_direction(direction);
        let mut builder = ParagraphBuilder::new(&config, fonts);
        builder.add_text("A (אב ");
        let cases = [(7., 11., 9.), (19., 25., 20.)];
        for (width, height, offset) in cases {
            builder.add_placeholder(&PlaceholderStyle {
                width,
                height,
                baseline_offset: offset,
                alignment: PlaceholderAlignment::Baseline,
                baseline: TextBaseline::Alphabetic,
            });
        }
        builder.add_text(" גד) B");
        let mut paragraph = builder.build();
        for layout_width in [400., 85.] {
            paragraph.layout(layout_width);
            let boxes = paragraph.get_rects_for_placeholders();
            assert_eq!(boxes.len(), 2);
            let metrics = paragraph.get_line_metrics();
            for (width, height, ascent) in cases {
                let rect = boxes
                    .iter()
                    .find(|b| (b.rect.width() - width).abs() < 0.1)
                    .expect("slot width")
                    .rect;
                assert!((rect.height() - height).abs() < 0.1);
                assert!(metrics
                    .iter()
                    .any(|line| ((rect.top + ascent) as f64 - line.baseline).abs() < 0.6));
            }
        }
    }
}
