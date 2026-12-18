//! Stable AT-SPI scalar offsets over parsed source, independent of viewport.
use crate::{
    accessibility::logical_text::{Content, LogicalText, Unit},
    ReaderDocument, Theme, ViewportAnchor,
};
use accesskit_unix::{DocumentText, Granularity};
use std::sync::{atomic::{AtomicI32, Ordering}, Arc};

pub(super) struct ReadingText {
    text: LogicalText,
    caret: AtomicI32,
    reveal: Box<dyn Fn(ViewportAnchor) + Send + Sync>,
}

impl ReadingText {
    pub(super) fn new(
        source: Arc<ReaderDocument>,
        theme: Theme,
        reveal: impl Fn(ViewportAnchor) + Send + Sync + 'static,
    ) -> Self {
        Self {
            text: LogicalText::new(source, theme, Content::WithLabels),
            caret: AtomicI32::new(0),
            reveal: Box::new(reveal),
        }
    }
}

impl DocumentText for ReadingText {
    fn character_count(&self) -> i32 { self.text.len() }

    fn caret_offset(&self) -> i32 { self.caret.load(Ordering::Relaxed) }

    fn set_caret_offset(&self, offset: i32) -> bool {
        if !(0..=self.text.len()).contains(&offset) { return false; }
        self.caret.store(offset, Ordering::Relaxed);
        true
    }

    fn text(&self, start: i32, end: i32) -> Option<String> { self.text.text(start, end) }

    fn string_at_offset(&self, offset: i32, granularity: Granularity) -> Option<(String, i32, i32)> {
        let unit = match granularity {
            Granularity::Char => Unit::Scalar,
            Granularity::Word => Unit::Word,
            Granularity::Sentence => Unit::Sentence,
            Granularity::Line => Unit::Line,
            _ => Unit::Paragraph,
        };
        self.text.text_at(offset, unit)
    }

    fn scroll(&self, start: i32, end: i32) -> bool {
        if end < start || end > self.text.len() || start >= self.text.len() { return false; }
        let Some(anchor) = self.text.anchor(start) else { return false; };
        (self.reveal)(anchor);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn stable_source_offsets_preserve_unicode_and_reveal_later_lines() {
        let doc = Arc::new(ReaderDocument::parse("# Beginning\n\n> e\u{301}中😀\n\n```rust\nfirst\nsecond\n```\n\n# End"));
        let revealed = Arc::new(Mutex::new(None));
        let sink = revealed.clone();
        let text = ReadingText::new(doc, Theme::light(), move |anchor| {
            *sink.lock().unwrap() = Some(anchor);
        });
        let all = text.text(0, -1).unwrap();
        assert_eq!(text.character_count(), all.chars().count() as i32);
        let scalar_index = |part| all[..all.find(part).unwrap()].chars().count() as i32;
        let emoji = scalar_index("😀");
        assert_eq!(text.text(emoji, emoji + 1).as_deref(), Some("😀"));
        assert_eq!(text.string_at_offset(emoji, Granularity::Char).unwrap().0, "😀");
        assert_eq!(text.text(-1, 1), None);
        assert_eq!(text.text(0, text.character_count() + 1), None);
        let second = scalar_index("second");
        assert!(text.set_caret_offset(second));
        assert!(text.scroll(second, second + 6));
        assert_eq!(text.caret_offset(), second);
        assert_eq!(revealed.lock().unwrap().unwrap().block(), 2);
    }
}
