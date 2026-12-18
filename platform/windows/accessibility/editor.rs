//! Project an editor's committed canvases into one HWND UIA tree. This layer
//! does not parse Markdown or own selections: the shared editor and layout do.
use super::{AccessibilityFrame, Effect, PresentedView, Request, State, TreeUpdate, ROOT};
use crate::{ReaderDocument, TextPosition};
use accesskit::{Action, ActionData, NodeId, Role, TreeId, TreeInfo};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pane {
    Source,
    Preview,
    Visual,
}

impl Pane {
    const ALL: [Self; 3] = [Self::Source, Self::Preview, Self::Visual];
    const NODE_SPACE: u64 = 1 << 48;

    fn slot(self) -> usize {
        self as usize
    }

    fn from_node(id: NodeId) -> Option<Self> {
        Self::ALL.get((id.0 / Self::NODE_SPACE) as usize).copied()
    }
}

pub struct PaneView<'a> {
    pub view: PresentedView<'a>,
    pub document: &'a Arc<ReaderDocument>,
    pub selection: Option<(TextPosition, TextPosition)>,
    /// Renderer generation for this pane's current document and geometry.
    pub generation: u64,
    pub label: &'a str,
    /// Exact editable source, without the encoding mark. Never pass it for a rendered pane.
    pub source_value: Option<&'a str>,
    /// Exact parsed task markers supported by this visual view, by document block.
    pub task_editable: Option<&'a dyn Fn(usize) -> bool>,
    pub writable: bool,
}

struct Surface {
    state: State,
    generation: u64,
    visible: bool,
    writable: bool,
    tasks_enabled: bool,
    logical_selection: Option<(TextPosition, TextPosition)>,
    logical_ticket: u64,
}

pub enum EditorEffect {
    Pane(Pane, Effect),
    SetSourceValue(Box<str>),
    ToggleTask(usize),
}

/// Holds only the platform projection. Before UIA asks to discover this window,
/// neither pane constructs an accessibility tree or copies its text.
pub struct EditorAccessibility {
    active: bool,
    surfaces: [Surface; 3],
    focus: Option<(Pane, Option<NodeId>)>,
    editable_tasks: Vec<(NodeId, usize)>,
    next_logical_ticket: u64,
}

impl Default for EditorAccessibility {
    fn default() -> Self {
        Self {
            active: false,
            surfaces: Pane::ALL.map(|pane| Surface {
                state: State {
                    node_base: pane.slot() as u64 * Pane::NODE_SPACE,
                    ..State::default()
                },
                generation: 0,
                visible: false,
                writable: false,
                tasks_enabled: false,
                logical_selection: None,
                logical_ticket: 0,
            }),
            focus: None,
            editable_tasks: Vec::new(),
            next_logical_ticket: 0,
        }
    }
}

impl EditorAccessibility {
    pub fn needed(&self) -> bool {
        self.active
    }

    /// The order of panes is Source, Preview, Visual. A split displays the
    /// source and preview simultaneously; focus never removes the other pane.
    pub fn present(
        &mut self,
        panes: [Option<PaneView<'_>>; 3],
        focused: Pane,
        chrome_focus: Option<NodeId>,
        chrome_changed: bool,
        decorate: impl FnOnce(&mut TreeUpdate),
    ) -> Option<AccessibilityFrame> {
        if !self.active {
            return None;
        }
        let focus_key = (focused, chrome_focus);
        let mut changed = chrome_changed || self.focus != Some(focus_key);
        self.focus = Some(focus_key);
        let mut source_value = None;
        let task_editable = panes[Pane::Visual.slot()]
            .as_ref()
            .and_then(|view| view.task_editable);
        for (pane, view) in Pane::ALL.into_iter().zip(panes) {
            let surface = &mut self.surfaces[pane.slot()];
            let was_visible = surface.visible;
            changed |= surface.visible != view.is_some();
            surface.visible = view.is_some();
            let Some(view) = view else {
                // Retire the cached subtree and source without recycling any
                // IDs if this pane is shown again.
                if surface.state.published.is_some() {
                    surface.state.reset(surface.generation);
                    surface.state.stamp = None;
                    surface.state.text_source = None;
                }
                surface.writable = false;
                surface.tasks_enabled = false;
                surface.logical_selection = None;
                surface.logical_ticket = 0;
                continue;
            };
            if !was_visible || surface.generation != view.generation || surface.writable != view.writable {
                self.next_logical_ticket = self.next_logical_ticket.wrapping_add(1).max(1);
                surface.logical_ticket = self.next_logical_ticket;
            }
            changed |= view.writable != surface.writable;
            changed |= view.task_editable.is_some() != surface.tasks_enabled;
            surface.tasks_enabled = view.task_editable.is_some();
            surface.writable = view.writable;
            surface.generation = view.generation;
            if pane == Pane::Source {
                source_value = view.source_value;
                if surface.state.text_source.as_ref().is_none_or(|(bound, _)| *bound != view.generation) {
                    surface.state.text_source = source_value
                        .and_then(|value| super::source::SourceText::literal(view.document.clone(), value))
                        .map(|source| (view.generation, Arc::new(source)));
                }
            } else {
                surface.state.bind_document_source(
                    view.generation,
                    view.document.clone(),
                    view.view.theme,
                );
            }
            changed |= surface.logical_selection != view.selection;
            surface.logical_selection = view.selection;
            changed |= surface
                .state
                .present(
                    view.view,
                    view.generation,
                    view.generation,
                    view.label,
                    view.selection,
                )
                .is_some();
        }
        if !changed {
            return None;
        }
        let mut root = accesskit::Node::new(Role::Window);
        root.set_label("JadeMarkdown Editor");
        root.add_action(Action::Focus);
        let mut children = Vec::with_capacity(3);
        let mut nodes = Vec::new();
        let mut focus = ROOT;
        self.editable_tasks.clear();
        for pane in Pane::ALL {
            let surface = &self.surfaces[pane.slot()];
            let state = &surface.state;
            let Some(snapshot) = state.published.as_ref().filter(|_| surface.visible) else {
                continue;
            };
            let document_id = state.document_id();
            children.push(document_id);
            if pane == focused {
                focus = snapshot.focus;
            }
            for (id, node) in &snapshot.nodes {
                if *id == ROOT {
                    continue;
                }
                let mut node = node.clone();
                if *id == document_id && pane != Pane::Preview {
                    node.set_role(Role::MultilineTextInput);
                    if surface.writable {
                        node.clear_read_only();
                    }
                    if pane == Pane::Source {
                        if let Some(value) = source_value {
                            node.set_value(value);
                            if surface.writable {
                                node.add_action(Action::SetValue);
                            }
                        }
                    }
                    // Visual uses actual TextRuns and native text-selection
                    // queries, not a fake Value setter which would lose markup.
                }
                if node.role() == Role::CheckBox {
                    let editable = task_editable
                        .filter(|_| pane == Pane::Visual)
                        .and_then(|is_editable| {
                            state.visible.iter().find_map(|(&owner, slot)| {
                                (slot.native == *id && owner.part == 0 && is_editable(owner.block))
                                    .then_some(owner.block)
                            })
                        });
                    if let Some(block) = editable {
                        node.clear_read_only();
                        node.add_action(Action::Click);
                        self.editable_tasks.push((*id, block));
                    } else {
                        // Keep the checked state available to UIA, but do not
                        // expose a successful no-op Toggle for preview/locked tasks.
                        node.set_disabled();
                    }
                }
                nodes.push((*id, node));
            }
        }
        if children.is_empty() {
            return None;
        }
        root.set_children(children);
        nodes.push((ROOT, root));
        let mut tree = TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(ROOT)),
            tree_id: TreeId::ROOT,
            focus: chrome_focus.unwrap_or(focus),
        };
        decorate(&mut tree);
        // Each pane owns its own full-text transcript. Measured ranges and
        // bounding boxes continue to come only from the committed viewport.
        Some(AccessibilityFrame {
            tree,
            sources: self.surfaces.iter().filter(|surface| surface.visible)
                .filter_map(|surface| {
                    let mut source = surface.state.bound_source()?;
                    source.revision = surface.logical_ticket;
                    source.selection = surface.logical_selection;
                    Some(source)
                }).collect(),
        })
    }

    pub fn receive(&mut self, request: Request) -> EditorEffect {
        if matches!(request, Request::Initialize) {
            self.editable_tasks.clear();
            self.active = true;
            self.focus = None;
            for pane in &mut self.surfaces {
                pane.state.receive(Request::Initialize, pane.generation);
            }
            return EditorEffect::Pane(Pane::Source, Effect::None);
        }
        let focused = self.focus.map(|(pane, _)| pane).unwrap_or(Pane::Source);
        let target = match &request {
            Request::Action(action) if action.target_node != ROOT => {
                Pane::from_node(action.target_node)
            }
            Request::RevealSource(ticket, ..) | Request::SelectSource(ticket, ..) => {
                Pane::ALL.into_iter().find(|&pane| {
                    let surface = &self.surfaces[pane.slot()];
                    surface.visible && surface.logical_ticket == *ticket
                })
            }
            _ => Some(focused),
        };
        let Some(target) = target else {
            return EditorEffect::Pane(focused, Effect::None);
        };
        let surface = &mut self.surfaces[target.slot()];
        if !self.active || !surface.visible {
            return EditorEffect::Pane(target, Effect::None);
        }
        if let Request::Action(action) = &request {
            if target == Pane::Visual
                && action.target_tree == TreeId::ROOT
                && action.action == Action::Click
            {
                if let Some(&(_, block)) = self
                    .editable_tasks
                    .iter()
                    .find(|(id, _)| *id == action.target_node)
                {
                    return EditorEffect::ToggleTask(block);
                }
            }
            if target == Pane::Source
                && surface.writable
                && action.target_tree == TreeId::ROOT
                && action.target_node == surface.state.document_id()
                && action.action == Action::SetValue
            {
                if let Some(ActionData::Value(value)) = &action.data {
                    return EditorEffect::SetSourceValue(value.clone());
                }
            }
        }
        // Pending logical actions cannot cross a pane switch or read-only
        // transition, even when those panes share the same renderer revision.
        let request = match request {
            Request::RevealSource(_, anchor, top) => Request::RevealSource(surface.generation, anchor, top),
            Request::SelectSource(_, from, to) => Request::SelectSource(surface.generation, from, to),
            other => other,
        };
        EditorEffect::Pane(target, surface.state.receive(request, surface.generation))
    }

    /// Focus and text selection are independent: changing the focused pane
    /// preserves the other pane's current selection.
    pub fn focus_document(&mut self, pane: Pane) {
        if self.active {
            self.surfaces[pane.slot()].state.focus_document();
        }
    }

    /// Match the standalone reader: on a real pointer press only a painted
    /// text run may seed the pane's reading caret, and real controls retain
    /// their own semantic focus. Coordinates are physical client pixels.
    pub fn focus_pointer(&mut self, pane: Pane, point: [f64; 2], anchor: Option<TextPosition>) {
        let surface = &mut self.surfaces[pane.slot()];
        if self.active && surface.visible {
            surface.state.focus_pointer(surface.generation, point, anchor);
        }
    }
}
