//! Native Markdown layout, drawing and text geometry. Hosts own input and windows.
pub mod accessibility;
#[cfg(feature = "editor")]
pub mod editor;
mod core;
pub mod file_cache;
pub mod fonts;
pub mod navigation;
mod render;
pub mod search;
mod style;

#[path = "../platform/mod.rs"]
pub mod platform;

#[cfg(target_os = "windows")]
pub use platform::windows;

pub use accessibility::{AccessibilityAction, AccessibilityContext, AccessibilityId, AccessibilityNode, AccessibilityRole, AccessibilityTextScript, AccessibilityTextStyle, ACCESSIBILITY_MAX_NODES};
pub use core::{Document, HeadingId, OutlineHeading, ParseOptions, ReaderDocument, ReaderSelection, TextPosition, TextSelection};
pub use fonts::{FontConfig, FontConfigError, FontRule, FontSelector, FontSource};
#[cfg(feature = "syntax")]
pub use render::HighlightPrefetch;
pub use render::{
    CodeBlock, Event, ImageLoader, Layout, LayoutJob, LinkTip, Match, NoticeStatus, Picture,
    RenderExecutor, RenderMode, Renderer, ViewportAnchor, WindowLayout,
};
#[cfg(feature = "svg-export")]
pub use render::{SvgExportError, SvgExportOptions};
pub use skia_safe as skia;
pub use style::{CodeCopyStyle, CodeTitleStyle, CopyButtonPalette, CopyButtonState};
pub use style::{Fonts, LinkStyle, LinkTipStyle, SelectionStyle, TableStyle, Theme, Type};
