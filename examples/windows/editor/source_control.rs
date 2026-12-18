//! The Source pane is an actual Win32 text editor; it is hidden in Visual.
use super::Wake;
use jade_markdown::editor::{byte_to_utf16, utf16_to_byte, Selection};
use std::{cell::Cell, ffi::c_void, io, ptr};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT},
    System::LibraryLoader::LoadLibraryW,
    UI::{
        Controls::EM_SCROLLCARET,
        Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_F6, VK_SHIFT},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};
use winit::event_loop::EventLoopProxy;

const SOURCE: usize = 17;
const CHANGE: usize = 0x300; // EN_CHANGE
const EM_EXGETSEL: u32 = WM_USER + 52;
const EM_EXLIMITTEXT: u32 = WM_USER + 53;
const EM_EXSETSEL: u32 = WM_USER + 55;
const EM_SETEVENTMASK: u32 = WM_USER + 69;
const EM_SETUNDOLIMIT: u32 = WM_USER + 82;
const EM_GETTEXTEX: u32 = WM_USER + 94;

#[repr(C)]
struct TextRequest {
    bytes: u32,
    flags: u32,
    codepage: u32,
    default_char: *const u8,
    used_default: *mut i32,
}

#[repr(C)]
#[derive(Default)]
struct CharRange {
    min: i32,
    max: i32,
}

struct Callbacks {
    proxy: EventLoopProxy<Wake>,
    updating: Cell<bool>,
    composition: Cell<bool>,
}

pub struct SourceControl {
    parent: HWND,
    child: HWND,
    module: HMODULE,
    callbacks: Box<Callbacks>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

impl SourceControl {
    pub fn new(parent: HWND, proxy: EventLoopProxy<Wake>) -> io::Result<Self> {
        let module = unsafe { LoadLibraryW(wide("Msftedit.dll").as_ptr()) };
        if module.is_null() {
            return Err(io::Error::last_os_error());
        }
        let child = unsafe {
            CreateWindowExW(
                0,
                wide("RICHEDIT50W").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD
                    | WS_TABSTOP
                    | WS_VSCROLL
                    | ES_MULTILINE as u32
                    | ES_WANTRETURN as u32
                    | ES_AUTOVSCROLL as u32
                    | ES_NOHIDESEL as u32,
                0,
                0,
                1,
                1,
                parent,
                SOURCE as *mut c_void,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if child.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                FreeLibrary(module);
            }
            return Err(err);
        }
        let this = Self {
            parent,
            child,
            module,
            callbacks: Box::new(Callbacks {
                proxy,
                updating: Cell::new(false),
                composition: Cell::new(false),
            }),
        };
        let data = this.callbacks.as_ref() as *const Callbacks as usize;
        unsafe {
            if SetWindowSubclass(parent, Some(parent_proc), SOURCE, data) == 0
                || SetWindowSubclass(child, Some(child_proc), SOURCE, data) == 0
            {
                return Err(io::Error::last_os_error());
            }
            SendMessageW(
                child,
                WM_SETFONT,
                GetStockObject(DEFAULT_GUI_FONT) as usize,
                0,
            );
            SendMessageW(child, EM_SETUNDOLIMIT, 0, 0); // shared editor owns undo
            SendMessageW(child, EM_EXLIMITTEXT, 0, 128 * 1024 * 1024);
            SendMessageW(child, EM_SETEVENTMASK, 0, 1); // ENM_CHANGE
        }
        Ok(this)
    }

    pub fn arrange(&self, top: i32, width: i32, height: i32, visible: bool) {
        unsafe {
            if visible {
                MoveWindow(self.child, 0, top, width.max(1), height.max(1), 1);
            }
            ShowWindow(self.child, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    #[cfg(test)]
    pub fn shown(&self) -> bool {
        unsafe { GetWindowLongW(self.child, GWL_STYLE) & WS_VISIBLE as i32 != 0 }
    }

    pub fn focus(&self) {
        unsafe {
            SetFocus(self.child);
        }
    }
    pub fn composing(&self) -> bool {
        self.callbacks.composition.get()
    }

    pub fn set(&self, text: &str, selection: Selection) -> io::Result<()> {
        if text.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Source control cannot show embedded NUL; the document was not altered.",
            ));
        }
        self.callbacks.updating.set(true);
        let ok = unsafe { SetWindowTextW(self.child, wide(text).as_ptr()) } != 0;
        self.callbacks.updating.set(false);
        if !ok {
            return Err(io::Error::last_os_error());
        }
        self.select(text, selection);
        Ok(())
    }

    pub fn select(&self, text: &str, selection: Selection) {
        let range = selection.range();
        let a = byte_to_utf16(text, range.start).unwrap_or(0);
        let b = byte_to_utf16(text, range.end).unwrap_or(a);
        let selection = CharRange {
            min: a as i32,
            max: b as i32,
        };
        unsafe {
            SendMessageW(
                self.child,
                EM_EXSETSEL,
                0,
                &selection as *const CharRange as LPARAM,
            );
            SendMessageW(self.child, EM_SCROLLCARET, 0, 0);
        }
    }

    pub fn read(&self) -> io::Result<(String, Selection)> {
        // Rich Edit returns one internal CR per paragraph. Keep a one-code-unit
        // LF projection to match EM_EXGETSEL and preserve saved EOLs in the core.
        let len = unsafe { GetWindowTextLengthW(self.child) }.max(0) as usize;
        let capacity = len
            .checked_mul(2)
            .and_then(|n| n.checked_add(1))
            .filter(|n| *n <= 128 * 1024 * 1024)
            .ok_or_else(|| io::Error::other("Source pane exceeds the supported size."))?;
        let mut buf = vec![0u16; capacity];
        let request = TextRequest {
            bytes: (buf.len() * 2) as u32,
            flags: 0,
            codepage: 1200,
            default_char: ptr::null(),
            used_default: ptr::null_mut(),
        };
        let n = unsafe {
            SendMessageW(
                self.child,
                EM_GETTEXTEX,
                &request as *const TextRequest as WPARAM,
                buf.as_mut_ptr() as LPARAM,
            )
        };
        let Some(slice) = usize::try_from(n).ok().and_then(|n| buf.get(..n)) else {
            return Err(io::Error::other(
                "Windows source control did not return text.",
            ));
        };
        let text = String::from_utf16(slice)
            .map_err(io::Error::other)?
            .replace('\r', "\n");
        let mut selection = CharRange::default();
        unsafe {
            SendMessageW(
                self.child,
                EM_EXGETSEL,
                0,
                &mut selection as *mut CharRange as LPARAM,
            );
        }
        let start = utf16_to_byte(&text, selection.min.max(0) as usize).unwrap_or(text.len());
        let end = utf16_to_byte(&text, selection.max.max(0) as usize).unwrap_or(start);
        Ok((
            text,
            Selection {
                anchor: start,
                focus: end,
            },
        ))
    }
}

impl Drop for SourceControl {
    fn drop(&mut self) {
        unsafe {
            RemoveWindowSubclass(self.parent, Some(parent_proc), SOURCE);
            RemoveWindowSubclass(self.child, Some(child_proc), SOURCE);
            DestroyWindow(self.child);
            FreeLibrary(self.module);
        }
    }
}

unsafe extern "system" fn parent_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let state = unsafe { &*(data as *const Callbacks) };
    if msg == WM_COMMAND
        && w & 0xFFFF == SOURCE
        && w >> 16 == CHANGE
        && !state.updating.get()
        && !state.composition.get()
    {
        let _ = state.proxy.send_event(Wake::SourceChanged);
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

unsafe extern "system" fn child_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let state = unsafe { &*(data as *const Callbacks) };
    if msg == WM_IME_STARTCOMPOSITION {
        state.composition.set(true);
    }
    if msg == WM_KEYDOWN && !state.composition.get() {
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
        let action = if w == VK_F6 as usize {
            Some(Wake::SwitchMode)
        } else if ctrl {
            match w as u32 {
                0x5A if shift => Some(Wake::History(true)),
                0x5A => Some(Wake::History(false)),
                0x59 => Some(Wake::History(true)),
                0x4F => Some(Wake::Open),
                0x53 => Some(Wake::Save(shift)),
                _ => None,
            }
        } else {
            None
        };
        if let Some(action) = action {
            let _ = state.proxy.send_event(action);
            return 0;
        }
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, w, l) };
    if msg == WM_IME_ENDCOMPOSITION {
        state.composition.set(false);
        let _ = state.proxy.send_event(Wake::SourceChanged);
    }
    result
}
