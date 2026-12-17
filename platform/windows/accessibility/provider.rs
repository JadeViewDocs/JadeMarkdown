//! Register the AccessKit UIA provider on the window's existing message pump.
use super::{Request, TreeUpdate};
use accesskit::{ActionHandler, ActionRequest, ActivationHandler};
use accesskit_windows::{SubclassingAdapter, HWND};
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
pub struct Provider(SubclassingAdapter);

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
            Relay(notify),
        ))
    }

    /// Publish a committed snapshot on the HWND thread. The caller must not
    /// hold a host/render lock: raising UIA events can re-enter discovery.
    pub fn submit(&mut self, update: TreeUpdate) {
        if let Some(events) = self.0.update_if_active(|| update) {
            events.raise();
        }
    }
}
