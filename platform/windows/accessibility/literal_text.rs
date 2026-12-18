//! Exact source text for UIA, without copying the existing literal lines.
use super::SourcePoint;
use crate::{core::blocks::ReaderBlock, AccessibilityId, ReaderDocument, ViewportAnchor};
use accesskit_windows::{LogicalDocument, ReadingUnit};
use std::{ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

struct Line {
    from: i32,
    to: i32,
    eol: &'static str,
}

pub(super) struct LiteralText {
    document: Arc<ReaderDocument>,
    lines: Vec<Line>,
}

impl LiteralText {
    pub(super) fn new(document: Arc<ReaderDocument>, source: &str) -> Option<Self> {
        let mut lines = Vec::new();
        let mut cursor = 0i32;
        let mut byte = 0;
        for (at, ending) in source.match_indices(['\r', '\n']) {
            if at < byte {
                continue;
            }
            let eol = if ending == "\r" {
                if source.as_bytes().get(at + 1) == Some(&b'\n') {
                    "\r\n"
                } else {
                    "\r"
                }
            } else {
                "\n"
            };
            let to = cursor.checked_add(source[byte..at].chars().count().try_into().ok()?)?;
            lines.push(Line {
                from: cursor,
                to,
                eol,
            });
            cursor = to.checked_add(eol.len() as i32)?;
            byte = at + eol.len();
        }
        let to = cursor.checked_add(source[byte..].chars().count().try_into().ok()?)?;
        lines.push(Line {
            from: cursor,
            to,
            eol: "",
        });
        (document.nodes.len() == lines.len()).then_some(Self { document, lines })
    }

    fn line(&self, offset: i32) -> Option<usize> {
        if offset < 0 || offset > self.len() {
            return None;
        }
        self.lines
            .partition_point(|line| line.from <= offset)
            .checked_sub(1)
    }

    fn body(&self, index: usize) -> Option<&str> {
        let line = self.lines.get(index)?;
        if line.from == line.to {
            return Some(""); // Skia uses a placeholder space only for geometry.
        }
        let ReaderBlock::Basic(block) = self.document.nodes.get(index)? else {
            return None;
        };
        Some(block.display_text())
    }

    pub(super) fn point(&self, offset: i32) -> Option<SourcePoint> {
        let block = self.line(offset)?;
        let count = (offset.min(self.lines[block].to) - self.lines[block].from) as usize;
        let utf16 = self
            .body(block)?
            .chars()
            .take(count)
            .map(char::len_utf16)
            .sum();
        Some(SourcePoint {
            owner: AccessibilityId { block, part: 0 },
            utf16,
        })
    }

    pub(super) fn anchor(&self, offset: i32) -> Option<ViewportAnchor> {
        let point = self.point(offset)?;
        Some(ViewportAnchor::for_accessibility(
            point.owner.block,
            Some(crate::search::SearchRegion::Text),
            point.utf16,
        ))
    }
}

fn byte_at(text: &str, scalar: usize) -> usize {
    text.char_indices()
        .nth(scalar)
        .map_or(text.len(), |(at, _)| at)
}

impl LogicalDocument for LiteralText {
    fn len(&self) -> i32 {
        self.lines.last().map_or(0, |line| line.to)
    }

    fn text(&self, range: Range<i32>) -> Option<String> {
        if range.start > range.end || range.end > self.len() {
            return None;
        }
        let first = self.line(range.start)?;
        let mut out = String::new();
        for index in first..self.lines.len() {
            let line = &self.lines[index];
            if line.from >= range.end {
                break;
            }
            let low = range.start.max(line.from);
            if low < line.to {
                let body = self.body(index)?;
                let low = byte_at(body, (low - line.from) as usize);
                let high = byte_at(body, (range.end.min(line.to) - line.from) as usize);
                out.push_str(&body[low..high]);
            }
            let eol_from = (range.start - line.to).max(0) as usize;
            let eol_to = ((range.end - line.to).max(0) as usize).min(line.eol.len());
            if eol_from < eol_to {
                out.push_str(&line.eol[eol_from..eol_to]);
            }
        }
        Some(out)
    }

    fn unit(&self, offset: i32, unit: ReadingUnit) -> Option<Range<i32>> {
        let index = self.line(offset)?;
        let line = &self.lines[index];
        let end = line.to + line.eol.len() as i32;
        if matches!(unit, ReadingUnit::Paragraph | ReadingUnit::Line) {
            return Some(line.from..end);
        }
        if offset >= line.to {
            return Some(line.to..end);
        }
        let text = self.body(index)?;
        let byte = byte_at(text, (offset - line.from) as usize);
        let (at, fragment) = match unit {
            ReadingUnit::Character => text
                .grapheme_indices(true)
                .find(|(i, part)| byte < *i + part.len()),
            ReadingUnit::Word => text
                .split_word_bound_indices()
                .find(|(i, part)| byte < *i + part.len()),
            _ => unreachable!(),
        }?;
        let from = line.from + text[..at].chars().count() as i32;
        Some(from..from + fragment.chars().count() as i32)
    }

    fn offset(&self, [block, part]: [usize; 2], utf16: usize) -> Option<i32> {
        if part != 0 {
            return None;
        }
        let line = self.lines.get(block)?;
        let (mut units, mut scalar) = (0, line.from);
        for ch in self.body(block)?.chars() {
            if units >= utf16 {
                break;
            }
            units += ch.len_utf16();
            scalar += 1;
        }
        Some(scalar)
    }

    fn break_len(&self, [block, _part]: [usize; 2]) -> i32 {
        self.lines
            .get(block)
            .map_or(0, |line| line.eol.len() as i32)
    }
}
