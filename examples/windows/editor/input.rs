#[cfg(any(test, not(feature = "editor-toolbar")))]
use super::view::Button;
use super::{
    App, Drag, Mode, Target,
    view::{self, ControlId, ToolbarState, Viewport},
};
#[cfg(feature = "editor-toolbar")]
pub(super) use jade_markdown::editor::toolbar::FormatAvailability as FormatButtons;
use jade_markdown::{
    TextPosition,
    editor::{
        ClipboardSurface, Editor, FormatSurface, MarkdownCommand, Selection, VisualDocument,
        VisualInput, VisualPosition, adjacent_grapheme,
        context_menu::{ContextMenuTrigger, EditorAction},
    },
    platform::windows::clipboard,
};
use winit::{
    event::{ElementState, Ime, KeyEvent},
    keyboard::{Key, NamedKey},
    window::CursorIcon,
};

#[cfg(feature = "editor-toolbar")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FormatStamp {
    revision: u64,
    selection: Selection,
    source: bool,
    projection: Option<u64>,
}

impl App {
    pub(super) fn area_at(&self, viewport: Viewport) -> Option<Target> {
        if viewport
            .source
            .is_some_and(|r| view::document_point(r, self.pointer, 0.).is_some())
        {
            Some(Target::Source)
        } else if view::document_point(viewport.area, self.pointer, 0.).is_some() {
            Some(Target::Rich)
        } else {
            None
        }
    }

    pub(super) fn hit(&self, target: Target) -> Option<TextPosition> {
        let (layout, area, offset) = self.committed_pane(target)?;
        let point = view::document_point(area, self.pointer, offset)?;
        let hit = layout.hit(point)?;
        if target == Target::Source {
            // A point below the last line still addresses its end, as in a text editor.
            return Some(hit);
        }
        (hit.block() == layout.block_at(point[1])
            && layout.block_bounds(hit.block())?.contains(&point[1]))
        .then_some(hit)
    }

    pub(super) fn text_at(
        &self,
        target: Target,
        hit: TextPosition,
        trailing: bool,
    ) -> Option<usize> {
        let p = VisualPosition::from_reader(hit, 0)?;
        match target {
            Target::Source => self.source_page.as_ref()?.projection.source_at(p, trailing),
            Target::Rich => self.page.as_ref()?.projection.source_at(p, trailing),
        }
    }

    pub(super) fn pointer_text_at(&self, target: Target, hit: TextPosition) -> Option<usize> {
        if target == Target::Rich && self.mode == Mode::Visual {
            let p = VisualPosition::from_reader(hit, 0)?;
            self.page.as_ref()?.projection.editable_source_hit(p, false)
        } else {
            self.text_at(target, hit, false)
        }
    }

    pub(super) fn update_drag(&mut self) {
        match self.drag {
            Some(Drag::Preview(anchor)) => {
                if let Some(hit) = self.hit(Target::Rich) {
                    self.preview_selection = Some((anchor, hit));
                }
            }
            Some(Drag::Edit(target, anchor)) => {
                if let Some(focus) = self
                    .hit(target)
                    .and_then(|p| self.text_at(target, p, false))
                {
                    let _ = self.editor.set_selection(Selection { anchor, focus });
                }
            }
            None => return,
        }
        self.redraw();
    }

    pub(super) fn moving(&mut self, [x, y]: [f64; 2]) {
        let Some(view) = self.viewport() else {
            return;
        };
        self.pointer = [x as f32 / view.scale, y as f32 / view.scale];
        let hovered = self.toolbar_control_at(view);
        if self.toolbar_hover != hovered {
            self.toolbar_hover = hovered;
            self.redraw();
        }
        if let Some(grab) = self.divider_drag {
            let next = view.divider_ratio(self.pointer[0] - grab);
            if self.split_ratio != next {
                self.prepare_scroll_reflow();
                self.split_ratio = next;
                self.displayed = None;
                self.redraw();
            }
        } else if self.scroll_drag.is_some() {
            self.move_scroll_drag();
        } else {
            self.update_drag();
        }
        let copy_hover = self.code_copy_hit().map(|code| code.index);
        if self.copy_hover != copy_hover {
            self.copy_hover = copy_hover;
            self.redraw();
        }
        self.update_cursor();
    }

    pub(super) fn update_cursor(&self) {
        if let Some(w) = &self.window {
            let cursor = if self.divider_drag.is_some()
                || self.viewport().is_some_and(|v| v.divider_hit(self.pointer))
            {
                CursorIcon::EwResize
            } else if self.scroll_drag.is_some()
                || self.viewport().is_some_and(|v| {
                    [Target::Source, Target::Rich].into_iter().any(|p| {
                        self.pane_scrollbar(v, p)
                            .is_some_and(|bar| bar.hit(self.pointer))
                    })
                })
            {
                CursorIcon::Default
            } else if self.code_copy_hit().is_some() || self.preview_link_hover() {
                CursorIcon::Pointer
            } else if self.viewport().and_then(|v| self.area_at(v)).is_some() {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            };
            w.set_cursor(cursor);
        }
    }

    pub(super) fn end_drag(&mut self) {
        self.drag = None;
        self.drag_after_scroll = false;
        self.divider_drag = None;
        self.scroll_drag = None;
        self.render_press = None;
        self.pressed_button = None;
        self.update_cursor();
    }

    pub(super) fn release(&mut self) {
        let pressed = self.pressed_button.take();
        let render_handled = self.finish_render_action();
        self.end_drag();
        if render_handled {
            return;
        }
        if pressed.is_some() {
            self.redraw();
        }
        if let Some(button) = pressed {
            if self
                .viewport()
                .is_some_and(|v| self.toolbar_control_at(v) == Some(button))
            {
                self.activate_control(button);
            }
        }
    }

    pub(super) fn click(&mut self) {
        if self.preedit.is_some() {
            return;
        }
        let Some(v) = self.viewport() else {
            return;
        };
        if let Some(button) = self.toolbar_control_at(v) {
            if self.toolbar_control_enabled(button) {
                self.pressed_button = Some(button);
                self.redraw();
            }
            return;
        }
        if self.start_scroll_drag(v) {
            self.update_cursor();
            return;
        }
        if v.divider_hit(self.pointer) {
            self.drag = None;
            self.divider_drag = Some(self.pointer[0] - v.area.left);
            self.update_cursor();
            return;
        }
        let Some(target) = self.area_at(v) else {
            return;
        };
        self.set_toolbar_focus(None);
        self.set_active(target);
        self.focus_accessible_document();
        self.reveal = None;
        if target == Target::Rich && self.press_render_action() {
            return;
        }
        if let Some(hit) = self.hit(target) {
            if self.rendered_read_only() && target == Target::Rich {
                if self.mode == Mode::Visual {
                    if let Some(at) = self.text_at(target, hit, false) {
                        self.point_source(target, at);
                    } else {
                        self.preview_selection = Some((hit, hit));
                        self.drag = Some(Drag::Preview(hit));
                        self.blocked = self
                            .page
                            .as_ref()
                            .and_then(|p| p.projection.source_range(hit.block()))
                            .map(|r| r.start);
                    }
                } else {
                    self.preview_selection = Some((hit, hit));
                    self.drag = Some(Drag::Preview(hit));
                }
            } else if let Some(source) = self.pointer_text_at(target, hit) {
                self.point_source(target, source);
            } else if self.mode == Mode::Visual {
                self.blocked = self
                    .page
                    .as_ref()
                    .and_then(|p| p.projection.source_range(hit.block()))
                    .map(|r| r.start);
                self.notice = "此内容暂不支持直接编辑，可切换到源码。".into();
            }
        } else if self.mode == Mode::Visual
            && self
                .displayed
                .is_some_and(|p| p.revision == self.editor.revision())
        {
            let end = self.editor.source().len();
            let saved = self.editor.selection();
            if self.editor.set_selection(Selection::caret(end)).is_ok() {
                if self
                    .page
                    .as_ref()
                    .is_some_and(|p| p.projection.accepts_text(&self.editor))
                {
                    self.point_source(target, end);
                } else {
                    let _ = self.editor.set_selection(saved);
                }
            }
        }
        self.redraw();
    }

    fn point_source(&mut self, target: Target, at: usize) {
        let anchor = if self.mods.shift_key() {
            self.editor.selection().anchor
        } else {
            at
        };
        let _ = self.editor.set_selection(Selection { anchor, focus: at });
        self.drag = Some(Drag::Edit(target, anchor));
        self.blocked = None;
        if self.mode == Mode::Visual {
            self.preview_selection = None;
        }
        self.notice.clear();
    }

    #[cfg(feature = "editor-toolbar")]
    fn formats(&self) -> FormatButtons {
        if self.preedit.is_some() || !self.editable() {
            return FormatButtons::default();
        }
        let source = self.editing_source();
        let stamp = FormatStamp {
            revision: self.editor.revision(),
            selection: self.editor.selection(),
            source,
            projection: (!source)
                .then(|| self.page.as_ref().map(|p| p.projection.revision()))
                .flatten(),
        };
        if let Some((old, result)) = self.format_buttons.get() {
            if old == stamp {
                return result;
            }
        }
        let surface = if source {
            Some(FormatSurface::Source)
        } else {
            self.page
                .as_ref()
                .map(|page| FormatSurface::Visual(&page.projection))
        };
        let result = surface.map_or_else(FormatButtons::default, |surface| {
            FormatButtons::for_selection(&self.editor, surface)
        });
        self.format_buttons.set(Some((stamp, result)));
        result
    }

    pub(super) fn toolbar_state(&self) -> ToolbarState {
        ToolbarState {
            mode: self.mode,
            #[cfg(feature = "editor-toolbar")]
            language: super::UI_LANGUAGE,
            read_only: self.editor.is_read_only(),
            blocked: self.blocked.is_some(),
            hovered: self.toolbar_hover.and_then(view::as_builtin),
            pressed: self.pressed_button.and_then(view::as_builtin),
            focused: self.toolbar_focus.and_then(view::as_builtin),
            #[cfg(feature = "editor-toolbar")]
            undo: self.history_available() && self.editor.can_undo(),
            #[cfg(feature = "editor-toolbar")]
            redo: self.history_available() && self.editor.can_redo(),
            #[cfg(feature = "editor-toolbar")]
            formats: self.formats(),
            #[cfg(feature = "editor-toolbar")]
            visual_typing: self.editor.visual_typing(),
        }
    }

    #[cfg(test)]
    pub(super) fn button(&mut self, button: Button) {
        // Tests enter through the same configured command dispatch as mouse or UIA.
        self.activate_control(view::builtin(button));
    }

    #[cfg(feature = "editor-toolbar")]
    pub(super) fn configured_toolbar(
        &self,
        width: f32,
    ) -> jade_markdown::editor::toolbar::ConfiguredToolbarLayout<'_> {
        jade_markdown::editor::toolbar::layout_configured_toolbar(
            width,
            self.toolbar_state(),
            &self.toolbar_config,
        )
    }

    fn toolbar_control_at(&self, viewport: Viewport) -> Option<ControlId> {
        if viewport.toolbar_height == 0. {
            return None;
        }
        #[cfg(feature = "editor-toolbar")]
        return self.configured_toolbar(viewport.width).hit(self.pointer);
        #[cfg(not(feature = "editor-toolbar"))]
        view::button_at(self.pointer, viewport.width, self.toolbar_state())
    }

    fn toolbar_control_enabled(&self, item: ControlId) -> bool {
        if self.toolbar_height() == 0. {
            return false;
        }
        #[cfg(feature = "editor-toolbar")]
        return self
            .configured_toolbar(self.viewport().map_or(530., |v| v.width))
            .action(item)
            .is_some();
        #[cfg(not(feature = "editor-toolbar"))]
        self.toolbar_state().enabled(item)
    }

    pub(super) fn activate_control(&mut self, item: ControlId) {
        #[cfg(not(feature = "editor-toolbar"))]
        if self.toolbar_control_enabled(item) {
            match item {
                Button::View => self.show_view_menu(),
                Button::SourceAt => self.switch(Mode::Source),
                Button::Open => self.open(),
                Button::Save => self.save(false),
                Button::ReadOnly => self.set_read_only(!self.editor.is_read_only()),
            }
        }
        #[cfg(feature = "editor-toolbar")]
        {
            use jade_markdown::editor::toolbar::{
                ConfiguredToolbarAction as Action, ToolbarAction as Tool,
            };
            let action = self
                .configured_toolbar(self.viewport().map_or(530., |v| v.width))
                .action(item);
            match action {
                Some(Action::Builtin(Tool::ViewMenu)) => self.show_view_menu(),
                Some(Action::Builtin(Tool::OpenOutline)) => self.show_outline(),
                Some(Action::Builtin(Tool::SetView(view))) => self.switch(view),
                Some(Action::Builtin(Tool::LocateSource)) => self.switch(Mode::Source),
                Some(Action::Builtin(Tool::OpenFile)) => self.open(),
                Some(Action::Builtin(Tool::SaveFile)) => self.save(false),
                Some(Action::Builtin(Tool::Undo)) => self.history(false),
                Some(Action::Builtin(Tool::Redo)) => self.history(true),
                Some(Action::Builtin(Tool::Format(command))) => self.format(command),
                Some(Action::Builtin(Tool::OverflowMenu)) => self.show_overflow_menu(),
                Some(Action::Builtin(Tool::ToggleReadOnly)) => {
                    self.set_read_only(!self.editor.is_read_only())
                }
                Some(Action::Custom(id)) => {
                    // This example reports the typed host action; applications
                    // can route the same identity to their own business code.
                    self.notice = format!("应用工具栏命令 {}", id.0);
                    #[cfg(test)]
                    self.custom_dispatch.push(id);
                    self.redraw();
                }
                None => {}
            }
        }
    }

    fn history_available(&self) -> bool {
        !self.editor.is_read_only()
            && self.preedit.is_none()
            && (self.mode == Mode::Visual || self.source_focused())
    }

    pub(super) fn history(&mut self, redo: bool) {
        if !self.history_available() {
            return;
        }
        let changed = if redo {
            self.editor.redo()
        } else {
            self.editor.undo()
        };
        if changed {
            if self.mode == Mode::Split {
                self.set_active(Target::Source);
            }
            self.changed();
        }
    }

    pub(super) fn result(&mut self, result: Result<bool, jade_markdown::editor::EditError>) {
        match result {
            Ok(true) => self.changed(),
            Ok(false) => {}
            Err(error) => {
                self.notice = if error == jade_markdown::editor::EditError::Unsupported {
                    "当前选区不适用该命令。复杂格式可在源码中修改。".into()
                } else {
                    error.to_string()
                };
                self.redraw();
            }
        }
    }

    fn visual_edit(
        &mut self,
        action: impl FnOnce(
            &VisualDocument,
            &mut Editor,
        ) -> Result<bool, jade_markdown::editor::EditError>,
    ) {
        if self.mode != Mode::Visual || !self.editable() {
            return;
        }
        let projection = self.ensure_visual_projection();
        let result = action(&projection, &mut self.editor);
        self.result(result);
    }

    fn structural_input(&mut self, action: VisualInput) {
        if self.editing_source() {
            match action {
                VisualInput::Enter | VisualInput::SoftBreak => self.insert("\n"),
                VisualInput::Backspace => self.delete(false),
                VisualInput::Outdent => {}
            }
        } else {
            self.visual_edit(|p, editor| p.apply_visual_input(editor, action));
        }
    }

    pub(super) fn insert(&mut self, text: &str) {
        if !self.editable() {
            return;
        }
        if self.editing_source() {
            let result = self.editor.insert_source(text);
            self.result(result);
        } else {
            self.visual_edit(|p, e| p.insert(e, text));
        }
    }

    pub(super) fn delete(&mut self, forward: bool) {
        if !self.editable() {
            return;
        }
        if self.editing_source() {
            let result = self.editor.delete_source(forward);
            self.result(result);
        } else {
            self.visual_edit(|p, e| p.delete(e, forward));
        }
    }

    #[cfg(test)]
    pub(super) fn format_available(&self, command: MarkdownCommand) -> bool {
        if self.preedit.is_some() || !self.editable() {
            return false;
        }
        if self.editing_source() {
            self.editor.can_format(FormatSurface::Source, command)
        } else {
            self.page.as_ref().is_some_and(|page| {
                self.editor
                    .can_format(FormatSurface::Visual(&page.projection), command)
            })
        }
    }

    pub(super) fn format(&mut self, command: MarkdownCommand) {
        if self.preedit.is_some() || !self.editable() {
            return;
        }
        if self.editing_source() {
            let result = self.editor.format(FormatSurface::Source, command);
            self.result(result);
        } else {
            self.notice.clear();
            self.visual_edit(|page, editor| editor.format(FormatSurface::Visual(page), command));
            // A caret format can change the checked tools without changing text.
            self.redraw();
        }
    }

    pub(super) fn copy_value(&self) -> Option<String> {
        if self.source_focused() {
            return self
                .editor
                .copy_selection(ClipboardSurface::Source)
                .ok()
                .flatten();
        }
        let page = self.page.as_ref()?;
        let (a, b) = self.rich_selection()?;
        self.editor
            .copy_rendered_selection(&page.projection, jade_markdown::TextSelection::new(a, b))
            .ok()
            .flatten()
    }

    pub(super) fn copy(&mut self) -> bool {
        let Some(text) = self.copy_value() else {
            return false;
        };
        let result = clipboard::copy_text(self.hwnd, &text);
        self.notice = match &result {
            Ok(()) => "Copied selection.".into(),
            Err(e) => e.to_string(),
        };
        self.redraw();
        result.is_ok()
    }

    pub(super) fn cut(&mut self) {
        let hwnd = self.hwnd;
        self.cut_with(|text| clipboard::copy_text(hwnd, text));
    }

    pub(super) fn cut_with(&mut self, write: impl FnOnce(&str) -> std::io::Result<()>) -> bool {
        if !self.editable() || self.preedit.is_some() {
            return false;
        }
        let prepared = if self.editing_source() {
            self.editor.prepare_cut(ClipboardSurface::Source)
        } else {
            let projection = self.ensure_visual_projection();
            self.editor
                .prepare_cut(ClipboardSurface::Visual(&projection))
        };
        let cut = match prepared {
            Ok(Some(cut)) => cut,
            Ok(None) => return false,
            Err(error) => {
                self.result(Err(error));
                return false;
            }
        };
        if let Err(error) = write(cut.text()) {
            self.notice = error.to_string();
            self.redraw();
            return false;
        }
        let result = self.editor.commit_cut(cut);
        let changed = matches!(result, Ok(true));
        self.result(result);
        if changed {
            self.notice = "Cut selection.".into();
        }
        changed
    }

    pub(super) fn paste(&mut self) {
        if !self.editable() || self.preedit.is_some() {
            return;
        }
        match clipboard::paste_text(self.hwnd) {
            Ok(text) => self.paste_value(&text),
            Err(error) => {
                self.notice = error.to_string();
                self.redraw();
            }
        }
    }

    pub(super) fn paste_value(&mut self, text: &str) {
        if !self.editable() || self.preedit.is_some() {
            return;
        }
        if self.editing_source() {
            let result = self.editor.paste_text(ClipboardSurface::Source, text);
            self.result(result);
        } else {
            self.visual_edit(|projection, editor| {
                editor.paste_text(ClipboardSurface::Visual(projection), text)
            });
        }
    }

    pub(super) fn select_everything(&mut self) {
        if self.source_focused() || self.mode == Mode::Visual {
            let _ = self.editor.select_all();
            self.blocked = None;
            if self.mode == Mode::Visual {
                self.preview_selection = None;
            }
        } else if self.rendered_read_only() {
            self.preview_selection = self
                .page
                .as_ref()
                .and_then(|p| {
                    p.projection
                        .all_rendered_selection(&self.editor)
                        .ok()
                        .flatten()
                })
                .map(|r| (r.anchor, r.focus));
        }
        self.redraw();
    }

    fn set_caret(&mut self, focus: usize, extend: bool) {
        let anchor = if extend {
            self.editor.selection().anchor
        } else {
            focus
        };
        if self
            .editor
            .set_selection(Selection { anchor, focus })
            .is_ok()
        {
            self.reveal = Some(focus);
            self.redraw();
        }
    }

    fn source_word_edge(&self, forward: bool) -> usize {
        use unicode_segmentation::UnicodeSegmentation;
        let start = self.editor.editable_start();
        let text = &self.editor.source()[start..];
        let at = self.editor.selection().focus - start;
        let next = if forward {
            text[at..]
                .split_word_bound_indices()
                .find(|(_, word)| !word.trim().is_empty())
                .map_or(text.len(), |(i, word)| at + i + word.len())
        } else {
            text[..at]
                .split_word_bound_indices()
                .rev()
                .find(|(_, word)| !word.trim().is_empty())
                .map_or(0, |(i, _)| i)
        };
        start + next
    }

    fn delete_source_word(&mut self, forward: bool) {
        let s = self.editor.selection();
        if !s.range().is_empty() {
            self.delete(forward);
            return;
        }
        let other = self.source_word_edge(forward);
        let range = other.min(s.focus)..other.max(s.focus);
        let after = Selection::caret(range.start);
        let result = self
            .editor
            .replace(self.editor.revision(), range, "", after);
        self.result(result);
    }

    fn horizontal(&mut self, forward: bool, word: bool, extend: bool) {
        let s = self.editor.selection();
        let range = s.range();
        let next = if !extend && !range.is_empty() {
            Some(if forward { range.end } else { range.start })
        } else if self.editing_source() {
            let start = self.editor.editable_start();
            let text = &self.editor.source()[start..];
            let at = s.focus - start;
            if word {
                Some(self.source_word_edge(forward))
            } else {
                adjacent_grapheme(text, at, forward).map(|p| start + p)
            }
        } else {
            self.page
                .as_ref()
                .filter(|p| p.projection.revision() == self.editor.revision())
                .and_then(|p| p.projection.step(s.focus, forward))
        };
        if let Some(next) = next {
            self.set_caret(next, extend);
        }
    }

    fn vertical(&mut self, amount: f32, extend: bool) {
        let target = self.active;
        let geometry = match target {
            Target::Source => self.source_page.as_ref().and_then(|p| {
                Some((
                    Self::source_caret(p, self.editor.selection().focus)?,
                    p.layout()?,
                    p.theme.body.line,
                ))
            }),
            Target::Rich => self.page.as_ref().and_then(|p| {
                Some((
                    self.rich_caret(self.editor.selection().focus)?,
                    p.layout()?,
                    p.theme.body.line,
                ))
            }),
        };
        if let Some((caret, layout, line)) = geometry {
            let dy = if amount.abs() == 1. {
                amount * line
            } else {
                amount
            };
            let hit = layout.hit([caret.left, (caret.center_y() + dy).max(0.)]);
            if let Some(at) = hit.and_then(|p| self.text_at(target, p, false)) {
                self.set_caret(at, extend);
            }
        }
    }

    pub(super) fn line_edge(&mut self, end: bool, whole: bool, extend: bool) {
        if !self.editing_source() {
            let next = self
                .page
                .as_ref()
                .filter(|page| {
                    self.mode == Mode::Visual
                        && page.projection.revision() == self.editor.revision()
                })
                .and_then(|page| {
                    if whole {
                        let eof = self.editor.source().len();
                        if end
                            && page
                                .projection
                                .trailing_blank_slot(&self.editor, eof)
                                .is_some()
                        {
                            return Some(eof);
                        }
                        return page.projection.document_edge(end);
                    }
                    let line = self.rich_caret(self.editor.selection().focus)?;
                    let hit = page
                        .layout()?
                        .hit([if end { page.width } else { 0. }, line.center_y()])?;
                    self.text_at(Target::Rich, hit, end)
                });
            if let Some(next) = next {
                self.set_caret(next, extend);
            }
            return;
        }
        let next = if whole {
            Some(if end {
                self.editor.source().len()
            } else {
                self.editor.editable_start()
            })
        } else {
            self.source_page
                .as_ref()
                .filter(|p| p.projection.revision() == self.editor.revision())
                .and_then(|p| {
                    p.projection.line_range(
                        p.projection
                            .position_at(self.editor.selection().focus)?
                            .block,
                    )
                })
                .map(|r| if end { r.end } else { r.start })
        };
        if let Some(at) = next {
            self.set_caret(at, extend);
        }
    }

    pub(super) fn read_navigation(&mut self, key: NamedKey) -> bool {
        if !self.editor.is_read_only()
            && !(self.active == Target::Rich && self.mode.rich_read_only())
        {
            return false;
        }
        let pane = self.active;
        let step = self.viewport().map_or(320., |v| {
            let area = if pane == Target::Source {
                v.source.unwrap_or(v.area)
            } else {
                v.area
            };
            area.height() * 0.9
        });
        match key {
            NamedKey::ArrowUp => self.scroll_by(pane, -32.),
            NamedKey::ArrowDown => self.scroll_by(pane, 32.),
            NamedKey::PageUp => self.scroll_by(pane, -step),
            NamedKey::PageDown => self.scroll_by(pane, step),
            NamedKey::Home => self.scroll_by(pane, -self.pane_scroll(pane)),
            NamedKey::End => {
                self.reveal = None;
                self.scroll_to_end = Some(pane);
                self.redraw();
            }
            _ => return false,
        }
        true
    }

    pub(super) fn scroll_by(&mut self, target: Target, dy: f32) {
        self.reveal = None;
        self.scroll_to_end = None;
        self.outline_jump = None;
        let wanted = match target {
            Target::Source => &mut self.source_scroll,
            Target::Rich => &mut self.rich_scroll,
        };
        let next = (*wanted + dy).max(0.);
        if !dy.is_finite() || (next - *wanted).abs() < 0.01 {
            return;
        }
        *wanted = next;
        self.request_scroll_sync(target);
        self.drag_after_scroll = matches!(self.drag, Some(Drag::Edit(p, _)) if p == target)
            || matches!(self.drag, Some(Drag::Preview(_)) if target == Target::Rich);
        self.redraw();
    }

    pub(super) fn set_toolbar_focus(&mut self, button: Option<ControlId>) {
        if self.toolbar_focus != button {
            self.context_epoch = self.context_epoch.wrapping_add(1);
            self.toolbar_focus = button;
            self.clear_caret();
            if let Some(window) = &self.window {
                window.set_ime_allowed(button.is_none() && self.editable());
            }
            if button.is_none() {
                self.focus_accessible_document();
            }
            self.redraw();
        }
    }

    #[cfg(not(feature = "editor-toolbar"))]
    fn toolbar_navigation(&self) -> Vec<Button> {
        let state = self.toolbar_state();
        let width = self.viewport().map_or(530., |v| v.width);
        view::buttons(width, state)
            .into_iter()
            .map(|(button, _)| button)
            .filter(|&button| state.enabled(button))
            .collect()
    }

    fn toolbar_target(&self, current: Option<ControlId>, key: NamedKey) -> Option<ControlId> {
        #[cfg(feature = "editor-toolbar")]
        {
            use jade_markdown::editor::toolbar::FocusMove;
            let width = self.viewport().map_or(530., |v| v.width);
            return self.configured_toolbar(width).focus_target(
                current,
                match key {
                    NamedKey::ArrowLeft => FocusMove::Previous,
                    NamedKey::ArrowRight => FocusMove::Next,
                    NamedKey::End => FocusMove::Last,
                    _ => FocusMove::First,
                },
            );
        }
        #[cfg(not(feature = "editor-toolbar"))]
        {
            let enabled = self.toolbar_navigation();
            if enabled.is_empty() {
                return None;
            }
            let old = enabled
                .iter()
                .position(|&button| Some(button) == current)
                .unwrap_or(0);
            let next = match key {
                NamedKey::ArrowLeft => (old + enabled.len() - 1) % enabled.len(),
                NamedKey::ArrowRight => (old + 1) % enabled.len(),
                NamedKey::End => enabled.len() - 1,
                _ => 0,
            };
            Some(enabled[next])
        }
    }

    pub(super) fn toolbar_key(&mut self, key: NamedKey) -> bool {
        if self.preedit.is_some() || self.toolbar_height() == 0. {
            return false;
        }
        if key == NamedKey::F10 {
            let next = self
                .toolbar_focus
                .is_none()
                .then(|| self.toolbar_target(None, NamedKey::Home))
                .flatten();
            self.set_toolbar_focus(next);
            return true;
        }
        let Some(current) = self.toolbar_focus else {
            return false;
        };
        match key {
            NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::Home | NamedKey::End => {
                self.set_toolbar_focus(self.toolbar_target(Some(current), key));
            }
            NamedKey::Enter | NamedKey::Space | NamedKey::ArrowDown => {
                self.activate_control(current);
            }
            NamedKey::Tab | NamedKey::Escape => self.set_toolbar_focus(None),
            _ => return false,
        }
        true
    }

    pub(super) fn keyboard(&mut self, key: KeyEvent) {
        if key.state == ElementState::Pressed {
            self.key_pressed(key.logical_key, key.text.as_deref());
        }
    }

    pub(super) fn key_pressed(&mut self, key: Key, text: Option<&str>) {
        if key == Key::Named(NamedKey::ContextMenu)
            || (key == Key::Named(NamedKey::F10) && self.mods.shift_key())
        {
            self.show_context_menu(ContextMenuTrigger::Keyboard);
            return;
        }
        if key == Key::Named(NamedKey::F6)
            || (self.mods.alt_key()
                && !self.mods.control_key()
                && matches!(&key, Key::Character(ch) if ch.eq_ignore_ascii_case("v")))
        {
            self.show_view_menu();
            return;
        }
        if self.preedit.is_some() {
            return;
        }
        if !self.mods.control_key() && !self.mods.alt_key() {
            if let Key::Named(named) = key.clone() {
                if self.toolbar_key(named) {
                    return;
                }
            }
        }
        #[cfg(feature = "editor-toolbar")]
        if self.mods.alt_key()
            && !self.mods.control_key()
            && matches!(&key, Key::Character(ch) if ch.eq_ignore_ascii_case("m"))
        {
            self.show_overflow_menu();
            return;
        }
        // Toolbar keystrokes never insert text into an unfocused canvas.
        if self.toolbar_focus.is_some() {
            return;
        }
        if key == Key::Named(NamedKey::Escape) && !self.editor.visual_typing().is_empty() {
            self.editor.clear_visual_typing();
            self.redraw();
            return;
        }
        let ctrl = self.mods.control_key() && !self.mods.alt_key();
        let shift = self.mods.shift_key();
        if ctrl {
            if let Key::Character(ch) = &key {
                match ch.to_ascii_lowercase().as_str() {
                    "1" => self.switch(Mode::Visual),
                    "2" => self.switch(Mode::Source),
                    "3" => self.switch(Mode::Split),
                    "l" if shift => self.set_read_only(!self.editor.is_read_only()),
                    "s" => self.save(shift),
                    "o" if shift => self.show_outline(),
                    "o" => self.open(),
                    "z" => self.dispatch_edit_action(if shift {
                        EditorAction::Redo
                    } else {
                        EditorAction::Undo
                    }),
                    "y" => self.dispatch_edit_action(EditorAction::Redo),
                    "c" => self.dispatch_edit_action(EditorAction::Copy),
                    "x" => self.dispatch_edit_action(EditorAction::Cut),
                    "v" => self.dispatch_edit_action(EditorAction::Paste),
                    "b" => self.format(MarkdownCommand::Bold),
                    "i" => self.format(MarkdownCommand::Italic),
                    "k" => self.format(MarkdownCommand::Link),
                    "a" => self.dispatch_edit_action(EditorAction::SelectAll),
                    _ => {}
                }
                return;
            }
        }
        // In Split, keyboard navigation can move between the two canvas panes without hitting the mouse.
        if self.mode == Mode::Split
            && key == Key::Named(NamedKey::Tab)
            && (ctrl || shift || self.active == Target::Rich)
        {
            self.set_active(if self.active == Target::Source {
                Target::Rich
            } else {
                Target::Source
            });
            self.redraw();
            return;
        }
        if !self.editable() {
            if let Key::Named(named) = key {
                self.read_navigation(named);
            }
            return;
        }
        match key {
            Key::Named(NamedKey::Backspace) if !ctrl && !self.mods.alt_key() => {
                self.structural_input(VisualInput::Backspace)
            }
            Key::Named(NamedKey::Delete) if !ctrl => self.delete(true),
            Key::Named(NamedKey::Backspace | NamedKey::Delete) if self.editing_source() => {
                self.delete_source_word(key == Key::Named(NamedKey::Delete))
            }
            Key::Named(NamedKey::Enter) if !ctrl && !self.mods.alt_key() => {
                self.structural_input(if shift {
                    VisualInput::SoftBreak
                } else {
                    VisualInput::Enter
                });
            }
            Key::Named(NamedKey::Tab) if self.editing_source() && !ctrl => self.insert("\t"),
            Key::Named(NamedKey::Tab) if shift && !ctrl && !self.mods.alt_key() => {
                self.structural_input(VisualInput::Outdent);
            }
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) => {
                self.horizontal(key == Key::Named(NamedKey::ArrowRight), ctrl, shift)
            }
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) => self.vertical(
                if key == Key::Named(NamedKey::ArrowUp) {
                    -1.
                } else {
                    1.
                },
                shift,
            ),
            Key::Named(NamedKey::Home | NamedKey::End) => {
                self.line_edge(key == Key::Named(NamedKey::End), ctrl, shift)
            }
            Key::Named(NamedKey::PageUp | NamedKey::PageDown) => {
                let height = self.viewport().map_or(350., |v| v.area.height());
                let amount = if key == Key::Named(NamedKey::PageUp) {
                    -height
                } else {
                    height
                };
                self.vertical(amount, shift);
            }
            _ if !ctrl => {
                if let Some(text) =
                    text.filter(|s| !s.is_empty() && s.chars().all(|c| !c.is_control()))
                {
                    self.insert(&text);
                }
            }
            _ => {}
        }
    }

    pub(super) fn ime(&mut self, event: Ime) {
        if !self.editable() {
            return;
        }
        match event {
            Ime::Preedit(marked, _) => {
                self.preedit = (!marked.is_empty()).then_some(marked);
                self.redraw();
            }
            Ime::Commit(text) => {
                self.preedit = None;
                if !text.is_empty() {
                    self.insert(&text);
                }
            }
            Ime::Disabled => {
                self.preedit = None;
                self.redraw();
            }
            Ime::Enabled => {}
        }
    }
}
