//! Exercise a positioned reopen in the hidden native Reader, without opening a link.
use super::{perf, Reader};
use jade_markdown::ViewportAnchor;
use std::time::Instant;

pub(super) struct Probe {
    selected: Option<String>,
    first_y: f32,
    anchor: Option<ViewportAnchor>,
    exercise: Exercise,
}

enum Exercise {
    None,
    Start,
    Move { expected: f32, initial_width: f32 },
    Resize { initial_width: f32 },
    Done,
}

pub(super) enum Next {
    Done,
    Wait,
    Paint,
    Resize,
}

impl Probe {
    pub(super) fn new(exercise: bool) -> Self {
        Self {
            selected: None,
            first_y: 0.0,
            anchor: None,
            exercise: if exercise {
                Exercise::Start
            } else {
                Exercise::None
            },
        }
    }

    pub(super) fn check(&mut self, reader: &mut Reader) -> Result<Next, String> {
        if !reader.jump.submitted {
            return Ok(Next::Wait);
        }
        if self.selected.is_none() {
            let (link, pick, block) = reader.find_navigation_probe()?;
            reader.move_pointer(link);
            let (layout, _, point) = reader.presented_point().ok_or("missing link hit")?;
            if layout.link_at(point) != Some("https://example.invalid/jade-nav-probe") {
                return Err("the visible link has no correct hit geometry".into());
            }
            let now = Instant::now();
            reader.move_pointer(pick);
            reader.left_click(true, now);
            reader.move_pointer(winit::dpi::PhysicalPosition::new(pick.x + 55., pick.y));
            reader.left_click(false, now);
            let selected = reader.selected_text();
            if selected.is_empty() {
                return Err("ordinary drag did not select text in the positioned view".into());
            }
            self.first_y = reader
                .jump
                .hot
                .as_ref()
                .and_then(|v| v.hint_y())
                .unwrap_or(reader.scroll[1]);
            self.anchor = reader.jump.anchor();
            perf::record(
                "navigation_target_interactive",
                format_args!(
                    "block={block} y={} hot={} indexed={} selected_bytes={}",
                    self.first_y,
                    reader.jump.hot.is_some(),
                    reader.layout_final,
                    selected.len()
                ),
            );
            self.selected = Some(selected);
        }

        match self.exercise {
            Exercise::Start => {
                if reader.layout_final || reader.jump.hot.is_none() {
                    return Err("input probe requires a warm viewport before full indexing".into());
                }
                let [initial_width, height] = reader.viewport();
                reader.scroll_page(1.0);
                for _ in 0..3 {
                    reader.input(
                        winit::event::WindowEvent::MouseWheel {
                            device_id: winit::event::DeviceId::dummy(),
                            delta: winit::event::MouseScrollDelta::LineDelta(0.0, -1.0),
                            phase: winit::event::TouchPhase::Moved,
                        },
                        Instant::now(),
                    );
                }
                self.exercise = Exercise::Move {
                    expected: self.first_y + height * 0.9 + 144.,
                    initial_width,
                };
                return Ok(Next::Paint);
            }
            Exercise::Move {
                expected,
                initial_width,
            } => {
                if reader.layout_final {
                    return Err("PageDown and wheel waited for the entire index".into());
                }
                if reader.jump.waiting() {
                    return Err("ordinary next-page fixture unexpectedly deferred".into());
                }
                let Some(y) = reader.jump.hot.as_ref().and_then(|v| v.hint_y()) else {
                    return Ok(Next::Wait);
                };
                if (y - expected).abs() > 1.0 {
                    return Ok(Next::Wait);
                }
                self.anchor = reader.jump.anchor();
                perf::record(
                    "navigation_inputs_painted",
                    format_args!("y={y} indexed=false"),
                );
                self.exercise = Exercise::Resize { initial_width };
                return Ok(Next::Resize);
            }
            Exercise::Resize { initial_width } => {
                let Some((layout, view)) = reader.presented_layout() else {
                    return Ok(Next::Wait);
                };
                if (view.extent[0] - initial_width).abs() < 2.0 {
                    return Ok(Next::Wait);
                }
                let anchor = self.anchor.ok_or("missing global anchor before resize")?;
                let actual = layout
                    .viewport_offset(anchor, view.first)
                    .ok_or("resized view lost the anchor block")?;
                if (actual - view.offset[1]).abs() > 1.0 {
                    return Err("resized viewport did not keep the same source line".into());
                }
                if !view.hot
                    || reader.layout_final
                    || reader.jump.hot.as_ref().unwrap().hint_y().is_some()
                {
                    return Err("resize must remeasure the nearby source before the index, without old cached y".into());
                }
                perf::record(
                    "navigation_resize_anchor",
                    format_args!(
                        "block={} width={} indexed=false",
                        anchor.block(),
                        view.extent[0]
                    ),
                );
                self.exercise = Exercise::Done;
            }
            Exercise::None | Exercise::Done => {}
        }

        if !reader.layout_final || reader.jump.hot.is_some() {
            return Ok(Next::Wait);
        }
        let final_y = self
            .anchor
            .and_then(|anchor| reader.index_layout()?.viewport_offset(anchor, 0))
            .unwrap_or(self.first_y);
        if (reader.scroll[1] - final_y).abs() > 1.0
            || self.selected.as_deref() != Some(reader.selected_text().as_str())
        {
            return Err(format!(
                "source position/selection moved at handoff ({} vs {final_y})",
                reader.scroll[1]
            ));
        }
        if reader.cache.as_ref().is_some_and(|cache| !cache.idle()) {
            return Ok(Next::Wait);
        }
        perf::record("navigation_probe_done", format_args!("normal_loop=true"));
        Ok(Next::Done)
    }
}

impl Reader {
    fn find_navigation_probe(
        &self,
    ) -> Result<
        (
            winit::dpi::PhysicalPosition<f64>,
            winit::dpi::PhysicalPosition<f64>,
            usize,
        ),
        String,
    > {
        let (layout, view) = self.presented_layout().ok_or("no positioned view")?;
        let first = layout.block_at(view.offset[1]);
        let end = layout.block_at(view.offset[1] + view.extent[1]);
        for local in first..=end {
            let Some(bounds) = layout.block_bounds(local) else {
                continue;
            };
            for line in [8.0, 14.0, 21.0, 27.0] {
                let y = bounds.start + line;
                if y >= bounds.end || y < view.offset[1] || y >= view.offset[1] + view.extent[1] {
                    continue;
                }
                let left = self.theme.margin + 3.;
                let point = |x| {
                    winit::dpi::PhysicalPosition::new(
                        (x - view.offset[0]) as f64 * view.factor as f64,
                        (y - view.offset[1]) as f64 * view.factor as f64 + super::view::BAR as f64,
                    )
                };
                if layout.link_at([left, y]) == Some("https://example.invalid/jade-nav-probe")
                    && layout.hit([left + 112., y]).is_some()
                {
                    return Ok((point(left), point(left + 112.), view.first + local));
                }
            }
        }
        Err("no navigation probe link visible in the target screen".into())
    }
}
