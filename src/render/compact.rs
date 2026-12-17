//! Retain document geometry, but keep native paragraphs only for the viewport.
use super::paragraph;
use crate::{core::SharedBlock, Theme};
use pulldown_cmark::Alignment;
use skia_safe::textlayout::{FontCollection, Paragraph};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

const DRAW_CACHE_LIMIT: usize = 160;
const DRAW_CACHE_SOURCE_BYTES: usize = 384 * 1024;

pub(super) type Pool = Option<Rc<ParagraphPool>>;

pub(super) enum Source {
    Block {
        block: SharedBlock,
        align: Alignment,
        inline: bool,
    },
    Marker,
    CodeTitle,
}

pub(super) struct Cold {
    id: usize,
    pool: Rc<ParagraphPool>,
    source: Source,
    width: f32,
    bytes: usize,
}

impl Cold {
    pub(super) fn new(pool: Rc<ParagraphPool>, source: Source, width: f32, bytes: usize) -> Self {
        let id = pool.next.get();
        pool.next.set(id + 1);
        Self {
            id,
            pool,
            source,
            width,
            bytes,
        }
    }

    pub(super) fn paragraph(&self, plain: &str) -> Rc<Paragraph> {
        let frame = self.pool.frame.get();
        {
            let mut cache = self.pool.cache.borrow_mut();
            if let Some(at) = cache.iter().position(|entry| entry.id == self.id) {
                let mut entry = cache.remove(at).unwrap();
                entry.frame = frame;
                let text = Rc::clone(&entry.text);
                cache.push_back(entry);
                return text;
            }
        }
        let fonts = &self.pool.fonts;
        let theme = &self.pool.theme;
        let text = match &self.source {
            Source::Block {
                block,
                align,
                inline: true,
            } => paragraph::shape_aligned(fonts, block, theme, self.width, *align).into_text(),
            Source::Block {
                block,
                inline: false,
                ..
            } => paragraph::shape_plain(fonts, block, theme, self.width).into_text(),
            Source::Marker => {
                paragraph::plain(fonts, plain, &paragraph::marker_style(theme), self.width)
            }
            Source::CodeTitle => paragraph::plain(
                fonts,
                plain,
                &paragraph::code_title_style(theme),
                self.width,
            ),
        };
        let text = Rc::new(text);
        self.remember(Rc::clone(&text));
        text
    }

    pub(super) fn seed(&self, text: Paragraph) {
        self.remember(Rc::new(text));
    }

    fn remember(&self, text: Rc<Paragraph>) {
        let mut cache = self.pool.cache.borrow_mut();
        while cache.len() >= DRAW_CACHE_LIMIT
            || (!cache.is_empty()
                && self.pool.bytes.get().saturating_add(self.bytes) > DRAW_CACHE_SOURCE_BYTES)
        {
            let Some(entry) = cache.pop_front() else {
                break;
            };
            self.pool.bytes.set(self.pool.bytes.get() - entry.bytes);
        }
        cache.push_back(Cached {
            id: self.id,
            frame: self.pool.frame.get(),
            bytes: self.bytes,
            text,
        });
        self.pool.bytes.set(self.pool.bytes.get() + self.bytes);
    }
}

struct Cached {
    id: usize,
    frame: usize,
    bytes: usize,
    text: Rc<Paragraph>,
}

pub(super) struct ParagraphPool {
    pub(super) keep_measured: Cell<bool>,
    fonts: FontCollection,
    theme: Theme,
    next: Cell<usize>,
    frame: Cell<usize>,
    bytes: Cell<usize>,
    cache: RefCell<VecDeque<Cached>>,
}

impl ParagraphPool {
    pub(super) fn new(fonts: FontCollection, theme: Theme) -> Rc<Self> {
        Rc::new(Self {
            keep_measured: Cell::new(false),
            fonts,
            theme,
            next: Cell::new(0),
            frame: Cell::new(0),
            bytes: Cell::new(0),
            cache: RefCell::new(VecDeque::new()),
        })
    }

    pub(super) fn begin_frame(&self) {
        self.frame.set(self.frame.get().wrapping_add(1));
    }

    pub(super) fn retain_frame(&self) {
        let frame = self.frame.get();
        let mut cache = self.cache.borrow_mut();
        cache.retain(|entry| entry.frame == frame);
        self.bytes.set(cache.iter().map(|entry| entry.bytes).sum());
    }

    #[cfg(test)]
    pub(super) fn cached_count(&self) -> usize {
        self.cache.borrow().len()
    }
}
