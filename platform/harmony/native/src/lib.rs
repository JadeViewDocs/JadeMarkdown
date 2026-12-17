//! HarmonyOS host only. JadeMarkdown is the layout/selection/paint implementation.
#[cfg(target_env = "ohos")]
mod accessibility;
#[cfg(target_env = "ohos")]
mod find;
#[cfg(any(target_env = "ohos", test))]
mod input;
#[cfg(target_env = "ohos")]
mod page;
#[cfg(target_env = "ohos")]
mod selection;
#[cfg(target_env = "ohos")]
mod surface;
#[cfg(target_env = "ohos")]
mod worker;

#[cfg(target_env = "ohos")]
mod bridge {
    use crate::accessibility::{Emit, Request, CANCEL_REVEAL, PAGE_DOWN, STOP};
    use crate::input::Pointer;
    use crate::worker::{self, Callback, Inbox, Metrics, Notify, Release, MAX_BYTES};
    use std::{ffi::c_void, ptr, slice, sync::Arc};

    pub struct Handle(Arc<Inbox>);

    #[no_mangle]
    pub extern "C" fn jm_oh_reader_new(
        context: *mut c_void,
        notify: Notify,
        release: Release,
        accessibility: Emit,
    ) -> *mut Handle {
        let callback = Callback {
            data: context as usize,
            notify,
            release,
            accessibility,
        };
        worker::spawn(callback)
            .map(|inbox| Box::into_raw(Box::new(Handle(inbox))))
            .unwrap_or(ptr::null_mut())
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_close(handle: *mut Handle) {
        if !handle.is_null() {
            let handle = unsafe { Box::from_raw(handle) };
            handle.0.stop();
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_document(
        handle: *const Handle,
        bytes: *const u8,
        len: usize,
        bundled: bool,
        generation: u64,
    ) -> bool {
        let Some(handle) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        if len > MAX_BYTES || len != 0 && bytes.is_null() {
            return false;
        }
        let data = if len == 0 {
            Vec::new()
        } else {
            unsafe { slice::from_raw_parts(bytes, len) }.to_vec()
        };
        handle.0.document(data, bundled, generation);
        true
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_accessibility(
        handle: *const Handle,
        document: u64,
        block: u64,
        part: u64,
        fragment: u64,
        command: u8,
        subscription: u64,
        sequence: u64,
    ) -> bool {
        let Some(handle) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        let (Ok(block), Ok(part), Ok(fragment)) =
            (usize::try_from(block), usize::try_from(part), usize::try_from(fragment))
        else {
            return false;
        };
        if command > PAGE_DOWN && command != CANCEL_REVEAL && command != STOP {
            return false;
        }
        handle.0.accessibility(Request {
            document,
            key: jade_markdown::accessibility::AccessibilityReadingId {
                owner: jade_markdown::AccessibilityId { block, part }, fragment,
            },
            command,
            subscription,
            sequence,
        })
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_surface(handle: *const Handle, id: u64) {
        if let Some(handle) = unsafe { handle.as_ref() } {
            handle.0.update(true, |work| work.surface = Some(id));
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_size(
        handle: *const Handle,
        width: u32,
        height: u32,
        density: f32,
        font_scale: f32,
    ) {
        if !density.is_finite() || !font_scale.is_finite() {
            return;
        }
        if let Some(handle) = unsafe { handle.as_ref() } {
            handle.0.metrics(Metrics {
                width: width.min(8192),
                height: height.min(8192),
                density: density.clamp(0.25, 8.0),
                font_scale: font_scale.clamp(0.5, 3.0),
            });
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_visible(handle: *const Handle, show: bool) {
        if let Some(handle) = unsafe { handle.as_ref() } {
            handle.0.update(true, |work| work.visible = Some(show));
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_theme(handle: *const Handle, dark: bool) {
        if let Some(handle) = unsafe { handle.as_ref() } {
            handle.0.update(true, |work| work.dark = Some(dark));
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_wheel(handle: *const Handle, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            if let Some(handle) = unsafe { handle.as_ref() } {
                handle.0.wheel([x, y]);
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_find(
        handle: *const Handle,
        id: u32,
        bytes: *const u8,
        len: usize,
    ) -> bool {
        let Some(handle) = (unsafe { handle.as_ref() }) else {
            return false;
        };
        if len > jade_markdown::search::MAX_QUERY_BYTES || (len > 0 && bytes.is_null()) {
            return false;
        }
        let bytes = if len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(bytes, len) }
        };
        let Ok(query) = std::str::from_utf8(bytes) else {
            return false;
        };
        handle.0.find(id, query.to_owned());
        true
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_search_colors(
        handle: *const Handle,
        ordinary: i64,
        active: i64,
    ) {
        if let Some(handle) = unsafe { handle.as_ref() } {
            let color = |argb| {
                let [a, r, g, b] = u32::try_from(argb).ok()?.to_be_bytes();
                Some(jade_markdown::skia::Color::from_argb(a, r, g, b))
            };
            handle.0.update(false, |work| {
                work.search_colors = Some([color(ordinary), color(active)]);
            });
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_find_step(
        handle: *const Handle,
        id: u32,
        direction: i32,
    ) {
        if matches!(direction, -1 | 1) {
            if let Some(handle) = unsafe { handle.as_ref() } {
                handle.0.find_step(id, direction);
            }
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn jm_oh_reader_pointer(
        handle: *const Handle,
        action: u32,
        x: f32,
        y: f32,
    ) {
        if action <= 14 && x.is_finite() && y.is_finite() {
            if let Some(handle) = unsafe { handle.as_ref() } {
                handle.0.pointer(Pointer { action, x, y });
            }
        }
    }
}
