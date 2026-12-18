//! Reuse the renderer's demand-driven Windows UIA projection for the focused pane.
use super::{
    positions,
    view::{self, Button, ToolbarState},
    App, Target, Viewport, Wake,
};
use accesskit::{Action, ActionData, HasPopup, Node, NodeId, Rect, Role, TreeId, TreeUpdate};
use jade_markdown::{
    accessibility::windows::{
        Effect, Mailbox, PresentedView, Projection, Provider, Request, State,
    },
    editor::{Selection, VisualPosition},
    ReaderDocument, TextPosition,
};
use std::{num::NonZeroIsize, sync::Arc};
use winit::event_loop::EventLoopProxy;

const COMMANDS: NodeId = NodeId(u64::MAX - 32);

fn command_id(button: Button) -> NodeId {
    NodeId(COMMANDS.0 + button as u64)
}

fn attach_commands(update: &mut TreeUpdate, toolbar: ToolbarState, scale: f32) {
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
    bar.set_label("工具栏");
    let mut children = Vec::new();
    let px = |n: f32| f64::from(n * scale);
    for (button, bounds) in view::buttons(toolbar.blocked) {
        let id = command_id(button);
        let mut node = Node::new(Role::Button);
        if button == Button::View {
            node.set_label(format!("视图，当前{}", toolbar.mode.label()));
            node.set_has_popup(HasPopup::Menu);
        } else {
            node.set_label(button.label());
        }
        if toolbar.enabled(button) {
            node.add_action(Action::Click);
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
    state: State,
    mailbox: Arc<Mailbox>,
    edit_node: Option<NodeId>,
    generation: u64,
}

impl Bridge {
    pub(super) fn new(hwnd: NonZeroIsize, proxy: EventLoopProxy<Wake>) -> Self {
        let provider = unsafe {
            Provider::install(hwnd, move |request| {
                let _ = proxy.send_event(Wake::Accessibility(request));
            })
        };
        let mailbox = Arc::new(Mailbox::default());
        Self {
            provider,
            state: State::new(mailbox.clone()),
            mailbox,
            edit_node: None,
            generation: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn source_input_id(&self) -> Option<NodeId> {
        self.edit_node
    }

    fn present(
        &mut self,
        view: PresentedView<'_>,
        document: &Arc<ReaderDocument>,
        selection: Option<(TextPosition, TextPosition)>,
        generation: u64,
        name: &str,
        editable_value: Option<&str>,
        toolbar: ToolbarState,
    ) {
        if !self.state.needed() {
            return;
        }
        self.generation = generation;
        self.state
            .bind_document_source(generation, document.clone(), view.theme);
        let scale = view.projection.factor;
        if let Some(mut update) = self
            .state
            .present(view, generation, generation, name, selection)
        {
            self.edit_node = None;
            if let Some(value) = editable_value {
                if let Some((id, node)) = update
                    .nodes
                    .iter_mut()
                    .find(|(_, n)| n.role() == Role::Document)
                {
                    self.edit_node = Some(*id);
                    node.set_role(Role::MultilineTextInput);
                    node.clear_read_only();
                    node.set_value(value);
                    node.add_action(Action::SetValue);
                }
            }
            attach_commands(&mut update, toolbar, scale);
            if self.state.send(update) {
                if let Some(frame) = self.mailbox.take_frame() {
                    self.provider.submit_frame(frame);
                }
            }
        }
    }
}

impl App {
    pub(super) fn present_accessibility(&mut self, viewport: Viewport) {
        let raw = self.editing_source();
        let toolbar = self.toolbar_state();
        let Some(bridge) = self.accessibility.as_mut().filter(|b| b.state.needed()) else {
            return;
        };
        let relevant = if raw {
            self.source_page.as_ref().and_then(|p| {
                Some((
                    p.layout()?,
                    p.projection.reader(),
                    &p.theme,
                    p.generation,
                    viewport.source?,
                    self.source_scroll,
                    positions(self.editor.selection(), |at| p.projection.position_at(at)),
                ))
            })
        } else {
            self.page.as_ref().and_then(|p| {
                Some((
                    p.layout()?,
                    p.projection.reader(),
                    &p.theme,
                    p.generation,
                    viewport.area,
                    self.rich_scroll,
                    if self.mode.rich_read_only() {
                        self.preview_selection
                    } else {
                        positions(self.editor.selection(), |at| p.projection.position_at(at))
                    },
                ))
            })
        };
        let Some((layout, document, theme, generation, area, scroll, selection)) = relevant else {
            return;
        };
        let view = PresentedView {
            layout,
            document,
            theme,
            first_block: 0,
            copy_font: None,
            projection: Projection {
                offset: [0., scroll],
                origin: [area.left * viewport.scale, area.top * viewport.scale],
                extent: [area.width(), area.height()],
                factor: viewport.scale,
                scroll_max: (layout.content_bottom() + 32. - area.height()).max(0.),
            },
        };
        let name = if raw {
            "Markdown 源码"
        } else if self.mode.rich_read_only() {
            "只读预览"
        } else {
            "可视化文档"
        };
        bridge.present(
            view,
            document,
            selection,
            generation,
            name,
            raw.then(|| &self.editor.source()[self.editor.editable_start()..]),
            toolbar,
        );
    }

    pub(super) fn accessibility_event(&mut self, request: Request) {
        let editing_source = self.editing_source();
        if let Request::Action(action) = &request {
            if action.target_tree == TreeId::ROOT
                && action.action == Action::Click
                && self
                    .accessibility
                    .as_ref()
                    .is_some_and(|b| b.state.needed())
            {
                if let Some((button, _)) = view::buttons(self.blocked.is_some())
                    .into_iter()
                    .find(|(button, _)| action.target_node == command_id(*button))
                {
                    self.button(button);
                    return;
                }
            }
        }
        let Some(bridge) = self.accessibility.as_mut() else {
            return;
        };
        // UIA Value applies to the actual editable source and is a single undoable change.
        if let Request::Action(action) = &request {
            if editing_source
                && self.preedit.is_none()
                && self.source_page.as_ref().is_some_and(|p| {
                    p.generation == bridge.generation
                        && p.projection.revision() == self.editor.revision()
                })
                && action.action == Action::SetValue
                && Some(action.target_node) == bridge.edit_node
                && action.target_tree == TreeId::ROOT
            {
                if let Some(ActionData::Value(value)) = &action.data {
                    if !value.contains('\0') {
                        let start = self.editor.editable_start();
                        let end = self.editor.source().len();
                        let result = self.editor.replace(
                            self.editor.revision(),
                            start..end,
                            value,
                            Selection::caret(start + value.len()),
                        );
                        self.result(result);
                    }
                }
                return;
            }
        }
        match bridge.state.receive(request, bridge.generation) {
            Effect::None => self.redraw(), // includes the first UIA discovery
            Effect::FocusWindow => {
                if let Some(window) = &self.window {
                    window.focus_window();
                }
            }
            Effect::Page(by) => {
                let height = self.viewport().map_or(300., |v| v.area.height());
                self.scroll_by(self.active, height * by);
            }
            Effect::ScrollTo(y) => {
                let now = if self.active == Target::Source {
                    self.source_scroll
                } else {
                    self.rich_scroll
                };
                self.scroll_by(self.active, y - now);
            }
            Effect::RevealSource(anchor, top) => {
                let layout = if self.active == Target::Source {
                    self.source_page.as_ref().and_then(|p| p.layout())
                } else {
                    self.page.as_ref().and_then(|p| p.layout())
                };
                if let Some(y) = layout.and_then(|l| l.measured_viewport_offset(anchor)) {
                    let inset = if top {
                        0.
                    } else {
                        self.viewport()
                            .map_or(0., |v| (v.area.height() - 28.).max(0.))
                    };
                    let now = if self.active == Target::Source {
                        self.source_scroll
                    } else {
                        self.rich_scroll
                    };
                    self.scroll_by(self.active, y - inset - now);
                }
            }
            Effect::SelectText(from, to) => {
                if self.active == Target::Source {
                    if let Some(p) = &self.source_page {
                        let map = |owner: jade_markdown::AccessibilityId, utf16, trailing| {
                            p.projection.source_at(
                                VisualPosition {
                                    block: owner.block,
                                    utf16,
                                },
                                trailing,
                            )
                        };
                        if let Some((anchor, focus)) =
                            map(from.owner, from.utf16, false).zip(map(to.owner, to.utf16, true))
                        {
                            let _ = self.editor.set_selection(Selection { anchor, focus });
                        }
                    }
                } else if let Some(p) = &self.page {
                    let doc = p.projection.reader();
                    if let Some((a, b)) = doc
                        .accessibility_text_position(from.owner, from.utf16)
                        .zip(doc.accessibility_text_position(to.owner, to.utf16))
                    {
                        if self.mode.rich_read_only() {
                            self.preview_selection = Some((a, b));
                        } else if let Some((anchor, focus)) = self
                            .text_at(Target::Rich, a, false)
                            .zip(self.text_at(Target::Rich, b, true))
                        {
                            let _ = self.editor.set_selection(Selection { anchor, focus });
                        }
                    }
                }
                self.redraw();
            }
            Effect::Execute(_, _) => {} // no imaginary host click or copy control
        }
    }
}
