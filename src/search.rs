//! Width-independent search of the renderer's parsed document text.
use crate::core::{blocks::ReaderBlock, Kind};
use crate::ReaderDocument;

pub const MAX_QUERY_BYTES: usize = 1024;
const MAX_RESULTS: usize = 2048;
const CHUNK: usize = 16 * 1024;

/// A rendered text region, independent of layout width and styling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchRegion {
    Text,
    TableCell { row: usize, column: usize },
}

/// An occurrence in document order. Offsets count UTF-16 units in this text
/// region, not bytes in the input Markdown.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchHit {
    pub block: usize,
    pub region: SearchRegion,
    pub start: usize,
    pub end: usize,
}

/// Search results from one document, anchored to the layout this frame paints.
/// Use hits in their original document order from ReaderDocument::find_text.
pub struct SearchOverlay<'a> {
    pub hits: &'a [SearchHit],
    pub active: Option<usize>,
    pub first_block: usize,
}

#[derive(Default, Debug)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    /// True only if another occurrence was observed beyond the result limit.
    pub truncated: bool,
}

impl ReaderDocument {
    /// Search parsed body text, code and individual table cells without measuring
    /// the document. Like Layout::find, ASCII case is ignored; other Unicode
    /// text matches exactly. Generated labels and image metadata are excluded.
    ///
    /// Intended for a background worker. Returns None on cancellation or a
    /// query longer than MAX_QUERY_BYTES, never partially completed results.
    pub fn find_text(
        &self,
        query: &str,
        mut cancelled: impl FnMut() -> bool,
    ) -> Option<SearchResults> {
        if query.len() > MAX_QUERY_BYTES {
            return None;
        }
        let mut results = SearchResults::default();
        if query.is_empty() {
            return Some(results);
        }
        let mut matcher = Matcher::new(query);
        for (block, node) in self.nodes.iter().enumerate() {
            if cancelled() {
                return None;
            }
            match node {
                ReaderBlock::Basic(body) if !matches!(body.kind, Kind::Image(_) | Kind::Rule) => {
                    matcher.scan(
                        body.display_text(),
                        block,
                        SearchRegion::Text,
                        &mut results,
                        &mut cancelled,
                    )?;
                }
                ReaderBlock::Table(table) => {
                    'cells: for (row, cells) in table.rows.iter().enumerate() {
                        for (column, cell) in
                            cells.iter().enumerate().take(table.align.len().max(1))
                        {
                            if cancelled() {
                                return None;
                            }
                            let text = cell.search_block(self.options);
                            matcher.scan(
                                text.display_text(),
                                block,
                                SearchRegion::TableCell { row, column },
                                &mut results,
                                &mut cancelled,
                            )?;
                            if results.truncated {
                                break 'cells;
                            }
                        }
                    }
                }
                _ => {}
            }
            if results.truncated {
                break;
            }
        }
        if cancelled() {
            None
        } else {
            Some(results)
        }
    }
}

struct Matcher {
    needle: String,
    units: usize,
    fold_ascii: bool,
    scratch: String,
}

impl Matcher {
    fn new(query: &str) -> Self {
        Self {
            needle: query.to_ascii_lowercase(),
            units: utf16_len(query),
            fold_ascii: query.bytes().any(|byte| byte.is_ascii_alphabetic()),
            scratch: String::new(),
        }
    }

    fn scan(
        &mut self,
        source: &str,
        block: usize,
        region: SearchRegion,
        results: &mut SearchResults,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Option<()> {
        let (mut start, mut units) = (0, 0);
        while start < source.len() {
            if cancelled() {
                return None;
            }
            let cut = boundary_after(source, start + CHUNK);
            // Inspect enough overlap for a match which starts before the cut.
            // A match's end becomes the next cursor if it crosses that cut.
            let end = boundary_after(source, cut + self.needle.len() - 1);
            let haystack = &source[start..end];
            let haystack = if self.fold_ascii {
                self.scratch.clear();
                self.scratch.push_str(haystack);
                self.scratch.make_ascii_lowercase();
                self.scratch.as_str()
            } else {
                haystack
            };
            let mut consumed = start;
            for (at, text) in haystack.match_indices(&self.needle) {
                let at = start + at;
                if at >= cut {
                    break;
                }
                if results.hits.len() == MAX_RESULTS {
                    results.truncated = true;
                    return Some(());
                }
                units += utf16_len(&source[consumed..at]);
                results.hits.push(SearchHit {
                    block,
                    region,
                    start: units,
                    end: units + self.units,
                });
                units += self.units;
                consumed = at + text.len();
            }
            start = cut.max(consumed);
            units += utf16_len(&source[consumed..start]);
        }
        Some(())
    }
}

fn boundary_after(source: &str, byte: usize) -> usize {
    let mut byte = byte.min(source.len());
    while !source.is_char_boundary(byte) {
        byte += 1;
    }
    byte
}

fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_search_uses_rendered_text_and_document_order() {
        let doc = ReaderDocument::parse(concat!(
            "Abs🐱中**文** [title](https://example.test/中文)\n\n",
            "| header | 中文 |\n| --- | --- |\n| 中文 | 中文 |\n\n",
            "~~~csharp\n中文\n~~~\n\n",
            "![中文](photo.png)\n"
        ));
        let result = doc.find_text("中文", || false).unwrap();
        assert!(!result.truncated);
        assert_eq!(
            result.hits.iter().map(|hit| hit.block).collect::<Vec<_>>(),
            [0, 1, 1, 1, 2]
        );
        assert_eq!(
            result.hits[0],
            SearchHit {
                block: 0,
                region: SearchRegion::Text,
                start: 5,
                end: 7
            }
        );
        assert_eq!(
            result.hits[3].region,
            SearchRegion::TableCell { row: 1, column: 1 }
        );
        assert!(doc.find_text("https:", || false).unwrap().hits.is_empty());
        assert!(doc.find_text("csharp", || false).unwrap().hits.is_empty());
        assert_eq!(doc.find_text("aBs", || false).unwrap().hits.len(), 1);
    }

    #[test]
    fn chunk_boundaries_keep_multilingual_nonoverlapping_matches() {
        let mut body = "x".repeat(CHUNK - 1);
        body.push_str("中Ab中ab中");
        let doc = ReaderDocument::parse(&body);
        let found = doc.find_text("中aB中", || false).unwrap();
        assert_eq!(
            (found.hits[0].start, found.hits[0].end),
            (CHUNK - 1, CHUNK + 3)
        );
        assert_eq!(found.hits.len(), 1);
        assert!(doc.find_text("absent", || true).is_none());
    }

    #[test]
    fn counted_limit_distinguishes_exact_and_limited_results() {
        let doc = ReaderDocument::parse(&("needle ".repeat(MAX_RESULTS)));
        let exact = doc.find_text("needle", || false).unwrap();
        assert_eq!(exact.hits.len(), MAX_RESULTS);
        assert!(!exact.truncated);
        let doc = ReaderDocument::parse(&("needle ".repeat(MAX_RESULTS + 1)));
        let capped = doc.find_text("needle", || false).unwrap();
        assert_eq!(capped.hits.len(), MAX_RESULTS);
        assert!(capped.truncated);
    }
}
