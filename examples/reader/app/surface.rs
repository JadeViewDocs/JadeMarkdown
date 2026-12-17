//! Single-window CPU presenter, using the same top-down DIB and BitBlt as the old backend.
use std::{io, mem, num::NonZeroU32, ptr, ptr::NonNull, sync::Arc};
use windows_sys::Win32::{Foundation::HWND, Graphics::Gdi::*};
use winit::window::Window;

pub(super) struct Surface {
    // Own the HWND until after Drop has released its DC.
    _window: Arc<Window>,
    hwnd: HWND,
    dc: HDC,
    stock: HGDIOBJ,
    bitmap: HBITMAP,
    pixels: Option<NonNull<u8>>,
    size: (i32, i32),
    bytes: usize,
    rendered: bool,
}

impl Surface {
    pub(super) fn new(window: Arc<Window>, hwnd: isize) -> io::Result<Self> {
        let hwnd = hwnd as HWND;
        // All HDC accesses, including ReleaseDC, stay on the thread that created this surface.
        let target = unsafe { GetDC(hwnd) };
        if target.is_null() {
            return Err(io::Error::last_os_error());
        }
        let dc = unsafe { CreateCompatibleDC(target) };
        let error = dc.is_null().then(io::Error::last_os_error);
        unsafe { ReleaseDC(hwnd, target) };
        if let Some(error) = error {
            return Err(error);
        }
        Ok(Self {
            _window: window,
            hwnd,
            dc,
            stock: ptr::null_mut(),
            bitmap: ptr::null_mut(),
            pixels: None,
            size: (0, 0),
            bytes: 0,
            rendered: false,
        })
    }

    pub(super) fn resize(&mut self, width: NonZeroU32, height: NonZeroU32) -> io::Result<()> {
        let w = i32::try_from(width.get()).map_err(io::Error::other)?;
        let h = i32::try_from(height.get()).map_err(io::Error::other)?;
        if self.size == (w, h) {
            return Ok(());
        }
        let bytes = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .filter(|&n| n <= isize::MAX as usize)
            .ok_or_else(|| io::Error::other("DIB dimensions overflow"))?;
        self.flush();
        // BI_RGB 32bpp on Windows is little-endian BGRX. Skia uses BGRA with opaque alpha.
        let mut info: BITMAPINFO = unsafe { mem::zeroed() };
        info.bmiHeader.biSize = mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut pixel_ptr = ptr::null_mut();
        let bitmap = unsafe {
            CreateDIBSection(
                self.dc,
                &info,
                DIB_RGB_COLORS,
                &mut pixel_ptr,
                ptr::null_mut(),
                0,
            )
        };
        if bitmap.is_null() {
            return Err(io::Error::last_os_error());
        }
        let Some(pixels) = NonNull::new(pixel_ptr.cast()) else {
            unsafe { DeleteObject(bitmap) };
            return Err(io::Error::other("DIB did not expose its pixels"));
        };
        let previous = unsafe { SelectObject(self.dc, bitmap) };
        if previous.is_null() || previous as isize == -1 {
            let e = io::Error::last_os_error();
            unsafe { DeleteObject(bitmap) };
            return Err(e);
        }
        if self.bitmap.is_null() {
            self.stock = previous;
        } else {
            unsafe { DeleteObject(self.bitmap) };
        }
        self.bitmap = bitmap;
        self.pixels = Some(pixels);
        self.size = (w, h);
        self.bytes = bytes;
        // Initialize the buffer before exposing an &mut [u8] to the renderer.
        unsafe { ptr::write_bytes(pixels.as_ptr(), 0, bytes) };
        Ok(())
    }

    pub(super) fn pixels_mut(&mut self) -> io::Result<&mut [u8]> {
        self.flush();
        let p = self
            .pixels
            .ok_or_else(|| io::Error::other("DIB has no size"))?;
        // The DIB owns exactly bytes accessible bytes and the mutable borrow excludes present.
        Ok(unsafe { std::slice::from_raw_parts_mut(p.as_ptr(), self.bytes) })
    }

    pub(super) fn present(&mut self) -> io::Result<()> {
        let (w, h) = self.size;
        // A held window DC may have the old clip during live resize.
        let target = unsafe { GetDC(self.hwnd) };
        if target.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ok = unsafe { BitBlt(target, 0, 0, w, h, self.dc, 0, 0, SRCCOPY) };
        let error = (ok == 0).then(io::Error::last_os_error);
        unsafe { ReleaseDC(self.hwnd, target) };
        if let Some(error) = error {
            return Err(error);
        }
        // Do not consume a paint invalidation for dimensions that this frame did not cover.
        if self._window.inner_size() == winit::dpi::PhysicalSize::new(w as u32, h as u32) {
            unsafe { ValidateRect(self.hwnd, ptr::null()) };
        }
        self.rendered = true;
        Ok(())
    }

    fn flush(&mut self) {
        if self.rendered {
            // Do not write or destroy the DIB until the preceding batched BitBlt is finished.
            unsafe { GdiFlush() };
            self.rendered = false;
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.flush();
        unsafe {
            if !self.bitmap.is_null() {
                SelectObject(self.dc, self.stock);
                DeleteObject(self.bitmap);
            }
            DeleteDC(self.dc);
        }
    }
}
