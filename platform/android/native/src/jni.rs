//! JNI calls are synchronous on the View's private HandlerThread.
//! No raw native handles, VM references, or pixel addresses cross thread / frame boundaries.
use crate::{
    pixels,
    reader::{Action, Reader},
    style::Style,
};
use jni_sys::{jboolean, jbyteArray, jclass, jfloat, jfloatArray, jintArray, jlong, jobject, jstring, JNIEnv};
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

/// Local array elements are read immediately and their JNI references released.
fn font_element(
    env: *mut JNIEnv,
    array: jni_sys::jobjectArray,
    index: i32,
    limit: usize,
) -> Result<Vec<u8>> {
    unsafe {
        let api = &**env;
        let value = api.GetObjectArrayElement.unwrap()(env, array, index);
        if value.is_null() {
            return Err("Font source bytes missing");
        }
        let len = api.GetArrayLength.unwrap()(env, value);
        let result = if len < 0 || len as usize > limit {
            Err("Android font source exceeds the configuration budget")
        } else {
            let mut data = vec![0u8; len as usize];
            if len != 0 {
                api.GetByteArrayRegion.unwrap()(env, value, 0, len, data.as_mut_ptr().cast());
            }
            if api.ExceptionCheck.unwrap()(env) != 0 {
                Err("Could not read font source")
            } else {
                Ok(data)
            }
        };
        api.DeleteLocalRef.unwrap()(env, value);
        result
    }
}

fn android_font_config(
    env: *mut JNIEnv,
    metadata: jni_sys::jintArray,
    values: jni_sys::jobjectArray,
    locale: jbyteArray,
    languages: jni_sys::jobjectArray,
) -> Result<jade_markdown::FontConfig> {
    use jade_markdown::{FontConfig, FontRule, FontSource};
    if metadata.is_null() || values.is_null() || languages.is_null() {
        return Err("Invalid Android font profile");
    }
    let (count, language_count, rows) = unsafe {
        let api = &**env;
        let count = api.GetArrayLength.unwrap()(env, values);
        let language_count = api.GetArrayLength.unwrap()(env, languages);
        if !(0..=256).contains(&count)
            || !(0..=256).contains(&language_count)
            || api.GetArrayLength.unwrap()(env, metadata) != count * 3
        {
            return Err("Invalid Android font profile length");
        }
        let mut rows = vec![0; count as usize * 3];
        if count > 0 {
            api.GetIntArrayRegion.unwrap()(env, metadata, 0, count * 3, rows.as_mut_ptr());
            if api.ExceptionCheck.unwrap()(env) != 0 {
                return Err("Could not read font profile metadata");
            }
        }
        (count, language_count, rows)
    };
    let mut config = FontConfig::default();
    let string = |bytes| String::from_utf8(bytes).map_err(|_| "Invalid UTF-8 in font profile");
    if !locale.is_null() {
        config.locale = Some(utf8(env, locale, 256)?);
    }
    for i in 0..language_count {
        let language = string(font_element(env, languages, i, 256)?)?;
        config.rules.push(FontRule::language(language, Vec::new()));
    }
    let mut remaining = 128 * 1024 * 1024;
    for i in 0..count {
        let row = &rows[i as usize * 3..][..3];
        let index = u32::try_from(row[2]).map_err(|_| "Invalid font face index")?;
        let source = match row[1] {
            0 if index == 0 => FontSource::system_default(),
            1 if index == 0 => FontSource::family(string(font_element(env, values, i, 1024)?)?),
            2 => FontSource::file_face(string(font_element(env, values, i, 4096)?)?, index),
            3 => {
                let bytes = font_element(env, values, i, remaining.min(64 * 1024 * 1024))?;
                remaining -= bytes.len();
                FontSource::bytes_face(bytes, index)
            }
            _ => return Err("Invalid font source kind"),
        };
        match row[0] {
            0 => config.chinese.push(source),
            1 => config.latin.push(source),
            2 => config.emoji.push(source),
            3 => config.code.push(source),
            4.. => config
                .rules
                .get_mut((row[0] - 4) as usize)
                .ok_or("Invalid language font rule")?
                .candidates
                .push(source),
            _ => return Err("Invalid font group"),
        }
    }
    Ok(config)
}

/// Null denotes success. Validation errors are distinct from native layout failures.
#[no_mangle]
pub extern "system" fn Java_run_jade_markdown_NativeBridge_setFonts(
    env: *mut JNIEnv,
    _: jclass,
    metadata: jni_sys::jintArray,
    values: jni_sys::jobjectArray,
    locale: jbyteArray,
    languages: jni_sys::jobjectArray,
) -> jstring {
    call(env, || {
        let profile = android_font_config(env, metadata, values, locale, languages)?;
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            match reader.replace_fonts(&profile) {
                Ok(()) => Ok(ptr::null_mut()),
                Err(e) => java_text(env, e.to_string().encode_utf16()),
            }
        })
    })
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
    scroll_delta: jintArray,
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
            let mut applied_scroll = 0.0;
            unsafe {
                pixels::paint(env, bitmap, |size, canvas| {
                    applied_scroll = reader.fit(size, density, style, delta)?;
                    if drag != 0 {
                        reader.drag_selection(drag, drag_start != 0, x, y);
                    }
                    reader.paint_with_copy(canvas, usize::try_from(pressed_copy).ok())
                })?;
            }
            if !scroll_delta.is_null() {
                // Only a subscribed accessibility scroll provides this one-element array.
                let applied = applied_scroll.round() as i32;
                unsafe {
                    let api = &**env;
                    api.SetIntArrayRegion.unwrap()(env, scroll_delta, 0, 1, &applied);
                    if api.ExceptionCheck.unwrap()(env) != 0 {
                        return Err("Could not publish accessibility scroll delta");
                    }
                }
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
    fragment: jni_sys::jlong,
    forward: jboolean,
) -> jstring {
    call(env, || {
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            let (Ok(block), Ok(part), Ok(fragment)) =
                (usize::try_from(block as u64), usize::try_from(part as u64), usize::try_from(fragment as u64))
            else {
                return Ok(ptr::null_mut());
            };
            use jade_markdown::{accessibility::AccessibilityReadingId, AccessibilityId};
            let Some(id) = reader.accessibility_reveal(
                AccessibilityReadingId { owner: AccessibilityId { block, part }, fragment },
                forward != 0,
            )
            else {
                return Ok(ptr::null_mut());
            };
            let result = format!("{}\t{}\t{}", id.owner.block, id.owner.part, id.fragment);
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
    fragment: jni_sys::jlong,
    start: jni_sys::jint,
    end: jni_sys::jint,
) -> jni_sys::jint {
    call(env, || {
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            let reader = page.as_mut().ok_or("No Android document")?;
            let (Ok(block), Ok(part), Ok(fragment), Ok(start), Ok(end)) = (
                usize::try_from(block as u64),
                usize::try_from(part as u64),
                usize::try_from(fragment as u64),
                usize::try_from(start),
                usize::try_from(end),
            ) else {
                return Ok(0);
            };
            use jade_markdown::{accessibility::AccessibilityReadingId, AccessibilityId};
            Ok(
                match reader.accessibility_set_selection(
                    AccessibilityReadingId { owner: AccessibilityId { block, part }, fragment },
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
