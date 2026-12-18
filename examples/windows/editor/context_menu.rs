//! Native context menu policy for the example host. The crate owns the public
//! request and action descriptors; only this adapter hit-tests the window panes.
#[cfg(not(test))]
use super::UI_LANGUAGE;
use super::{
    App, Mode, Target,
    view::{self, Viewport},
};
#[cfg(not(test))]
use jade_markdown::platform::windows::editor_toolbar::{MenuItem, popup_grouped_menu};
use jade_markdown::{
    Event, Layout, Match, TextSelection,
    editor::{
        ClipboardSurface, Selection,
        context_menu::{
            ContextContent, ContextMenuDecision, ContextMenuRequested, ContextMenuState,
            ContextMenuTrigger, ContextSelection, ContextTarget, EditorAction,
        },
    },
    platform::windows::{clipboard, shell},
    skia::{Contains, Point, Rect},
};
#[cfg(not(test))]
use std::num::NonZeroIsize;

pub(super) struct PendingContextMenu {
    pub(super) request: ContextMenuRequested,
    serial: u64,
    epoch: u64,
    mode: Mode,
    active: Target,
    selection: Selection,
    preview: Option<(jade_markdown::TextPosition, jade_markdown::TextPosition)>,
    target_bounds: Option<Rect>,
}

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

    fn context_pointer_focus(&mut self, target: Target) {
        let hit = self.hit(target);
        let raw = hit.and_then(|p| self.pointer_text_at(target, p));
        let inside = self
            .menu_selection(target)
            .is_some_and(|selection| match selection {
                ContextSelection::Source(s) => {
                    raw.is_some_and(|at| (s.range().start..=s.range().end).contains(&at))
                }
                ContextSelection::Visual(s) => {
                    let (from, to) = s.ordered();
                    hit.is_some_and(|at| (from..=to).contains(&at))
                }
            });
        if inside {
            return;
        }
        // A right click inside the selection must not change it. Outside it,
        // use the real shaped position; don't dismiss the source selection
        // merely by context-clicking the independent Split preview.
        if target == Target::Source || self.mode == Mode::Visual {
            if let Some(byte) = raw {
                let _ = self.editor.set_selection(Selection::caret(byte));
                self.blocked = None;
                if target == Target::Rich {
                    self.preview_selection = None;
                }
                return;
            }
        }
        if target == Target::Rich {
            self.preview_selection = hit.map(|p| (p, p));
            if self.mode == Mode::Visual {
                self.blocked = hit.and_then(|p| {
                    self.page
                        .as_ref()?
                        .projection
                        .source_range(p.block())
                        .map(|r| r.start)
                });
            }
        }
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
                    if self
                        .page
                        .as_ref()
                        .is_some_and(|p| p.theme.code_copy.enabled)
                    {
                        if let Some(code) = layout
                            .code_blocks(point[1]..point[1] + 1.)
                            .find(|code| code.bounds.contains(Point::new(point[0], point[1])))
                        {
                            return (ContextTarget::Code { block: code.index }, Some(code.bounds));
                        }
                    }
                }
            }
        }
        (ContextTarget::Text, None)
    }

    fn context_flags(&self, target: Target, selected: bool, has_text: bool) -> ContextMenuState {
        let editable = self.editable();
        let surface = if target == Target::Source {
            Some(ClipboardSurface::Source)
        } else {
            self.page
                .as_ref()
                .map(|p| ClipboardSurface::Visual(p.projection.as_ref()))
        };
        let can_cut = editable
            && selected
            && surface.is_some_and(|surface| {
                self.editor
                    .prepare_cut(surface)
                    .is_ok_and(|cut| cut.is_some())
            });
        ContextMenuState {
            read_only: !editable,
            can_undo: editable && self.editor.can_undo(),
            can_redo: editable && self.editor.can_redo(),
            can_cut,
            can_copy: selected,
            can_paste: editable && has_text && surface.is_some_and(|s| self.editor.can_paste(s)),
            can_delete: can_cut,
            can_select_all: if target == Target::Source {
                self.editor.editable_start() < self.editor.source().len()
            } else {
                self.page
                    .as_ref()
                    .is_some_and(|p| p.projection.reader().full_selection().is_some())
            },
        }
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
        if trigger == ContextMenuTrigger::Pointer {
            self.set_toolbar_focus(None);
            self.set_active(target);
            self.context_pointer_focus(target);
            self.focus_accessible_document();
            self.redraw();
        }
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
        Some(PendingContextMenu {
            request: ContextMenuRequested {
                trigger,
                content: if target == Target::Source {
                    ContextContent::Source
                } else {
                    ContextContent::Visual
                },
                editable: self.editable(),
                editor_locked: self.editor.is_read_only(),
                revision: self.editor.revision(),
                anchor,
                selection_bounds,
                selection,
                target: hit_target,
                edit_flags: self.context_flags(target, selection.is_some(), has_text),
            },
            serial: self.document_serial,
            epoch: self.context_epoch,
            mode: self.mode,
            active: target,
            selection: self.editor.selection(),
            preview: self.preview_selection,
            target_bounds,
        })
    }

    pub(super) fn context_command(
        &mut self,
        menu: &PendingContextMenu,
        action: EditorAction,
        has_text: bool,
    ) -> bool {
        if menu.serial != self.document_serial
            || menu.epoch != self.context_epoch
            || menu.mode != self.mode
            || menu.active != self.active
            || menu.request.revision != self.editor.revision()
            || menu.selection != self.editor.selection()
            || menu.preview != self.preview_selection
            || self.toolbar_focus.is_some()
            || self.preedit.is_some()
            || menu.request.editor_locked != self.editor.is_read_only()
            || menu.request.editable != self.editable()
        {
            return false;
        }
        let context = ContextMenuRequested {
            edit_flags: self.context_flags(menu.active, menu.request.selection.is_some(), has_text),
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
            (action, _) => self.dispatch_edit_action(action),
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

    pub(super) fn show_context_menu(&mut self, trigger: ContextMenuTrigger) {
        #[cfg(test)]
        {
            self.context_menu_probe = None;
        }
        let has_text = clipboard::has_text();
        let Some(menu) = self.prepare_context_menu(trigger, has_text) else {
            return;
        };
        if self.context_menus.evaluate(&menu.request) == ContextMenuDecision::Handled {
            return;
        }
        #[cfg(test)]
        {
            // The hidden test takes the actual request, without opening a visible modal popup.
            self.context_menu_probe = Some(menu);
        }
        #[cfg(not(test))]
        {
            let Some(hwnd) = NonZeroIsize::new(self.hwnd) else {
                return;
            };
            let Some(view) = self.viewport() else {
                return;
            };
            let at = menu.request.anchor.map(|p| (p * view.scale).round() as i32);
            let items: Vec<_> = menu.request.items().collect();
            let labels: Vec<_> = items
                .iter()
                .map(|item| {
                    let label = item.action.label(UI_LANGUAGE);
                    let shortcut = item.action.shortcut();
                    if shortcut.is_empty() {
                        label.into()
                    } else {
                        format!("{label}\t{shortcut}")
                    }
                })
                .collect();
            let entries: Vec<_> = items
                .iter()
                .zip(&labels)
                .map(|(item, label)| MenuItem {
                    enabled: item.enabled,
                    label,
                })
                .collect();
            let groups: Vec<_> = items
                .windows(2)
                .enumerate()
                .filter_map(|(i, pair)| (pair[0].group != pair[1].group).then_some(i + 1))
                .collect();
            self.clear_caret();
            match unsafe { popup_grouped_menu(hwnd, at, &entries, None, &groups) } {
                Ok(Some(i)) => {
                    self.context_command(&menu, items[i].action, clipboard::has_text());
                }
                Ok(None) => {}
                Err(error) => self.notice = error.to_string(),
            }
            self.redraw();
        }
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
