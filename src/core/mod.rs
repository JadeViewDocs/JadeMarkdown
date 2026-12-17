//! Renderer-independent Markdown document model and parsing.

pub(crate) mod blocks;
mod html;
mod model;
mod parser;
mod shared_text;
pub(crate) mod table;

pub use blocks::ReaderDocument;
pub(crate) use model::{Block, Face, ImageSpec, Kind, Marker, Run, Script};
pub use model::{Document, ParseOptions};

pub(crate) use shared_text::SharedBlock;
