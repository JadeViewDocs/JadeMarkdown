//! The initial viewport is a real, interactive prefix of the document.
use super::Reader;
use jade_markdown::Renderer;

impl Reader {
    pub(super) fn jump_to_end(&mut self) {
        self.jump = super::navigation::Jump::default();
        if !self.layout_final {
            self.end_when_ready = true;
        } else {
            self.scroll_target = None;
            self.scroll[1] = self.scroll_bounds()[1];
        }
    }

    /// Exercise the ordinary hit test, scroll, selection and End paths on the
    /// first presented frame, while the document index is still incomplete.
    pub(super) fn verify_first_interaction(
        &mut self,
        renderer: &Renderer,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let layout = self
            .index_layout()
            .ok_or("first frame is not interactive")?;
        if self.layout_final {
            return Err("probe did not run before final layout".into());
        }
        let hit = layout
            .hit([self.theme.margin + 8.0, self.theme.margin + 12.0])
            .ok_or("cannot hit test first screen")?;
        self.selection = layout.expanded_selection_at(hit);
        if self.selection.is_none() {
            return Err("cannot select first-screen text".into());
        }
        self.wheel(winit::event::MouseScrollDelta::LineDelta(0.0, -2.0));
        self.draw(renderer, false)?;
        if self.scroll[1] <= 0.0 {
            return Err("cannot scroll before the full index".into());
        }
        super::perf::record(
            "first_interactive",
            format_args!("scroll={}", self.scroll[1]),
        );
        self.jump_to_end();
        if !self.end_when_ready {
            return Err("End must wait for the full document bounds".into());
        }
        Ok(())
    }
}
