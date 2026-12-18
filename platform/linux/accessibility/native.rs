//! Only platform-independent document data crosses into this Linux transport.
//! Never wait for the window or renderer from an AccessKit callback.
use super::document::{action_source_id, Command, Frame};
use super::reading::ReadingText;
use crate::ViewportAnchor;
use accesskit::{
    Action, ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler,
    Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate,
};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

const WINDOW: NodeId = NodeId(0);
const DOCUMENT: NodeId = NodeId(1);

pub type WindowRect = [f64; 4];

pub enum NativeEvent {
    Activated(u64),
    Deactivated(u64),
    Action(u64, ActionRequest),
    RevealReading(u64, TreeId, ViewportAnchor),
}

#[derive(Clone)]
pub struct Demand {
    state: Arc<AtomicU64>,
    stamp: u64,
}

impl Demand {
    pub(super) fn is_current(&self) -> bool {
        self.stamp == self.state.load(Ordering::Acquire)
    }

    pub(super) fn stamp(&self) -> u64 {
        self.stamp
    }
}

pub enum Dispatch {
    /// Start or stop generating document snapshots on the render owner.
    SetDemand(Option<Demand>),
    Command(Command),
}

/// AccessKit's adapter is owned by the window, never by the layout worker.
pub struct Bridge {
    adapter: accesskit_unix::Adapter,
    state: Arc<AtomicU64>,
    opt_in: bool,
    demand: Option<Demand>,
    applied: Option<Applied>,
    reading: Option<Arc<dyn accesskit_unix::DocumentText>>,
    notify: Notify,
}

struct Applied {
    document: TreeId,
    nodes: BTreeMap<NodeId, Node>,
    focus: NodeId,
}

type Notify = Arc<dyn Fn(NativeEvent) + Send + Sync>;

struct Activate(Arc<AtomicU64>, Notify);
struct Deactivate(Arc<AtomicU64>, Notify);
struct HandleAction(Arc<AtomicU64>, Notify);

// Reserve bit 0 for the current state so a queued event or frame from an old
// activation cannot be accepted after a deactivate/reactivate cycle.
fn transition(state: &AtomicU64, active: bool) -> u64 {
    let bit = if active { 1 } else { 0 };
    let old = state
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |old| {
            Some((old & !1).wrapping_add(2) | bit)
        })
        .unwrap_or_else(|old| old);
    (old & !1).wrapping_add(2) | bit
}

impl ActivationHandler for Activate {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let stamp = transition(&self.0, true);
        (self.1)(NativeEvent::Activated(stamp));
        // This is the actual discoverable document, not a temporary full-tree
        // request. It contains no source, layout, title from the file or glyphs.
        Some(discovery_update(None, true))
    }
}

impl DeactivationHandler for Deactivate {
    fn deactivate_accessibility(&mut self) {
        let stamp = transition(&self.0, false);
        (self.1)(NativeEvent::Deactivated(stamp));
    }
}

impl ActionHandler for HandleAction {
    fn do_action(&mut self, request: ActionRequest) {
        let stamp = self.0.load(Ordering::Acquire);
        if stamp & 1 != 0 {
            (self.1)(NativeEvent::Action(stamp, request));
        }
    }
}

impl Bridge {
    /// Call on the native window owner. notify must only queue an event; it
    /// must not call back into AccessKit, render or wait on another thread.
    ///
    /// desktop_opt_in is a per-window explicit choice, not a claim that a
    /// system-wide accessibility setting counts as this window's consumer.
    pub fn new(
        desktop_opt_in: bool,
        notify: impl Fn(NativeEvent) + Send + Sync + 'static,
    ) -> Self {
        let state = Arc::new(AtomicU64::new(0));
        let notify: Notify = Arc::new(notify);
        Self {
            adapter: accesskit_unix::Adapter::new(
                Activate(state.clone(), notify.clone()),
                HandleAction(state.clone(), notify.clone()),
                Deactivate(state.clone(), notify.clone()),
            ),
            state,
            opt_in: desktop_opt_in,
            demand: None,
            applied: None,
            reading: None,
            notify,
        }
    }

    /// Whether this live window has admitted an explicit source-access demand.
    pub fn content_enabled(&self) -> bool {
        self.demand.as_ref().is_some_and(Demand::is_current)
    }

    /// Actual X11 outer/client rectangles in physical screen coordinates.
    pub fn window_bounds(&mut self, outer: WindowRect, inner: WindowRect) {
        self.adapter.set_root_window_bounds(rect(outer), rect(inner));
    }

    pub fn window_focused(&mut self, focused: bool) {
        self.adapter.update_window_focus_state(focused);
    }

    pub fn handle_event(&mut self, event: NativeEvent) -> Option<Dispatch> {
        let current = self.state.load(Ordering::Acquire);
        match event {
            NativeEvent::Activated(stamp) if stamp == current => {
                // An explicit action could already have been delivered for
                // this stamp. Do not undo that enable request.
                if self.demand.as_ref().is_some_and(|d| d.stamp == stamp) {
                    return None;
                }
                self.applied = None;
                self.demand = self.opt_in.then(|| Demand {
                    state: self.state.clone(),
                    stamp,
                });
                Some(Dispatch::SetDemand(self.demand.clone()))
            }
            NativeEvent::Deactivated(stamp) if stamp == current => {
                self.applied = None;
                self.reading = None;
                self.demand = None;
                Some(Dispatch::SetDemand(None))
            }
            NativeEvent::RevealReading(stamp, tree, id) if stamp == current
                && self.applied.as_ref().is_some_and(|frame| frame.document == tree) =>
            {
                Some(Dispatch::Command(Command::RevealReading(tree, id)))
            }
            NativeEvent::Action(stamp, request) if stamp == current => {
                if self.demand.as_ref().is_some_and(|d| d.stamp != stamp) {
                    self.applied = None;
                    self.demand = None;
                }
                if request.target_tree == TreeId::ROOT
                    && request.target_node == DOCUMENT
                    && request.action == Action::Click
                    && self.demand.is_none()
                {
                    let demand = Demand { state: self.state.clone(), stamp };
                    self.demand = Some(demand.clone());
                    return Some(Dispatch::SetDemand(Some(demand)));
                }
                let applied = self.applied.as_ref()?;
                if request.target_tree != applied.document {
                    return None;
                }
                if request.target_node == super::document::DOCUMENT && request.action == Action::Focus {
                    return Some(Dispatch::Command(Command::FocusDocument(applied.document)));
                }
                let data = applied.nodes.get(&request.target_node)?;
                let source = action_source_id(request.action, request.target_node)?;
                let command = match request.action {
                    Action::Focus => Command::Focus(applied.document, source),
                    Action::ScrollIntoView => Command::Reveal(applied.document, source),
                    Action::Click if data.supports_action(Action::Click) => {
                        Command::Click(applied.document, source)
                    }
                    _ => return None,
                };
                Some(Dispatch::Command(command))
            }
            _ => None,
        }
    }

    /// Consume a snapshot only after the corresponding frame was presented.
    /// Diff against the snapshot actually accepted by AccessKit.
    pub fn publish(&mut self, frame: Frame) {
        let Some(demand) = &self.demand else { return };
        if frame.stamp != demand.stamp || !demand.is_current() {
            return;
        }
        let fresh = self
            .applied
            .as_ref()
            .is_none_or(|applied| applied.document != frame.document);
        let stamp = frame.stamp;
        let mut previous = self.applied.take();
        if fresh {
            // First install the graft, without focusing it until its subtree
            // exists. Detaching an older document cannot rebind stale node IDs.
            previous = None;
            let notify = self.notify.clone();
            let tree = frame.document;
            let reading: Arc<dyn accesskit_unix::DocumentText> = Arc::new(ReadingText::new(
                frame.source.clone(), frame.theme.clone(),
                move |id| notify(NativeEvent::RevealReading(stamp, tree, id)),
            ));
            self.adapter.set_document_text(&reading);
            self.reading = Some(reading);
            if !self.apply(stamp, discovery_update(Some(frame.document), false)) {
                return;
            }
        }
        let nodes: Vec<_> = frame
            .nodes
            .iter()
            .filter_map(|(key, node)| {
                (previous.as_ref().and_then(|old| old.nodes.get(key)) != Some(node))
                    .then(|| (*key, node.clone()))
            })
            .collect();
        if fresh || !nodes.is_empty() || previous.as_ref().is_some_and(|old| old.focus != frame.focus) {
            if !self.apply(stamp, TreeUpdate {
                tree_id: frame.document,
                tree: fresh.then(|| TreeInfo::new(super::document::DOCUMENT)),
                nodes,
                focus: frame.focus,
            }) {
                return;
            }
        }
        // Once explicitly enabled, the reader's client area is a real
        // document focus target; AccessKit still gates it on OS window focus.
        if fresh && !self.apply(stamp, TreeUpdate {
            nodes: Vec::new(),
            tree: None,
            tree_id: TreeId::ROOT,
            focus: DOCUMENT,
        }) {
            return;
        }
        self.applied = Some(Applied {
            document: frame.document,
            nodes: frame.nodes,
            focus: frame.focus,
        });
    }

    fn apply(&mut self, stamp: u64, update: TreeUpdate) -> bool {
        let mut applied = false;
        let state = &self.state;
        self.adapter.update_if_active(|| {
            // This closure holds AccessKit's adapter lock. A desktop
            // reactivation may race between sending the parent and its
            // subtree, so recheck here before targeting the old subtree.
            if state.load(Ordering::Acquire) != stamp {
                return TreeUpdate {
                    nodes: Vec::new(),
                    tree: None,
                    tree_id: TreeId::ROOT,
                    focus: WINDOW,
                };
            }
            applied = true;
            update
        });
        applied
    }
}

fn discovery_update(document: Option<TreeId>, initial: bool) -> TreeUpdate {
    let mut window = Node::new(Role::Window);
    window.set_label("JadeMarkdown");
    window.set_children(vec![DOCUMENT]);
    let entry = if let Some(document) = document {
        let mut node = Node::new(Role::GenericContainer);
        node.set_tree_id(document);
        node
    } else {
        let mut node = Node::new(Role::Document);
        node.set_label("Markdown document");
        node.set_description("Activate to make this document available to assistive technology.");
        node.add_action(Action::Click);
        node
    };
    TreeUpdate {
        nodes: vec![(WINDOW, window), (DOCUMENT, entry)],
        tree: initial.then(|| {
            let mut info = TreeInfo::new(WINDOW);
            info.toolkit_name = Some("JadeMarkdown".into());
            info
        }),
        tree_id: TreeId::ROOT,
        focus: WINDOW,
    }
}

fn rect([x0, y0, x1, y1]: WindowRect) -> Rect {
    Rect { x0, y0, x1, y1 }
}
