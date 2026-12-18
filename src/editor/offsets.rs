use super::{bom, snap_grapheme, valid_offset};
use std::{borrow::Cow, ops::Range};

/// The source editor's LF-only projection. A source BOM remains in the saved bytes.
pub fn normalized_source(source: &str) -> Cow<'_, str> {
    let source = &source[bom(source)..];
    if source.as_bytes().contains(&b'\r') {
        Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(source)
    }
}

/// Convert an LF-only source editor byte boundary back to the original document.
pub fn view_to_source(source: &str, view_byte: usize) -> Option<usize> {
    let get = source.as_bytes();
    let mut raw = bom(source);
    let mut remaining = view_byte;
    while remaining != 0 {
        let byte = *get.get(raw)?;
        raw += if byte == b'\r' && get.get(raw + 1) == Some(&b'\n') {
            2
        } else {
            1
        };
        remaining -= 1;
    }
    valid_offset(source, raw).then_some(raw)
}

/// Convert an original source byte boundary to the LF-only control projection.
pub fn source_to_view(source: &str, raw_byte: usize) -> Option<usize> {
    if !valid_offset(source, raw_byte) {
        return None;
    }
    let source = &source.as_bytes()[bom(source)..raw_byte];
    Some(source.len() - source.windows(2).filter(|w| *w == b"\r\n").count())
}

/// The minimal changed range in the old UTF-8 text, with the replacement slice in new.
pub fn normalized_diff<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let mut prefix = 0;
    for (o, n) in old.chars().zip(new.chars()) {
        if o != n {
            break;
        }
        prefix += o.len_utf8();
    }
    let mut suffix = 0;
    for (o, n) in old[prefix..].chars().rev().zip(new[prefix..].chars().rev()) {
        if o != n {
            break;
        }
        suffix += o.len_utf8();
    }
    (prefix..old.len() - suffix, &new[prefix..new.len() - suffix])
}

pub fn utf16_to_byte(text: &str, utf16: usize) -> Option<usize> {
    let mut n = 0;
    for (byte, c) in text.char_indices() {
        if n == utf16 {
            return Some(byte);
        }
        if n > utf16 {
            return None;
        }
        n += c.len_utf16();
    }
    (n == utf16).then_some(text.len())
}

pub(crate) fn grapheme_at_utf16(text: &str, utf16: usize, trailing: bool) -> Option<usize> {
    let byte = utf16_to_byte(text, utf16).or_else(|| {
        // Some shaping backends can place a UTF-16 caret inside an astral character.
        let before = utf16_to_byte(text, utf16.checked_sub(1)?)?;
        let c = text.get(before..)?.chars().next()?;
        (c.len_utf16() == 2).then_some(before + if trailing { c.len_utf8() } else { 0 })
    })?;
    snap_grapheme(text, byte, trailing)
}

pub fn byte_to_utf16(text: &str, byte: usize) -> Option<usize> {
    Some(text.get(..byte)?.encode_utf16().count())
}

/// Move to the next directional word edge, counting punctuation as a segment.
/// The input and returned positions are UTF-8 byte offsets on grapheme boundaries.
pub fn word_edge(text: &str, at: usize, forward: bool) -> Option<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    let offset = if forward {
        text.get(at..)?
            .split_word_bound_indices()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(text.len(), |(i, word)| at + i + word.len())
    } else {
        text.get(..at)?
            .split_word_bound_indices()
            .rev()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(0, |(i, _)| i)
    };
    snap_grapheme(text, offset, forward)
}
