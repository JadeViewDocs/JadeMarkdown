//! JNI calls are synchronous on the View's private HandlerThread.
//! No raw native handles, VM references, or pixel addresses cross thread / frame boundaries.
use crate::{
    pixels,
    reader::{Action, Reader},
    style::Style,
};
use jni_sys::{jboolean, jbyteArray, jclass, jfloat, jfloatArray, jlong, jobject, jstring, JNIEnv};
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
    drag: jlong,
    drag_start: jboolean,
    x: jfloat,
    y: jfloat,
    selection: jfloatArray,
    pressed_copy: jni_sys::jint,
    copy_targets: jfloatArray,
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
                    if drag != 0 {
                        reader.drag_selection(drag, drag_start != 0, x, y);
                    }
                    reader.paint_with_copy(canvas, usize::try_from(pressed_copy).ok())
                })?;
            }
            let mut targets = [0f32; 1 + 128 * 5];
            let count = reader.code_copy_targets(&mut targets[1..]);
            targets[0] = count as f32;
            unsafe {
                let api = &**env;
                let len = api.GetArrayLength.unwrap()(env, copy_targets);
                if len < (count + 1) as i32 {
                    return Err("Copy target buffer too small");
                }
                api.SetFloatArrayRegion.unwrap()(
                    env,
                    copy_targets,
                    0,
                    (count + 1) as i32,
                    targets.as_ptr(),
                );
                if api.ExceptionCheck.unwrap()(env) != 0 {
                    return Err("Could not publish code targets");
                }
            }
            let mut flags = reader.directions();
            if let Some(carets) = reader.selection_carets() {
                // SAFETY: RenderWorker always supplies a float[4] on this same thread.
                // The JNI implementation also bounds-checks the destination.
                unsafe {
                    let api = &**env;
                    api.SetFloatArrayRegion.unwrap()(env, selection, 0, 4, carets.as_ptr());
                    if api.ExceptionCheck.unwrap()(env) != 0 {
                        return Err("Could not publish selection geometry");
                    }
                }
                flags |= 4; // The two low bits remain scroll directions.
            }
            Ok(flags)
        })
    })
}

fn java_text(env: *mut JNIEnv, utf16: impl Iterator<Item = u16>) -> Result<jstring> {
    let text: Vec<u16> = utf16.collect();
    let len = i32::try_from(text.len()).map_err(|_| "Text exceeds the JNI limit")?;
    // SAFETY: NewString copies UTF-16, including NUL and supplementary characters.
    Ok(unsafe { ((**env).NewString.unwrap())(env, text.as_ptr(), len) })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_accessibilitySnapshot(
    env: *mut JNIEnv,
    _: jclass,
) -> jstring {
    call(env, || {
        PAGE.with(|page| {
            let page = page.borrow();
            let reader = page.as_ref().ok_or("No Android document")?;
            let text = reader.accessibility_snapshot();
            java_text(env, text.encode_utf16())
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_accessibilityReveal(
    env: *mut JNIEnv,
    _: jclass,
    block: jni_sys::jlong,
    part: jni_sys::jlong,
    forward: jboolean,
) -> jstring {
    call(env, || {
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            let (Ok(block), Ok(part)) =
                (usize::try_from(block as u64), usize::try_from(part as u64))
            else {
                return Ok(ptr::null_mut());
            };
            let Some(id) = reader
                .accessibility_reveal(jade_markdown::AccessibilityId { block, part }, forward != 0)
            else {
                return Ok(ptr::null_mut());
            };
            let result = format!("{}\t{}", id.block, id.part);
            java_text(env, result.encode_utf16())
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_accessibilitySetSelection(
    env: *mut JNIEnv,
    _: jclass,
    block: jni_sys::jlong,
    part: jni_sys::jlong,
    start: jni_sys::jint,
    end: jni_sys::jint,
) -> jni_sys::jint {
    call(env, || {
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            let (Ok(block), Ok(part), Ok(start), Ok(end)) = (
                usize::try_from(block as u64),
                usize::try_from(part as u64),
                usize::try_from(start),
                usize::try_from(end),
            ) else {
                return Ok(0);
            };
            Ok(
                match reader.accessibility_set_selection(
                    jade_markdown::AccessibilityId { block, part },
                    start,
                    end,
                ) {
                    Some(true) => 2,
                    Some(false) => 1,
                    None => 0,
                },
            )
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_accessibilityActivate(
    env: *mut JNIEnv,
    _: jclass,
    block: jni_sys::jlong,
    part: jni_sys::jlong,
    action: jni_sys::jint,
) -> jstring {
    use jade_markdown::{AccessibilityAction as A, AccessibilityId};
    call(env, || {
        PAGE.with(|page| {
            let page = page.borrow();
            let reader = page.as_ref().ok_or("No Android document")?;
            let id = AccessibilityId {
                block: usize::try_from(block as u64).map_err(|_| "Invalid accessibility block")?,
                part: usize::try_from(part as u64).map_err(|_| "Invalid accessibility part")?,
            };
            let action = match action {
                1 => A::Activate,
                2 => A::Copy,
                _ => return Ok(ptr::null_mut()),
            };
            let Some((tag, text)) = reader.accessibility_action(id, action) else {
                return Ok(ptr::null_mut());
            };
            if text.len() > 256 * 1024 {
                return Err("Action exceeds 256 KiB");
            }
            java_text(env, std::iter::once(tag as u16).chain(text.encode_utf16()))
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_codeCopy(
    env: *mut JNIEnv,
    _: jclass,
    block: jni_sys::jint,
) -> jstring {
    call(env, || {
        PAGE.with(|page| {
            let page = page.borrow();
            let reader = page.as_ref().ok_or("No Android document")?;
            let Some(text) = usize::try_from(block)
                .ok()
                .and_then(|id| reader.copy_original_code(id))
            else {
                return Ok(ptr::null_mut());
            };
            if text.len() > 256 * 1024 {
                return Err("Code exceeds 256 KiB");
            }
            java_text(env, std::iter::once('C' as u16).chain(text.encode_utf16()))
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
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            let Some(action) = reader.hit(x, y, long_press != 0) else {
                return Ok(ptr::null_mut());
            };
            // A single ASCII discriminator followed by the exact UTF-16 payload. A task
            // uses its checked state as the tag and its absolute block index as payload.
            let (tag, value) = match action {
                Action::Code(body) => ('C', body),
                Action::Word(word) => ('W', word),
                Action::SelectionCleared => ('S', String::new()),
                Action::Link(url) => ('L', url),
                Action::Image(dest) => ('I', dest),
                Action::Task(index, checked) => {
                    (if checked { '1' } else { '0' }, index.to_string())
                }
            };
            if value.len() > 256 * 1024 {
                return Err("Action exceeds 256 KiB");
            }
            java_text(env, std::iter::once(tag as u16).chain(value.encode_utf16()))
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_setSelection(
    env: *mut JNIEnv,
    _: jclass,
    all: jboolean,
) -> jboolean {
    call(env, || {
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            Ok(jboolean::from(if all != 0 {
                reader.select_all()
            } else {
                reader.clear_selection()
            }))
        })
    })
}

#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_selectedText(
    env: *mut JNIEnv,
    _: jclass,
) -> jstring {
    call(env, || {
        PAGE.with(|page| {
            let page = page.borrow();
            let reader = page.as_ref().ok_or("No Android document")?;
            let selected = reader.selected_text();
            java_text(env, selected.encode_utf16())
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
