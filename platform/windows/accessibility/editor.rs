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
    pub generation: u64,
    pub label: &'a str,
    /// Exact editable source, without the encoding mark. Never pass it for a rendered pane.
    pub source_value: Option<&'a str>,
    pub writable: bool,
}

struct Surface {
    state: State,
    generation: u64,
    visible: bool,
    writable: bool,
}

pub enum EditorEffect {
    Pane(Pane, Effect),
    SetSourceValue(Box<str>),
}

/// Holds only the platform projection. Before UIA asks to discover this window,
/// neither pane constructs an accessibility tree or copies its text.
pub struct EditorAccessibility {
    active: bool,
    surfaces: [Surface; 3],
    focus: Option<(Pane, Option<NodeId>)>,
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
            }),
            focus: None,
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
        for (pane, view) in Pane::ALL.into_iter().zip(panes) {
            let surface = &mut self.surfaces[pane.slot()];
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
                continue;
            };
            changed |= view.writable != surface.writable;
            surface.writable = view.writable;
            surface.generation = view.generation;
            if pane == Pane::Source {
                source_value = view.source_value;
            }
            if pane == Pane::Preview {
                surface.state.bind_document_source(
                    view.generation,
                    view.document.clone(),
                    view.view.theme,
                );
            }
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
        // The read-only preview keeps the reader's complete logical document
        // provider. Editable ranges are the renderer's committed geometry;
        // the Source value additionally exposes its full exact text.
        let preview = &self.surfaces[Pane::Preview.slot()];
        Some(if preview.visible {
            preview.state.make_frame(tree)
        } else {
            AccessibilityFrame::plain(tree)
        })
    }

    pub fn receive(&mut self, request: Request) -> EditorEffect {
        if matches!(request, Request::Initialize) {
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
            Request::RevealSource(..) | Request::SelectSource(..) => Some(Pane::Preview),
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
        EditorEffect::Pane(target, surface.state.receive(request, surface.generation))
    }

    /// Focus and text selection are independent: changing the focused pane
    /// preserves the other pane's current selection.
    pub fn focus_document(&mut self, pane: Pane) {
        if self.active {
            self.surfaces[pane.slot()].state.focus_document();
        }
    }
}
