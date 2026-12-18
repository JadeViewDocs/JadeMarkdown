//! Translate corresponding scroll positions through measured source/geometry pairs.
//!
//! Both panes share UTF-8 document offsets, not a scroll percentage. The host
//! supplies anchors from its current layout revision; a span never extrapolates
//! through an unmeasured prefix or guesses the height of the remaining document.

/// A known source byte at a measured pane-local document Y (before scrolling).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollAnchor {
    pub source: usize,
    pub y: f32,
}

/// A local, monotone pair of source/geometry anchors, such as the bounds of a
/// large image or two measured lines. Construct on demand without indexing the
/// whole document again on each input event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollSpan {
    start: ScrollAnchor,
    end: ScrollAnchor,
}

impl ScrollSpan {
    pub fn new(start: ScrollAnchor, end: ScrollAnchor) -> Option<Self> {
        (start.source <= end.source && start.y.is_finite() && end.y.is_finite() && start.y <= end.y)
            .then_some(Self { start, end })
    }

    /// Estimate the corresponding source byte only inside the measured span.
    /// A geometric sample can fall between UTF-8 bytes; use
    /// `source_at_y_with_text` before treating it as a text position.
    pub fn source_at_y(self, y: f32) -> Option<usize> {
        if !(self.start.y..=self.end.y).contains(&y) {
            return None;
        }
        if y == self.start.y {
            return Some(self.start.source);
        }
        if y == self.end.y {
            return Some(self.end.source);
        }
        let progress = (f64::from(y) - f64::from(self.start.y))
            / (f64::from(self.end.y) - f64::from(self.start.y));
        let bytes = self.end.source - self.start.source;
        Some(self.start.source + ((progress * bytes as f64).floor() as usize).min(bytes))
    }

    /// Snap a geometric byte toward the leading UTF-8 boundary, including CRLF.
    /// The text must be the same revision the geometry was measured against.
    pub fn source_at_y_with_text(self, y: f32, source: &str) -> Option<usize> {
        let mut at = self.source_at_y(y)?;
        if !source.is_char_boundary(self.start.source) || !source.is_char_boundary(self.end.source)
        {
            return None;
        }
        while !source.is_char_boundary(at) {
            at -= 1;
        }
        if at > self.start.source && source.as_bytes().get(at - 1..=at) == Some(b"\r\n") {
            at -= 1;
        }
        Some(at)
    }

    /// Return the corresponding Y only within this span. For duplicate source
    /// offsets (empty source line or expanded element) use the leading edge.
    pub fn y_at_source(self, source: usize) -> Option<f32> {
        if !(self.start.source..=self.end.source).contains(&source) {
            return None;
        }
        if source == self.start.source {
            return Some(self.start.y);
        }
        if source == self.end.source {
            return Some(self.end.y);
        }
        let progress =
            (source - self.start.source) as f64 / (self.end.source - self.start.source) as f64;
        let top = f64::from(self.start.y);
        Some((top + progress * (f64::from(self.end.y) - top)) as f32)
    }
}

/// Keep the panes pinned at the actual top or bottom. A measured prefix's
/// clamped scroll value is not the bottom; provide `None` for its maximum.
/// A non-scrolling short pane maps zero to the top, not to the other pane's end.
pub fn synchronized_edge(
    from_y: f32,
    from_complete_max: Option<f32>,
    to_complete_max: Option<f32>,
) -> Option<f32> {
    if !from_y.is_finite() {
        return None;
    }
    if from_y <= 0. {
        return Some(0.);
    }
    let from_max = from_complete_max.filter(|max| max.is_finite() && *max > 0.)?;
    let to_max = to_complete_max.filter(|max| max.is_finite() && *max >= 0.)?;
    (from_y >= from_max).then_some(to_max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(a: usize, y: f32, b: usize, bottom: f32) -> ScrollSpan {
        ScrollSpan::new(
            ScrollAnchor { source: a, y },
            ScrollAnchor {
                source: b,
                y: bottom,
            },
        )
        .unwrap()
    }

    #[test]
    fn a_large_image_tracks_local_source_not_global_scroll_percent() {
        let image_source = span(100, 180., 140, 200.);
        let image_preview = span(100, 370., 140, 1170.);
        let byte = image_source.source_at_y(190.).unwrap();
        assert_eq!(byte, 120);
        assert_eq!(image_preview.y_at_source(byte), Some(770.));
        assert_eq!(
            image_preview
                .source_at_y(770.)
                .and_then(|b| image_source.y_at_source(b)),
            Some(190.)
        );
    }

    #[test]
    fn active_wrapped_line_should_use_its_own_anchors() {
        let source_line = span(30, 42., 45, 60.);
        let preview_line = span(30, 155., 45, 190.);
        assert_eq!(source_line.source_at_y(42.), Some(30));
        assert_eq!(preview_line.y_at_source(30), Some(155.));
        assert_eq!(preview_line.source_at_y(190.), Some(45));
    }

    #[test]
    fn table_row_and_collapsed_preview_gap_have_stable_affinity() {
        let row = span(54, 290., 68, 335.);
        assert_eq!(row.y_at_source(61), Some(312.5));
        assert_eq!(row.source_at_y(312.5), Some(61));
        let collapsed_gap = span(68, 335., 72, 335.);
        assert_eq!(collapsed_gap.y_at_source(70), Some(335.));
        assert_eq!(collapsed_gap.source_at_y(335.), Some(68));
        let empty_line = span(72, 80., 72, 98.);
        assert_eq!(empty_line.source_at_y(90.), Some(72));
        assert_eq!(empty_line.y_at_source(72), Some(80.));
    }

    #[test]
    fn does_not_guess_unmeasured_geometry() {
        let measured = span(100, 40., 180, 75.);
        assert_eq!(measured.y_at_source(181), None);
        assert_eq!(measured.source_at_y(75.5), None);
        assert_eq!(measured.source_at_y(f32::NAN), None);
        assert_eq!(synchronized_edge(75., None, Some(400.)), None);
        assert_eq!(synchronized_edge(75., Some(75.), None), None);
    }

    #[test]
    fn handles_true_viewport_edges_not_short_pane_bottom() {
        assert_eq!(synchronized_edge(0., None, None), Some(0.));
        assert_eq!(synchronized_edge(0., Some(0.), Some(300.)), Some(0.));
        assert_eq!(synchronized_edge(9., Some(10.), Some(300.)), None);
        assert_eq!(synchronized_edge(10., Some(10.), Some(300.)), Some(300.));
    }

    #[test]
    fn does_not_create_a_position_inside_an_emoji_or_crlf() {
        let text = "a🍎\r\nz";
        let measured = span(0, 0., text.len(), text.len() as f32);
        assert_eq!(measured.source_at_y(3.), Some(3));
        assert_eq!(measured.source_at_y_with_text(3., text), Some(1));
        assert_eq!(measured.source_at_y_with_text(6., text), Some(5));
        assert_eq!(measured.source_at_y_with_text(7., text), Some(7));
    }

    #[test]
    fn rejects_reversed_or_invalid_spans() {
        let a = ScrollAnchor { source: 10, y: 0. };
        assert!(ScrollSpan::new(a, ScrollAnchor { source: 9, y: 10. }).is_none());
        assert!(ScrollSpan::new(
            a,
            ScrollAnchor {
                source: 20,
                y: -0.1
            }
        )
        .is_none());
        assert!(ScrollSpan::new(
            a,
            ScrollAnchor {
                source: 20,
                y: f32::INFINITY
            }
        )
        .is_none());
    }
}
