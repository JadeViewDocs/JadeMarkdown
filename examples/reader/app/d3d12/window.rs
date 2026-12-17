//! Put the flip chain on a separate, input-transparent child of the Reader HWND.
use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::ValidateRect,
    UI::WindowsAndMessaging::*,
};

pub(crate) struct Target(HWND);

impl Target {
    pub(crate) fn new(parent: isize, width: u32, height: u32) -> io::Result<Self> {
        let parent = parent as HWND;
        let name: Vec<u16> = "JadeMarkdown.D3D12.Canvas\0".encode_utf16().collect();
        let instance = unsafe { GetWindowLongPtrW(parent, GWLP_HINSTANCE) } as _;
        let class = WNDCLASSW {
            lpfnWndProc: Some(present_window_proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS as i32) {
                return Err(err);
            }
        }
        let child = unsafe {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                name.as_ptr(),
                ptr::null(),
                WS_CHILD | WS_DISABLED,
                0,
                0,
                width as i32,
                height as i32,
                parent,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if child.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(child))
    }

    pub(crate) fn hwnd(&self) -> isize {
        self.0 as isize
    }

    pub(crate) fn show(&self) {
        // Keep the child hidden until its first frame matches the CPU presenter.
        unsafe { ShowWindow(self.0, SW_SHOWNA) };
    }

    pub(crate) fn resize(&self, width: u32, height: u32) {
        // Keep hit testing, focus, IME and the non-client area on the parent.
        unsafe {
            SetWindowPos(
                self.0,
                ptr::null_mut(),
                0,
                0,
                width as i32,
                height as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

unsafe extern "system" fn present_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            ValidateRect(hwnd, ptr::null());
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
