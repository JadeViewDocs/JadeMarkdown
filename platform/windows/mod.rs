//! Native Win32 integrations for Rust hosts.

pub mod accessibility;
#[cfg(feature = "editor")]
pub mod caret;
pub mod clipboard;
#[cfg(feature = "editor")]
pub mod editor_toolbar;
pub mod shell;
