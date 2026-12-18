//! Renderer-independent Markdown document model and parsing.

pub(crate) mod blocks;
mod html;
mod model;
mod outline;
mod parser;
mod selection;
mod shared_text;
pub(crate) mod table;

#[cfg(feature = "editor")]
pub(crate) use html::editor_island::closed_authoring_root;

pub use blocks::ReaderDocument;
pub(crate) use model::{Block, Face, Heading, ImageSpec, Kind, Marker, Run, Script};
#[cfg(feature = "editor")]
pub(crate) use model::InlineSourceKind;
pub use model::{Document, ParseOptions};
pub use outline::{HeadingId, OutlineHeading};
pub(crate) use selection::CODE_BODY_CELL;
pub use selection::{ReaderSelection, TextPosition, TextSelection};

pub(crate) use shared_text::SharedBlock;
