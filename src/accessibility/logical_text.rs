//! Lazy, layout-independent reader text. Positions are Unicode scalar offsets.
use crate::{AccessibilityId, AccessibilityRole, ReaderDocument, Theme, ViewportAnchor};
use std::sync::{Arc, OnceLock};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Content {
    // A Windows UIA DocumentRange contains body text; images and toolbar
    // controls keep their own providers and are not injected into the source.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    Body,
    // AT-SPI's existing reading text also includes the image/title labels.
    WithLabels,
}

#[derive(Clone, Copy)]
pub(crate) enum Unit {
    #[cfg(target_os = "linux")]
    Scalar,
    #[cfg(any(windows, test))]
    Grapheme,
    Word,
    #[cfg(target_os = "linux")]
    Sentence,
    Line,
    Paragraph,
}

pub(crate) struct LogicalText {
    source: Arc<ReaderDocument>,
    theme: Theme,
    content: Content,
    index: OnceLock<Index>,
}

#[derive(Default)]
struct Index {
    spans: Vec<Span>,
    total: i32,
}

struct Span {
    source: AccessibilityId,
    start: i32,
    end: i32,
    newline: bool,
}

impl LogicalText {
    pub(crate) fn new(source: Arc<ReaderDocument>, theme: Theme, content: Content) -> Self {
        Self {
            source,
            theme,
            content,
            index: OnceLock::new(),
        }
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| {
            let mut index = Index::default();
            let mut id = self.source.accessibility_edge_with_theme(true, &self.theme);
            while let Some(current) = id {
                if let Some(text) = self.content(current) {
                    let newline = !text.ends_with('\n');
                    let Ok(len) = i32::try_from(text.chars().count() + usize::from(newline)) else {
                        break;
                    };
                    let Some(end) = index.total.checked_add(len) else {
                        break;
                    };
                    index.spans.push(Span {
                        source: current,
                        start: index.total,
                        end,
                        newline,
                    });
                    index.total = end;
                }
                id = self
                    .source
                    .accessibility_neighbor_with_theme(current, true, &self.theme);
            }
            index
        })
    }

    fn content(&self, id: AccessibilityId) -> Option<&str> {
        let node = self.source.accessibility_read(id)?;
        let text = match node.role {
            AccessibilityRole::Paragraph
            | AccessibilityRole::BlockQuote { .. }
            | AccessibilityRole::Heading { .. }
            | AccessibilityRole::ListItem { .. }
            | AccessibilityRole::Task { .. }
            | AccessibilityRole::TableCell { .. }
            | AccessibilityRole::CodeBlock => self.source.accessibility_text(id),
            AccessibilityRole::Image | AccessibilityRole::CodeTitle
                if self.content == Content::WithLabels =>
            {
                Some(node.label)
            }
            _ => None,
        }?;
        (!text.is_empty()).then_some(text)
    }

    pub(crate) fn len(&self) -> i32 {
        self.index().total
    }

    fn span(&self, offset: i32) -> Option<&Span> {
        let index = self.index();
        if !(0..index.total).contains(&offset) {
            return None;
        }
        index
            .spans
            .get(index.spans.partition_point(|span| span.end <= offset))
    }

    #[cfg(any(windows, test))]
    pub(crate) fn offset_for(&self, id: AccessibilityId, utf16: usize) -> Option<i32> {
        let spans = &self.index().spans;
        let wanted = self.source.accessibility_order(id);
        let span = spans.get(
            spans.partition_point(|span| self.source.accessibility_order(span.source) < wanted),
        )?;
        if span.source != id {
            return None;
        }
        let text = self.content(id)?;
        let mut used = 0;
        for (offset, ch) in text.chars().enumerate() {
            if used == utf16 {
                return span.start.checked_add(i32::try_from(offset).ok()?);
            }
            used += ch.len_utf16();
            if used > utf16 {
                return None;
            }
        }
        if used == utf16 {
            return Some(span.end - i32::from(span.newline));
        }
        None
    }

    #[cfg(windows)]
    pub(crate) fn offset_for_position(&self, position: crate::TextPosition) -> Option<i32> {
        let spans = &self.index().spans;
        let block = position.block();
        let first = spans.partition_point(|span| span.source.block < block);
        spans[first..].iter().take_while(|span| span.source.block == block).find_map(|span| {
            let start = self.source.accessibility_text_position(span.source, 0)?;
            if start.region() != position.region() { return None; }
            let offset = position.utf16_offset().checked_sub(start.utf16_offset())?;
            self.offset_for(span.source, offset)
        })
    }

    pub(crate) fn source_point(&self, offset: i32) -> Option<(AccessibilityId, usize)> {
        let index = self.index();
        let span = if offset == index.total {
            index.spans.last()?
        } else {
            self.span(offset)?
        };
        let text = self.content(span.source)?;
        let utf16 = text
            .chars()
            .take((offset - span.start) as usize)
            .map(char::len_utf16)
            .sum();
        Some((span.source, utf16))
    }

    pub(crate) fn anchor(&self, offset: i32) -> Option<ViewportAnchor> {
        let (id, local) = self.source_point(offset)?;
        let base = self.source.accessibility_anchor(id)?;
        if self.source.accessibility_text(id).is_none() {
            return Some(base);
        }
        let pos = self.source.accessibility_text_position(id, local)?;
        let region = match self.source.accessibility_read(id)?.role {
            AccessibilityRole::TableCell { row, column, .. } => {
                crate::search::SearchRegion::TableCell { row, column }
            }
            _ => crate::search::SearchRegion::Text,
        };
        Some(ViewportAnchor::for_accessibility(
            pos.block,
            Some(region),
            pos.offset,
        ))
    }

    pub(crate) fn text(&self, start: i32, end: i32) -> Option<String> {
        let index = self.index();
        let end = if end == -1 { index.total } else { end };
        if start < 0 || end < start || end > index.total {
            return None;
        }
        let mut output = String::new();
        for span in &index.spans[index.spans.partition_point(|item| item.end <= start)..] {
            if span.start >= end {
                break;
            }
            let text = self.content(span.source)?;
            let from = start.max(span.start) - span.start;
            let to = end.min(span.end) - span.start;
            if from == 0 && to == span.end - span.start {
                output.push_str(text);
                if span.newline {
                    output.push('\n');
                }
            } else {
                output.extend(
                    text.chars()
                        .chain(span.newline.then_some('\n'))
                        .skip(from as usize)
                        .take((to - from) as usize),
                );
            }
        }
        Some(output)
    }

    pub(crate) fn text_at(&self, offset: i32, unit: Unit) -> Option<(String, i32, i32)> {
        if offset == self.len() {
            return Some((String::new(), offset, offset));
        }
        let span = self.span(offset)?;
        let text = self.content(span.source)?;
        let text = if span.newline {
            std::borrow::Cow::Owned(format!("{text}\n"))
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        #[cfg(target_os = "linux")]
        let local = (offset - span.start) as usize;
        let mut start = span.start;
        let parts: Box<dyn Iterator<Item = &str>> = match unit {
            #[cfg(target_os = "linux")]
            Unit::Scalar => {
                let c = text.chars().nth(local)?;
                return Some((c.to_string(), offset, offset + 1));
            }
            #[cfg(any(windows, test))]
            Unit::Grapheme => Box::new(text.graphemes(true)),
            Unit::Word => Box::new(text.split_word_bounds()),
            #[cfg(target_os = "linux")]
            Unit::Sentence => Box::new(text.split_sentence_bounds()),
            Unit::Line => Box::new(text.split_inclusive('\n')),
            Unit::Paragraph => Box::new(std::iter::once(text.as_ref())),
        };
        for part in parts {
            let end = start + part.chars().count() as i32;
            if offset < end {
                return Some((part.to_owned(), start, end));
            }
            start = end;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_ranges_reach_the_tail_and_round_trip_utf16_without_layout() {
        let mut source = String::from("# Beginning\n\n> e\u{301}\u{1f642}\n\n");
        for index in 0..118 {
            source.push_str(&format!("paragraph {index}\n\n"));
        }
        source.push_str("# DOCUMENT-END");
        let text = LogicalText::new(
            Arc::new(ReaderDocument::parse(&source)),
            Theme::light(),
            Content::Body,
        );
        assert!(
            text.index.get().is_none(),
            "construction does not scan source"
        );
        let all = text.text(0, -1).unwrap();
        assert_eq!(text.len() as usize, all.chars().count());
        assert!(all.ends_with("DOCUMENT-END\n"));
        let emoji = all[..all.find('\u{1f642}').unwrap()].chars().count() as i32;
        let (id, local) = text.source_point(emoji).unwrap();
        assert_eq!(text.offset_for(id, local), Some(emoji));
        assert_eq!(text.offset_for(id, local + 1), None, "no split surrogate");
        let combining = emoji - 1;
        assert_eq!(
            text.text_at(combining, Unit::Grapheme).unwrap().0,
            "e\u{301}"
        );
        let last = text.anchor(text.len() - 5).unwrap();
        assert_eq!(last.block(), 120);
    }
}
