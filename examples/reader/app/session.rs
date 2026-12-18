//! Publish a growing document index and manage width changes on the render thread.
use super::{document::Revision, perf, Reader};
use jade_markdown::{Layout, LayoutJob, Renderer, WindowLayout};
use std::{path::Path, time::Duration};

pub(super) struct Reflow {
    width: f32,
    revision: Revision,
    pub(super) job: LayoutJob,
}

pub(super) struct ResizeView {
    job: WindowLayout,
    width: f32,
    pub(super) first: usize,
    pub(super) y: f32,
}

impl Reflow {
    pub(super) fn block_buffer_bytes(&self) -> usize {
        self.job.block_buffer_bytes()
    }
}

impl ResizeView {
    pub(super) fn layout(&self) -> &Layout {
        self.job.measured()
    }

    pub(super) fn block_buffer_bytes(&self) -> usize {
        self.layout().block_buffer_bytes()
    }
}

impl Reader {
    // A previously completed width remains the scroll/anchor reference while a new
    // width builds. A newly opened document starts directly on the growing pass.
    pub(super) fn index_layout(&self) -> Option<&Layout> {
        self.layout
            .as_ref()
            .or_else(|| self.reflow.as_ref()?.job.measured())
    }

    pub(super) fn index_width(&self) -> Option<f32> {
        if self.layout.is_some() {
            Some(self.layout_width)
        } else {
            self.reflow.as_ref().map(|running| running.width)
        }
    }

    fn stop_stale_width(&mut self, width: f32) {
        if self
            .reflow
            .as_ref()
            .is_some_and(|running| running.width != width || running.revision != self.revision)
        {
            let old = self.reflow.take().unwrap();
            perf::record("index_cancel", format_args!("{}", old.width));
            if self.layout.is_none() && old.revision == self.revision {
                self.layout_width = old.width;
                self.layout = old.job.into_measured();
            }
        }
    }

    pub(super) fn start_reflow(&mut self, renderer: &Renderer) {
        let width = self.viewport()[0];
        self.start_width(renderer, width);
        self.start_navigation_cache(width);
    }

    fn start_width(&mut self, renderer: &Renderer, width: f32) {
        self.stop_stale_width(width);
        if self.layout_final && self.layout_width == width {
            self.reflow = None;
            return;
        }
        if self.reflow.is_some() {
            return;
        }
        perf::record("index_begin", format_args!("{width}"));
        let job = self
            .layout
            .as_ref()
            .and_then(|old| renderer.start_reflow_job(old, width))
            .unwrap_or_else(|| {
                renderer.start_layout_job(
                    self.document().clone(),
                    self.file
                        .as_deref()
                        .and_then(Path::parent)
                        .map(Path::to_path_buf),
                    width,
                    self.theme.clone(),
                )
            });
        self.revision.layout = self.revision.layout.wrapping_add(1);
        self.reflow = Some(Reflow {
            width,
            revision: self.revision,
            job,
        });
    }

    pub(super) fn advance_reflow(&mut self, renderer: &Renderer) -> bool {
        self.stop_stale_width(self.viewport()[0]);
        let Some(mut reflow) = self.reflow.take() else {
            return false;
        };
        let started = perf::start();
        let advanced = renderer.advance_layout_job(&mut reflow.job, Duration::from_millis(5));
        perf::duration("layout_slice", started);
        if let Some(layout) = advanced {
            if self.viewport()[0] == reflow.width && self.revision == reflow.revision {
                self.install_layout(layout, reflow.width);
            } else if self.layout.is_none() && self.revision.document == reflow.revision.document {
                // A new size arrived in the last slice; keep this valid width as an anchor.
                self.layout_width = reflow.width;
                self.layout = Some(layout);
                self.layout_final = true;
            }
            return false;
        }
        self.promote_resized_prefix(&reflow);
        self.reflow = Some(reflow);
        true
    }

    fn promote_resized_prefix(&mut self, reflow: &Reflow) {
        if self.jump.hot.is_some() { return; }
        let Some(old) = self.layout.as_ref().filter(|_| !self.layout_final) else {
            return;
        };
        if reflow.width != self.viewport()[0] {
            return;
        }
        let Some(growing) = reflow.job.measured() else {
            return;
        };
        let y = if self.scroll[1] > 0.0 {
            let Some(y) = old
                .viewport_anchor(self.scroll[1])
                .and_then(|anchor| growing.measured_viewport_offset(anchor))
            else {
                return;
            };
            y
        } else {
            0.0
        };
        if growing.size()[1] < y + self.viewport()[1] {
            return;
        }
        self.restore_scroll(y);
        self.layout = None;
        self.resize_view = None;
        self.fresh_layout = true;
    }

    fn restore_scroll(&mut self, y: f32) {
        if let Some(goal) = self.scroll_target.as_mut() {
            *goal = (*goal + y - self.scroll[1]).max(0.0);
        }
        self.scroll[1] = y.max(0.0);
    }

    fn install_layout(&mut self, layout: Layout, width: f32) {
        if self.jump.hot.is_none() && self.layout.is_some() && width != self.layout_width && self.scroll[1] > 0.0 {
            if let Some(y) = self
                .layout
                .as_ref()
                .and_then(|old| old.viewport_anchor(self.scroll[1]))
                .and_then(|anchor| layout.viewport_offset(anchor, 0))
            {
                self.restore_scroll(y);
            }
        }
        let end_when_ready = std::mem::take(&mut self.end_when_ready);
        let active_match = self.active_match;
        let refresh_matches = !self.layout_final;
        self.resize_view = None;
        self.reflow = None;
        self.pressed_copy = None;
        perf::record("index_end", format_args!("{width}"));
        self.layout_width = width;
        self.layout = Some(layout);
        self.layout_final = true;
        self.fresh_layout = true;
        if refresh_matches {
            self.refresh_search();
            if !self.matches.is_empty() {
                self.active_match = active_match.min(self.matches.len() - 1);
            }
        }
        if end_when_ready {
            self.scroll_target = None;
            self.scroll[1] = self.scroll_bounds()[1];
        }
        self.update_title();
        self.trace_resources("index_ready");
        self.write_navigation_cache();
    }

    pub(super) fn request_scroll(&mut self, y: f32) {
        self.end_when_ready = false;
        self.jump = super::navigation::Jump::default();
        self.scroll_target = Some(y.max(0.0));
    }

    pub(super) fn scroll_by(&mut self, delta: f32) {
        self.end_when_ready = false;
        if !self.jump.scroll(delta) {
            self.request_scroll(self.scroll_target.unwrap_or(self.scroll[1]) + delta);
        }
    }

    fn apply_scroll_bounds(&mut self, view: [f32; 2]) {
        let bounds = self.scroll_bounds_at(view);
        self.scroll[0] = self.scroll[0].clamp(0.0, bounds[0]);
        let wanted = self.scroll_target.unwrap_or(self.scroll[1]);
        self.scroll[1] = wanted.clamp(0.0, bounds[1]);
        // Do not turn an unmeasured scroll target into the current prefix boundary.
        self.scroll_target = (!self.layout_final && wanted > bounds[1]).then_some(wanted);
    }

    pub(super) fn should_paint_progress(&self) -> bool {
        self.layout.is_none()
            && self.scroll_target.is_some_and(|target| {
                let reached = self.scroll_bounds()[1].min(target);
                reached > self.scroll[1] && (reached == target || reached - self.scroll[1] >= 32.0)
            })
    }

    #[cfg(feature = "syntax")]
    pub(super) fn warm_nearby_highlights(&mut self) {
        let Some((layout, displayed)) = self.presented_layout() else {
            return;
        };
        let first = displayed.first.saturating_add(layout.block_at(displayed.offset[1]));
        if let Some(doc) = &self.doc {
            self.highlight_prefetch.near(doc, first, &self.theme);
        }
    }

    pub(super) fn prepare_view(&mut self, renderer: &Renderer, view: [f32; 2], full: bool) {
        let [width, height] = view;
        self.stop_stale_width(width);
        let has_index = self.index_layout().is_some();
        if full && (!self.layout_final || self.index_width() != Some(width)) {
            if has_index && self.layout.is_none() && self.index_width() == Some(width) {
                let mut running = self.reflow.take().unwrap();
                if let Some(layout) = renderer.advance_layout_job(&mut running.job, Duration::MAX) {
                    self.install_layout(layout, width);
                }
            } else {
                let layout = renderer.layout_reader(
                    self.document(),
                    self.file.as_deref().and_then(Path::parent),
                    width,
                    &self.theme,
                );
                self.install_layout(layout, width);
            }
        } else if !has_index {
            self.start_width(renderer, width);
            let mut running = self.reflow.take().unwrap();
            let started = perf::start();
            let done = renderer.layout_job_through(&mut running.job, height * 1.25);
            perf::duration("first_layout", started);
            if let Some(layout) = done {
                self.install_layout(layout, width);
            } else {
                self.reflow = Some(running);
                self.refresh_search();
                self.update_title();
                if self.status.is_empty() {
                    self.status = "Indexing the rest of the document…".into();
                }
            }
        }
        if self.update_jump(renderer, view) {
            self.resize_view = None;
            return;
        }
        self.apply_scroll_bounds(view);

        if self.index_width() == Some(width) {
            self.resize_view = None;
            return;
        }
        let Some(index) = self.index_layout() else {
            return;
        };
        let first = index.block_at(self.scroll[1]);
        let anchor = (self.scroll[1] > 0.0)
            .then(|| index.viewport_anchor(self.scroll[1]))
            .flatten();
        let started = perf::start();
        if self
            .resize_view
            .as_ref()
            .is_none_or(|p| p.width != width || p.first != first)
        {
            self.resize_view = Some(ResizeView {
                job: renderer.start_window_layout(
                    self.document().clone(),
                    self.file.as_deref().and_then(Path::parent).map(Path::to_path_buf),
                    width,
                    self.theme.clone(),
                    first,
                ),
                width,
                first,
                y: 0.0,
            });
        }
        let preview = self.resize_view.as_mut().unwrap();
        preview.y = renderer.measure_window(&mut preview.job, anchor, height + 96.0);
        perf::duration("resize_layout", started);
        perf::record("resize_view", format_args!("{width}x{height} first={first} y={} bottom={}",
            preview.y, preview.layout().content_bottom()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::reader;
    use jade_markdown::ReaderDocument;
    use std::sync::{Arc, Mutex};

    #[test]
    fn scroll_intent_waits_for_unmeasured_content() {
        let mut reader = reader(Arc::new(Mutex::new(Vec::new())), Arc::default());
        let renderer = Renderer::default();
        let view = [540., 300.];
        reader.doc = Some(Arc::new(ReaderDocument::parse(
            &"Line one.\n\n".repeat(700),
        )));
        reader.start_width(&renderer, view[0]);
        let work = &mut reader.reflow.as_mut().unwrap().job;
        assert!(renderer.layout_job_through(work, 410.).is_none());
        reader.request_scroll(820.);
        reader.apply_scroll_bounds(view);
        assert!(reader.scroll[1] < 820.);
        assert_eq!(reader.scroll_target, Some(820.));
        reader.scroll_by(25.);
        assert_eq!(reader.scroll_target, Some(845.));
        let work = &mut reader.reflow.as_mut().unwrap().job;
        assert!(renderer.layout_job_through(work, 1200.).is_none());
        reader.apply_scroll_bounds(view);
        assert_eq!(reader.scroll[1], 845.);
        assert!(reader.scroll_target.is_none());
    }
}
