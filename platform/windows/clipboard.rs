//! One native Win32 clipboard path for Unicode text and bitmaps.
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
    #[cfg(feature = "editor")]
    fn GetClipboardData(format: u32) -> Handle;
    #[cfg(feature = "editor")]
    fn IsClipboardFormatAvailable(format: u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, size: usize) -> Handle;
    fn GlobalLock(memory: Handle) -> Handle;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalFree(memory: Handle) -> Handle;
    #[cfg(feature = "editor")]
    fn GlobalSize(memory: Handle) -> usize;
}

/// Write plain Unicode text to the current Win32 clipboard.
pub fn copy_text(owner: isize, text: &str) -> io::Result<()> {
    let units = text.encode_utf16().count();
    write(owner, CF_UNICODETEXT, (units + 1) * 2, |bytes| {
        for (slot, unit) in bytes.chunks_exact_mut(2).zip(text.encode_utf16()) {
            slot.copy_from_slice(&(if unit == 0 { 0xfffd } else { unit }).to_le_bytes());
        }
        bytes[units * 2..].fill(0);
        Ok(())
    })
}
/// Check Unicode text availability for a menu without opening or reading the clipboard.
#[cfg(feature = "editor")]
pub fn has_text() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 }
}

/// Read bounded plain Unicode text for visual editing. Does not accept rich clipboard formats.
#[cfg(feature = "editor")]
pub fn paste_text(owner: isize) -> io::Result<String> {
    let _open = Open::for_owner(owner)?;
    let handle = NonNull::new(unsafe { GetClipboardData(CF_UNICODETEXT) })
        .ok_or_else(io::Error::last_os_error)?;
    let bytes = unsafe { GlobalSize(handle.as_ptr()) };
    if bytes < 2 || bytes > 16 * 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Clipboard text is too large or invalid."));
    }
    let ptr = NonNull::new(unsafe { GlobalLock(handle.as_ptr()) })
        .ok_or_else(io::Error::last_os_error)?;
    let _lock = Lock(handle.as_ptr());
    let text = unsafe { std::slice::from_raw_parts(ptr.as_ptr().cast::<u16>(), bytes / 2) };
    let len = text.iter().position(|unit| *unit == 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Clipboard text lacks a terminator."))?;
    String::from_utf16(&text[..len]).map_err(io::Error::other)
}

pub fn write(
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
