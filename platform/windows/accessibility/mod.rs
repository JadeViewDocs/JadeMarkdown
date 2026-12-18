//! Native Windows UI Automation, independent of the drawing backend and windowing crate.
//! Install a [Provider] on the HWND and pass only successfully presented views to [State].
#[cfg(feature = "editor")]
pub mod editor;
mod frame;
mod measured_text;
mod literal_text;
mod provider;
mod snapshot;
mod source;
pub use source::AccessibilityFrame;
mod visible_text;

use accesskit::{Action, ActionData, ActionRequest, NodeId, Point, Rect, Role, ScrollHint, ScrollUnit, TreeId};
use crate::{AccessibilityAction, AccessibilityId, ReaderDocument, TextPosition, Theme, ViewportAnchor};
use std::{collections::HashMap, sync::{Arc, Mutex}};

pub use accesskit::TreeUpdate;
pub use frame::{PresentedView, Projection};
pub use measured_text::SourcePoint;
pub use provider::Provider;

const ROOT: NodeId = NodeId(1);
const DOCUMENT: NodeId = NodeId(2);

/// Provider work to queue on the render owner; never process layout in a UIA callback.
pub enum Request {
    Initialize,
    Action(ActionRequest),
    RevealSource(u64, ViewportAnchor, bool),
    SelectSource(u64, SourcePoint, SourcePoint),
}

pub enum Effect {
    None,
    FocusWindow,
    Page(f32),
    ScrollTo(f32),
    RevealSource(ViewportAnchor, bool),
    Execute(AccessibilityId, AccessibilityAction),
    SelectText(SourcePoint, SourcePoint),
}

#[derive(Clone, Copy)]
struct Slot {
    native: NodeId,
    action: Option<AccessibilityAction>,
    picture: bool,
    quote_text: Option<NodeId>,
    scroll_bounds: Option<[f32; 2]>,
    pointer_bounds: Option<Rect>,
}

impl Slot {
    fn focusable(self) -> bool {
        self.action.is_some() || self.picture || self.pointer_bounds.is_some()
    }
}

/// Latest full snapshot only; a slow native loop does not accumulate frames.
#[derive(Default)]
pub struct Mailbox(Mutex<Option<AccessibilityFrame>>);

impl Mailbox {
    pub fn take(&self) -> Option<TreeUpdate> {
        self.take_frame().map(|frame| frame.tree)
    }

    pub fn take_frame(&self) -> Option<AccessibilityFrame> {
        self.0.lock().unwrap_or_else(|error| error.into_inner()).take()
    }

    fn put(&self, update: AccessibilityFrame) -> bool {
        self.0.lock().unwrap_or_else(|error| error.into_inner()).replace(update).is_none()
    }
}

/// Document projection state, owned by the same thread as the renderer.
#[derive(Default)]
pub struct State {
    active: bool,
    revision: u64,
    counter: u64,
    node_base: u64,
    visible: HashMap<AccessibilityId, Slot>,
    focus: Option<NodeId>,
    pending_picture: Option<(u64, usize)>,
    chrome_focused: bool,
    reading: measured_text::Reading,
    stamp: Option<frame::FrameStamp>,
    scroll: (f32, f32),
    text_scroll: Option<Projection>,
    text_source: Option<(u64, Arc<source::SourceText>)>,
    published: Option<TreeUpdate>,
    pending: Arc<Mailbox>,
}

impl State {
    fn next_native_id(&mut self) -> NodeId {
        self.counter += 1;
        NodeId(self.counter + self.document_id().0)
    }

    fn document_id(&self) -> NodeId {
        NodeId(self.node_base + DOCUMENT.0)
    }

    pub fn new(pending: Arc<Mailbox>) -> Self {
        Self { pending, ..Self::default() }
    }

    pub fn needed(&self) -> bool {
        self.active
    }

    /// Return true when the HWND thread needs to be woken.
    pub fn send(&self, update: TreeUpdate) -> bool {
        self.pending.put(self.make_frame(update))
    }

    fn make_frame(&self, tree: TreeUpdate) -> AccessibilityFrame {
        AccessibilityFrame { tree, sources: self.bound_source().into_iter().collect() }
    }

    fn bound_source(&self) -> Option<source::BoundSource> {
        self.text_source.as_ref()
            .filter(|(revision, _)| *revision == self.revision)
            .map(|(revision, source)| source::BoundSource {
                root: self.document_id(),
                revision: *revision,
                document: source.clone(),
                runs: self.reading.logical_runs(),
                selection: None,
            })
    }

    /// Supply the immutable source owned by this committed frame. No text is
    /// indexed here; the Windows document provider first asks for it on demand.
    pub fn bind_document_source(&mut self, revision: u64, document: Arc<ReaderDocument>, theme: &Theme) {
        if self.active && self.text_source.as_ref().is_none_or(|(bound, _)| *bound != revision) {
            self.text_source = Some((revision, Arc::new(source::SourceText::new(document, theme))));
        }
    }

    pub fn focus_document(&mut self) {
        self.focus_text_at(None);
    }

    pub fn focus_text_at(&mut self, position: Option<TextPosition>) {
        self.pending_picture = None;
        self.focus = None;
        self.chrome_focused = false;
        self.reading.enter(position);
        self.stamp = None;
    }

    /// Called for an actual decoded-image click, not for pointer hover or drag.
    pub fn focus_picture(&mut self, revision: u64, block: usize) {
        if self.active {
            self.pending_picture = Some((revision, block));
            self.stamp = None;
        }
    }

    /// Unlike drag selection, a click must hit painted content, not nearby text.
    pub fn focus_pointer(&mut self, revision: u64, point: [f64; 2], anchor: Option<TextPosition>) {
        if !self.active || self.revision != revision {
            return;
        }
        let point = Point::new(point[0], point[1]);
        let target = self.visible.values().filter_map(|slot| {
            let bounds = slot.pointer_bounds.filter(|bounds| bounds.contains(point))?;
            Some((slot.native, bounds.width() * bounds.height()))
        }).min_by(|(a, area_a), (b, area_b)| area_a.total_cmp(area_b).then(a.0.cmp(&b.0)));
        if let Some((id, _)) = target {
            self.pending_picture = None;
            self.focus = Some(id);
            self.chrome_focused = false;
            self.stamp = None;
        } else if anchor.is_some() && self.published.as_ref().is_some_and(|snapshot| {
            snapshot.nodes.iter().any(|(_, node)| {
                node.role() == Role::TextRun && node.bounds().is_some_and(|bounds| bounds.contains(point))
            })
        }) {
            self.focus_text_at(anchor);
        }
    }

    pub fn focus_chrome(&mut self) {
        self.pending_picture = None;
        if !self.chrome_focused {
            self.focus = None;
            self.chrome_focused = true;
            self.stamp = None;
        }
    }

    pub fn window_activated(&mut self) {
        // The HWND subclass handles native focus; preserve the currently
        // focused link, picture or search field when the window is reactivated.
        if !self.chrome_focused && self.focus.is_none() {
            self.reading.enter(None);
            self.stamp = None;
        }
    }

    fn reset(&mut self, revision: u64) {
        self.revision = revision;
        self.visible.clear();
        self.reading.reset();
        self.stamp = self.stamp.filter(|stamp| stamp.document_revision == revision);
        self.pending_picture = None;
        self.focus = None;
        self.scroll = (0.0, 0.0);
        self.text_scroll = None;
        self.text_source = self.text_source.take().filter(|(bound, _)| *bound == revision);
        self.published = None;
        let _ = self.pending.take();
        // Never recycle a native ID for an object from another document.
    }

    pub fn receive(&mut self, request: Request, document_revision: u64) -> Effect {
        if self.revision != document_revision {
            self.reset(document_revision);
        }
        match request {
            Request::Initialize => {
                self.active = true;
                self.published = None;
                self.stamp = None;
                Effect::None
            }
            Request::Action(request) if self.active && request.target_tree == TreeId::ROOT => {
                self.action(request)
            }
            Request::RevealSource(revision, anchor, top)
                if self.active && revision == document_revision => Effect::RevealSource(anchor, top),
            Request::SelectSource(revision, from, to)
                if self.active && revision == document_revision => Effect::SelectText(from, to),
            _ => Effect::None,
        }
    }

    fn scroll_text_into_view(&self, target: NodeId, data: Option<ActionData>) -> Effect {
        let Some(view) = self.text_scroll else { return Effect::None };
        let bounds = self.reading.scroll_bounds(target).or_else(|| {
            self.visible.values()
                .find(|slot| slot.native == target || slot.quote_text == Some(target))
                .and_then(|slot| slot.scroll_bounds)
        });
        let Some([top, bottom]) = bounds else { return Effect::None };
        let start = view.offset[1];
        let end = start + view.extent[1];
        let y = match data {
            Some(ActionData::ScrollHint(ScrollHint::TopEdge | ScrollHint::TopLeft)) => top,
            Some(ActionData::ScrollHint(ScrollHint::BottomEdge | ScrollHint::BottomRight)) => {
                bottom - view.extent[1]
            }
            _ if top < start => top,
            _ if bottom > end => bottom - view.extent[1],
            _ => return Effect::None,
        };
        let y = y.clamp(0.0, view.scroll_max);
        if y == start { Effect::None } else { Effect::ScrollTo(y) }
    }

    fn action(&mut self, request: ActionRequest) -> Effect {
        if request.action == Action::ScrollIntoView {
            return self.scroll_text_into_view(request.target_node, request.data);
        }
        let document_id = self.document_id();
        if request.target_node == ROOT || request.target_node == document_id {
            return match request.action {
                Action::Focus => {
                    self.pending_picture = None;
                    self.focus = None;
                    if request.target_node == document_id {
                        self.chrome_focused = false;
                        self.reading.enter(None);
                    }
                    self.stamp = None;
                    Effect::FocusWindow
                }
                Action::SetTextSelection if request.target_node == document_id => match request.data {
                    Some(ActionData::SetTextSelection(selection)) => self.reading.map_selection(selection)
                        .map_or(Effect::None, |(from, to)| Effect::SelectText(from, to)),
                    _ => Effect::None,
                },
                Action::ScrollUp | Action::ScrollDown => {
                    let sign = if request.action == Action::ScrollUp { -1.0 } else { 1.0 };
                    let step = match request.data {
                        Some(ActionData::ScrollUnit(ScrollUnit::Item)) => 0.1,
                        _ => 0.9,
                    };
                    Effect::Page(sign * step)
                },
                Action::SetScrollOffset if self.scroll.0 > 0.0 && self.scroll.1 > 0.0 => {
                    match request.data {
                        Some(ActionData::SetScrollOffset(point)) if point.y.is_finite() => {
                            Effect::ScrollTo((point.y / f64::from(self.scroll.0))
                                .clamp(0.0, f64::from(self.scroll.1)) as f32)
                        }
                        _ => Effect::None,
                    }
                }
                _ => Effect::None,
            };
        }
        let Some((&id, slot)) = self.visible.iter().find(|(_, slot)| slot.native == request.target_node)
        else {
            return Effect::None;
        };
        match request.action {
            Action::Focus if slot.focusable() => {
                self.pending_picture = None;
                self.focus = Some(slot.native);
                self.chrome_focused = false;
                self.stamp = None;
                Effect::FocusWindow
            }
            Action::Click => slot.action.map_or(Effect::None, |action| Effect::Execute(id, action)),
            _ => Effect::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_focus_uses_committed_bounds_and_does_not_snap_blank_space() {
        let mut state = State { active: true, revision: 7, ..State::default() };
        for (block, native, rect) in [
            (0, NodeId(8), Rect::new(0.0, 0.0, 80.0, 30.0)),
            (1, NodeId(9), Rect::new(10.0, 5.0, 40.0, 20.0)),
        ] {
            state.visible.insert(AccessibilityId { block, part: 0 }, Slot {
                native, action: None, picture: false, quote_text: None, scroll_bounds: None, pointer_bounds: Some(rect),
            });
        }
        state.focus_pointer(7, [20.0, 10.0], None);
        assert_eq!(state.focus, Some(NodeId(9)), "focus the most specific target");
        let doc = crate::ReaderDocument::parse("Nearest text");
        let anchor = doc.accessibility_text_position(AccessibilityId { block: 0, part: 0 }, 0);
        assert!(anchor.is_some());
        let mut text = accesskit::Node::new(Role::TextRun);
        text.set_bounds(Rect::new(95.0, 45.0, 145.0, 60.0));
        state.published = Some(TreeUpdate {
            nodes: vec![(NodeId(10), text)], tree: None, tree_id: TreeId::ROOT, focus: NodeId(9),
        });
        state.focus_pointer(7, [90.0, 45.0], anchor);
        assert_eq!(state.focus, Some(NodeId(9)), "blank space must not reset focus");
        state.focus_pointer(8, [65.0, 10.0], None);
        assert_eq!(state.focus, Some(NodeId(9)), "ignore stale document geometry");
        state.focus_pointer(7, [106.0, 50.0], anchor);
        assert_eq!(state.focus, None, "painted text returns to document focus");
    }
}
