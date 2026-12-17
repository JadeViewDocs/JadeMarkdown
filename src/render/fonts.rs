//! Immutable, renderer-owned font collection. Each old layout/pool keeps its
//! original collection, including when a new font config replaces the renderer.
mod assets;
mod routing;
pub(super) use routing::RunWriter;

use crate::{FontConfig, FontConfigError};
use skia_safe::{textlayout::FontCollection, FontMgr};
use std::rc::Rc;

#[derive(Clone)]
pub(super) struct FontSet {
    pub(super) collection: FontCollection,
    pub(super) resolved: Option<Rc<Resolved>>,
}

pub(super) struct Resolved {
    pub(super) chinese: Vec<Candidate>,
    pub(super) latin: Vec<Candidate>,
    pub(super) emoji: Vec<Candidate>,
    pub(super) code: Vec<Candidate>,
    pub(super) locale: Option<String>,
    rules: Vec<(routing::Selector, Vec<Candidate>)>,
    pub(super) persistent_key: Option<[u8; 16]>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Candidate {
    System,
    Family(String),
}

impl Default for FontSet {
    fn default() -> Self {
        let mut collection = FontCollection::new();
        collection.set_default_font_manager(FontMgr::new(), None);
        collection.enable_font_fallback();
        Self {
            collection,
            resolved: None,
        }
    }
}

impl FontSet {
    pub(super) fn configured(config: &FontConfig) -> Result<Self, FontConfigError> {
        assets::resolve(config)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
