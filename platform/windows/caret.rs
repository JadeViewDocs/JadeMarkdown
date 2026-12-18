//! The HWND owns one Windows insertion caret. Skia only computes its location.
use skia_safe::Rect;
use std::{io, num::NonZeroIsize, ptr};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::GdiFlush,
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::GetFocus,
        WindowsAndMessaging::{
            CreateCaret, DestroyCaret, GetGUIThreadInfo, HideCaret, SetCaretPos, ShowCaret,
            SystemParametersInfoW, GUITHREADINFO, SPI_GETCARETWIDTH,
        },
    },
};

/// Client-pixel bounds for the system insertion caret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Placement {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Placement {
    fn inside(line: Rect, pane: Rect, scale: f32, width: i32) -> Option<Self> {
        if !scale.is_finite()
            || scale <= 0.
            || ![line.left, line.top, line.bottom]
                .into_iter()
                .all(f32::is_finite)
        {
            return None;
        }
        let x = (line.left * scale).round() as i32;
        let y = (line.top * scale).round() as i32;
        let bottom = (line.bottom * scale).round() as i32;
        let height = bottom.checked_sub(y)?;
        if height <= 0
            || width <= 0
            || x < (pane.left * scale).ceil() as i32
            || y < (pane.top * scale).ceil() as i32
            || x.checked_add(width)? > (pane.right * scale).floor() as i32
            || bottom > (pane.bottom * scale).floor() as i32
        {
            return None;
        }
        Some(Self {
            x,
            y,
            width,
            height,
        })
    }
}

/// UI-thread owner of a single window's native insertion caret.
pub struct NativeCaret {
    hwnd: HWND,
    thread_id: u32,
    shown: bool,
    current: Option<Placement>,
}

impl NativeCaret {
    /// # Safety
    /// Pass a live HWND owned by the calling UI thread. Drop this adapter on
    /// that thread before destroying or replacing the window.
    pub unsafe fn new(hwnd: NonZeroIsize) -> Self {
        Self {
            hwnd: hwnd.get() as HWND,
            thread_id: unsafe { GetCurrentThreadId() },
            shown: false,
            current: None,
        }
    }

    /// Convert renderer client-logical geometry to a caret inside the visible edit pane.
    /// Returns None for an unfocused window or clipped or empty line geometry.
    pub fn placement(&self, line: Rect, pane: Rect, scale: f32) -> Option<Placement> {
        if unsafe { GetFocus() } != self.hwnd {
            return None;
        }
        let mut width = 1u32;
        unsafe { SystemParametersInfoW(SPI_GETCARETWIDTH, 0, (&mut width as *mut u32).cast(), 0) };
        Placement::inside(line, pane, scale, i32::try_from(width).unwrap_or(1).max(1))
    }

    fn info(&self) -> Option<GUITHREADINFO> {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        (unsafe { GetGUIThreadInfo(self.thread_id, &mut info) } != 0).then_some(info)
    }

    /// Drop the caret on loss of edit focus or when transferring input to a menu/dialog.
    pub fn clear(&mut self) {
        // The thread can also own an Open/Save dialog. Never destroy that control's caret.
        if self.current.take().is_some() && self.info().is_some_and(|i| i.hwndCaret == self.hwnd) {
            unsafe { DestroyCaret() };
        }
        self.shown = false;
    }

    /// Temporarily hide the Win32 XOR caret while the host blits a frame without BeginPaint.
    /// Do not additionally draw an insertion caret into that frame.
    pub fn present(
        &mut self,
        next: Option<Placement>,
        paint: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let hwnd = self.hwnd;
        self.present_focused(next, paint, || unsafe { GetFocus() } == hwnd)
    }

    fn present_focused(
        &mut self,
        next: Option<Placement>,
        paint: impl FnOnce() -> io::Result<()>,
        still_focused: impl FnOnce() -> bool,
    ) -> io::Result<()> {
        let Some(next) = next else {
            self.clear();
            return paint();
        };
        // Our presenter uses GetDC+BitBlt, not BeginPaint. Windows' XOR
        // caret must be absent from that blit, including any queued GDI work.
        if self.shown {
            self.shown = false;
            if unsafe { HideCaret(self.hwnd) } == 0 {
                self.clear();
            }
        }
        if let Err(error) = paint() {
            self.clear();
            return Err(error);
        }
        unsafe { GdiFlush() };
        if !still_focused() {
            self.clear();
            return Ok(());
        }
        if self
            .current
            .is_none_or(|p| (p.width, p.height) != (next.width, next.height))
        {
            self.clear();
            if unsafe { CreateCaret(self.hwnd, ptr::null_mut(), next.width, next.height) } == 0 {
                return Ok(());
            }
            // Remember ownership before positioning, so failures still clean up.
            self.current = Some(Placement {
                x: -1,
                y: -1,
                ..next
            });
        }
        if self.current != Some(next) {
            if unsafe { SetCaretPos(next.x, next.y) } == 0 {
                self.clear();
                return Ok(());
            }
            self.current = Some(next);
        }
        if unsafe { ShowCaret(self.hwnd) } == 0 {
            self.clear();
        } else {
            self.shown = true;
        }
        Ok(())
    }

    #[cfg(test)]
    fn test_win32_caret(&mut self, paint: impl FnOnce() -> io::Result<()>) {
        use windows_sys::Win32::UI::WindowsAndMessaging::GUI_CARETBLINKING;
        // This test never activates the hidden HWND. Explicitly exercise the
        // OS caret lifecycle separate from the production GetFocus gate.
        assert!(self
            .placement(Rect::new(25., 35., 25., 58.), Rect::from_wh(200., 100.), 1.)
            .is_none());
        let first = Placement {
            x: 25,
            y: 35,
            width: 2,
            height: 23,
        };
        self.present_focused(Some(first), || Ok(()), || true)
            .unwrap();
        let info = self.info().unwrap();
        assert_eq!(info.hwndCaret, self.hwnd);
        assert_eq!((info.rcCaret.left, info.rcCaret.top), (first.x, first.y));
        assert_eq!(info.rcCaret.right - info.rcCaret.left, first.width);
        assert_eq!(info.rcCaret.bottom - info.rcCaret.top, first.height);
        assert_ne!(info.flags & GUI_CARETBLINKING, 0);

        let hwnd = self.hwnd;
        let thread = self.thread_id;
        let next = Placement {
            x: 43,
            y: 49,
            ..first
        };
        self.present_focused(
            Some(next),
            || {
                let mut during = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                assert_ne!(unsafe { GetGUIThreadInfo(thread, &mut during) }, 0);
                assert_eq!(during.hwndCaret, hwnd);
                assert_eq!(during.flags & GUI_CARETBLINKING, 0);
                paint()
            },
            || true,
        )
        .unwrap();
        let after = self.info().unwrap();
        assert_eq!((after.rcCaret.left, after.rcCaret.top), (next.x, next.y));
        assert_ne!(after.flags & GUI_CARETBLINKING, 0);
        // If focus was lost during the blit, do not recreate/show on the old owner.
        self.present_focused(Some(next), || Ok(()), || false)
            .unwrap();
        assert_ne!(self.info().unwrap().hwndCaret, hwnd);
    }
}

impl Drop for NativeCaret {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_caret_lifecycle_brackets_a_real_gdi_blit_without_activating_desktop() {
        use windows_sys::Win32::{
            Graphics::Gdi::{
                BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
                PatBlt, ReleaseDC, SelectObject, SRCCOPY, WHITENESS,
            },
            UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow},
        };
        let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                150,
                110,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        let raw = NonZeroIsize::new(hwnd as isize).unwrap();
        let mut caret = unsafe { NativeCaret::new(raw) };
        let target = unsafe { GetDC(hwnd) };
        assert!(!target.is_null());
        let source = unsafe { CreateCompatibleDC(target) };
        assert!(!source.is_null());
        let bitmap = unsafe { CreateCompatibleBitmap(target, 100, 100) };
        assert!(!bitmap.is_null());
        let stock = unsafe { SelectObject(source, bitmap) };
        assert!(!stock.is_null());
        assert_ne!(unsafe { PatBlt(source, 0, 0, 100, 100, WHITENESS) }, 0);
        caret.test_win32_caret(|| {
            assert_ne!(
                unsafe { BitBlt(target, 0, 0, 100, 100, source, 0, 0, SRCCOPY) },
                0
            );
            Ok(())
        });
        drop(caret);
        unsafe {
            SelectObject(source, stock);
            DeleteObject(bitmap);
            DeleteDC(source);
            ReleaseDC(hwnd, target);
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn physical_caret_respects_zoom_parent_clip_and_system_width() {
        let pane = Rect::from_ltrb(12., 72., 332., 342.);
        let line = Rect::from_ltrb(31., 97., 31., 116.);
        assert_eq!(
            Placement::inside(line, pane, 1.25, 3),
            Some(Placement {
                x: 39,
                y: 121,
                width: 3,
                height: 24
            })
        );
        assert_eq!(
            Placement::inside(line, pane, 2., 4),
            Some(Placement {
                x: 62,
                y: 194,
                width: 4,
                height: 38
            })
        );
        assert!(Placement::inside(line.with_offset((300., 0.)), pane, 1., 3).is_none());
        assert!(Placement::inside(line.with_offset((0., -26.)), pane, 1., 3).is_none());
        assert!(Placement::inside(line.with_offset((0., 228.)), pane, 1., 3).is_none());
    }
}
