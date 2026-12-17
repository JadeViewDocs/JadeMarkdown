use super::{union, Content, Extra, Layout, Place, Rect};
use crate::{
    accessibility::{
        AccessibilityNode, AccessibilityRole, AccessibilityTextCluster, AccessibilityTextRun,
    },
    ReaderDocument, TextPosition,
};
use skia_safe::textlayout::{Paragraph, TextDirection};
use std::ops::Range;

// get_glyph_cluster_at walks the containing visual line. Limit both calls
// and line size; do not run it over unwrapped, multi-megabyte lines.
const MAX_LINE_BYTES: usize = 1536;
const MAX_SCANS: usize = 4096;
const MAX_SPAN_BYTES: usize = 16 * 1024;
const MAX_RUNS: usize = 256;

/// A view of one semantic portion of Skia's already laid-out paragraph.
struct Piece<'a, 'doc> {
    item: AccessibilityNode<'doc>,
    source: TextPosition,
    bytes: Range<usize>,
    text: &'doc str,
    content: &'a Content,
    origin: [f32; 2],
}

struct Scan<'doc> {
    left: usize,
    runs: Vec<AccessibilityTextRun<'doc>>,
}

impl Layout {
    /// Real painted UTF-8 slices and cluster rectangles, in layout-content
    /// coordinates. Call only after an assistive client asks for text and on
    /// a visible layout change. No painting, whole-document strings, export
    /// of unmeasured nodes or made-up metrics for unsupported long lines.
    pub fn accessibility_text_geometry<'doc>(
        &self,
        document: &'doc ReaderDocument,
        first: usize,
        items: &[AccessibilityNode<'doc>],
        viewport: [f32; 4],
    ) -> Vec<AccessibilityTextRun<'doc>> {
        if !viewport.iter().all(|v| v.is_finite())
            || viewport[0] >= viewport[2]
            || viewport[1] >= viewport[3]
        {
            return Vec::new();
        }
        let clip = Rect::from_ltrb(viewport[0], viewport[1], viewport[2], viewport[3]);
        let mut scan = Scan {
            left: MAX_SCANS,
            runs: Vec::new(),
        };
        for &item in items {
            if scan.done() {
                break;
            }
            if let Some(piece) = Piece::from_node(self, document, first, item, clip) {
                piece
                    .content
                    .with_text(|paragraph| scan.piece(&piece, paragraph, clip));
            }
        }
        scan.runs
    }
}

impl<'doc> Piece<'_, 'doc> {
    fn from_node<'a>(
        layout: &'a Layout,
        document: &'doc ReaderDocument,
        first: usize,
        item: AccessibilityNode<'doc>,
        clip: Rect,
    ) -> Option<Piece<'a, 'doc>> {
        // Inline links stay actionable in the semantic tree but are already
        // part of their parent's display text.
        if !matches!(
            item.role,
            AccessibilityRole::Paragraph
                | AccessibilityRole::BlockQuote { .. }
                | AccessibilityRole::Heading { .. }
                | AccessibilityRole::ListItem { .. }
                | AccessibilityRole::Task { .. }
                | AccessibilityRole::CodeBlock
                | AccessibilityRole::TableCell { .. }
        ) {
            return None;
        }
        let [x0, y0, x1, y1] = item.bounds?;
        if x0 >= clip.right || x1 <= clip.left || y0 >= clip.bottom || y1 <= clip.top {
            return None;
        }
        let source = document.accessibility_text_position(item.id, 0)?;
        let paint = layout.blocks.get(item.id.block.checked_sub(first)?)?;
        let [x, y] = paint.origin;
        let source_node = document.accessibility_source(item.id)?;
        let (content, origin, bytes) = match source_node.place {
            Place::Text { bytes, .. } => (paint.content.as_ref()?, [x, y], bytes),
            Place::Cell { row, column } => {
                let Some(Extra::Table(rows)) = &paint.extra else {
                    return None;
                };
                let row = rows.get(row)?;
                let (rect, content) = row.cells.get(column)?;
                (
                    content.as_ref(),
                    [x + rect.left + row.pad, y + rect.top + row.pad],
                    0..content.plain.len(),
                )
            }
            _ => return None,
        };
        let text = document.accessibility_text(item.id)?;
        // Both the borrowed source and the measured paragraph must be from
        // the same document generation, including temporary layout slices.
        (bytes.len() <= MAX_SPAN_BYTES
            && content.plain.get(bytes.clone())? == text
            && !item.label.trim().is_empty())
        .then_some(Piece {
            item,
            source,
            bytes,
            text,
            content,
            origin,
        })
    }
}

impl<'doc> Scan<'doc> {
    fn done(&self) -> bool {
        self.left == 0 || self.runs.len() >= MAX_RUNS
    }

    fn piece(&mut self, piece: &Piece<'_, 'doc>, paragraph: &Paragraph, clip: Rect) {
        let [x, y] = piece.origin;
        let (mut low, mut high) = (0, paragraph.line_number());
        // Find the first measured line intersecting the viewport without
        // copying all LineMetrics or walking offscreen lines.
        while low < high {
            let middle = (low + high) / 2;
            let Some(m) = paragraph.get_line_metrics_at(middle) else {
                return;
            };
            if y + (m.baseline + m.descent) as f32 <= clip.top {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        for line in low..paragraph.line_number() {
            if self.done() {
                break;
            }
            let Some(m) = paragraph.get_line_metrics_at(line) else {
                break;
            };
            if y + (m.baseline - m.ascent) as f32 >= clip.bottom {
                break;
            }
            let range = paragraph.get_actual_text_range(line, true);
            if range.start >= range.end || range.end - range.start > MAX_LINE_BYTES {
                continue;
            }
            let source_range = piece.content.source_bytes(range.clone());
            if source_range.end <= piece.bytes.start {
                continue;
            }
            if source_range.start >= piece.bytes.end {
                break;
            }

            let mut at = range.start;
            let mut group = None::<Group>;
            while at < range.end && !self.done() {
                self.left -= 1;
                let Some(glyph) = paragraph.get_glyph_cluster_at(at) else {
                    at += 1;
                    continue;
                };
                at = glyph.text_range.end.max(at + 1);
                let source = piece.content.source_bytes(glyph.text_range);
                if source.start >= source.end
                    || source.start < piece.bytes.start
                    || source.end > piece.bytes.end
                {
                    continue;
                }
                let Ok(len) = u8::try_from(source.len()) else {
                    continue;
                };
                let bounds = glyph.bounds.with_offset((x, y));
                let Some(rect) = clipped(bounds, clip) else {
                    continue;
                };
                let rtl = glyph.position == TextDirection::RTL;
                if group
                    .as_ref()
                    .is_some_and(|g| g.bytes.end != source.start || g.rtl != rtl)
                {
                    if let Some(group) = group.take() {
                        self.finish(piece, line, group);
                    }
                }
                if self.done() {
                    break;
                }
                let group = group.get_or_insert_with(|| Group {
                    bytes: source.start..source.start,
                    rect,
                    rtl,
                    clusters: Vec::new(),
                });
                group.bytes.end = source.end;
                group.rect = union(group.rect, rect);
                group.clusters.push((len, rect.left, rect.right));
            }
            if let Some(group) = group {
                self.finish(piece, line, group);
            }
        }
    }

    fn finish(&mut self, piece: &Piece<'_, 'doc>, line: usize, group: Group) {
        if self.runs.len() >= MAX_RUNS {
            return;
        }
        let start = group.bytes.start - piece.bytes.start;
        let end = group.bytes.end - piece.bytes.start;
        let (Some(prefix), Some(text)) = (piece.text.get(..start), piece.text.get(start..end))
        else {
            return;
        };
        let mut from = piece.source;
        from.offset += prefix.encode_utf16().count();
        let mut to = from;
        to.offset += text.encode_utf16().count();
        let r = group.rect;
        self.runs.push(AccessibilityTextRun {
            owner: piece.item.id,
            text,
            start: from,
            end: to,
            line,
            owner_offset: from.utf16_offset() - piece.source.utf16_offset(),
            hard_break_after: piece.text[end..].starts_with(['\r', '\n']),
            bounds: [r.left, r.top, r.right, r.bottom],
            right_to_left: group.rtl,
            clusters: group
                .clusters
                .into_iter()
                .map(|(len, left, right)| AccessibilityTextCluster {
                    utf8_len: len,
                    position: if group.rtl {
                        r.right - right
                    } else {
                        left - r.left
                    },
                    advance: right - left,
                })
                .collect(),
        });
    }
}

struct Group {
    bytes: Range<usize>,
    rect: Rect,
    rtl: bool,
    clusters: Vec<(u8, f32, f32)>,
}

fn clipped(a: Rect, b: Rect) -> Option<Rect> {
    let r = Rect::from_ltrb(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    );
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Renderer, TextSelection, Theme};

    #[test]
    fn rendered_text_has_real_boxes_and_round_trips_unicode_source_positions() {
        let source = ReaderDocument::parse(
            "# Title\n\n正文 example A🙂B `inline` and 中文 more words on the next visible line.\n\n| 表 | Right |\n| --- | --- |\n| 甲乙 | target |\n",
        );
        let layout = Renderer::default().layout_reader(&source, None, 252.0, &Theme::dark());
        let viewport = [0.0, 0.0, 252.0, 320.0];
        let items = layout.accessibility_window(&source, 0, 0.0..320.0);
        let runs = layout.accessibility_text_geometry(&source, 0, &items, viewport);
        assert!(runs.iter().any(|run| run.text.contains("正文")));
        assert!(runs.iter().any(|run| run.text.contains('🙂')));
        assert!(runs.iter().any(|run| run.text.contains("inline")));
        assert!(runs.iter().any(|run| run.text == "甲乙"));
        assert!(runs
            .iter()
            .filter(|run| run.start.block() == 1)
            .any(|run| run.line > 0));
        for run in runs {
            assert_eq!(
                source.selected_text(TextSelection::new(run.start, run.end)),
                run.text,
            );
            assert_eq!(
                run.clusters
                    .iter()
                    .map(|c| usize::from(c.utf8_len))
                    .sum::<usize>(),
                run.text.len(),
            );
            assert!(run.bounds[0] < run.bounds[2] && run.bounds[1] < run.bounds[3]);
            assert!(run.clusters.iter().all(|c| {
                c.position >= 0.0
                    && c.advance > 0.0
                    && c.position + c.advance <= run.bounds[2] - run.bounds[0] + 0.01
            }));
        }
    }

    #[test]
    fn skips_huge_unwrapped_geometry_without_faking_metrics() {
        let text = format!("# Short\n\n{}", "a".repeat(100_000));
        let source = ReaderDocument::parse(&text);
        let mut theme = Theme::dark();
        theme.wrap = false;
        let layout = Renderer::default().layout_reader(&source, None, 400.0, &theme);
        let items = layout.accessibility_window(&source, 0, 0.0..100.0);
        let runs = layout.accessibility_text_geometry(&source, 0, &items, [0.0, 0.0, 400.0, 100.0]);
        assert!(runs.iter().any(|run| run.text == "Short"));
        assert!(runs.iter().all(|run| run.start.block() == 0));
    }
}
