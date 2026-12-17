//! Native Markdown layout, drawing and text geometry. Hosts own input and windows.
mod core;
pub mod file_cache;
pub mod navigation;
mod render;
mod style;

pub use core::{Document, ParseOptions, ReaderDocument};
#[cfg(feature = "syntax")]
pub use render::HighlightPrefetch;
pub use render::{
    CodeBlock, Event, ImageLoader, Layout, LayoutJob, LinkTip, Match, NoticeStatus, Picture,
    RenderExecutor, RenderMode, Renderer, TextPosition, ViewportAnchor, WindowLayout,
};
#[cfg(feature = "svg-export")]
pub use render::{SvgExportError, SvgExportOptions};
pub use skia_safe as skia;
pub use style::{CodeCopyStyle, CodeTitleStyle, CopyButtonPalette, CopyButtonState};
pub use style::{Fonts, LinkStyle, LinkTipStyle, SelectionStyle, TableStyle, Theme, Type};
