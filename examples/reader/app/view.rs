//! Present a cached page with a native-sized viewport, not a full-document bitmap.
use super::{presenter::Drawn, Reader};
use jade_markdown::{Layout, Renderer, Theme};
use skia_safe::{Canvas, Color, Color4f, Font, Paint, Rect};

pub(super) const BAR: f32 = 38.0;
const TRACK: f32 = 7.0;

#[derive(Clone, Copy)]
pub(super) struct Presented {
    pub(super) preview: bool,
    pub(super) hot: bool,
    pub(super) first: usize,
    pub(super) offset: [f32; 2],
    pub(super) extent: [f32; 2],
    pub(super) factor: f32,
    hit_bottom: Option<f32>,
    pub(super) sidebar_left: Option<f32>,
    pub(super) scroll: ScrollView,
}

#[derive(Clone, Copy)]
pub(super) struct ScrollView {
    pub(super) tracks: (Rect, Rect),
    pub(super) bounds: [f32; 2],
    pub(super) offsets: [f32; 2],
    pub(super) extent: [f32; 2],
}

impl Presented {
    pub(super) fn document_point(&self, point: winit::dpi::PhysicalPosition<f64>) -> Option<[f32; 2]> {
        let x = point.x as f32 / self.factor;
        let y = (point.y as f32 - BAR) / self.factor;
        let absolute_y = y + self.offset[1];
        (x >= 0.0 && y >= 0.0 && x < self.extent[0] && y < self.extent[1]
            && self.hit_bottom.is_none_or(|bottom| absolute_y < bottom))
            .then_some([x + self.offset[0], absolute_y])
    }
}

impl Reader {
    pub(super) fn viewport(&self) -> [f32; 2] {
        let native = self.native.as_ref().expect("window");
        let size = native.window.inner_size();
        [
            (size.width as f32 - self.sidebar_width(size.width as f32) - TRACK).max(1.0)
                / self.factor(),
            (size.height as f32 - BAR - TRACK).max(1.0) / self.factor(),
        ]
    }

    pub(super) fn factor(&self) -> f32 {
        self.zoom
            * self
                .native
                .as_ref()
                .map_or(1.0, |n| n.window.scale_factor() as f32)
    }

    pub(super) fn scroll_bounds(&self) -> [f32; 2] {
        self.scroll_bounds_at(self.viewport())
    }

    pub(super) fn scroll_bounds_at(&self, view: [f32; 2]) -> [f32; 2] {
        self.index_layout().map_or([0.0; 2], |l| {
            [
                (l.content_width() - view[0]).max(0.0),
                (l.size()[1] - view[1]).max(0.0),
            ]
        })
    }

    pub(super) fn presented_layout(&self) -> Option<(&Layout, Presented)> {
        let view = self.presented?;
        let layout = if view.hot {
            &self.jump.hot.as_ref()?.layout
        } else if view.preview {
            self.resize_view.as_ref()?.layout()
        } else {
            self.index_layout()?
        };
        Some((layout, view))
    }

    pub(super) fn presented_point(&self) -> Option<(&Layout, Presented, [f32; 2])> {
        let (layout, view) = self.presented_layout()?;
        let at = view.document_point(self.pointer)?;
        Some((layout, view, at))
    }

    pub(super) fn on_toolbar(&self) -> bool {
        (self.pointer.y as f32) < BAR
    }

    pub(super) fn presented_scroll(&self) -> Option<ScrollView> {
        self.presented.map(|view| view.scroll)
    }

    pub(super) fn draw(
        &mut self,
        renderer: &Renderer,
        full: bool,
    ) -> Result<Drawn, Box<dyn std::error::Error>> {
        let native = self.native.as_mut().unwrap();
        let s = native.window.inner_size();
        let Some(w) = std::num::NonZeroU32::new(s.width) else { return Ok(Drawn::Idle) };
        let Some(h) = std::num::NonZeroU32::new(s.height) else { return Ok(Drawn::Idle) };
        let size = s;
        let next_size = (s.width, s.height);
        match native.buffer.prepare(next_size) {
            Ok(false) => return Ok(Drawn::Deferred),
            Ok(true) => {}
            Err(error) => native.use_cpu(error)?,
        }
        let factor = self.factor();
        let width = size.width as f32;
        let sidebar = self.sidebar_width(width);
        let page_width = width - sidebar;
        let view = [
            (page_width - TRACK).max(1.0) / factor,
            (size.height as f32 - BAR - TRACK).max(1.0) / factor,
        ];
        let width_changed = self.index_width().is_some_and(|w| w != view[0]);
        self.prepare_view(renderer, view, full);
        let fresh_layout = std::mem::take(&mut self.fresh_layout);
        // The provisional jump has a real local view, not a complete scroll range.
        let hot = self.jump.hot.is_some();
        let bounds = if let Some(viewport) = &self.jump.hot {
            [(viewport.layout.content_width() - view[0]).max(0.0), 0.0]
        } else {
            self.scroll_bounds_at(view)
        };
        let previewing = self.resize_view.is_some();
        self.drain_events();
        let (layout, paint_y, first) = if let Some(p) = &self.jump.hot {
            (&p.layout, p.y, p.first)
        } else if let Some(p) = &self.resize_view {
            (p.layout(), p.y, p.first)
        } else if let Some(layout) = self.layout.as_ref().or_else(|| self.reflow.as_ref().and_then(|r| r.job.measured())) {
            (layout, self.scroll[1], 0)
        } else {
            return Ok(Drawn::Idle);
        };
        let show_link_tip = self.pressed.is_none() && !self.on_toolbar() && (self.pointer.x as f32) < page_width - TRACK;
        let (vertical_track, horizontal_track) = scroll_tracks(page_width, size.height as f32);
        let displayed = Presented {
            preview: previewing,
            hot,
            first,
            offset: [self.scroll[0], paint_y],
            extent: view,
            factor,
            // Do not hit new rows added to a progressive layout since this frame.
            hit_bottom: (previewing || !self.layout_final).then(|| layout.content_bottom()),
            sidebar_left: (sidebar > 0.0).then_some(page_width),
            scroll: ScrollView { tracks: (vertical_track, horizontal_track), bounds, offsets: self.scroll, extent: view },
        };
        let native = self.native.as_mut().unwrap();
        let changed = native.size != next_size;
        let resizing = native.size != (0, 0) && changed;
        let backend = native.buffer.label();
        let fallback = native.buffer.warning().map(str::to_owned);
        let selected = self.selection.is_some_and(|(a, b)| a != b);
        let result = native.buffer.paint((w, h), changed, selected, |c| {
            c.clear(layout.background());
            c.save();
            c.clip_rect(
                Rect::from_xywh(0.0, BAR, page_width - TRACK, s.height as f32 - BAR - TRACK),
                None,
                false,
            );
            c.translate((0.0, BAR));
            c.scale((factor, factor));
            c.translate((-self.scroll[0], -paint_y));
            let visible = paint_y..paint_y + view[1];
            let point = self.pointer;
            let highlights = self
                .matches
                .iter()
                .enumerate()
                .flat_map(|(i, m)| {
                    let local = m.from.relative_to_block(first).zip(m.to.relative_to_block(first))
                        .map(|(from, to)| jade_markdown::Match { from, to });
                    local.map_or_else(Vec::new, |local| layout.visible_match_rects(&local, visible.clone()))
                        .into_iter()
                        .map(move |r| (r, i))
                })
                .filter(|(r, _)| r.bottom > visible.start && r.top < visible.end)
                .map(|(r, i)| {
                    (
                        r,
                        if i == self.active_match {
                            self.theme.active_search_highlight
                        } else {
                            self.theme.search_highlight
                        },
                    )
                })
                .collect::<Vec<_>>();
            if width_changed || resizing || fresh_layout {
                // Both the live viewport and the completed layout must keep the same
                // syntax colors; a new width invalidates geometry, not the colors.
                let start = super::perf::start();
                layout.paint_overlays_sync(c, visible.clone(), &self.theme, &highlights);
                super::perf::duration("sync_color_and_document_paint", start);
            } else {
                layout.paint_overlays(c, visible.clone(), &self.theme, &highlights);
            }
            if let Some((a, b)) = self.selection.and_then(|(a, b)| layout.local_selection(a, b, first)) {
                layout.paint_selection(c, a, b, visible.clone(), self.theme.selection);
            }
            if let Some(index) = self.picture_selection.and_then(|index| index.checked_sub(first)) {
                layout.paint_picture_selection(c, index, visible.clone(), self.theme.selection);
            }
            let at = [
                point.x as f32 / factor + self.scroll[0],
                (point.y as f32 - BAR) / factor + paint_y,
            ];
            super::code_copy::paint(
                c,
                layout,
                visible,
                at,
                self.pressed_copy.and_then(|index| index.checked_sub(first)),
                &self.theme,
                &native.code_font,
            );
            if show_link_tip {
                let viewport = Rect::from_xywh(self.scroll[0], paint_y, view[0], view[1]);
                layout.paint_link_tip(c, at, viewport, &self.theme);
            }
            c.restore();
            let mut label = match &self.search {
                Some(search) => format!(
                    "Find: {search}    {} / {}    Enter/F3: next   Esc: close{}",
                    if self.matches.is_empty() {
                        0
                    } else {
                        self.active_match + 1
                    },
                    self.matches.len(),
                    if self.jump.waiting() { "   Preparing nearby content…" } else { "" },
                ),
                None if self.jump.waiting() => "Preparing nearby content · current position kept".into(),
                None if !self.status.is_empty() => self.status.clone(),
                None if self.picture_selection.is_some() => "Image selected · Ctrl+C to copy".into(),
                None => format!(
                    "Ctrl+O Open   Ctrl+F Find   Ctrl+± Zoom {}%   Alt+Z Wrap {}   F12 Tools",
                    (self.zoom * 100.0).round(),
                    if self.theme.wrap { "on" } else { "off" }
                ),
            };
            if let Some(error) = &fallback {
                label = format!("D3D12 → CPU ({error})   ·   {label}");
            }
            toolbar(c, s.width as f32, &label, &self.theme, &native.font);
            let sh = s.height as f32;
            if sidebar > 0.0 {
                super::sidebar::paint(
                    c,
                    &native.font,
                    &self.theme,
                    super::sidebar::SidebarState {
                        left: page_width,
                        height: sh,
                        zoom: self.zoom,
                        edit: self.zoom_edit.as_deref(),
                        pointer: [point.x as f32, point.y as f32],
                        html: self.options.html,
                        backend,
                    },
                );
            }
            scrollbar(
                c,
                vertical_track,
                self.scroll[1],
                bounds[1],
                view[1],
                false,
                &self.theme,
            );
            scrollbar(
                c,
                horizontal_track,
                self.scroll[0],
                bounds[0],
                view[0],
                true,
                &self.theme,
            );
        });
        match result {
            Ok(Drawn::Presented) => {}
            Ok(other) => {
                // A driver rejection after painting must not publish the new hit map.
                self.presented = None;
                return Ok(other);
            }
            Err(error) => {
                native.use_cpu(error)?;
                return self.draw(renderer, full);
            }
        }
        native.size = next_size;
        self.presented = Some(displayed);
        self.navigation_frame_submitted();
        if changed && self.first_painted {
            self.trace_resources("viewport_resize");
        }
        super::perf::record(
            "frame",
            format_args!("{}x{} preview={previewing}", s.width, s.height),
        );
        Ok(Drawn::Presented)
    }
}

impl super::WindowState {
    fn use_cpu(&mut self, error: std::io::Error) -> std::io::Result<()> {
        self.buffer.recover(self.window.clone(), self.hwnd, error)?;
        self.size = (0, 0);
        Ok(())
    }
}

fn scroll_tracks(page_width: f32, height: f32) -> (Rect, Rect) {
    (
        Rect::from_xywh(page_width - TRACK, BAR, TRACK, (height - BAR - TRACK).max(0.0)),
        Rect::from_xywh(0.0, height - TRACK, (page_width - TRACK).max(0.0), TRACK),
    )
}

fn toolbar(c: &Canvas, w: f32, text: &str, theme: &Theme, font: &Font) {
    c.draw_rect(
        Rect::from_xywh(0.0, 0.0, w, BAR),
        &Paint::new(Color4f::from(theme.panel), None),
    );
    let mut p = Paint::default();
    p.set_color(theme.ink);
    p.set_anti_alias(true);
    c.draw_str(text, (12.0, 24.0), font, &p);
}

/// 计算滚动条滑块矩形；`view` 与 `max` 为同一坐标系下的可视长度和可滚动范围。
pub(super) fn scroll_thumb(
    track: Rect,
    pos: f32,
    max: f32,
    view: f32,
    horizontal: bool,
) -> Option<Rect> {
    if max <= 0.0 {
        return None;
    }
    let len = if horizontal {
        track.width()
    } else {
        track.height()
    };
    if len <= 0.0 {
        return None;
    }
    let thumb = (len * view / (view + max)).max(24.0).min(len);
    let travel = (len - thumb).max(0.0);
    let at = (travel * pos / max).clamp(0.0, travel);
    Some(if horizontal {
        Rect::from_xywh(track.left + at, track.top, thumb, track.height())
    } else {
        Rect::from_xywh(track.left, track.top + at, track.width(), thumb)
    })
}

fn scrollbar(
    c: &Canvas,
    track: Rect,
    pos: f32,
    max: f32,
    view: f32,
    horizontal: bool,
    theme: &Theme,
) {
    let Some(r) = scroll_thumb(track, pos, max, view, horizontal) else {
        return;
    };
    c.draw_rect(track, &Paint::new(Color4f::from(theme.panel), None));
    c.draw_round_rect(
        r,
        3.0,
        3.0,
        &Paint::new(Color4f::from(Color::from_rgb(91, 97, 107)), None),
    );
}


#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;

    #[test]
    fn presented_point_excludes_unpainted_scroll_and_table_rows() {
        let view = Presented {
            preview: false,
            hot: false,
            first: 0,
            offset: [12.0, 300.0],
            extent: [100.0, 200.0],
            factor: 2.0,
            hit_bottom: Some(340.0),
            sidebar_left: None,
            scroll: ScrollView {
                tracks: (Rect::default(), Rect::default()),
                bounds: [0.0, 300.0],
                offsets: [12.0, 300.0],
                extent: [100.0, 200.0],
            },
        };
        let at = |x, y| view.document_point(PhysicalPosition::new(x, y));
        assert_eq!(at(8.0, 78.0), Some([16.0, 320.0]));
        assert_eq!(at(8.0, 118.0), None);
        assert_eq!(at(200.0, 78.0), None);
    }
}
