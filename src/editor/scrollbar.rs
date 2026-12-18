//! Optional editor-overlay scrollbar. A host supplies its actual viewport and
//! scroll range, and keeps owning scrolling and the platform input events.

use crate::skia::{Canvas, Color, Contains, Paint, Point, Rect};

const EDGE_INSET: f32 = 7.;
const VERTICAL_INSET: f32 = 5.;
const MIN_VIEWPORT_HEIGHT: f32 = 48.;
const MIN_THUMB_HEIGHT: f32 = 24.;
const DEFAULT_THUMB_WIDTH: f32 = 6.;
const MIN_HIT_WIDTH: f32 = 10.;
const MAX_WIDTH: f32 = 40.;
const DEFAULT_RADIUS: f32 = 3.;

/// Appearance of an editor pane's vertical overlay scrollbar, in logical pixels.
/// This does not take document width or change the pane's scroll range. It is
/// independent of the editor toolbar and does not style a host's system scrollbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorScrollbarStyle {
    /// False disables drawing and pointer interception, not scrolling.
    pub visible: bool,
    /// The visual width, clamped to 1–40 and the available pane width.
    pub thumb_width: f32,
    /// The pointer hit band's width, at least 10 or the visual width, and
    /// at most 40 (or the available width of an unusually narrow pane).
    pub hit_width: f32,
    /// Radius of the painted thumb and track; clamped to half the visual width.
    pub radius: f32,
    pub thumb_color: Color,
    /// None leaves the region behind the thumb transparent. A track is painted
    /// at the visual width, not the wider hit width.
    pub track_color: Option<Color>,
}

impl Default for EditorScrollbarStyle {
    fn default() -> Self {
        Self {
            visible: true,
            thumb_width: DEFAULT_THUMB_WIDTH,
            hit_width: MIN_HIT_WIDTH,
            radius: DEFAULT_RADIUS,
            thumb_color: Color::from_rgb(121, 143, 165),
            track_color: None,
        }
    }
}

impl EditorScrollbarStyle {
    pub fn hidden() -> Self {
        Self {
            visible: false,
            ..Self::default()
        }
    }

    /// Prepare one overlay for both painting and hit testing. Pass the host's
    /// clamped scroll range, not a document-length estimate. Non-finite style
    /// numbers fall back to defaults. Empty/tiny panes and a zero range have
    /// no overlay. Coordinates are in the same space as `area`.
    pub fn measure(self, area: Rect, scroll_y: f32, max_scroll: f32) -> Option<EditorScrollbar> {
        let width = area.width() - EDGE_INSET;
        let height = area.height();
        if !self.visible
            || !max_scroll.is_finite()
            || max_scroll <= 0.
            || !area.left.is_finite()
            || !area.top.is_finite()
            || !width.is_finite()
            || !height.is_finite()
            || width < 1.
            || height < MIN_VIEWPORT_HEIGHT
        {
            return None;
        }
        let number = |value: f32, default| if value.is_finite() { value } else { default };
        let limit = width.min(MAX_WIDTH);
        let thumb_width = number(self.thumb_width, DEFAULT_THUMB_WIDTH).clamp(1., limit);
        let hit_width = number(self.hit_width, MIN_HIT_WIDTH)
            .max(thumb_width)
            .clamp(MIN_HIT_WIDTH.min(limit), limit);
        // Keep the built-in edge clearance so the split divider's resize band
        // remains usable. The painted thumb is centred on the wider hit band.
        let hit = Rect::from_ltrb(
            area.right - EDGE_INSET - hit_width,
            area.top + VERTICAL_INSET,
            area.right - EDGE_INSET,
            area.bottom - VERTICAL_INSET,
        );
        let thumb_height = (hit.height() * height / (max_scroll + height))
            .clamp(MIN_THUMB_HEIGHT, hit.height() - 2.);
        let thumb = Rect::from_xywh(
            hit.left + (hit_width - thumb_width) * 0.5,
            hit.top
                + (hit.height() - thumb_height) * number(scroll_y, 0.).clamp(0., max_scroll)
                    / max_scroll,
            thumb_width,
            thumb_height,
        );
        Some(EditorScrollbar {
            hit,
            thumb,
            max_scroll,
            radius: number(self.radius, DEFAULT_RADIUS).clamp(0., thumb_width * 0.5),
            thumb_color: self.thumb_color,
            track_color: self.track_color,
        })
    }
}

/// One measured vertical editor overlay. Re-measure when the pane or range
/// changes; a host can retain a copy for the duration of a mouse drag.
#[derive(Clone, Copy, Debug)]
pub struct EditorScrollbar {
    hit: Rect,
    thumb: Rect,
    max_scroll: f32,
    radius: f32,
    thumb_color: Color,
    track_color: Option<Color>,
}

impl EditorScrollbar {
    pub fn hit_bounds(self) -> Rect {
        self.hit
    }

    pub fn thumb_bounds(self) -> Rect {
        self.thumb
    }

    pub fn hit(self, [x, y]: [f32; 2]) -> bool {
        self.hit.contains(Point::new(x, y))
    }

    /// A click in the wider hit band alongside the thumb also grabs it.
    pub fn on_thumb(self, point: [f32; 2]) -> bool {
        self.hit(point) && (self.thumb.top..self.thumb.bottom).contains(&point[1])
    }

    /// Return the scroll offset for a proposed thumb top; never scrolls directly.
    pub fn scroll_at(self, thumb_top: f32) -> f32 {
        let y = if thumb_top.is_nan() {
            self.thumb.top
        } else {
            thumb_top
        };
        self.max_scroll
            * ((y - self.hit.top) / (self.hit.height() - self.thumb.height())).clamp(0., 1.)
    }

    /// Paint the optional track then the thumb in the original viewport space.
    pub fn paint(self, canvas: &Canvas) {
        let draw = |bounds, color| {
            let mut paint = Paint::default();
            paint.set_color(color);
            paint.set_anti_alias(true);
            canvas.draw_round_rect(bounds, self.radius, self.radius, &paint);
        };
        if let Some(color) = self.track_color {
            draw(
                Rect::from_ltrb(
                    self.thumb.left,
                    self.hit.top,
                    self.thumb.right,
                    self.hit.bottom,
                ),
                color,
            );
        }
        draw(self.thumb, self.thumb_color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skia::surfaces;

    #[test]
    fn default_matches_old_editor_geometry_color_and_scroll_endpoints() {
        let area = Rect::from_ltrb(25., 40., 246., 221.);
        let max = 535.;
        let style = EditorScrollbarStyle::default();
        let track = Rect::from_ltrb(
            area.right - 17.,
            area.top + 5.,
            area.right - 7.,
            area.bottom - 5.,
        );
        for y in [0., 327., max] {
            let bar = style.measure(area, y, max).unwrap();
            let height = (track.height() * area.height() / (max + area.height()))
                .clamp(24., track.height() - 2.);
            let top = track.top + (track.height() - height) * y / max;
            assert_eq!(bar.hit_bounds(), track);
            assert_eq!(
                bar.thumb_bounds(),
                Rect::from_xywh(track.left + 2., top, 6., height)
            );
            assert_eq!(bar.radius, 3.);
            assert_eq!(bar.thumb_color, Color::from_rgb(121, 143, 165));
            assert_eq!(bar.track_color, None);
            assert!((bar.scroll_at(bar.thumb.top) - y).abs() < 0.01);
            assert_eq!(bar.scroll_at(track.top - 500.), 0.);
            assert_eq!(bar.scroll_at(track.bottom + 500.), max);
        }
    }

    #[test]
    fn paint_colors_and_width_are_independent_of_the_hit_band() {
        let style = EditorScrollbarStyle {
            thumb_width: 4.,
            hit_width: 20.,
            radius: 0.,
            thumb_color: Color::BLUE,
            track_color: Some(Color::RED),
            ..EditorScrollbarStyle::default()
        };
        let bar = style
            .measure(Rect::from_wh(100., 190.), 300., 530.)
            .unwrap();
        let thumb = bar.thumb_bounds();
        let hit = bar.hit_bounds();
        assert_eq!((thumb.width(), hit.width()), (4., 20.));
        assert!(bar.on_thumb([hit.left + 1., thumb.center_y()]));
        assert!(!bar.on_thumb([hit.left - 1., thumb.center_y()]));
        assert!(!bar.on_thumb([thumb.center_x(), hit.top + 3.]));

        let mut surf = surfaces::raster_n32_premul((100, 190)).unwrap();
        surf.canvas().clear(Color::WHITE);
        bar.paint(surf.canvas());
        let pixels = surf.peek_pixels().unwrap();
        let x = thumb.center_x() as i32;
        assert_eq!(pixels.get_color((x, thumb.center_y() as i32)), Color::BLUE);
        assert_eq!(pixels.get_color((x, hit.top as i32 + 4)), Color::RED);
        assert_eq!(
            pixels.get_color((hit.left as i32 + 1, thumb.center_y() as i32)),
            Color::WHITE
        );
    }

    #[test]
    fn hidden_and_non_scrollable_panes_have_no_overlay_and_dimensions_are_bounded() {
        let area = Rect::from_wh(300., 190.);
        let style = EditorScrollbarStyle::default();
        assert!(
            EditorScrollbarStyle::hidden()
                .measure(area, 0., 100.)
                .is_none()
        );
        assert!(style.measure(area, 0., 0.).is_none());
        assert!(style.measure(area, 0., f32::INFINITY).is_none());
        assert!(style.measure(Rect::from_wh(6., 190.), 0., 10.).is_none());
        assert!(style.measure(Rect::from_wh(300., 30.), 0., 10.).is_none());

        let oversize = EditorScrollbarStyle {
            thumb_width: 5_000.,
            hit_width: -15.,
            radius: 5_000.,
            ..style
        };
        let bar = oversize.measure(area, 0., 100.).unwrap();
        assert_eq!(
            (bar.thumb.width(), bar.hit.width(), bar.radius),
            (40., 40., 20.)
        );
        let narrow = oversize
            .measure(Rect::from_wh(11., 190.), 0., 100.)
            .unwrap();
        assert_eq!(
            (narrow.thumb.width(), narrow.hit.width(), narrow.radius),
            (4., 4., 2.)
        );
        assert_eq!(narrow.hit.left, 0.);

        let fallback = EditorScrollbarStyle {
            thumb_width: f32::NAN,
            hit_width: f32::NAN,
            radius: f32::NAN,
            ..style
        }
        .measure(area, f32::NAN, 100.)
        .unwrap();
        assert_eq!(
            (
                fallback.thumb.width(),
                fallback.hit.width(),
                fallback.radius
            ),
            (6., 10., 3.)
        );
        assert_eq!(fallback.scroll_at(f32::NAN), 0.);
    }
}
