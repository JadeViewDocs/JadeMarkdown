//! Resolve code colors independently of the window width; only the renderer shapes paragraphs.
use super::{Layout, Theme};
use std::ops::Range;

#[cfg(feature = "syntax")]
use super::{highlight, paragraph, ViewportState};
#[cfg(feature = "syntax")]
use crate::render::syntax;

impl Layout {
    /// Submit missing visible code blocks and apply completed colors.
    /// White-space and geometry remain available before `Event::HighlightUpdated`.
    pub fn prepare_viewport(&self, visible: Range<f32>, theme: &Theme) {
        #[cfg(not(feature = "syntax"))]
        let _ = (visible, theme);
        #[cfg(feature = "syntax")]
        self.prepare_colors(visible, theme, false);
    }

    /// Fill visible code colors synchronously for width changes and exports.
    pub(crate) fn prepare_visible_sync(&self, visible: Range<f32>, theme: &Theme) {
        #[cfg(not(feature = "syntax"))]
        let _ = (visible, theme);
        #[cfg(feature = "syntax")]
        self.prepare_colors(visible, theme, true);
    }

    #[cfg(feature = "svg-export")]
    pub(crate) fn prepare_all_sync(&self, theme: &Theme) {
        self.prepare_visible_sync(0.0..self.height, theme);
    }

    #[cfg(feature = "syntax")]
    fn prepare_colors(&self, visible: Range<f32>, theme: &Theme, synchronous: bool) {
        let start = self
            .blocks
            .partition_point(|block| block.bottom <= visible.start);
        let end = self
            .blocks
            .partition_point(|block| block.top < visible.end)
            .max(start);
        let range = start..end;
        let ready = self.highlights.enter(range.clone());
        let mut state = self.viewport.borrow_mut();
        {
            let store = &mut *state;
            store.cache.retain(|&index, _| {
                range.contains(&index)
                    || (self.paragraph_pool.is_none()
                        && !self.blocks[index].code_source.as_ref().is_some_and(|code| {
                            highlight::oversize_source(code.block.display_text().len())
                        }))
            });
            store.order.retain(|index| store.cache.contains_key(index));
        }
        let mut batch_theme = None;
        for index in range {
            let Some(source) = &self.blocks[index].code_source else {
                continue;
            };
            if state.cache.contains_key(&index) {
                state.touch(index);
                continue;
            }
            let text = source.block.display_text();
            let language = source.block.language.as_deref();
            let completed = ready.iter().find(|entry| entry.block == index);
            let computed;
            let spans = if let Some(spans) = completed.and_then(|entry| entry.spans.as_deref()) {
                spans
            } else {
                if completed.is_none()
                    && !synchronous
                    && self.highlights.request(index, text, language, || {
                        std::sync::Arc::clone(
                            batch_theme.get_or_insert_with(|| std::sync::Arc::new(theme.clone())),
                        )
                    })
                {
                    continue;
                }
                if synchronous {
                    self.highlights.cancel(index);
                }
                // A block exceeding the asynchronous budget still renders, without leaving a
                // large result in the worker queue. Slicing huge blocks is a separate change.
                computed = syntax::highlight_spans(text, language, theme);
                computed.as_ref()
            };
            let content = paragraph::shape_highlighted(
                &self.fonts,
                &source.block,
                theme,
                source.width,
                spans,
            );
            state.cache.insert(index, content);
            state.touch(index);
        }
        state.evict();
    }
}

#[cfg(feature = "syntax")]
impl ViewportState {
    fn touch(&mut self, index: usize) {
        if let Some(position) = self.order.iter().position(|&entry| entry == index) {
            self.order.remove(position);
        }
        self.order.push_back(index);
    }

    fn evict(&mut self) {
        const LIMIT: usize = 48;
        while self.cache.len() > LIMIT {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.cache.remove(&oldest);
        }
    }
}
