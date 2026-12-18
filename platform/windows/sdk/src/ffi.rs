//! Versioned C boundary. Rust ownership never crosses the DLL interface.
use crate::window::{Handler, Window};
use jade_markdown::HeadingId;
use std::{
    ffi::{c_char, c_void, OsString},
    mem,
    os::windows::ffi::OsStringExt,
    panic::{catch_unwind, AssertUnwindSafe},
    path::PathBuf,
    ptr, slice, str,
};
use windows_sys::Win32::{
    Foundation::HWND, System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

type Status = i32;
const OK: Status = 0;
const NO_SELECTION: Status = 1;
const BUFFER_TOO_SMALL: Status = 2;
const QUEUED: Status = 3;
const INVALID_ARGUMENT: Status = -1;
const WIN32_ERROR: Status = -2;
const WRONG_THREAD: Status = -3;
const WINDOW_DESTROYED: Status = -4;
const BUSY: Status = -5;
const INVALID_UTF8: Status = -6;
const INTERNAL_ERROR: Status = -7;
const STALE_DOCUMENT: Status = -8;

#[repr(C)]
pub struct HeadingInfo {
    block: usize,
    level: u32,
    has_source_range: u32,
    source_start: usize,
    source_end: usize,
}

type OutlineVisitor = unsafe extern "C" fn(*mut c_void, u64, *const HeadingInfo, *const c_char, usize);

fn status(action: impl FnOnce() -> Result<Status, Status>) -> Status {
    match catch_unwind(AssertUnwindSafe(action)) {
        Ok(Ok(result) | Err(result)) => result,
        Err(_) => INTERNAL_ERROR,
    }
}

// A live handle is allocated once, never shared, and freed by destroy, not DestroyWindow.
// Only the immutable owner id is read before verifying the calling thread.
unsafe fn owned<'a>(view: *const Window) -> Result<&'a Window, Status> {
    if view.is_null() {
        return Err(INVALID_ARGUMENT);
    }
    if ptr::addr_of!((*view).thread).read() != GetCurrentThreadId() {
        return Err(WRONG_THREAD);
    }
    Ok(&*view)
}

unsafe fn alive<'a>(view: *const Window) -> Result<&'a Window, Status> {
    let view = owned(view)?;
    if view.hwnd().is_null() {
        return Err(WINDOW_DESTROYED);
    }
    Ok(view)
}

unsafe fn input<'a, T>(data: *const T, length: usize) -> Result<&'a [T], Status> {
    if length == 0 {
        return Ok(&[]);
    }
    if data.is_null() || length > isize::MAX as usize / mem::size_of::<T>() {
        return Err(INVALID_ARGUMENT);
    }
    Ok(slice::from_raw_parts(data, length))
}

#[no_mangle]
pub extern "C" fn jade_markdown_abi_version() -> u32 {
    0x0001_0001
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_create(parent: HWND, out: *mut *mut Window) -> Status {
    status(|| {
        if out.is_null() {
            return Err(INVALID_ARGUMENT);
        }
        out.write(ptr::null_mut());
        if parent.is_null() {
            return Err(INVALID_ARGUMENT);
        }
        let thread = GetWindowThreadProcessId(parent, ptr::null_mut());
        if thread == 0 {
            return Err(WIN32_ERROR);
        }
        if thread != GetCurrentThreadId() {
            return Err(WRONG_THREAD);
        }
        let wnd = Window::create(parent).ok_or(WIN32_ERROR)?;
        out.write(Box::into_raw(wnd));
        Ok(OK)
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_hwnd(view: *const Window) -> HWND {
    owned(view).map_or(ptr::null_mut(), Window::hwnd)
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_destroy(view: *mut Window) -> Status {
    status(|| {
        let wnd = owned(view)?;
        if wnd.busy() {
            return Err(BUSY);
        }
        if !wnd.close() {
            return Err(WIN32_ERROR);
        }
        drop(Box::from_raw(view));
        Ok(OK)
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_set_document(
    view: *mut Window,
    markdown: *const c_char,
    markdown_length: usize,
    image_root: *const u16,
    image_root_length: usize,
) -> Status {
    status(|| {
        let wnd = alive(view)?;
        let markdown = str::from_utf8(input(markdown.cast::<u8>(), markdown_length)?)
            .map_err(|_| INVALID_UTF8)?;
        let root = input(image_root, image_root_length)?;
        let root = if root.is_empty() {
            None
        } else {
            if root.contains(&0) {
                return Err(INVALID_ARGUMENT);
            }
            let path = PathBuf::from(OsString::from_wide(root));
            if !path.is_absolute() {
                return Err(INVALID_ARGUMENT);
            }
            Some(path)
        };
        wnd.view
            .try_borrow_mut()
            .map_err(|_| BUSY)?
            .document(markdown, root);
        wnd.redraw();
        Ok(OK)
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_visit_outline(
    view: *mut Window,
    visitor: Option<OutlineVisitor>,
    context: *mut c_void,
    out_revision: *mut u64,
) -> Status {
    status(|| {
        let wnd = alive(view)?;
        if out_revision.is_null() {
            return Err(INVALID_ARGUMENT);
        }
        let (revision, document) = wnd.view.try_borrow().map_err(|_| BUSY)?.outline_snapshot();
        out_revision.write(revision);
        if let Some(visitor) = visitor {
            let _dispatch = wnd.guard_dispatch();
            // Traverse a retained document, not a borrow of the live View.
            // A reentrant document change does not change this snapshot.
            for entry in document.outline() {
                let (has_source_range, source_start, source_end) = entry.source_range
                    .map_or((0, 0, 0), |range| (1, range.start, range.end));
                let info = HeadingInfo {
                    block: entry.id.block(),
                    level: u32::from(entry.level),
                    has_source_range,
                    source_start,
                    source_end,
                };
                visitor(context, revision, &info, entry.text.as_ptr().cast(), entry.text.len());
            }
        }
        Ok(OK)
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_scroll_to_heading(
    view: *mut Window,
    revision: u64,
    block: usize,
) -> Status {
    status(|| {
        let wnd = alive(view)?;
        let mut current = wnd.view.try_borrow_mut().map_err(|_| BUSY)?;
        if !current.accepts_outline_revision(revision) {
            return Err(STALE_DOCUMENT);
        }
        let applied = current.reveal_heading(HeadingId::from_block(block)).ok_or(INVALID_ARGUMENT)?;
        drop(current);
        wnd.redraw();
        Ok(if applied { OK } else { QUEUED })
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_set_dark_mode(view: *mut Window, enabled: i32) -> Status {
    status(|| {
        let wnd = alive(view)?;
        if !matches!(enabled, 0 | 1) {
            return Err(INVALID_ARGUMENT);
        }
        wnd.view
            .try_borrow_mut()
            .map_err(|_| BUSY)?
            .set_dark(enabled == 1);
        wnd.redraw();
        Ok(OK)
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_select_all(view: *mut Window) -> Status {
    status(|| {
        let wnd = alive(view)?;
        wnd.view.try_borrow_mut().map_err(|_| BUSY)?.select_all();
        wnd.redraw();
        Ok(OK)
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_copy_selection(view: *mut Window) -> Status {
    status(|| {
        let wnd = alive(view)?;
        let result = wnd
            .view
            .try_borrow()
            .map_err(|_| BUSY)?
            .copy(wnd.hwnd())
            .map_err(|_| WIN32_ERROR)?;
        Ok(if result { OK } else { NO_SELECTION })
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_selected_text_utf8(
    view: *mut Window,
    buffer: *mut c_char,
    capacity: usize,
    out_required: *mut usize,
) -> Status {
    status(|| {
        let wnd = alive(view)?;
        if out_required.is_null() || (buffer.is_null() && capacity != 0) {
            return Err(INVALID_ARGUMENT);
        }
        let text = wnd.view.try_borrow().map_err(|_| BUSY)?.selected_text();
        let required = text.len() + 1;
        out_required.write(required);
        if !buffer.is_null() {
            if capacity < required {
                return Ok(BUFFER_TOO_SMALL);
            }
            ptr::copy_nonoverlapping(text.as_ptr(), buffer.cast(), text.len());
            buffer.add(text.len()).write(0);
        }
        Ok(OK)
    })
}

#[no_mangle]
pub unsafe extern "C" fn jade_markdown_set_event_handler(
    view: *mut Window,
    handler: Option<Handler>,
    context: *mut c_void,
) -> Status {
    status(|| {
        alive(view)?
            .callback
            .set(handler.map(|handler| (handler, context)));
        Ok(OK)
    })
}
