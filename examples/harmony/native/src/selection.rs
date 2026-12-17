use crate::{page::View, worker::Metrics};
use jade_markdown::TextPosition;

/// Positions in the presented surface's local physical pixels; nothing
/// about glyph storage or the document crosses to ArkUI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Chrome {
    width: u32,
    height: u32,
    density: f32,
    range: (TextPosition, TextPosition),
    start: Option<[i32; 2]>,
    end: Option<[i32; 2]>,
}

impl Chrome {
    pub(super) fn for_view(
        view: &View<'_>,
        range: (TextPosition, TextPosition),
        scroll_x: f32,
        metrics: Metrics,
        handles: bool,
    ) -> Option<Self> {
        let (a, b) = range;
        if a == b {
            return None;
        }
        let endpoint = |position: TextPosition, end: bool| {
            let [x, y] = view
                .layout
                .selection_caret(position.relative_to_block(view.first)?, end)?;
            let x = (x - scroll_x) * metrics.zoom() + metrics.left_px();
            let y = (y - view.scroll) * metrics.zoom();
            (x.is_finite()
                && y.is_finite()
                && x >= 0.0
                && x <= metrics.width as f32
                && y >= 0.0
                && y < metrics.height as f32)
                .then_some([x.round() as i32, y.round() as i32])
        };
        // Desktop observes the same logical range without mobile grip geometry.
        let start = handles.then(|| endpoint(a.min(b), false)).flatten();
        let end = handles.then(|| endpoint(a.max(b), true)).flatten();
        Some(Self {
            width: metrics.width,
            height: metrics.height,
            density: metrics.density,
            range: (a.min(b), a.max(b)),
            start,
            end,
        })
    }

    pub(super) fn wire(self) -> String {
        let [ax, ay] = self.start.unwrap_or([-1, -1]);
        let [bx, by] = self.end.unwrap_or([-1, -1]);
        let (a, b) = self.range;
        format!(
            "{},{},{},{ax},{ay},{bx},{by},{},{},{},{},{},{}",
            self.width,
            self.height,
            self.density,
            a.block(),
            a.region(),
            a.utf16_offset(),
            b.block(),
            b.region(),
            b.utf16_offset()
        )
    }
}
