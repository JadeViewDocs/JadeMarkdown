//! Use the shared renderer's hit/semantic events; the example chooses native output.
use super::{view, App};
use jade_markdown::{AccessibilityAction, AccessibilityId, CodeBlock, Event};

#[derive(Clone, Copy)]
pub(super) struct PressedRenderAction {
    generation: u64,
    pointer: [f32; 2],
    copy: Option<usize>,
    task: Option<usize>,
}

impl App {
    fn shown_rich(
        &self,
    ) -> Option<(
        &view::Page<std::sync::Arc<jade_markdown::editor::VisualDocument>>,
        [f32; 2],
    )> {
        let shown = self
            .displayed
            .filter(|v| v.revision == self.editor.revision())?;
        let page = self.page.as_ref()?;
        let (generation, scroll) = shown.rich?;
        if generation != page.generation {
            return None;
        }
        Some((
            page,
            view::document_point(shown.projection.area, self.pointer, scroll)?,
        ))
    }

    pub(super) fn code_copy_hit(&self) -> Option<CodeBlock<'_>> {
        let (page, point) = self.shown_rich()?;
        page.layout()?.code_copy_at(point, &page.theme, &self.font)
    }

    pub(super) fn preview_link_hover(&self) -> bool {
        self.rendered_read_only()
            && self.shown_rich().is_some_and(|(page, point)| {
                page.layout()
                    .is_some_and(|layout| layout.link_at(point).is_some())
            })
    }

    fn task_checkbox_hit(&self) -> Option<usize> {
        if self.mode != super::Mode::Visual || self.rendered_read_only() || self.preedit.is_some() {
            return None;
        }
        let (page, point) = self.shown_rich()?;
        let block = page.layout()?.task_checkbox_at(point)?;
        page.projection
            .can_toggle_task(&self.editor, block)
            .then_some(block)
    }

    pub(super) fn toggle_rendered_task(&mut self, block: usize) {
        if self.mode != super::Mode::Visual || self.rendered_read_only() || self.preedit.is_some() {
            return;
        }
        if let Some(page) = &self.page {
            let result = page.projection.toggle_task(&mut self.editor, block);
            self.result(result);
            // Discrete checkbox action must not scroll back to the existing caret.
            if result == Ok(true) {
                self.reveal = None;
            }
        }
    }

    pub(super) fn press_render_action(&mut self) -> bool {
        let Some((page, _)) = self.shown_rich() else {
            return false;
        };
        let copy = self.code_copy_hit().map(|code| code.index);
        let task = self.task_checkbox_hit();
        if self.rendered_read_only() || copy.is_some() || task.is_some() {
            self.render_press = Some(PressedRenderAction {
                generation: page.generation,
                pointer: self.pointer,
                copy,
                task,
            });
        }
        if copy.is_some() {
            self.redraw();
        }
        copy.is_some() || task.is_some()
    }

    pub(super) fn render_copy_pressed(&self) -> Option<usize> {
        self.render_press
            .filter(|press| {
                self.page
                    .as_ref()
                    .is_some_and(|page| page.generation == press.generation)
            })?
            .copy
    }

    pub(super) fn finish_render_action(&mut self) -> bool {
        let Some(press) = self.render_press.take() else {
            return false;
        };
        if let Some(block) = press.task {
            if self
                .page
                .as_ref()
                .is_some_and(|page| page.generation == press.generation)
                && self.task_checkbox_hit() == Some(block)
            {
                self.toggle_rendered_task(block);
            }
            return true;
        }
        let event = self.shown_rich().and_then(|(page, point)| {
            if page.generation != press.generation {
                return None;
            }
            if let Some(index) = press.copy {
                let code = self.code_copy_hit().filter(|code| code.index == index)?;
                return Some(Event::CodeCopy {
                    index,
                    language: code.language.map(str::to_owned),
                    text: page.projection.reader().code_source(index)?.into_owned(),
                });
            }
            let dx = self.pointer[0] - press.pointer[0];
            let dy = self.pointer[1] - press.pointer[1];
            if dx.hypot(dy) > 4. || self.preview_selection.is_some_and(|(a, b)| a != b) {
                return None;
            }
            page.layout()?.click(point)
        });
        let handled = event.is_some() || press.copy.is_some();
        if let Some(event) = event {
            self.dispatch_render_action(event);
        } else if press.copy.is_some() {
            self.redraw();
        }
        handled
    }

    pub(super) fn activate_render_semantics(
        &mut self,
        id: AccessibilityId,
        action: AccessibilityAction,
    ) {
        let Some(page) = self
            .page
            .as_ref()
            .filter(|page| page.projection.revision() == self.editor.revision())
        else {
            return;
        };
        if action == AccessibilityAction::Copy {
            let Some((layout, viewport)) = page.layout().zip(self.viewport()) else {
                return;
            };
            let visible = self.rich_scroll..self.rich_scroll + viewport.area.height();
            if layout
                .accessibility_code_copy_bounds(id, 0, visible, &page.theme, &self.font)
                .is_none()
            {
                return;
            }
        }
        if let Some(event) =
            page.projection
                .reader()
                .accessibility_action_with_theme(id, action, &page.theme)
        {
            self.dispatch_render_action(event);
        }
    }

    pub(super) fn dispatch_render_action(&mut self, event: Event) {
        // Expose exact same assignment to tests without touching a running
        // user's clipboard or launching their default browser.
        #[cfg(test)]
        {
            self.render_evidence.push(event);
        }
        #[cfg(not(test))]
        {
            use jade_markdown::platform::windows::{clipboard, shell};
            match event {
                Event::CodeCopy { text, .. } => {
                    self.notice = match clipboard::copy_text(self.hwnd, &text) {
                        Ok(()) => "已复制代码".into(),
                        Err(error) => error.to_string(),
                    }
                }
                Event::LinkClick { url, .. } => match shell::open_http(&url) {
                    Ok(()) => self.notice.clear(),
                    Err(error) => self.notice = error.into(),
                },
                Event::TaskClick { .. } => self.notice = "预览中的任务列表为只读".into(),
                _ => {}
            }
        }
        self.redraw();
    }
}
