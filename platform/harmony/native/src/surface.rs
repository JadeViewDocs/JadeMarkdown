//! Scoped native buffer, handed back before the next worker operation.
use jade_markdown::skia::{surfaces, AlphaType, Canvas, ColorType, ImageInfo};
use std::{ffi::c_void, slice};

#[repr(C)]
struct Mapping {
    bytes: *mut u8,
    len: usize,
    stride: usize,
    width: u32,
    height: u32,
}

extern "C" {
    fn jm_oh_surface_open(id: u64) -> *mut c_void;
    fn jm_oh_surface_close(window: *mut c_void);
    fn jm_oh_surface_acquire(
        window: *mut c_void,
        width: u32,
        height: u32,
        mapping: *mut Mapping,
    ) -> i32;
    fn jm_oh_surface_finish(window: *mut c_void, present: bool) -> i32;
}

pub(super) struct Surface {
    window: *mut c_void,
}

impl Surface {
    pub(super) fn create(id: u64) -> Option<Self> {
        let window = unsafe { jm_oh_surface_open(id) };
        (!window.is_null()).then_some(Self { window })
    }

    pub(super) fn begin(&mut self, width: u32, height: u32) -> Result<Frame<'_>, i32> {
        let mut mapping = Mapping {
            bytes: std::ptr::null_mut(),
            len: 0,
            stride: 0,
            width: 0,
            height: 0,
        };
        let status = unsafe { jm_oh_surface_acquire(self.window, width, height, &mut mapping) };
        if status != 0 {
            return Err(status);
        }
        Ok(Frame {
            owner: self,
            mapping,
            finished: false,
        })
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe { jm_oh_surface_close(self.window) };
    }
}

pub(super) struct Frame<'a> {
    owner: &'a mut Surface,
    mapping: Mapping,
    finished: bool,
}

impl Frame<'_> {
    pub(super) fn draw(&mut self, draw: impl FnOnce(&Canvas)) -> bool {
        let mapping = &self.mapping;
        if mapping.bytes.is_null() || mapping.width == 0 || mapping.height == 0 {
            return false;
        }
        let Some(required) = mapping.stride.checked_mul(mapping.height as usize) else {
            return false;
        };
        if required > mapping.len || mapping.stride < mapping.width as usize * 4 {
            return false;
        }
        let image = ImageInfo::new(
            (mapping.width as i32, mapping.height as i32),
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        );
        // SAFETY: C validates dimensions, actual byte stride and allocated size.
        // This Frame uniquely borrows the owner and returns its buffer on Drop.
        let bytes = unsafe { slice::from_raw_parts_mut(mapping.bytes, required) };
        let Some(mut surface) = surfaces::wrap_pixels(&image, bytes, mapping.stride, None) else {
            return false;
        };
        draw(surface.canvas());
        true
    }

    pub(super) fn finish(mut self, present: bool) -> i32 {
        self.finished = true;
        unsafe { jm_oh_surface_finish(self.owner.window, present) }
    }
}

impl Drop for Frame<'_> {
    fn drop(&mut self) {
        if !self.finished {
            unsafe { jm_oh_surface_finish(self.owner.window, false) };
        }
    }
}
