//! JNI calls are synchronous on the View's private HandlerThread.
//! No raw native handles, VM references, or pixel addresses cross thread / frame boundaries.
use crate::{
    pixels,
    reader::{Action, Reader},
    style::Style,
};
use jni_sys::{jboolean, jbyteArray, jclass, jfloat, jobject, jstring, JNIEnv};
use std::{
    cell::RefCell,
    ffi::CString,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr,
};

thread_local! {
    static PAGE: RefCell<Option<Reader>> = const { RefCell::new(None) };
}

type Result<T> = std::result::Result<T, &'static str>;

/// Fence panics at the JNI boundary. Never overwrite pending exceptions (e.g. Java OOM).
fn call<T: Default>(env: *mut JNIEnv, work: impl FnOnce() -> Result<T>) -> T {
    let result = catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err("Renderer failed"));
    match result {
        Ok(value) => value,
        Err(message) => {
            // SAFETY: env is supplied by ART for this call. Messages are static ASCII.
            unsafe {
                let api = &**env;
                if api.ExceptionCheck.unwrap()(env) == 0 {
                    let class =
                        api.FindClass.unwrap()(env, c"java/lang/IllegalStateException".as_ptr());
                    if !class.is_null() {
                        if let Ok(text) = CString::new(message) {
                            api.ThrowNew.unwrap()(env, class, text.as_ptr());
                        }
                    }
                }
            }
            T::default()
        }
    }
}

fn utf8(env: *mut JNIEnv, bytes: jbyteArray, max: usize) -> Result<String> {
    if bytes.is_null() {
        return Err("Missing UTF-8 input");
    }
    // SAFETY: each argument is a byte[] reference supplied by ART. The checked length
    // bounds the destination and the local buffer is never published or pinned.
    let buf = unsafe {
        let api = &**env;
        let len = api.GetArrayLength.unwrap()(env, bytes);
        if len < 0 || len as usize > max {
            return Err("Android input exceeds the size limit");
        }
        let mut buf = vec![0u8; len as usize];
        if len > 0 {
            api.GetByteArrayRegion.unwrap()(env, bytes, 0, len, buf.as_mut_ptr().cast());
            if api.ExceptionCheck.unwrap()(env) != 0 {
                return Err("Could not read input");
            }
        }
        buf
    };
    String::from_utf8(buf).map_err(|_| "Invalid UTF-8 input")
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_open(
    env: *mut JNIEnv,
    _: jclass,
    content: jbyteArray,
    root: jbyteArray,
) {
    call(env, || {
        let source = utf8(env, content, 16 * 1024 * 1024)?;
        let root = if root.is_null() {
            None
        } else {
            Some(utf8(env, root, 4096)?.into())
        };
        PAGE.with(|page| {
            page.replace(None);
            page.replace(Some(Reader::new(&source, root)?));
            Ok(())
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_paint(
    env: *mut JNIEnv,
    _: jclass,
    bitmap: jobject,
    density: jfloat,
    text_scale: jfloat,
    delta: jfloat,
    dark: jboolean,
    toolbar: jboolean,
) -> i32 {
    call(env, || {
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            let style = Style {
                text_scale,
                dark: dark != 0,
                toolbar: toolbar != 0,
            };
            // SAFETY: only RenderWorker creates and uses this mutable bitmap, and its blit
            // is synchronous after this method returns. No local references escape.
            unsafe {
                pixels::paint(env, bitmap, |size, canvas| {
                    reader.fit(size, density, style, delta)?;
                    reader.paint(canvas)
                })?;
            }
            Ok(reader.directions())
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_hit(
    env: *mut JNIEnv,
    _: jclass,
    x: jfloat,
    y: jfloat,
    long_press: jboolean,
) -> jstring {
    call(env, || {
        PAGE.with(|page| {
            let page = page.borrow();
            let reader = page.as_ref().ok_or("No Android document")?;
            let Some(action) = reader.hit(x, y, long_press != 0) else {
                return Ok(ptr::null_mut());
            };
            // A single ASCII discriminator followed by the exact UTF-16 payload. A task
            // uses its checked state as the tag and its absolute block index as payload.
            let (tag, value) = match action {
                Action::Code(body) => ('C', body),
                Action::Word(word) => ('W', word),
                Action::Link(url) => ('L', url),
                Action::Image(dest) => ('I', dest),
                Action::Task(index, checked) => {
                    (if checked { '1' } else { '0' }, index.to_string())
                }
            };
            if value.len() > 256 * 1024 {
                return Err("Action exceeds 256 KiB");
            }
            let text: Vec<u16> = std::iter::once(tag as u16)
                .chain(value.encode_utf16())
                .collect();
            // SAFETY: NewString copies UTF-16. Unlike NewStringUTF this permits NUL and
            // supplementary characters without assuming JNI modified UTF-8 is UTF-8.
            Ok(unsafe { ((**env).NewString.unwrap())(env, text.as_ptr(), text.len() as i32) })
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_suspend(env: *mut JNIEnv, _: jclass) {
    call(env, || {
        PAGE.with(|page| {
            if let Some(reader) = page.borrow_mut().as_mut() {
                reader.suspend();
            }
            Ok(())
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_close(env: *mut JNIEnv, _: jclass) {
    call(env, || {
        PAGE.with(|page| {
            page.replace(None);
            Ok(())
        })
    })
}
