//! Stable source positions and selection state shared by every reader host.
use super::{blocks::ReaderBlock, ReaderDocument};

pub(crate) const CODE_BODY_CELL: usize = 1;

/// A block-relative textual position returned by a layout. Offsets are UTF-16.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TextPosition {
    pub(crate) block: usize,
    pub(crate) cell: usize,
    pub(crate) offset: usize,
}

impl TextPosition {
    pub fn block(self) -> usize {
        self.block
    }

    /// The position among the text regions of this block. Table cells are
    /// row-major; the code body keeps its region across title visibility changes.
    pub fn region(self) -> usize {
        self.cell
    }

    pub fn utf16_offset(self) -> usize {
        self.offset
    }

    /// Translate a position in a local viewport to document block numbering.
    pub fn with_block_base(self, first: usize) -> Option<Self> {
        Some(Self {
            block: self.block.checked_add(first)?,
            ..self
        })
    }

    /// Translate a document position into the block numbering of a local viewport.
    pub fn relative_to_block(self, first: usize) -> Option<Self> {
        Some(Self {
            block: self.block.checked_sub(first)?,
            ..self
        })
    }
}

/// Anchor and focus in whole-document coordinates, independent of layout width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextSelection {
    pub anchor: TextPosition,
    pub focus: TextPosition,
}

impl TextSelection {
    pub fn new(anchor: TextPosition, focus: TextPosition) -> Self {
        Self { anchor, focus }
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.focus
    }

    pub fn ordered(self) -> (TextPosition, TextPosition) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }
}

/// Owns the current text selection for one open document. Clear or replace it
/// when opening a different document, not when changing width or scrolling.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReaderSelection {
    range: Option<TextSelection>,
}

impl ReaderSelection {
    pub fn range(&self) -> Option<TextSelection> {
        self.range
    }

    /// Returns true only when the selection changes, for host notifications and repaint.
    pub fn set(&mut self, range: Option<TextSelection>) -> bool {
        let changed = self.range != range;
        self.range = range;
        changed
    }

    pub fn clear(&mut self) -> bool {
        self.set(None)
    }

    /// Select every source block, including content unmeasured or outside the viewport.
    pub fn select_all(&mut self, document: &ReaderDocument) -> bool {
        self.set(document.full_selection())
    }

    pub fn selected_text(&self, document: &ReaderDocument) -> String {
        self.range
            .map_or_else(String::new, |range| document.selected_text(range))
    }

    /// Give the host the current plain-text selection exactly once. Hosts supply
    /// their system clipboard by default or a caller-provided replacement.
    /// Returns false for an empty selection without touching the clipboard.
    pub fn copy_selection<E>(
        &self,
        document: &ReaderDocument,
        write_text: impl FnOnce(&str) -> Result<(), E>,
    ) -> Result<bool, E> {
        let text = self.selected_text(document);
        if text.is_empty() {
            return Ok(false);
        }
        write_text(&text)?;
        Ok(true)
    }
}

impl ReaderDocument {
    pub fn full_selection(&self) -> Option<TextSelection> {
        let last = self.nodes.len().checked_sub(1)?;
        Some(TextSelection::new(
            TextPosition {
                block: 0,
                cell: 0,
                offset: 0,
            },
            TextPosition {
                block: last,
                cell: usize::MAX,
                offset: usize::MAX,
            },
        ))
    }

    /// Plain text present in the chosen source regions, without loading images,
    /// shaping paragraphs, or advancing the layout. Render-only headings such as
    /// code language badges, list decorations, and images are not copied.
    pub fn selected_text(&self, selection: TextSelection) -> String {
        let (start, end) = selection.ordered();
        let mut text = String::new();
        for (block, node) in self.nodes.iter().enumerate().skip(start.block) {
            if block > end.block {
                break;
            }
            let mut part = |cell, plain: &str| {
                if block == start.block && cell < start.cell
                    || block == end.block && cell > end.cell
                {
                    return;
                }
                let a = if block == start.block && cell == start.cell {
                    start.offset
                } else {
                    0
                };
                let b = if block == end.block && cell == end.cell {
                    end.offset
                } else {
                    usize::MAX
                };
                if a >= b || plain.is_empty() {
                    return;
                }
                let begin = byte_after_utf16(plain, a);
                let finish = byte_after_utf16(plain, b);
                if begin < finish {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&plain[begin..finish]);
                }
            };
            match node {
                ReaderBlock::Basic(source) => {
                    let cell = if matches!(source.kind, super::Kind::Code) {
                        CODE_BODY_CELL
                    } else {
                        0
                    };
                    part(cell, source.display_text());
                }
                ReaderBlock::Table(table) => {
                    let n = table.align.len().max(1);
                    for (row, cells) in table.rows.iter().enumerate() {
                        for (column, cell) in cells.iter().take(n).enumerate() {
                            let index = row * n + column;
                            if block == start.block && index < start.cell {
                                continue;
                            }
                            if block == end.block && index > end.cell {
                                break;
                            }
                            part(index, cell.block(self.options).display_text());
                        }
                    }
                }
                ReaderBlock::Image(_) => {}
            }
        }
        text
    }
}

// Public positions come from glyph boundaries. For manually held stale offsets
// clamp to UTF-8 boundaries rather than manufacturing broken surrogate halves.
fn byte_after_utf16(text: &str, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    if offset >= text.len() {
        return text.len();
    }
    let mut utf16 = 0;
    for (byte, ch) in text.char_indices() {
        if utf16 >= offset {
            return byte;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
}
