//! AndroidBitmap_lockPixels grants temporary exclusive access to a software RGBA bitmap.
use jade_markdown::skia::{surfaces, AlphaType, Canvas, ColorType, ImageInfo};
use jni_sys::{jobject, JNIEnv};
use std::{ffi::c_void, ptr, slice};

#[derive(Default)]
#[repr(C)]
struct BitmapInfo {
    width: u32,
    height: u32,
    stride: u32,
    format: i32,
    flags: u32,
}

#[link(name = "jnigraphics")]
extern "C" {
    fn AndroidBitmap_getInfo(env: *mut JNIEnv, bitmap: jobject, info: *mut BitmapInfo) -> i32;
    fn AndroidBitmap_lockPixels(env: *mut JNIEnv, bitmap: jobject, addr: *mut *mut c_void) -> i32;
    fn AndroidBitmap_unlockPixels(env: *mut JNIEnv, bitmap: jobject) -> i32;
}

struct Locked(*mut JNIEnv, jobject);

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: created only after a successful lock in this same native frame.
        unsafe { AndroidBitmap_unlockPixels(self.0, self.1) };
    }
}

/// # Safety
/// The bitmap must be mutable, allocated by RenderWorker, and exclusively owned by this JNI call.
pub unsafe fn paint(
    env: *mut JNIEnv,
    bitmap: jobject,
    draw: impl FnOnce([u32; 2], &Canvas) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut info = BitmapInfo::default();
    // SAFETY: the VM supplies the environment and the live bitmap; info is an out parameter.
    if bitmap.is_null() || unsafe { AndroidBitmap_getInfo(env, bitmap, &mut info) } != 0 {
        return Err("Invalid Android bitmap");
    }
    let BitmapInfo {
        width,
        height,
        format,
        stride,
        ..
    } = info;
    let bytes = u64::from(stride) * u64::from(height);
    // ANDROID_BITMAP_FORMAT_RGBA_8888 = 1. Bound allocation independently of Java.
    if format != 1
        || !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || stride < width * 4
        || bytes > 64 * 1024 * 1024
    {
        return Err("Unsupported bitmap format or size");
    }
    let mut address = ptr::null_mut();
    // SAFETY: verified software bitmap; access lasts only until the guard is dropped.
    if unsafe { AndroidBitmap_lockPixels(env, bitmap, &mut address) } != 0 {
        return Err("Could not lock bitmap");
    }
    let _unlock = Locked(env, bitmap);
    if address.is_null() {
        return Err("Bitmap has no pixels");
    }
    // SAFETY: getInfo supplies the pitch. The only owner is the renderer thread and
    // wrap_pixels borrows this slice; its surface is dropped before the unlock guard.
    let pixels = unsafe { slice::from_raw_parts_mut(address.cast::<u8>(), bytes as usize) };
    let spec = ImageInfo::new(
        (width as i32, height as i32),
        ColorType::RGBA8888,
        AlphaType::Premul,
        None,
    );
    let mut surface = surfaces::wrap_pixels(&spec, pixels, stride as usize, None)
        .ok_or("Skia rejected bitmap")?;
    draw([width, height], surface.canvas())
}
