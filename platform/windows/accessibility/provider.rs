//! Register the AccessKit UIA provider on the window's existing message pump.
use super::{AccessibilityFrame, Request, TreeUpdate};
use accesskit::{ActionHandler, ActionRequest, ActivationHandler};
use accesskit_windows::{LogicalAction, LogicalProjection, SubclassingAdapter, HWND};
use std::{num::NonZeroIsize, sync::Arc};

struct Relay(Arc<dyn Fn(Request) + Send + Sync>);

impl ActivationHandler for Relay {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        (self.0)(Request::Initialize);
        // The render owner will publish its real committed view asynchronously.
        // AccessKit supplies the temporary window-only placeholder for the query.
        None
    }
}

impl ActionHandler for Relay {
    fn do_action(&mut self, request: ActionRequest) {
        (self.0)(Request::Action(request));
    }
}

/// UI-thread owner of a native Windows accessibility provider.
pub struct Provider(SubclassingAdapter, Arc<dyn Fn(Request) + Send + Sync>);

impl Provider {
    /// Register discovery before showing/focusing the window. No document is
    /// available to the provider until Windows requests it. Route the callback
    /// to the render owner's queue without waiting for layout or drawing.
    ///
    /// # Safety
    /// The handle must identify a live, hidden Win32 window owned by the calling
    /// thread. Install only one provider per HWND and drop it on the same thread
    /// before replacing the window procedure or destroying the window.
    pub unsafe fn install(
        hwnd: NonZeroIsize,
        notify: impl Fn(Request) + Send + Sync + 'static,
    ) -> Self {
        let notify: Arc<dyn Fn(Request) + Send + Sync> = Arc::new(notify);
        Self(SubclassingAdapter::new(
            HWND(hwnd.get() as *mut _),
            Relay(Arc::clone(&notify)),
            Relay(Arc::clone(&notify)),
        ), notify)
    }

    /// Publish a committed snapshot on the HWND thread. The caller must not
    /// hold a host/render lock: raising UIA events can re-enter discovery.
    pub fn submit(&mut self, update: TreeUpdate) {
        self.submit_frame(AccessibilityFrame::plain(update));
    }

    pub fn submit_frame(&mut self, frame: AccessibilityFrame) {
        let sources = frame.sources.into_iter().map(|source| {
            let super::source::BoundSource { root, revision, document, runs, selection } = source;
            let selection = selection.map(|(a, b)| {
                let document = document.clone();
                let resolve: Arc<dyn Fn() -> Option<std::ops::Range<i32>> + Send + Sync> = Arc::new(move || {
                    let (a, b) = (document.offset_for_position(a)?, document.offset_for_position(b)?);
                    Some(a.min(b)..a.max(b))
                });
                resolve
            });
            let notify = self.1.clone();
            let actions = document.clone();
            LogicalProjection::new(document, runs, move |action| match action {
                LogicalAction::Reveal { offset, top } => {
                    if let Some(anchor) = actions.anchor(offset) {
                        notify(Request::RevealSource(revision, anchor, top));
                    }
                }
                LogicalAction::Select(span) => {
                    if let Some((start, end)) = actions.point(span.start).zip(actions.point(span.end)) {
                        notify(Request::SelectSource(revision, start, end));
                    }
                }
            }).for_root(root).with_selection(selection)
        }).collect();
        if let Some(events) = self.0.update_if_active_with_sources(|| frame.tree, sources) {
            events.raise();
        }
    }
}
