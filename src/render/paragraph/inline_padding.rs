//! Reserve pixels in Skia without putting spacing into the document's text.
use skia_safe::textlayout::{ParagraphBuilder, PlaceholderStyle, TextStyle};
use std::ops::Range;

pub(super) const PAD_X: f32 = 3.0;
// An object-replacement character from Skia and a zero-width word joiner.
// Keep each edge glued to its own code run, without disabling internal wraps.
const PAD_UTF16: usize = 2;
const PAD_BYTES: usize = 6;
const JOINER: &str = "\u{2060}";

#[derive(Default)]
pub(super) struct Offsets(Vec<Insertion>);

struct Insertion {
    source_utf16: usize,
    shaped_utf16: usize,
    shaped_byte: usize,
}

impl Offsets {
    pub(super) fn reserve(
        &mut self,
        builder: &mut ParagraphBuilder,
        style: &TextStyle,
        source: (usize, usize),
        leading: bool,
    ) {
        let (source_utf16, source_byte) = source;
        self.0.push(Insertion {
            source_utf16,
            shaped_utf16: source_utf16 + self.added_utf16(),
            shaped_byte: source_byte + self.0.len() * PAD_BYTES,
        });
        let placeholder = PlaceholderStyle {
            width: PAD_X,
            ..Default::default()
        };
        builder.push_style(style);
        if leading {
            builder.add_placeholder(&placeholder).add_text(JOINER);
        } else {
            builder.add_text(JOINER).add_placeholder(&placeholder);
        }
        builder.pop();
    }

    pub(super) fn added_utf16(&self) -> usize {
        self.0.len() * PAD_UTF16
    }

    pub(super) fn into_map(self) -> Option<Box<Self>> {
        (!self.0.is_empty()).then(|| Box::new(self))
    }

    pub(super) fn to_shaped(&self, source: usize, after_edge: bool) -> usize {
        source.saturating_add(
            PAD_UTF16
                * self.0.partition_point(|pad| {
                    pad.source_utf16 < source || (after_edge && pad.source_utf16 == source)
                }),
        )
    }

    pub(super) fn to_source(&self, shaped: usize) -> usize {
        map_back(&self.0, shaped, PAD_UTF16, |p| p.shaped_utf16)
    }

    pub(super) fn byte_range(&self, shaped: Range<usize>) -> Range<usize> {
        let source = |at| map_back(&self.0, at, PAD_BYTES, |p| p.shaped_byte);
        source(shaped.start)..source(shaped.end)
    }
}

fn map_back(
    pads: &[Insertion],
    index: usize,
    size: usize,
    start: impl Fn(&Insertion) -> usize,
) -> usize {
    let completed = pads.partition_point(|pad| start(pad) + size <= index);
    let mut source = index - completed * size;
    if let Some(pad) = pads.get(completed) {
        source -= index.saturating_sub(start(pad));
    }
    source
}
