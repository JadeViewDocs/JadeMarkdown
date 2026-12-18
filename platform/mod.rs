//! Native integrations for hosts that use the Rust renderer directly.
//!
//! Only targets with reusable Rust host adapters are exported here. The Android
//! JNI, HarmonyOS Node-API, and Apple Swift bridges have their own native build
//! targets and use the same renderer; their FFI is not a Rust host API.

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;
