//! Bind committed editor views and the host's command bar to Windows UIA.
#[cfg(not(feature = "editor-toolbar"))]
use super::view::{self, Button};
use super::{
    positions,
    view::{ControlId, ToolbarState},
    App, Target, Viewport, Wake,
};
use accesskit::{Action, TreeId};
#[cfg(not(feature = "editor-toolbar"))]
use accesskit::{HasPopup, Node, NodeId, Rect, Role, Toggled, TreeUpdate};
#[cfg(feature = "editor-toolbar")]
use jade_markdown::platform::windows::editor_toolbar::automation::{
    attach_toolbar, item_id as command_id,
};
use jade_markdown::{
    accessibility::windows::{
        editor::{EditorAccessibility, EditorEffect, Pane, PaneView},
        Effect, PresentedView, Projection, Provider, Request,
    },
    editor::{EditCause, Selection, VisualPosition},
    TextPosition,
};
use std::num::NonZeroIsize;
use winit::event_loop::EventLoopProxy;

#[cfg(not(feature = "editor-toolbar"))]
const COMMANDS: NodeId = NodeId(u64::MAX - 32);

#[cfg(not(feature = "editor-toolbar"))]
fn command_id(button: Button) -> NodeId {
    NodeId(COMMANDS.0 + button as u64)
}

#[cfg(not(feature = "editor-toolbar"))]
fn popup_button(button: Button) -> bool {
    button == Button::View
}

#[cfg(not(feature = "editor-toolbar"))]
fn attach_commands(
    update: &mut TreeUpdate,
    toolbar: ToolbarState,
    width: f32,
    scale: f32,
    popup: Option<Button>,
) {
    let Some(root_id) = update.tree.as_ref().map(|tree| tree.root) else {
        return;
    };
    let Some((_, root)) = update.nodes.iter_mut().find(|(id, _)| *id == root_id) else {
        return;
    };
    let mut root_children = root.children().to_vec();
    root_children.insert(0, COMMANDS);
    root.set_children(root_children);
    let mut bar = Node::new(Role::Toolbar);
    bar.set_label("编辑器工具栏");
    let mut children = Vec::new();
    let px = |n: f32| f64::from(n * scale);
    for (button, bounds) in view::buttons(width, toolbar) {
        let id = command_id(button);
        let mut node = Node::new(Role::Button);
        if button == Button::View {
            node.set_label(format!(
                "视图，当前{}",
                toolbar.mode.label(super::UI_LANGUAGE)
            ));
        } else {
            node.set_label(button.label(super::UI_LANGUAGE));
        }
        if button == Button::ReadOnly {
            node.set_toggled(if toolbar.read_only {
                Toggled::True
            } else {
                Toggled::False
            });
        }
        if popup_button(button) {
            node.set_has_popup(HasPopup::Menu);
            node.set_expanded(popup == Some(button));
        }
        if toolbar.enabled(button) {
            node.add_action(Action::Focus);
            if popup_button(button) {
                node.add_action(Action::Expand);
            } else {
                node.add_action(Action::Click);
            }
        } else {
            node.set_disabled();
        }
        if !button.shortcut().is_empty() {
            node.set_keyboard_shortcut(button.shortcut());
        }
        node.set_bounds(Rect::new(
            px(bounds.left),
            px(bounds.top),
            px(bounds.right),
            px(bounds.bottom),
        ));
        children.push(id);
        update.nodes.push((id, node));
    }
    bar.set_children(children);
    update.nodes.push((COMMANDS, bar));
}

pub(super) struct Bridge {
    provider: Provider,
    state: EditorAccessibility,
    chrome: Option<(ToolbarState, f32, f32, f32, Option<ControlId>)>,
}

impl Bridge {
    #[cfg(feature = "editor-toolbar")]
    pub(super) fn invalidate_toolbar(&mut self) {
        self.chrome = None;
    }

    pub(super) fn new(hwnd: NonZeroIsize, proxy: EventLoopProxy<Wake>) -> Self {
        let provider = unsafe {
            Provider::install(hwnd, move |request| {
                let _ = proxy.send_event(Wake::Accessibility(request));
            })
        };
        Self {
            provider,
            state: EditorAccessibility::default(),
            chrome: None,
        }
    }
}

impl App {
    fn active_uia_pane(&self) -> Pane {
        match self.active {
            Target::Source => Pane::Source,
            Target::Rich if self.rendered_read_only() => Pane::Preview,
            Target::Rich => Pane::Visual,
        }
    }

    pub(super) fn focus_accessible_document(&mut self) {
        let pane = self.active_uia_pane();
        if let Some(bridge) = &mut self.accessibility {
            bridge.state.focus_document(pane);
        }
    }

    pub(super) fn focus_accessible_pointer(&mut self, hit: TextPosition, scale: f32) {
        let pane = self.active_uia_pane();
        if let Some(bridge) = &mut self.accessibility {
            let point = self.pointer.map(|position| f64::from(position * scale));
            bridge.state.focus_pointer(pane, point, Some(hit));
        }
    }

    pub(super) fn present_accessibility(&mut self, viewport: Viewport) {
        // No toolbar planning, text copying or tree generation on the reader-off path.
        if self
            .accessibility
            .as_ref()
            .is_none_or(|b| !b.state.needed())
        {
            return;
        }
        let active = self.active_uia_pane();
        let toolbar = ToolbarState {
            hovered: None,
            pressed: None,
            ..self.toolbar_state()
        };
        #[cfg(feature = "editor-toolbar")]
        let configured = jade_markdown::editor::toolbar::layout_configured_toolbar(
            viewport.width,
            toolbar,
            &self.toolbar_config,
        );
        let focused_button = self
            .toolbar_focus
            .filter(|&id| {
                if viewport.toolbar_height == 0. {
                    return false;
                }
                #[cfg(feature = "editor-toolbar")]
                return configured
                    .items
                    .iter()
                    .any(|item| item.id == id && item.enabled);
                #[cfg(not(feature = "editor-toolbar"))]
                toolbar.enabled(id)
            })
            .map(command_id);
        let is_editable = self.editable();
        let rich_selection = self.rich_selection();
        let rich_read_only = self.rendered_read_only();
        let bridge = self.accessibility.as_mut().unwrap();
        let project =
            |area: jade_markdown::skia::Rect, scroll: f32, content_bottom: f32| Projection {
                offset: [0., scroll],
                origin: [area.left * viewport.scale, area.top * viewport.scale],
                extent: [area.width(), area.height()],
                factor: viewport.scale,
                scroll_max: (content_bottom + 32. - area.height()).max(0.),
            };
        let revision = self.editor.revision();
        let source = self.source_page.as_ref().and_then(|page| {
            let area = viewport.source?;
            let layout = page.layout()?;
            let document = page.projection.reader();
            (page.projection.revision() == revision).then(|| PaneView {
                view: PresentedView {
                    layout,
                    document,
                    theme: &page.theme,
                    first_block: 0,
                    copy_font: None,
                    projection: project(area, self.source_scroll, layout.content_bottom()),
                },
                document,
                label: "Markdown 源码",
                selection: positions(self.editor.selection(), |at| {
                    page.projection.position_at(at)
                }),
                generation: page.generation,
                writable: active == Pane::Source && is_editable,
                source_value: Some(&self.editor.source()[self.editor.editable_start()..]),
                task_editable: None,
            })
        });
        let task_editable = |block| {
            self.page
                .as_ref()
                .is_some_and(|page| page.projection.can_toggle_task(&self.editor, block))
        };
        let rich = self.page.as_ref().and_then(|page| {
            let layout = page.layout()?;
            let document = page.projection.reader();
            (page.projection.revision() == revision).then(|| PaneView {
                view: PresentedView {
                    layout,
                    document,
                    theme: &page.theme,
                    first_block: 0,
                    copy_font: Some(&self.font),
                    projection: project(viewport.area, self.rich_scroll, layout.content_bottom()),
                },
                document,
                label: if self.mode.rich_read_only() {
                    "只读预览"
                } else if self.editor.is_read_only() {
                    "可视化（只读）"
                } else {
                    "可视化编辑"
                },
                selection: rich_selection,
                generation: page.generation,
                writable: !rich_read_only && is_editable,
                source_value: None,
                task_editable: (!rich_read_only && self.preedit.is_none())
                    .then_some(&task_editable),
            })
        });
        let (preview, visual) = if rich_read_only {
            (rich, None)
        } else {
            (None, rich)
        };
        let chrome = (
            toolbar,
            viewport.scale,
            viewport.width,
            viewport.toolbar_height,
            self.open_menu,
        );
        let changed = bridge.chrome != Some(chrome);
        if let Some(frame) = bridge.state.present(
            [source, preview, visual],
            active,
            focused_button,
            changed,
            |tree| {
                #[cfg(feature = "editor-toolbar")]
                attach_toolbar(
                    tree,
                    &configured,
                    super::UI_LANGUAGE,
                    toolbar.mode,
                    viewport.scale,
                    self.open_menu,
                );
                #[cfg(not(feature = "editor-toolbar"))]
                if viewport.toolbar_height > 0. {
                    attach_commands(
                        tree,
                        toolbar,
                        viewport.width,
                        viewport.scale,
                        self.open_menu,
                    );
                }
            },
        ) {
            bridge.chrome = Some(chrome);
            bridge.provider.submit_frame(frame);
        }
    }

    pub(super) fn accessibility_event(&mut self, request: Request) {
        if let Request::Action(action) = &request {
            if action.target_tree == TreeId::ROOT
                && self
                    .accessibility
                    .as_ref()
                    .is_some_and(|b| b.state.needed())
            {
                let width = self.viewport().map_or(530., |v| v.width);
                #[cfg(feature = "editor-toolbar")]
                let item = self
                    .configured_toolbar(width)
                    .items
                    .into_iter()
                    .find(|item| action.target_node == command_id(item.id))
                    .map(|item| (item.id, item.popup, item.enabled));
                #[cfg(not(feature = "editor-toolbar"))]
                let item = (self.toolbar_height() > 0.)
                    .then(|| view::buttons(width, self.toolbar_state()))
                    .into_iter()
                    .flatten()
                    .find(|(button, _)| action.target_node == command_id(*button))
                    .map(|(button, _)| {
                        (
                            button,
                            popup_button(button),
                            self.toolbar_state().enabled(button),
                        )
                    });
                if let Some((id, popup, enabled)) = item {
                    if enabled {
                        match action.action {
                            Action::Click if !popup => self.activate_control(id),
                            Action::Expand if popup => self.activate_control(id),
                            Action::Focus => {
                                self.set_toolbar_focus(Some(id));
                                self.focus_window_for_accessibility();
                            }
                            _ => {}
                        }
                    }
                    return;
                }
            }
        }
        let Some(bridge) = &mut self.accessibility else {
            return;
        };
        let effect = bridge.state.receive(request);
        match effect {
            EditorEffect::SetSourceValue(value) => {
                if self.editing_source()
                    && self.preedit.is_none()
                    && !value.contains('\0')
                    && self
                        .source_page
                        .as_ref()
                        .is_some_and(|p| p.projection.revision() == self.editor.revision())
                {
                    let base = self.editor.editable_start();
                    let source = &self.editor.source()[base..];
                    if let Some((span, replacement)) = source_value_edit(source, &value) {
                        let start = base + span.start;
                        let result = self.editor.with_edit_cause(EditCause::Programmatic, |editor| {
                            editor.replace(
                                editor.revision(),
                                start..base + span.end,
                                &replacement,
                                Selection::caret(start + replacement.len()),
                            )
                        });
                        self.result(result);
                    }
                }
            }
            EditorEffect::ToggleTask(block) => self.toggle_rendered_task(block),
            EditorEffect::Pane(pane, effect) => self.accessibility_pane_event(pane, effect),
        }
    }

    fn focus_window_for_accessibility(&self) {
        if let Some(window) = self
            .window
            .as_ref()
            .filter(|w| w.is_visible() == Some(true))
        {
            window.focus_window();
        }
    }

    fn accessibility_pane_event(&mut self, pane: Pane, effect: Effect) {
        let target = if pane == Pane::Source {
            Target::Source
        } else {
            Target::Rich
        };
        let scroll = if target == Target::Source {
            self.source_scroll
        } else {
            self.rich_scroll
        };
        let area = self.viewport().and_then(|v| match target {
            Target::Source => v.source,
            Target::Rich => Some(v.area),
        });
        match effect {
            Effect::None => self.redraw(), // also starts the first UIA snapshot
            Effect::FocusWindow => {
                self.set_toolbar_focus(None);
                self.set_active(target);
                self.focus_window_for_accessibility();
                self.redraw();
            }
            Effect::Page(by) => self.scroll_by(target, area.map_or(300., |a| a.height()) * by),
            Effect::ScrollTo(y) => self.scroll_by(target, y - scroll),
            Effect::RevealSource(anchor, top) => {
                let layout = match target {
                    Target::Source => self.source_page.as_ref().and_then(|p| p.layout()),
                    Target::Rich => self.page.as_ref().and_then(|p| p.layout()),
                };
                if let Some(y) = layout.and_then(|l| l.measured_viewport_offset(anchor)) {
                    let inset = if top {
                        0.
                    } else {
                        area.map_or(0., |a| (a.height() - 28.).max(0.))
                    };
                    self.scroll_by(target, y - inset - scroll);
                }
            }
            Effect::SelectText(from, to) => {
                if self.preedit.is_some() {
                    return;
                }
                if pane == Pane::Source {
                    if let Some(p) = self
                        .source_page
                        .as_ref()
                        .filter(|p| p.projection.revision() == self.editor.revision())
                    {
                        let map = |point: jade_markdown::accessibility::windows::SourcePoint,
                                   trailing| {
                            p.projection.source_at(
                                VisualPosition {
                                    block: point.owner.block,
                                    utf16: point.utf16,
                                },
                                trailing,
                            )
                        };
                        if let Some((anchor, focus)) = map(from, false).zip(map(to, true)) {
                            if self
                                .editor
                                .set_selection(Selection { anchor, focus })
                                .is_ok()
                            {
                                self.set_toolbar_focus(None);
                                self.set_active(Target::Source);
                                self.reveal = Some(focus);
                            }
                        }
                    }
                } else if let Some(p) = self
                    .page
                    .as_ref()
                    .filter(|p| p.projection.revision() == self.editor.revision())
                {
                    let reader = p.projection.reader();
                    if let Some((a, b)) = reader
                        .accessibility_text_position(from.owner, from.utf16)
                        .zip(reader.accessibility_text_position(to.owner, to.utf16))
                    {
                        if pane == Pane::Preview || self.rendered_read_only() {
                            self.preview_selection = Some((a, b));
                            self.set_toolbar_focus(None);
                            self.set_active(Target::Rich);
                        } else {
                            let selection = (a.block() == b.block() && a.region() == b.region())
                                .then(|| {
                                    let anchor = self.text_at(Target::Rich, a, a != b)?;
                                    let focus = if a == b { anchor } else { self.text_at(Target::Rich, b, false)? };
                                    (anchor <= focus).then_some(Selection { anchor, focus })
                                })
                                .flatten()
                                .filter(|&selection| p.projection.accepts_source_selection(&self.editor, selection));
                            let fallback = p.projection.source_range(b.block())
                                .map_or(self.editor.selection().focus, |range| range.start);
                            if let Some(selection) = selection.filter(|&selection| self.editor.set_selection(selection).is_ok()) {
                                self.blocked = None;
                                self.preview_selection = None;
                                self.set_toolbar_focus(None);
                                self.set_active(Target::Rich);
                                self.reveal = Some(selection.focus);
                            } else {
                                // This is a real rendered selection, not a
                                // guessed writable source span across markup.
                                self.editor.end_typing_group();
                                self.preview_selection = Some((a, b));
                                self.set_toolbar_focus(None);
                                self.set_active(Target::Rich);
                                self.blocked = Some(fallback);
                                self.reveal = None;
                                self.notice = "此选区仅用于阅读或复制。".into();
                                self.clear_caret();
                            }
                        }
                    }
                }
                self.redraw();
            }
            Effect::Execute(id, action) if pane != Pane::Source => {
                self.activate_render_semantics(id, action)
            }
            Effect::Execute(_, _) => {}
        }
    }
}

// UIA clients may round-trip every CRLF as LF. Match using logical end of
// line tokens, never split CRLF, and replace just the changed source bytes.
fn source_value_edit<'a>(old: &str, new: &'a str) -> Option<(std::ops::Range<usize>, std::borrow::Cow<'a, str>)> {
    fn forward(text: &str) -> Option<(char, usize)> {
        let ch = text.chars().next()?;
        Some(if ch == '\r' { ('\n', if text.starts_with("\r\n") { 2 } else { 1 }) }
             else { (ch, ch.len_utf8()) })
    }
    fn backward(text: &str) -> Option<(char, usize)> {
        let ch = text.chars().next_back()?;
        Some(match ch {
            '\n' if text.ends_with("\r\n") => ('\n', 2),
            '\r' => ('\n', 1),
            _ => (ch, ch.len_utf8()),
        })
    }
    let (mut start, mut incoming) = (0, 0);
    while let Some(((a, n), (b, m))) = forward(&old[start..]).zip(forward(&new[incoming..])) {
        if a != b { break; }
        start += n;
        incoming += m;
    }
    let (mut end, mut tail) = (old.len(), new.len());
    while let Some(((a, n), (b, m))) = backward(&old[start..end]).zip(backward(&new[incoming..tail])) {
        if a != b { break; }
        end -= n;
        tail -= m;
    }
    if start == end && incoming == tail { return None; }
    let changed = &new[incoming..tail];
    let replacement = if changed.contains('\n') && !changed.contains('\r') {
        let b = old.as_bytes();
        let nearest = b[..start].iter().rposition(|c| matches!(c, b'\r' | b'\n'))
            .or_else(|| b[start..].iter().position(|c| matches!(c, b'\r' | b'\n')).map(|i| start + i));
        let ending = match nearest {
            Some(i) if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') => "\r\n",
            Some(i) if b[i] == b'\n' && i > 0 && b[i - 1] == b'\r' => "\r\n",
            Some(i) if b[i] == b'\r' => "\r",
            _ => "\n",
        };
        if ending == "\n" { changed.into() } else { changed.replace('\n', ending).into() }
    } else {
        changed.into()
    };
    Some((start..end, replacement))
}

#[cfg(test)]
#[test]
fn uia_source_value_preserves_unchanged_delimiters_and_unicode_boundaries() {
    let edit = |old: &str, new: &str| {
        let mut output = old.to_owned();
        if let Some((span, replacement)) = source_value_edit(old, new) {
            output.replace_range(span, &replacement);
        }
        output
    };
    assert_eq!(edit("头😀\r\n中\n末\r", "头😀\n中\n末\n"), "头😀\r\n中\n末\r");
    assert_eq!(edit("头😀\r\n中\n末\r", "头🙂\n中\n末\n"), "头🙂\r\n中\n末\r");
    assert_eq!(edit("首\r\n旧\r\n尾", "首\n新\n加\n尾"), "首\r\n新\r\n加\r\n尾");
    assert_eq!(edit("首\r\n旧\r\n尾", "首\n尾"), "首\r\n尾");
}
