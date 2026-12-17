//! Small speculative code-color window, independent of width and Skia.
use super::highlight::Inbox;
use crate::core::blocks::ReaderBlock;
use crate::core::Kind;
use crate::{ReaderDocument, Theme};
use std::{ops::Range, sync::Arc};

const LOOKAHEAD: usize = 64;
const MAX_CODE_BYTES: usize = 8 * 1024;

/// Compute a couple of nearby color spans after a viewport was presented.
/// Drop this when the document or theme changes; width changes keep warm spans.
pub struct HighlightPrefetch {
    inbox: Inbox,
    previous: Option<usize>,
}

impl Default for HighlightPrefetch {
    fn default() -> Self {
        Self {
            inbox: Inbox::new(None),
            previous: None,
        }
    }
}

impl HighlightPrefetch {
    pub fn near(&mut self, doc: &ReaderDocument, first: usize, theme: &Theme) {
        if self.previous.is_some_and(|prev| prev.abs_diff(first) < 8) {
            return;
        }
        self.previous = Some(first);
        let first = first.min(doc.nodes.len());
        let range = first..first.saturating_add(LOOKAHEAD).min(doc.nodes.len());
        drop(self.inbox.enter(range.clone()));
        let mut batch_theme = None;
        for (index, code, language) in nearby(doc, range).take(2) {
            self.inbox.prefetch(index, code, language, || {
                Arc::clone(batch_theme.get_or_insert_with(|| Arc::new(theme.clone())))
            });
        }
    }
}

fn nearby(
    doc: &ReaderDocument,
    range: Range<usize>,
) -> impl Iterator<Item = (usize, &Arc<str>, Option<&str>)> {
    let first = range.start;
    doc.nodes[range].iter().enumerate().filter_map(move |(local, node)| {
        let ReaderBlock::Basic(block) = node else {
            return None;
        };
        let code = block.display_text();
        let language = block.language.as_deref();
        (matches!(block.kind, Kind::Code)
            && !code.is_empty()
            && code.len() <= MAX_CODE_BYTES
            // The worker, not this post-paint path, may initialize syntax assets.
            && language.is_some_and(|language| !language.trim().is_empty()))
            .then_some((first + local, code, language))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_small_code_only_near_the_current_source_block() {
        let doc = ReaderDocument::parse(&format!(
            "```rust\nlet before = 0;\n```\n\nheading\n\n```rust\n{}\n```\n\n```rust\nlet next = 1;\n```\n\n```python\nprint(2)\n```\n",
            "long input\n".repeat(900)
        ));
        let blocks = nearby(&doc, 1..doc.nodes.len()).map(|(id, _, _)| id).collect::<Vec<_>>();
        assert_eq!(blocks, [3, 4]);
        assert_eq!(nearby(&doc, 1..3).count(), 0);
    }
}
