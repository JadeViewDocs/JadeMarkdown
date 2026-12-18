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
        ClipboardSurface, EditError, Editor, EditorCommand, EditorCommandError, EditorCommandOutcome,
        FormatSurface, MarkdownCommand, Selection, VisualDocument,
        VisualInput, VisualPosition, adjacent_grapheme,
        context_menu::{ContextMenuTrigger, EditorAction},
    },
    platform::windows::clipboard,
};
use std::{sync::OnceLock, time::Instant};
use winit::{
    event::{ElementState, KeyEvent},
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
    pending: jade_markdown::editor::VisualTyping,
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

    fn layout_hit(&self, target: Target, layout: &jade_markdown::Layout, point: [f32; 2]) -> Option<TextPosition> {
        if target == Target::Rich && self.mode == Mode::Visual {
            layout.editor_table_cell_hit(point)
                .or_else(|| layout.editor_code_hit(point))
                .or_else(|| layout.hit(point))
        } else {
            layout.hit(point)
        }
    }

    pub(super) fn hit(&self, target: Target) -> Option<TextPosition> {
        let (layout, area, offset) = self.committed_pane(target)?;
        let point = view::document_point(area, self.pointer, offset)?;
        let hit = self.layout_hit(target, layout, point)?;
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
        match target {
            Target::Source => self.source_page.as_ref()?.projection.source_at(
                VisualPosition::from_reader(hit, 0)?,
                trailing,
            ),
            Target::Rich => {
                let page = self.page.as_ref()?;
                // Semantic selections can name offscreen cells and code lines
                // before their geometry exists. The projection proves the
                // storage range; the pointer path checks painted bounds.
                page.projection.table_source_hit(&self.editor, hit, trailing)
                    .or_else(|| page.projection.code_source_hit(&self.editor, hit, trailing))
                    .or_else(|| page.projection.source_at(VisualPosition::from_reader(hit, 0)?, trailing))
            }
        }
    }

    pub(super) fn pointer_text_at(&self, target: Target, hit: TextPosition) -> Option<usize> {
        if target == Target::Rich && self.mode == Mode::Visual {
            let page = self.page.as_ref()?;
            let layout = page.layout()?;
            let cell = layout.editor_table_cell_bounds(hit);
            if let Some(bounds) = cell.or_else(|| layout.editor_code_body_bounds(hit)) {
                let (_, area, scroll) = self.committed_pane(target)?;
                let [x, y] = view::document_point(area, self.pointer, scroll)?;
                if !(bounds.left..bounds.right).contains(&x) || !(bounds.top..bounds.bottom).contains(&y) {
                    return None;
                }
                return if cell.is_some() {
                    page.projection.table_source_hit(&self.editor, hit, false)
                } else {
                    page.projection.code_source_hit(&self.editor, hit, false)
                };
            }
            page.projection.editable_source_hit(VisualPosition::from_reader(hit, 0)?, false)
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
                    .or_else(|| self.visual_blank_hit(target))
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
        self.click_sequence.moved([x as f32, y as f32]);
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
        self.editor.end_typing_group();
        let Some(v) = self.viewport() else {
            return;
        };
        if let Some(button) = self.toolbar_control_at(v) {
            self.click_sequence.clear();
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
            self.click_sequence.clear();
            return;
        }
        if let Some(hit) = self.hit(target) {
            if target == Target::Rich && self.rendered_read_only() {
                self.focus_accessible_pointer(hit, v.scale);
            }
            if self.select_repeated_click(target, hit) {
                return;
            }
            if self.rendered_read_only() && target == Target::Rich {
                if self.mode == Mode::Visual {
                    if let Some(at) = self.text_at(target, hit, false) {
                        self.point_source(target, at);
                    } else {
                        self.preview_selection = Some((hit, hit));
                        self.drag = Some(Drag::Preview(hit));
                        self.blocked = self.protected_rendered_caret(hit);
                    }
                } else {
                    self.preview_selection = Some((hit, hit));
                    self.drag = Some(Drag::Preview(hit));
                }
            } else if let Some(source) = self.pointer_text_at(target, hit) {
                self.point_source(target, source);
            } else if self.mode == Mode::Visual {
                self.preview_selection = Some((hit, hit));
                self.drag = Some(Drag::Preview(hit));
                self.blocked = self.protected_rendered_caret(hit)
                    .or(Some(self.editor.selection().focus));
                self.notice = "此内容暂不支持直接编辑，可切换到源码。".into();
            }
        } else if let Some(edge) = self.visual_blank_hit(target) {
            self.click_sequence.clear();
            self.point_source(target, edge);
            self.reveal = Some(edge);
        }
        self.redraw();
    }

    fn visual_blank_hit(&self, target: Target) -> Option<usize> {
        if target != Target::Rich || self.mode != Mode::Visual || self.editor.is_read_only() {
            return None;
        }
        let (layout, area, scroll) = self.committed_pane(target)?;
        let page = self.page.as_ref()?;
        let [x, y] = view::document_point(area, self.pointer, scroll)?;
        // Exclude the outside gutters; the toolbar, footer, divider and any
        // painted scrollbar are already excluded by the normal click path.
        if !(page.theme.margin * 0.5..area.width() - page.theme.margin * 0.5).contains(&x) {
            return None;
        }
        let start = self.editor.editable_start();
        let end = self.editor.source().len();
        if let Some(first) = layout.block_bounds(0) {
            if y < first.start {
                // Use the first editable glyph edge, not a heading/list marker
                // at the start of its raw source. Do not jump past a protected block.
                return page.projection
                    .editable_source_hit(VisualPosition { block: 0, utf16: 0 }, false)
                    .filter(|&at| page.projection.accepts_source_selection(&self.editor, Selection::caret(at)));
            }
        } else if page.ready() && self.editor.source()[start..].trim().is_empty() {
            let first_row = self.visual_tail_caret(start)?;
            return Some(if y < first_row.bottom { start } else { end });
        }
        let next = layout.block_at(y);
        if let Some(previous) = next.checked_sub(1).and_then(|i| layout.block_bounds(i)) {
            if layout.block_top(next).is_some_and(|top| y >= previous.end && y < top) {
                return page.projection.blank_caret_between_blocks(&self.editor, next);
            }
        }
        // content_bottom() alone only describes the measured prefix until the
        // layout job finishes. It must never send an early click to raw EOF.
        if page.ready() && y >= layout.content_bottom()
            && (page.projection.trailing_blank_slot(&self.editor, end).is_some()
                || page.projection.accepts_source_selection(&self.editor, Selection::caret(end)))
        {
            return Some(end);
        }
        None
    }

    pub(super) fn protected_rendered_caret(&self, hit: TextPosition) -> Option<usize> {
        let page = self.page.as_ref()
            .filter(|page| page.projection.revision() == self.editor.revision())?;
        page.projection.source_target_at(&self.editor, hit).map(|target| target.caret)
            .or_else(|| page.projection.source_range(hit.block()).map(|raw| raw.start))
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
        let Some(surface) = self
            .editor_command_context(self.active, false)
            .format_surface(&self.editor)
        else {
            return FormatButtons::default();
        };
        let source = matches!(surface, FormatSurface::Source);
        let stamp = FormatStamp {
            revision: self.editor.revision(),
            selection: self.editor.selection(),
            source,
            pending: self.editor.visual_typing(),
            projection: (!source)
                .then(|| self.page.as_ref().map(|p| p.projection.revision()))
                .flatten(),
        };
        if let Some((old, result)) = self.format_buttons.get() {
            if old == stamp {
                return result;
            }
        }
        let result = FormatButtons::for_selection(&self.editor, surface);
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
            undo: self.history_available(false),
            #[cfg(feature = "editor-toolbar")]
            redo: self.history_available(true),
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

    fn history_available(&self, redo: bool) -> bool {
        self.editor_command_context(self.active, false)
            .history_available(&self.editor, redo)
    }

    pub(super) fn history(&mut self, redo: bool) {
        let command = if redo { EditorCommand::Redo } else { EditorCommand::Undo };
        let ticket = self.editor.interaction_token();
        // History does not require layout, even when a Visual hit is protected.
        let context = self.editor_command_context_for(self.active, false, None);
        if matches!(
            self.editor.execute_command(&ticket, context, command),
            Ok(EditorCommandOutcome::DocumentChanged)
        ) {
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
                self.notice = match error {
                    jade_markdown::editor::EditError::Unsupported => {
                        "当前选区不适用该命令。复杂格式可在源码中修改。".into()
                    }
                    jade_markdown::editor::EditError::HistoryBudgetExceeded => {
                        "本次修改超出撤销历史上限（4 MiB），文档未改动。".into()
                    }
                    _ => error.to_string(),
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
                VisualInput::Indent | VisualInput::Outdent => {}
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

    fn type_text(&mut self, text: &str) {
        static START: OnceLock<Instant> = OnceLock::new();
        let now = START.get_or_init(Instant::now).elapsed();
        #[cfg(test)]
        let now = self.typing_test_time.unwrap_or(now);
        if self.editing_source() {
            let result = self.editor.type_source(text, now);
            self.result(result);
        } else {
            self.visual_edit(|projection, editor| projection.type_text(editor, text, now));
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
        self.editor_command_context(self.active, false)
            .format_available(&self.editor, command)
    }
    pub(super) fn format(&mut self, command: MarkdownCommand) {
        if self.preedit.is_some() || !self.editable() {
            return;
        }
        let visual = !self.editing_source();
        if visual {
            self.notice.clear();
        }
        let projection = visual.then(|| self.ensure_visual_projection());
        let context = self.editor_command_context_for(self.active, false, projection.as_deref());
        let ticket = self.editor.interaction_token();
        let result = self.editor.execute_command(&ticket, context, EditorCommand::Format(command));
        let legacy = match result {
            Ok(EditorCommandOutcome::DocumentChanged) => Ok(true),
            Ok(_) => Ok(false),
            Err(EditorCommandError::Stale) => Err(EditError::Stale),
            Err(EditorCommandError::ReadOnly) => Err(EditError::ReadOnly),
            Err(EditorCommandError::HistoryBudgetExceeded) => Err(EditError::HistoryBudgetExceeded),
            Err(EditorCommandError::InvalidBoundary) => Err(EditError::InvalidBoundary),
            Err(_) => Err(EditError::Unsupported),
        };
        self.result(legacy);
        if visual {
            // A caret format can change the checked tools without changing text.
            self.redraw();
        }
    }
    #[cfg(test)]
    pub(super) fn copy_value(&self) -> Option<String> {
        self.copy_value_from(self.active)
    }

    pub(super) fn copy_value_from(&self, target: Target) -> Option<String> {
        if target == Target::Source {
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
        self.copy_from(self.active)
    }

    pub(super) fn copy_from(&mut self, target: Target) -> bool {
        let Some(text) = self.copy_value_from(target) else {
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
            self.select_all_preview();
        }
        self.redraw();
    }

    pub(super) fn select_all_preview(&mut self) {
        self.preview_selection = self.page.as_ref()
            .and_then(|p| p.projection.all_rendered_selection(&self.editor).ok().flatten())
            .map(|r| (r.anchor, r.focus));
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

    fn horizontal(&mut self, forward: bool, word: bool, extend: bool) {
        let s = self.editor.selection();
        let range = s.range();
        let word_edge = word
            .then(|| self.directional_word(s.focus, forward))
            .flatten()
            .filter(|&next| next != s.focus);
        let next = if !extend && !range.is_empty() {
            Some(if forward { range.end } else { range.start })
        } else if word_edge.is_some() {
            word_edge
        } else if self.editing_source() {
            let start = self.editor.editable_start();
            let text = &self.editor.source()[start..];
            adjacent_grapheme(text, s.focus - start, forward).map(|p| start + p)
        } else {
            self.page
                .as_ref()
                .filter(|p| p.projection.revision() == self.editor.revision())
                .and_then(|p| {
                    if p.projection.table_position_at(&self.editor, s.focus).is_some() {
                        p.projection.step_table_cell(&self.editor, s.focus, forward)
                    } else if p.projection.code_position_at(&self.editor, s.focus).is_some() {
                        p.projection.step_code_body(&self.editor, s.focus, forward)
                    } else {
                        p.projection.step(s.focus, forward)
                    }
                })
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
                let at = self.editor.selection().focus;
                let caret = self.rich_caret(at)?;
                let line = if p.projection.code_position_at(&self.editor, at).is_some() {
                    p.theme.code.line
                } else {
                    p.theme.body.line
                };
                Some((caret, p.layout()?, line))
            }),
        };
        if let Some((caret, layout, line)) = geometry {
            if amount.abs() == 1. {
                let focus = self.editor.selection().focus;
                let position = match target {
                    Target::Source => self.source_page.as_ref()
                        .and_then(|page| page.projection.position_at(focus)?.reader_position(0)),
                    Target::Rich => self.rich_position_at(focus),
                };
                let measured = position
                    .and_then(|p| layout.editor_adjacent_row(p, caret, amount > 0.))
                    .and_then(|hit| self.text_at(target, hit, amount > 0.));
                if let Some(at) = measured.filter(|&at| at != focus) {
                    self.set_caret(at, extend);
                    return;
                }
            }
            let dy = if amount.abs() == 1. {
                amount * line
            } else {
                amount
            };
            let hit = self.layout_hit(target, layout, [caret.left, (caret.center_y() + dy).max(0.)]);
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
                    let at = self.editor.selection().focus;
                    let line = self.rich_caret(at)?;
                    let layout = page.layout()?;
                    let x = page.projection.table_position_at(&self.editor, at)
                        .and_then(|p| layout.editor_table_cell_bounds(p))
                        .or_else(|| layout.editor_code_body_bounds(self.rich_position_at(at)?))
                        .map_or(if end { page.width } else { 0. }, |cell| {
                            let inset = (cell.width() * 0.25).min(0.5);
                            if end { cell.right - inset } else { cell.left + inset }
                        });
                    let hit = self.layout_hit(Target::Rich, layout, [x, line.center_y()])?;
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

    pub(super) fn tab_visual_cell(&mut self, backward: bool) -> bool {
        if self.mode != Mode::Visual || !self.editable() {
            return false;
        }
        let page = self.ensure_visual_projection();
        let at = self.editor.selection().focus;
        if page.table_position_at(&self.editor, at).is_none() {
            return false;
        }
        match page.tab_table_cell(&mut self.editor, backward) {
            Ok(true) => {
                self.preview_selection = None;
                self.notice.clear();
                self.reveal = Some(self.editor.selection().focus);
                self.redraw();
            }
            Ok(false) => {
                if let Some(outside) = page.table_exit_position(&self.editor, at, backward) {
                    self.set_caret(outside, false);
                } else {
                    let edge = if backward { NamedKey::End } else { NamedKey::Home };
                    let control = (self.toolbar_height() > 0.)
                        .then(|| self.toolbar_target(None, edge))
                        .flatten();
                    self.set_toolbar_focus(control);
                    if control.is_none() {
                        // A table-only document without a toolbar still lets
                        // Tab leave the editing cell; no row is synthesized.
                        self.editor.end_typing_group();
                        self.blocked = Some(at);
                        self.clear_caret();
                        self.focus_accessible_document();
                        self.redraw();
                    }
                }
            }
            Err(error) => self.result(Err(error)),
        }
        true
    }

    pub(super) fn tab_visual_code(&mut self, backward: bool) -> bool {
        if backward || self.mode != Mode::Visual || !self.editable() {
            return false;
        }
        let page = self.ensure_visual_projection();
        if page.code_position_at(&self.editor, self.editor.selection().focus).is_none() {
            return false;
        }
        self.insert("\t");
        true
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
            self.editor.end_typing_group();
            self.context_epoch = self.context_epoch.wrapping_add(1);
            self.toolbar_focus = button;
            self.clear_caret();
            self.sync_ime();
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
        self.click_sequence.clear();
        use super::find_panel::FindAction;
        if self.mods.control_key() && !self.mods.alt_key() {
            if let Key::Character(ch) = &key {
                if ch.eq_ignore_ascii_case("f") || ch.eq_ignore_ascii_case("h") {
                    self.show_find(ch.eq_ignore_ascii_case("h"));
                    return;
                }
            }
        }
        if self.find.is_open() {
            match key {
                Key::Named(NamedKey::Escape) => {
                    self.find_action(FindAction::Close);
                    return;
                }
                Key::Named(NamedKey::F3) => {
                    self.find_action(FindAction::Step(!self.mods.shift_key()));
                    return;
                }
                _ => {}
            }
        }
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
        // Only Ctrl+Tab switches Split panes. Plain Tab and Shift+Tab follow
        // editing/focus rules and must not silently jump into the preview.
        if self.mode == Mode::Split && key == Key::Named(NamedKey::Tab) && ctrl {
            self.set_active(if self.active == Target::Source {
                Target::Rich
            } else {
                Target::Source
            });
            self.redraw();
            return;
        }
        if key == Key::Named(NamedKey::Tab) && !ctrl && !self.mods.alt_key() {
            if self.editable() {
                self.tab_document(shift);
            } else {
                self.tab_focus(shift);
            }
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
            Key::Named(NamedKey::Backspace | NamedKey::Delete) if ctrl => {
                self.delete_word(key == Key::Named(NamedKey::Delete))
            }
            Key::Named(NamedKey::Enter) if !ctrl && !self.mods.alt_key() => {
                self.structural_input(if shift {
                    VisualInput::SoftBreak
                } else {
                    VisualInput::Enter
                });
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
                    self.type_text(text);
                }
            }
            _ => {}
        }
    }

}
