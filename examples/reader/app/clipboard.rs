//! One native Win32 clipboard path for Unicode text and bitmaps.
use super::Reader;
use std::{ffi::c_void, io, ptr::NonNull, time::Duration};

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;
type Handle = *mut c_void;

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: isize) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, memory: Handle) -> Handle;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, size: usize) -> Handle;
    fn GlobalLock(memory: Handle) -> Handle;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalFree(memory: Handle) -> Handle;
}

impl Reader {
    pub(super) fn clipboard_owner(&self) -> Option<isize> {
        self.native.as_ref().map(|window| window.hwnd)
    }

    pub(super) fn copy_text(&self, text: &str) -> io::Result<()> {
        self.clipboard_owner()
            .ok_or_else(|| io::Error::other("window not available"))
            .and_then(|owner| {
                let units = text.encode_utf16().count();
                write(owner, CF_UNICODETEXT, (units + 1) * 2, |bytes| {
                    for (slot, unit) in bytes.chunks_exact_mut(2).zip(text.encode_utf16()) {
                        slot.copy_from_slice(
                            &(if unit == 0 { 0xfffd } else { unit }).to_le_bytes(),
                        );
                    }
                    bytes[units * 2..].fill(0);
                    Ok(())
                })
            })
    }
}

pub(super) fn write(
    owner: isize,
    format: u32,
    size: usize,
    fill: impl FnOnce(&mut [u8]) -> io::Result<()>,
) -> io::Result<()> {
    // SAFETY: Allocate and lock a movable block of exactly this length. The guards unlock and
    // free it unless ownership has been transferred to Windows by SetClipboardData.
    let mut memory = Memory(Some(
        NonNull::new(unsafe { GlobalAlloc(GMEM_MOVEABLE, size) })
            .ok_or_else(io::Error::last_os_error)?,
    ));
    let handle = memory.0.expect("allocated").as_ptr();
    let bytes = NonNull::new(unsafe { GlobalLock(handle) }).ok_or_else(io::Error::last_os_error)?;
    {
        let _lock = Lock(handle);
        fill(unsafe { std::slice::from_raw_parts_mut(bytes.as_ptr().cast::<u8>(), size) })?;
    }
    let _open = Open::for_owner(owner)?;
    if unsafe { EmptyClipboard() } == 0 || unsafe { SetClipboardData(format, handle) }.is_null() {
        return Err(io::Error::last_os_error());
    }
    memory.0 = None;
    Ok(())
}

struct Memory(Option<NonNull<c_void>>);
impl Drop for Memory {
    fn drop(&mut self) {
        if let Some(p) = self.0 {
            unsafe { GlobalFree(p.as_ptr()) };
        }
    }
}
struct Lock(Handle);
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe { GlobalUnlock(self.0) };
    }
}
struct Open;
impl Open {
    fn for_owner(owner: isize) -> io::Result<Self> {
        for _ in 0..4 {
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if unsafe { OpenClipboard(owner) } != 0 {
            Ok(Self)
        } else {
            Err(io::Error::last_os_error())
        }
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}
