//! The Android bridge is a consumer of the renderer, not a backend in the desktop crate.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(target_os = "android")]
mod jni;
#[cfg(target_os = "android")]
mod pixels;
#[cfg(any(target_os = "android", test))]
mod reader;
#[cfg(any(target_os = "android", test))]
mod style;
#[cfg(test)]
mod tests;
