//! Skia text shaping, layout, painting and hit testing.

mod accessibility;
mod code_toolbar;
mod compact;
mod document_search;
mod event;
mod executor;
mod fonts;
mod layout;
mod paint;
mod paragraph;
mod selection;
mod supplement;
#[cfg(feature = "svg-export")]
mod svg_export;
#[cfg(feature = "syntax")]
mod syntax;

pub use event::{Event, NoticeStatus};
pub use executor::{RenderExecutor, RenderMode};
#[cfg(feature = "syntax")]
pub use layout::HighlightPrefetch;
pub use layout::{CodeBlock, Layout, LayoutJob, Picture, Renderer, ViewportAnchor, WindowLayout};
pub use selection::{LinkTip, Match};
#[cfg(feature = "svg-export")]
pub use svg_export::{SvgExportError, SvgExportOptions};

/// 调用方自定义图片加载入口；返回图片会按布局宽度缩放。
pub trait ImageLoader {
    fn load(&self, dest: &str) -> Option<skia_safe::Image>;
}
