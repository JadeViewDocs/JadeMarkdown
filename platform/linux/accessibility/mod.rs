//! Optional Linux AT-SPI glue. All document semantics and native-independent
//! actions come from the same source/layout API as the other platforms.
//!
//! AccessKit Unix exposes desktop-wide enablement, not per-window read calls.
//! Standard discovery exposes an empty document with an explicit enable action.
//! Hosts that opt in can expose bounded content when the desktop bus activates
//! this adapter, including to clients that never invoke an action.
mod document;
mod native;
mod reading;

pub use document::{Command, DocumentAccess, Frame, Navigation, Presented};
pub use native::{Bridge, Demand, Dispatch, NativeEvent, WindowRect};
