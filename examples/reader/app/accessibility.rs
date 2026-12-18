//! Relay the reference window's presented state and OS actions to the library adapter.
use super::{view::BAR, Reader};
use jade_markdown::{
    accessibility::windows::{Effect, PresentedView, Projection, Request, TreeUpdate},
    AccessibilityAction,
};

impl Reader {
    fn accessibility_view(&self) -> Option<PresentedView<'_>> {
        let (layout, view) = self.presented_layout()?;
        Some(PresentedView {
            layout,
            document: self.document(),
            theme: &self.theme,
            first_block: view.first,
            projection: Projection {
                offset: view.offset,
                origin: [0.0, BAR],
                extent: view.extent,
                factor: view.factor,
                scroll_max: view.scroll.bounds[1],
            },
            copy_font: self.native.as_ref().map(|native| &native.code_font),
        })
    }

    pub(super) fn accessibility_event(&mut self, request: Request) {
        match self.accessibility.receive(request, self.revision.document) {
            Effect::FocusWindow => {
                if let Some(native) = &self.native {
                    native.window.focus_window();
                }
            }
            Effect::Page(by) => self.scroll_page(by),
            Effect::ScrollTo(y) => self.request_scroll(y),
            Effect::RevealSource(anchor, top) => {
                if let Some(y) = self.index_layout().and_then(|layout| layout.measured_viewport_offset(anchor)) {
                    let inset = if top { 0.0 } else { (self.viewport()[1] - self.theme.body.size).max(0.0) };
                    self.request_scroll(y - inset);
                }
            }
            Effect::Execute(id, action) => {
                if action == AccessibilityAction::Copy
                    && !self.accessibility_view().is_some_and(|view| view.can_copy(id))
                {
                    return;
                }
                if let Some(event) = self.document().accessibility_action_with_theme(id, action, &self.theme) {
                    self.events.lock().unwrap_or_else(|error| error.into_inner()).push(event);
                }
            }
            Effect::SelectText(from, to) if self.theme.selection.enabled => {
                let source = self.document();
                let a = source.accessibility_text_position(from.owner, from.utf16);
                let b = source.accessibility_text_position(to.owner, to.utf16);
                if let Some(range) = a.zip(b) {
                    self.selection = Some(range);
                }
            }
            Effect::None | Effect::SelectText(..) => {}
        }
    }

    pub(super) fn accessibility_frame(&mut self) -> Option<TreeUpdate> {
        if !self.accessibility.needed() {
            return None;
        }
        let mut state = std::mem::take(&mut self.accessibility);
        state.bind_document_source(self.revision.document, self.document().clone(), &self.theme);
        let update = (|| {
            let view = self.accessibility_view()?;
            let title = self.file.as_deref().and_then(std::path::Path::file_name)
                .map_or_else(|| "README".into(), |name| name.to_string_lossy());
            state.present(
                view,
                self.revision.document,
                self.revision.layout,
                &title,
                self.selection,
            )
        })();
        self.accessibility = state;
        update
    }
}
