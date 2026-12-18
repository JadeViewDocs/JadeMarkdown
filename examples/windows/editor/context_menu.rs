//! Native context menu policy for the example host. The crate owns the public
//! request and action descriptors; only this adapter hit-tests the window panes.
use super::UI_LANGUAGE;
use super::{
    App, Mode, Target,
    object_properties::Properties,
    view::{self, Viewport},
};
#[cfg(not(test))]
use jade_markdown::platform::windows::editor_toolbar::{MenuItem, popup_grouped_menu};
use jade_markdown::{
    Event, Layout, Match, TextPosition, TextSelection,
    editor::{
        CommandContext, CommandPane, CommandState, EditorInteractionToken, Selection,
        VisualDocument, VisualHtmlObject, VisualObject, VisualObjectEdit, VisualObjectKind,
        VisualPosition, VisualTableEdit,
        context_menu::{
            ContextContent, ContextMenuDecision, ContextMenuRequested, ContextMenuState,
            ContextMenuTrigger, ContextObjectDetails, ContextPane, ContextSelection, ContextTarget,
            EditorAction, ScopedContextMenuRequested,
        },
    },
    platform::windows::{clipboard, shell},
    skia::{Contains, Point, Rect},
};
#[cfg(not(test))]
use std::num::NonZeroIsize;

pub(super) struct PendingContextMenu {
    pub(super) request: ContextMenuRequested,
    interaction: EditorInteractionToken,
    serial: u64,
    epoch: u64,
    mode: Mode,
    target: Target,
    owner: Target,
    selection: Selection,
    preview: Option<(jade_markdown::TextPosition, jade_markdown::TextPosition)>,
    target_bounds: Option<Rect>,
    hit_point: [f32; 2],
    table_cell: Option<TextPosition>,
    properties: Option<PropertyTarget>,
}

enum PropertyTarget {
    Object(VisualObject),
    Html {
        object: VisualHtmlObject,
        source: String,
    },
    Code {
        projection: std::sync::Arc<VisualDocument>,
        block: usize,
        language: String,
    },
}

impl PropertyTarget {
    #[cfg(not(test))]
    fn label(&self) -> &'static str {
        match self {
            Self::Object(object) if object.kind() == VisualObjectKind::Link => "链接属性…",
            Self::Object(_) => "图片属性…",
            Self::Code { .. } => "代码块语言…",
            Self::Html { .. } => "编辑 HTML 片段…",
        }
    }

    fn form(&self) -> Properties {
        match self {
            Self::Object(object) if object.kind() == VisualObjectKind::Link => Properties::Link {
                destination: object.destination().to_owned(),
            },
            Self::Object(object) => Properties::Image {
                alt: object.label().to_owned(),
                destination: object.destination().to_owned(),
                title: object.title().map(str::to_owned),
            },
            Self::Html { source, .. } => Properties::Html {
                source: source.clone(),
            },
            Self::Code { language, .. } => Properties::FencedCode {
                language: language.clone(),
            },
        }
    }

    fn same_hit(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(a), Self::Object(b)) => {
                a.kind() == b.kind() && a.source_range() == b.source_range()
            }
            (Self::Html { object: a, .. }, Self::Html { object: b, .. }) => {
                a.kind() == b.kind() && a.source_range() == b.source_range()
            }
            (Self::Code { block: a, .. }, Self::Code { block: b, .. }) => a == b,
            _ => false,
        }
    }
}

const TABLE_MENU: [(VisualTableEdit, &str); 6] = [
    (VisualTableEdit::InsertRowAbove, "在上方插入行"),
    (VisualTableEdit::InsertRowBelow, "在下方插入行"),
    (VisualTableEdit::DeleteRow, "删除此行"),
    (VisualTableEdit::InsertColumnLeft, "在左侧插入列"),
    (VisualTableEdit::InsertColumnRight, "在右侧插入列"),
    (VisualTableEdit::DeleteColumn, "删除此列"),
];

fn intersection(r: Rect, area: Rect) -> Option<Rect> {
    let clipped = Rect::from_ltrb(
        r.left.max(area.left),
        r.top.max(area.top),
        r.right.min(area.right),
        r.bottom.min(area.bottom),
    );
    (clipped.left < clipped.right && clipped.top < clipped.bottom).then_some(clipped)
}

fn merge(a: Rect, b: Rect) -> Rect {
    Rect::from_ltrb(
        a.left.min(b.left),
        a.top.min(b.top),
        a.right.max(b.right),
        a.bottom.max(b.bottom),
    )
}

impl App {
    pub(super) fn committed_pane(&self, target: Target) -> Option<(&Layout, Rect, f32)> {
        let shown = self
            .displayed
            .filter(|v| v.revision == self.editor.revision())?;
        match target {
            Target::Source => {
                let (generation, y) = shown.source?;
                let page = self
                    .source_page
                    .as_ref()
                    .filter(|p| p.generation == generation)?;
                Some((page.layout()?, shown.projection.source?, y))
            }
            Target::Rich => {
                let (generation, y) = shown.rich?;
                let page = self.page.as_ref().filter(|p| p.generation == generation)?;
                Some((page.layout()?, shown.projection.area, y))
            }
        }
    }

    fn menu_selection(&self, target: Target) -> Option<ContextSelection> {
        match target {
            Target::Source => {
                let selection = self.editor.selection();
                (!selection.range().is_empty()).then_some(ContextSelection::Source(selection))
            }
            Target::Rich => {
                let (a, b) = self.rich_selection()?;
                (a != b).then_some(ContextSelection::Visual(TextSelection::new(a, b)))
            }
        }
    }

    fn menu_selection_bounds(&self, target: Target, selection: ContextSelection) -> Option<Rect> {
        let (layout, area, y) = self.committed_pane(target)?;
        let (from, to) = match selection {
            ContextSelection::Source(selection) => {
                let s = &self.source_page.as_ref()?.projection;
                (
                    s.position_at(selection.anchor)?.reader_position(0)?,
                    s.position_at(selection.focus)?.reader_position(0)?,
                )
            }
            ContextSelection::Visual(selection) => (selection.anchor, selection.focus),
        };
        layout
            .visible_match_rects(&Match { from, to }, y..y + area.height())
            .into_iter()
            .filter_map(|r| intersection(r.with_offset((area.left, area.top - y)), area))
            .reduce(merge)
    }

    fn context_caret(&self, target: Target) -> Option<Rect> {
        let (layout, area, scroll) = self.committed_pane(target)?;
        let byte = self.editor.selection().focus;
        let rect = match target {
            Target::Source => Self::source_caret(self.source_page.as_ref()?, byte),
            Target::Rich if self.mode == Mode::Visual => self.rich_caret(byte),
            Target::Rich => {
                let (_, focus) = self.rich_selection()?;
                layout.selection_caret_line(focus, false)
            }
        }?;
        Some(rect.with_offset((area.left, area.top - scroll)))
    }

    fn menu_target(&self, target: Target, at: [f32; 2]) -> (ContextTarget, Option<Rect>) {
        if target == Target::Rich {
            if let Some((layout, area, scroll)) = self.committed_pane(target) {
                if let Some(point) = view::document_point(area, at, scroll) {
                    if let Some(link) = layout.link_tip(point) {
                        return (
                            ContextTarget::Link {
                                url: link.url.to_owned(),
                                can_open: shell::can_open_http(link.url),
                            },
                            Some(link.bounds),
                        );
                    }
                    if let Some(picture) = layout.picture_at(point) {
                        return (
                            ContextTarget::Image {
                                block: picture.index,
                            },
                            Some(picture.bounds),
                        );
                    }
                    // A failed image decode still paints its alt placeholder.
                    // Offer repair only on a glyph, not a nearby empty margin.
                    if let Some((at, _)) = layout.word_at(point) {
                        let block = at.block();
                        if self
                            .page
                            .as_ref()
                            .and_then(|p| p.projection.image_metadata(block))
                            .is_some()
                        {
                            return (ContextTarget::Image { block }, None);
                        }
                    }
                    if let Some(code) = layout
                        .code_blocks(point[1]..point[1] + 1.)
                        .find(|code| code.bounds.contains(Point::new(point[0], point[1])))
                    {
                        return (ContextTarget::Code { block: code.index }, Some(code.bounds));
                    }
                }
            }
        }
        (ContextTarget::Text, None)
    }

    pub(super) fn editor_command_context(
        &self,
        target: Target,
        has_text: bool,
    ) -> CommandContext<'_> {
        let document = self.page.as_ref().map(|page| page.projection.as_ref());
        self.editor_command_context_for(target, has_text, document)
    }

    pub(super) fn editor_command_context_for<'a>(
        &self,
        target: Target,
        has_text: bool,
        document: Option<&'a jade_markdown::editor::VisualDocument>,
    ) -> CommandContext<'a> {
        let pane = match (target, self.mode) {
            (Target::Source, _) => CommandPane::Source,
            (Target::Rich, Mode::Visual) => CommandPane::Visual {
                document,
                displayed_selection: self
                    .blocked
                    .is_some()
                    .then(|| {
                        self.preview_selection
                            .map(|(a, b)| TextSelection::new(a, b))
                    })
                    .flatten(),
            },
            (Target::Rich, _) => CommandPane::Preview {
                document,
                selection: self
                    .preview_selection
                    .map(|(a, b)| TextSelection::new(a, b)),
            },
        };
        CommandContext {
            pane,
            protected_hit: target == Target::Rich
                && self.mode == Mode::Visual
                && self.blocked.is_some(),
            composing: self.preedit.is_some(),
            clipboard_has_text: has_text,
        }
    }

    fn menu_properties(
        &self,
        target: Target,
        semantic: &ContextTarget,
        hit_point: [f32; 2],
    ) -> Option<PropertyTarget> {
        if target != Target::Rich || self.mode != Mode::Visual || self.editor.is_read_only() {
            return None;
        }
        let (layout, area, scroll) = self.committed_pane(target)?;
        let point = view::document_point(area, hit_point, scroll)?;
        let page = self.page.as_ref()?;
        let projection = &page.projection;
        // Only a painted fragment or a real table cell can name an HTML island.
        // Do not use the renderer's clamped nearest insertion hit on blank space.
        let html_hit = layout
            .editor_table_cell_hit(point)
            .map(TextPosition::block)
            .or_else(|| layout.picture_at(point).map(|picture| picture.index))
            .or_else(|| layout.word_at(point).map(|(at, _)| at.block()));
        if let Some((object, source)) = html_hit
            .and_then(|block| {
                projection
                    .html_object_at(&self.editor, block)
                    .ok()
                    .flatten()
            })
            .and_then(|object| {
                let source = object.raw(&self.editor).ok()?.to_owned();
                Some((object, source))
            })
        {
            return Some(PropertyTarget::Html { object, source });
        }
        match semantic {
            ContextTarget::Link { url, .. } if layout.link_at(point) == Some(url.as_str()) => {
                let object = projection
                    .object_at(&self.editor, layout.hit(point)?)
                    .ok()??;
                (object.kind() == VisualObjectKind::Link && object.destination() == url)
                    .then_some(PropertyTarget::Object(object))
            }
            ContextTarget::Image { block }
                if layout
                    .picture_at(point)
                    .is_some_and(|picture| picture.index == *block)
                    || layout
                        .word_at(point)
                        .is_some_and(|(at, _)| at.block() == *block) =>
            {
                let position = VisualPosition {
                    block: *block,
                    utf16: 0,
                }
                .reader_position(0)?;
                let object = projection.object_at(&self.editor, position).ok()??;
                (object.kind() == VisualObjectKind::Image && object.can_edit_label())
                    .then_some(PropertyTarget::Object(object))
            }
            ContextTarget::Code { block }
                if layout.code_blocks(point[1]..point[1] + 1.).any(|code| {
                    code.index == *block && code.bounds.contains(Point::new(point[0], point[1]))
                }) =>
            {
                let info = projection.code_info(&self.editor, *block).ok()?;
                Some(PropertyTarget::Code {
                    projection: projection.clone(),
                    block: *block,
                    language: info.split_whitespace().next().unwrap_or("").to_owned(),
                })
            }
            _ => None,
        }
    }

    fn menu_table_cell(
        &self,
        target: Target,
        trigger: ContextMenuTrigger,
        hit_point: [f32; 2],
    ) -> Option<TextPosition> {
        if target != Target::Rich || self.mode != Mode::Visual || self.editor.is_read_only() {
            return None;
        }
        let (layout, area, scroll) = self.committed_pane(target)?;
        match trigger {
            ContextMenuTrigger::Pointer => {
                layout.editor_table_cell_hit(view::document_point(area, hit_point, scroll)?)
            }
            ContextMenuTrigger::Keyboard => {
                let cell = self
                    .page
                    .as_ref()?
                    .projection
                    .table_position_at(&self.editor, self.editor.selection().focus)?;
                layout.editor_table_cell_bounds(cell).map(|_| cell)
            }
        }
    }

    fn table_menu_items(
        &self,
        menu: &PendingContextMenu,
    ) -> impl Iterator<Item = (VisualTableEdit, &'static str, bool)> + '_ {
        let table = menu.table_cell.zip(self.page.as_ref());
        TABLE_MENU.into_iter().filter_map(move |(action, label)| {
            let (cell, page) = table?;
            Some((
                action,
                label,
                page.projection
                    .can_apply_table_edit(&self.editor, cell, action),
            ))
        })
    }

    fn context_editable(&self, target: Target) -> bool {
        !self.editor.is_read_only()
            && (target == Target::Source || self.mode == Mode::Visual && self.blocked.is_none())
    }

    fn context_flags(&self, target: Target, has_text: bool) -> (CommandState, ContextMenuState) {
        let context = self.editor_command_context(target, has_text);
        let state = self.editor.command_state(context);
        let legacy = ContextMenuState {
            read_only: state.locked || matches!(context.pane, CommandPane::Preview { .. }),
            can_undo: state.edits.can_undo,
            can_redo: state.edits.can_redo,
            can_cut: state.edits.can_cut,
            can_copy: state.edits.can_copy,
            can_paste: state.edits.can_paste,
            can_delete: state.edits.can_delete_selection,
            can_select_all: state.edits.can_select_all,
        };
        (state, legacy)
    }
    pub(super) fn prepare_context_menu(
        &mut self,
        trigger: ContextMenuTrigger,
        has_text: bool,
    ) -> Option<PendingContextMenu> {
        if self.preedit.is_some() || self.divider_drag.is_some() || self.scroll_drag.is_some() {
            return None;
        }
        let v = self.viewport()?;
        let target = match trigger {
            ContextMenuTrigger::Pointer => self.area_at(v)?,
            ContextMenuTrigger::Keyboard if self.toolbar_focus.is_none() => self.active,
            ContextMenuTrigger::Keyboard => return None,
        };
        let area = area_for(v, target)?;
        let selection = self.menu_selection(target);
        let selection_bounds =
            selection.and_then(|range| self.menu_selection_bounds(target, range));
        let caret = self.context_caret(target);
        let (anchor, hit_point) = if trigger == ContextMenuTrigger::Pointer {
            (self.pointer, self.pointer)
        } else {
            let line = caret.or(selection_bounds);
            let [x, y] = line.map_or([area.left + 12., area.top + 12.], |r| {
                [r.left, r.bottom + 3.]
            });
            (
                [
                    x.clamp(area.left, area.right),
                    y.clamp(area.top, area.bottom),
                ],
                line.map_or([x, y], |r| [r.left, r.center_y()]),
            )
        };
        let (hit_target, target_bounds) = self.menu_target(target, hit_point);
        let properties = self.menu_properties(target, &hit_target, hit_point);
        let table_cell = if matches!(&properties, Some(PropertyTarget::Html { .. })) {
            None // HTML table structure is authored in the island draft, not Markdown grid commands.
        } else {
            self.menu_table_cell(target, trigger, hit_point)
        };
        let (_, edit_flags) = self.context_flags(target, has_text);
        self.context_epoch = self.context_epoch.wrapping_add(1);
        Some(PendingContextMenu {
            request: ContextMenuRequested {
                trigger,
                content: if target == Target::Source {
                    ContextContent::Source
                } else {
                    ContextContent::Visual
                },
                editable: self.context_editable(target),
                editor_locked: self.editor.is_read_only(),
                revision: self.editor.revision(),
                anchor,
                selection_bounds,
                selection,
                target: hit_target,
                edit_flags,
            },
            interaction: self.editor.interaction_token(),
            serial: self.document_serial,
            epoch: self.context_epoch,
            mode: self.mode,
            target,
            owner: self.active,
            selection: self.editor.selection(),
            preview: self.preview_selection,
            target_bounds,
            hit_point,
            table_cell,
            properties,
        })
    }

    fn context_request_is_current(&self, menu: &PendingContextMenu) -> bool {
        menu.interaction.is_current(&self.editor)
            && menu.serial == self.document_serial
            && menu.epoch == self.context_epoch
            && menu.mode == self.mode
            && menu.owner == self.active
            && menu.request.revision == self.editor.revision()
            && menu.selection == self.editor.selection()
            && menu.preview == self.preview_selection
            && self.preedit.is_none()
            && menu.request.editor_locked == self.editor.is_read_only()
            && menu.request.editable == self.context_editable(menu.target)
    }

    fn context_property_form(&self, menu: &PendingContextMenu) -> Option<Properties> {
        if !self.context_request_is_current(menu) {
            return None;
        }
        let stored = menu.properties.as_ref()?;
        let current = self.menu_properties(menu.target, &menu.request.target, menu.hit_point)?;
        stored.same_hit(&current).then(|| stored.form())
    }

    fn apply_context_properties(&mut self, menu: &PendingContextMenu, draft: Properties) -> bool {
        // A native modal may change focus and expire the popup epoch. Do not
        // reject a legitimate return solely for losing and regaining focus.
        if !menu.interaction.document.is_current(&self.editor)
            || menu.serial != self.document_serial
            || self.mode != Mode::Visual
            || self.editor.is_read_only()
            || self.preedit.is_some()
        {
            self.notice = "文档状态已变化，未修改属性。".into();
            self.redraw();
            return false;
        }
        let result = match (menu.properties.as_ref(), draft) {
            (Some(PropertyTarget::Html { object, .. }), Properties::Html { source }) => {
                self.editor.replace_html_object(object, &source)
            }
            (Some(PropertyTarget::Object(object)), Properties::Link { destination })
                if object.kind() == VisualObjectKind::Link =>
            {
                self.editor
                    .edit_visual_object(object, VisualObjectEdit::Destination(&destination))
            }
            (
                Some(PropertyTarget::Object(object)),
                Properties::Image {
                    alt,
                    destination,
                    title,
                },
            ) if object.kind() == VisualObjectKind::Image => self.editor.edit_visual_object(
                object,
                VisualObjectEdit::Properties {
                    label: Some(&alt),
                    destination: Some(&destination),
                    title: Some(title.as_deref()),
                },
            ),
            (
                Some(PropertyTarget::Code {
                    projection, block, ..
                }),
                Properties::FencedCode { language },
            ) => {
                let language = language.trim();
                projection.set_code_language(
                    &mut self.editor,
                    *block,
                    (!language.is_empty()).then_some(language),
                )
            }
            _ => return false,
        };
        let changed = result == Ok(true);
        self.result(result);
        changed
    }

    fn edit_context_properties(&mut self, menu: &PendingContextMenu) {
        let Some(form) = self.context_property_form(menu) else {
            return;
        };
        let chinese = UI_LANGUAGE == jade_markdown::editor::EditorLanguage::SimplifiedChinese;
        match super::object_properties::edit(self.hwnd as _, form, chinese) {
            Ok(Some(draft)) => {
                self.apply_context_properties(menu, draft);
            }
            Ok(None) => {}
            Err(error) => self.notice = error.to_string(),
        }
    }

    fn context_table_command(
        &mut self,
        menu: &PendingContextMenu,
        action: VisualTableEdit,
    ) -> bool {
        if !self.context_request_is_current(menu)
            || self.mode != Mode::Visual
            || menu.target != Target::Rich
            || self.editor.is_read_only()
        {
            return false;
        }
        let Some((cell, page)) = menu.table_cell.zip(self.page.as_ref()) else {
            return false;
        };
        if !page
            .projection
            .can_apply_table_edit(&self.editor, cell, action)
        {
            return false;
        }
        // The validated edit owns the resulting caret. A rejected command
        // does not temporarily place the cursor in the clicked cell.
        let result = page
            .projection
            .apply_table_edit(&mut self.editor, cell, action);
        let changed = result == Ok(true);
        self.result(result);
        changed
    }

    pub(super) fn context_command(
        &mut self,
        menu: &PendingContextMenu,
        action: EditorAction,
        has_text: bool,
    ) -> bool {
        if !self.context_request_is_current(menu) {
            return false;
        }
        let context = ContextMenuRequested {
            edit_flags: self.context_flags(menu.target, has_text).1,
            ..menu.request.clone()
        };
        if !context.items().any(|i| i.action == action && i.enabled) {
            return false;
        }
        match (action, context.target) {
            (EditorAction::OpenLink, ContextTarget::Link { url, .. }) => {
                let Some(bounds) = menu.target_bounds else {
                    return false;
                };
                self.dispatch_render_action(Event::LinkClick { url, bounds });
            }
            (EditorAction::CopyLink, ContextTarget::Link { url, .. }) => {
                self.copy_context_link(&url)
            }
            (EditorAction::CopyCode, ContextTarget::Code { block }) => {
                let Some(page) = &self.page else {
                    return false;
                };
                let Some(text) = page.projection.reader().code_source(block) else {
                    return false;
                };
                let language = page.layout().and_then(|layout| {
                    layout
                        .code_blocks(layout.block_bounds(block)?)
                        .find(|code| code.index == block)?
                        .language
                        .map(str::to_owned)
                });
                self.dispatch_render_action(Event::CodeCopy {
                    index: block,
                    language,
                    text: text.into_owned(),
                });
            }
            (EditorAction::OpenLink | EditorAction::CopyLink | EditorAction::CopyCode, _) => {
                return false;
            }
            (EditorAction::Copy, _) => {
                self.copy_from(menu.target);
            }
            (EditorAction::SelectAll, _)
                if menu.target == Target::Rich && self.mode == Mode::Split =>
            {
                self.select_all_preview();
            }
            (action, _) => {
                let owner = self.active;
                self.active = menu.target;
                self.dispatch_edit_action(action);
                self.active = owner;
            }
        }
        true
    }

    pub(super) fn dispatch_edit_action(&mut self, action: EditorAction) {
        match action {
            EditorAction::Undo => self.history(false),
            EditorAction::Redo => self.history(true),
            EditorAction::Cut => self.cut(),
            EditorAction::Copy => {
                self.copy();
            }
            EditorAction::Paste => self.paste(),
            EditorAction::Delete => self.delete(true),
            EditorAction::SelectAll => self.select_everything(),
            EditorAction::OpenLink | EditorAction::CopyLink | EditorAction::CopyCode => {}
        }
    }

    fn menu_object(&self, menu: &PendingContextMenu) -> ContextObjectDetails {
        let Some(page) = self.page.as_ref() else {
            return ContextObjectDetails::None;
        };
        match menu.request.target {
            ContextTarget::Link { .. } => self
                .committed_pane(menu.target)
                .and_then(|(layout, area, scroll)| {
                    layout.editor_link_label_at(view::document_point(area, menu.hit_point, scroll)?)
                })
                .map_or(ContextObjectDetails::None, |label| {
                    ContextObjectDetails::Link { label }
                }),
            ContextTarget::Code { block } => {
                let language = page.layout().and_then(|layout| {
                    layout
                        .code_blocks(layout.block_bounds(block)?)
                        .find(|code| code.index == block)?
                        .language
                        .map(str::to_owned)
                });
                ContextObjectDetails::Code {
                    language,
                    source_range: page.projection.source_range(block),
                }
            }
            ContextTarget::Image { block } => page.projection.image_metadata(block).map_or(
                ContextObjectDetails::None,
                |(source, alt)| ContextObjectDetails::Image {
                    source: source.to_owned(),
                    alt: alt.to_owned(),
                    source_range: page.projection.source_range(block),
                },
            ),
            ContextTarget::Text => ContextObjectDetails::None,
        }
    }
    pub(super) fn show_context_menu(&mut self, trigger: ContextMenuTrigger) {
        #[cfg(test)]
        {
            self.context_menu_probe = None;
        }
        let has_text = clipboard::has_text();
        let Some(menu) = self.prepare_context_menu(trigger, has_text) else {
            return;
        };
        let decision = if self.context_menus.has_scoped_handler() {
            let pane = if menu.target == Target::Source {
                ContextPane::Source
            } else if menu.mode == Mode::Visual {
                ContextPane::Visual
            } else {
                ContextPane::Preview
            };
            let selection_text = self.copy_value_from(menu.target);
            let object = self.menu_object(&menu);
            let commands = self.context_flags(menu.target, has_text).0;
            self.context_menus
                .evaluate_scoped(&ScopedContextMenuRequested {
                    document: menu.interaction.document.clone(),
                    interaction: menu.interaction.clone(),
                    request_id: menu.epoch,
                    pane,
                    edit_flags: commands.edits,
                    selection_text,
                    object,
                    request: menu.request.clone(),
                })
        } else {
            self.context_menus.evaluate(&menu.request)
        };
        if decision == ContextMenuDecision::Handled {
            return;
        }
        #[cfg(test)]
        {
            // Unit/host tests observe the prepared request without entering a Win32 menu loop.
            self.context_menu_probe = Some(menu);
        }
        #[cfg(not(test))]
        {
            let (Some(hwnd), Some(view)) = (NonZeroIsize::new(self.hwnd), self.viewport()) else {
                return;
            };
            let at = menu.request.anchor.map(|p| (p * view.scale).round() as i32);
            let items: Vec<_> = menu.request.items().collect();
            let table: Vec<_> = self.table_menu_items(&menu).collect();
            let labels: Vec<_> = items
                .iter()
                .map(|item| {
                    let label = item.action.label(UI_LANGUAGE);
                    let shortcut = item.action.shortcut();
                    if shortcut.is_empty() {
                        label.to_owned()
                    } else {
                        format!("{label}\t{shortcut}")
                    }
                })
                .collect();
            let mut entries: Vec<_> = items
                .iter()
                .zip(&labels)
                .map(|(item, label)| MenuItem {
                    label,
                    enabled: item.enabled,
                })
                .collect();
            entries.extend(
                table
                    .iter()
                    .map(|&(_, label, enabled)| MenuItem { label, enabled }),
            );
            if let Some(properties) = menu.properties.as_ref() {
                entries.push(MenuItem {
                    label: properties.label(),
                    enabled: true,
                });
            }
            let mut groups: Vec<_> = items
                .windows(2)
                .enumerate()
                .filter_map(|(i, pair)| (pair[0].group != pair[1].group).then_some(i + 1))
                .collect();
            if !items.is_empty() && !table.is_empty() {
                groups.push(items.len());
            }
            let properties_index = items.len() + table.len();
            if menu.properties.is_some() && properties_index != 0 {
                groups.push(properties_index);
            }
            // The standard TrackPopupMenuEx loop owns native menu navigation,
            // not document focus. Do not change pane, caret, selection or HWND
            // focus here (including on cancellation).
            match unsafe { popup_grouped_menu(hwnd, at, &entries, None, &groups) } {
                Ok(Some(index)) => {
                    if let Some(item) = items.get(index) {
                        self.context_command(&menu, item.action, clipboard::has_text());
                    } else if index == properties_index && menu.properties.is_some() {
                        self.edit_context_properties(&menu);
                    } else if let Some(&(action, _, true)) = table.get(index - items.len()) {
                        self.context_table_command(&menu, action);
                    }
                }
                Ok(None) => {}
                Err(error) => self.notice = error.to_string(),
            }
            self.redraw();
        }
    }

    #[cfg(test)]
    pub(super) fn property_context_regression(&mut self, label: &str) {
        let before = self.editor.source().to_owned();
        let (layout, area, scroll) = self.committed_pane(Target::Rich).unwrap();
        let hit = layout.find(label).remove(0);
        let bounds = layout.match_rects(&hit)[0];
        let old_pointer = self.pointer;
        self.pointer = [
            area.left + bounds.center_x(),
            area.top + bounds.center_y() - scroll,
        ];
        let menu = self
            .prepare_context_menu(ContextMenuTrigger::Pointer, false)
            .unwrap();
        let form = self
            .context_property_form(&menu)
            .expect("native decision must offer supported property target");
        let (expected_form, expected_source, draft) = match label {
            "next();" => (
                Properties::FencedCode {
                    language: "rust".into(),
                },
                before.replacen("rust", "python", 1),
                Properties::FencedCode {
                    language: "python".into(),
                },
            ),
            "linkname" => (
                Properties::Link {
                    destination: "https://example.invalid".into(),
                },
                before.replacen("https://example.invalid", "https://example.test", 1),
                Properties::Link {
                    destination: "https://example.test".into(),
                },
            ),
            "OldAlt" => (
                Properties::Image {
                    alt: "OldAlt".into(),
                    destination: "jade-missing-object-a.png".into(),
                    title: Some("old title".into()),
                },
                before.replacen(
                    r#"![OldAlt](jade-missing-object-a.png "old title")"#,
                    r#"![NewAlt](jade-missing-object-b.png "new title")"#,
                    1,
                ),
                Properties::Image {
                    alt: "NewAlt".into(),
                    destination: "jade-missing-object-b.png".into(),
                    title: Some("new title".into()),
                },
            ),
            "CellBefore" => {
                let island =
                    "<table>\r\n<tr><th>Head</th></tr>\r\n<tr><td>CellBefore</td></tr>\r\n</table>";
                (
                    Properties::Html {
                        source: island.into(),
                    },
                    before.replacen("CellBefore", "CellAfter", 1),
                    Properties::Html {
                        source: island
                            .replace("CellBefore", "CellAfter")
                            .replace("\r\n", "\n"),
                    },
                )
            }
            _ => unreachable!("fixture label"),
        };
        assert_eq!(form, expected_form);
        if let Properties::Html { source } = &form {
            assert!(
                menu.table_cell.is_none(),
                "HTML is not a Markdown table command target"
            );
            let state = self.editor.state();
            assert!(!self.apply_context_properties(
                &menu,
                Properties::Html {
                    source: source.replace("\r\n", "\n")
                },
            ));
            assert_eq!(self.editor.state(), state);
            self.editor.set_read_only(true);
            assert!(
                self.menu_properties(menu.target, &menu.request.target, menu.hit_point)
                    .is_none(),
                "read-only Visual cannot offer HTML authoring"
            );
            assert!(!self.apply_context_properties(&menu, draft.clone()));
            self.editor.set_read_only(false);
        }
        let state = self.editor.state();
        assert_eq!(
            self.window.as_ref().and_then(|window| window.is_visible()),
            Some(false)
        );
        self.edit_context_properties(&menu); // Hidden owner must return without opening a dialog.
        assert_eq!(self.editor.state(), state);
        assert!(!self.apply_context_properties(&menu, form));
        assert_eq!(
            self.editor.state(),
            state,
            "unchanged modal draft must not write or move selection"
        );

        self.context_epoch = self.context_epoch.wrapping_add(1);
        assert!(
            self.context_property_form(&menu).is_none(),
            "stale menu cannot open a modal"
        );
        assert!(
            self.apply_context_properties(&menu, draft.clone()),
            "focus epoch alone must not reject a returning modal"
        );
        assert_eq!(self.editor.source(), expected_source);
        assert!(
            !self.apply_context_properties(&menu, draft),
            "changed revision rejects a stale modal draft"
        );
        self.history(false);
        assert_eq!(self.editor.source(), before);
        assert_eq!(self.editor.selection(), state.selection);
        self.pointer = old_pointer;
    }

    #[cfg(test)]
    pub(super) fn table_context_regression(&mut self, header: usize, body: usize) {
        let before = self.editor.source().to_owned();
        let state = self.editor.state();
        let owner = self.active;
        let pointer = self.pointer;
        let point_at = |app: &App, byte| {
            let (layout, area, scroll) = app.committed_pane(Target::Rich).unwrap();
            let position = app
                .page
                .as_ref()
                .unwrap()
                .projection
                .table_position_at(&app.editor, byte)
                .unwrap();
            let bounds = layout.editor_table_cell_bounds(position).unwrap();
            [
                area.left + bounds.center_x(),
                area.top + bounds.center_y() - scroll,
            ]
        };

        self.pointer = point_at(self, header);
        let header_menu = self
            .prepare_context_menu(ContextMenuTrigger::Pointer, false)
            .unwrap();
        assert_eq!(header_menu.table_cell.unwrap().region(), 0);
        let enabled = |action| {
            self.table_menu_items(&header_menu)
                .find(|(candidate, _, _)| *candidate == action)
                .unwrap()
                .2
        };
        assert!(!enabled(VisualTableEdit::DeleteRow));
        assert!(!enabled(VisualTableEdit::InsertRowAbove));
        assert!(enabled(VisualTableEdit::InsertRowBelow));
        assert!(!self.context_table_command(&header_menu, VisualTableEdit::DeleteRow));
        assert_eq!(self.editor.state(), state);

        self.pointer = point_at(self, body);
        let row_menu = self
            .prepare_context_menu(ContextMenuTrigger::Pointer, false)
            .unwrap();
        assert_eq!(row_menu.table_cell.unwrap().region(), 3);
        assert_eq!(self.active, owner);
        assert_eq!(
            self.editor.state(),
            state,
            "opening the native request does not move the caret"
        );
        assert!(
            !self.context_table_command(&header_menu, VisualTableEdit::InsertRowBelow),
            "replaced native menu cannot dispatch stale coordinates"
        );
        assert!(self.context_table_command(&row_menu, VisualTableEdit::InsertRowBelow));
        assert!(!self.context_table_command(&row_menu, VisualTableEdit::InsertRowBelow));
        let edited = self.editor.source();
        assert_eq!(edited.lines().count(), before.lines().count() + 1);
        assert_eq!(self.active, owner);
        let caret = self.editor.selection().focus;
        let projection = self.ensure_visual_projection();
        assert_eq!(
            projection
                .table_position_at(&self.editor, caret)
                .unwrap()
                .region(),
            6
        );
        self.history(false);
        assert_eq!(self.editor.source(), before);
        assert_eq!(self.editor.selection(), state.selection);
        self.pointer = pointer;
    }

    fn copy_context_link(&mut self, url: &str) {
        #[cfg(test)]
        self.context_link_evidence.push(url.to_owned());
        #[cfg(not(test))]
        {
            self.notice = match clipboard::copy_text(self.hwnd, url) {
                Ok(()) => "已复制链接地址".into(),
                Err(error) => error.to_string(),
            };
        }
        self.redraw();
    }
}

fn area_for(v: Viewport, target: Target) -> Option<Rect> {
    if target == Target::Source {
        v.source
    } else {
        Some(v.area)
    }
}
