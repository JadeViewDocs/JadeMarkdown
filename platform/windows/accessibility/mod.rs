//! Native Windows UI Automation, independent of the drawing backend and windowing crate.
//! Install a [Provider] on the HWND and pass only successfully presented views to [State].
mod frame;
mod measured_text;
mod provider;
mod snapshot;
mod visible_text;

use accesskit::{Action, ActionData, ActionRequest, NodeId, TreeId};
use crate::{AccessibilityAction, AccessibilityId, TextPosition};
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
}

pub enum Effect {
    None,
    FocusWindow,
    Page(f32),
    ScrollTo(f32),
    Execute(AccessibilityId, AccessibilityAction),
    SelectText(SourcePoint, SourcePoint),
}

#[derive(Clone, Copy)]
struct Slot {
    native: NodeId,
    action: Option<AccessibilityAction>,
    picture: bool,
}

impl Slot {
    fn focusable(self) -> bool {
        self.action.is_some() || self.picture
    }
}

/// Latest full snapshot only; a slow native loop does not accumulate frames.
#[derive(Default)]
pub struct Mailbox(Mutex<Option<TreeUpdate>>);

impl Mailbox {
    pub fn take(&self) -> Option<TreeUpdate> {
        self.0.lock().unwrap_or_else(|error| error.into_inner()).take()
    }

    fn put(&self, update: TreeUpdate) -> bool {
        self.0.lock().unwrap_or_else(|error| error.into_inner()).replace(update).is_none()
    }
}

/// Document projection state, owned by the same thread as the renderer.
#[derive(Default)]
pub struct State {
    active: bool,
    revision: u64,
    counter: u64,
    visible: HashMap<AccessibilityId, Slot>,
    focus: Option<NodeId>,
    pending_picture: Option<(u64, usize)>,
    chrome_focused: bool,
    reading: measured_text::Reading,
    stamp: Option<frame::FrameStamp>,
    scroll: (f32, f32),
    published: Option<TreeUpdate>,
    pending: Arc<Mailbox>,
}

impl State {
    pub fn new(pending: Arc<Mailbox>) -> Self {
        Self { pending, ..Self::default() }
    }

    pub fn needed(&self) -> bool {
        self.active
    }

    /// Return true when the HWND thread needs to be woken.
    pub fn send(&self, update: TreeUpdate) -> bool {
        self.pending.put(update)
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
            _ => Effect::None,
        }
    }

    fn action(&mut self, request: ActionRequest) -> Effect {
        if matches!(request.target_node, ROOT | DOCUMENT) {
            return match request.action {
                Action::Focus => {
                    self.pending_picture = None;
                    self.focus = None;
                    if request.target_node == DOCUMENT {
                        self.chrome_focused = false;
                        self.reading.enter(None);
                    }
                    self.stamp = None;
                    Effect::FocusWindow
                }
                Action::SetTextSelection if request.target_node == DOCUMENT => match request.data {
                    Some(ActionData::SetTextSelection(selection)) => self.reading.map_selection(selection)
                        .map_or(Effect::None, |(from, to)| Effect::SelectText(from, to)),
                    _ => Effect::None,
                },
                Action::ScrollUp => Effect::Page(-0.9),
                Action::ScrollDown => Effect::Page(0.9),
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
