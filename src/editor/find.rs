//! Literal search and atomic replacement of the original Markdown bytes.
//! Rendered text has separate search semantics in `crate::search`.
use super::{EditError, Editor, Selection, history::check_budget};
use std::{fmt, ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

pub const MAX_SOURCE_FIND_QUERY_BYTES: usize = 1024;
pub const MAX_SOURCE_FIND_MATCHES: usize = 2048;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SourceFindCase {
    #[default]
    Exact,
    /// Only ASCII case is folded; other Unicode characters match exactly.
    AsciiInsensitive,
}

#[derive(Debug)]
pub struct SourceFindResults {
    document: Arc<()>,
    revision: u64,
    ranges: Vec<Range<usize>>,
    truncated: bool,
}

impl SourceFindResults {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Check both the document identity and the revision before displaying
    /// or applying results, for example after an asynchronous host request.
    pub fn is_current(&self, editor: &Editor) -> bool {
        self.revision == editor.revision() && Arc::ptr_eq(&self.document, &editor.id)
    }

    /// Ordered, non-overlapping, half-open UTF-8 byte ranges into the source.
    /// They are valid only in this editor and this revision.
    pub fn ranges(&self) -> &[Range<usize>] {
        &self.ranges
    }

    /// True only if one or more further complete matches exist.
    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceFindError {
    QueryTooLong,
    Cancelled,
    NoMatch,
    Truncated,
    /// The original and replacement spans cannot fit in one undo entry.
    ReplacementTooLarge,
    InvalidReplacement,
    Edit(EditError),
}

impl fmt::Display for SourceFindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueryTooLong => {
                write!(f, "Find text exceeds {MAX_SOURCE_FIND_QUERY_BYTES} bytes.")
            }
            Self::Cancelled => f.write_str("Find was cancelled."),
            Self::NoMatch => f.write_str("No match exists at this index."),
            Self::Truncated => f.write_str("Too many matches to replace all; narrow the search."),
            Self::ReplacementTooLarge => {
                f.write_str("The replacement would not fit in undo history.")
            }
            Self::InvalidReplacement => f.write_str("Replace text cannot contain NUL."),
            Self::Edit(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SourceFindError {}
impl From<EditError> for SourceFindError {
    fn from(error: EditError) -> Self {
        Self::Edit(error)
    }
}

impl Editor {
    /// Search literal Markdown (including syntax), not rendered text. Newline
    /// matching is literal too. BOM and incomplete graphemes never match.
    /// An empty query is valid and yields no matches. On cancellation this
    /// returns an error, never partial results.
    pub fn find_source(
        &self,
        needle: &str,
        case: SourceFindCase,
        cancelled: impl FnMut() -> bool,
    ) -> Result<SourceFindResults, SourceFindError> {
        find_snapshot(
            &self.id,
            self.revision(),
            self.source(),
            self.editable_start(),
            needle,
            case,
            cancelled,
        )
    }

    /// Capture source bytes and their identity for a worker search. Results
    /// remain valid only for this document at the captured revision.
    pub fn source_find_snapshot(&self) -> SourceFindSnapshot {
        SourceFindSnapshot {
            id: Arc::clone(&self.id),
            revision: self.revision(),
            source: self.source().into(),
            start: self.editable_start(),
        }
    }

    /// Replace one match from the current snapshot. Replacement bytes are
    /// literal: callers choose their line endings, and existing bytes outside
    /// the match are left unchanged. Returns false for an identical replacement.
    pub fn replace_source_match(
        &mut self,
        results: &SourceFindResults,
        index: usize,
        replacement: &str,
    ) -> Result<bool, SourceFindError> {
        self.replace_one(results, index, replacement, false)
    }

    /// Host edit that preserves the existing selection relative to source text.
    /// None replaces all complete matches, atomically; Some selects one hit.
    pub fn replace_source_matches_preserving_selection(
        &mut self,
        results: &SourceFindResults,
        index: Option<usize>,
        replacement: &str,
    ) -> Result<usize, SourceFindError> {
        match index {
            Some(index) => self
                .replace_one(results, index, replacement, true)
                .map(usize::from),
            None => self.replace_all(results, replacement, true),
        }
    }

    fn replace_one(
        &mut self,
        results: &SourceFindResults,
        index: usize,
        replacement: &str,
        preserve_selection: bool,
    ) -> Result<bool, SourceFindError> {
        self.check_source_replacement(results, replacement)?;
        let range = results.ranges.get(index).ok_or(SourceFindError::NoMatch)?;
        if self.source().get(range.clone()) == Some(replacement) {
            return Ok(false);
        }
        let selection = preserve_selection.then(|| {
            remap_selection(
                self.selection(),
                std::iter::once((range, replacement.len())),
            )
        });
        self.commit_source_replacement(range.clone(), replacement, selection)
    }

    /// Replace all complete matches from a single current snapshot as one
    /// undo entry and one document change event. Refuses partial or over-budget
    /// replacements without modifying the editor. Returns the number changed.
    pub fn replace_all_source_matches(
        &mut self,
        results: &SourceFindResults,
        replacement: &str,
    ) -> Result<usize, SourceFindError> {
        self.replace_all(results, replacement, false)
    }

    fn replace_all(
        &mut self,
        results: &SourceFindResults,
        replacement: &str,
        preserve_selection: bool,
    ) -> Result<usize, SourceFindError> {
        self.check_source_replacement(results, replacement)?;
        if results.truncated {
            return Err(SourceFindError::Truncated);
        }
        let source = self.source();
        let ranges = || {
            results
                .ranges
                .iter()
                .filter(|range| source[(*range).clone()] != *replacement)
        };
        let (Some(first), Some(last)) = (ranges().next(), ranges().next_back()) else {
            return Ok(0);
        };
        let range = first.start..last.end;
        let mut capacity = range.len();
        let mut count = 0;
        for hit in ranges() {
            capacity = capacity
                .checked_sub(hit.len())
                .and_then(|size| size.checked_add(replacement.len()))
                .ok_or(SourceFindError::ReplacementTooLarge)?;
            count += 1;
        }
        check_history_budget(range.len(), capacity)?;
        let mut text = String::with_capacity(capacity);
        let mut last = range.start;
        for hit in ranges() {
            text.push_str(&source[last..hit.start]);
            text.push_str(replacement);
            last = hit.end;
        }
        let selection = preserve_selection
            .then(|| remap_selection(self.selection(), ranges().map(|r| (r, replacement.len()))));
        self.commit_source_replacement(range, &text, selection)?;
        Ok(count)
    }

    fn check_source_replacement(
        &self,
        results: &SourceFindResults,
        replacement: &str,
    ) -> Result<(), SourceFindError> {
        if self.is_read_only() {
            return Err(EditError::ReadOnly.into());
        }
        if !results.is_current(self) {
            return Err(EditError::Stale.into());
        }
        if replacement.contains('\0') {
            return Err(SourceFindError::InvalidReplacement);
        }
        Ok(())
    }

    pub(super) fn commit_source_replacement(
        &mut self,
        range: Range<usize>,
        text: &str,
        preserved: Option<Selection>,
    ) -> Result<bool, SourceFindError> {
        check_history_budget(range.len(), text.len())?;
        // Inspect the virtual result instead of cloning unaffected bytes. A
        // replacement can form a CRLF across either splice boundary or a
        // literal BOM at the document start.
        let src = self.source().as_bytes();
        let new_end = range.start + text.len();
        let byte = |at: usize| {
            if at < range.start {
                src.get(at).copied()
            } else if at < new_end {
                text.as_bytes().get(at - range.start).copied()
            } else {
                src.get(range.end + (at - new_end)).copied()
            }
        };
        let start =
            usize::from([byte(0), byte(1), byte(2)] == [Some(0xef), Some(0xbb), Some(0xbf)]) * 3;
        let legalize = |at: usize| {
            let at = at.max(start);
            at + usize::from(at > 0 && (byte(at - 1), byte(at)) == (Some(b'\r'), Some(b'\n')))
        };
        let selection = preserved.unwrap_or(Selection::caret(new_end));
        let selection = Selection {
            anchor: legalize(selection.anchor),
            focus: legalize(selection.focus),
        };
        Ok(
            self.with_edit_cause(super::EditCause::FindReplace, |editor| {
                editor.replace(editor.revision(), range, text, selection)
            })?,
        )
    }
}

pub(super) fn remap_selection<'a>(
    selection: Selection,
    edits: impl Iterator<Item = (&'a Range<usize>, usize)> + Clone,
) -> Selection {
    let remap = |at| {
        let (mut old, mut new) = (0, 0);
        for (hit, insert_len) in edits.clone() {
            if at <= hit.start {
                return new + (at - old);
            }
            new += hit.start - old + insert_len;
            old = hit.end;
            if at <= hit.end {
                return new;
            }
        }
        new + (at - old)
    };
    Selection {
        anchor: remap(selection.anchor),
        focus: remap(selection.focus),
    }
}

/// Immutable source and identity for a cancellable worker search.
pub struct SourceFindSnapshot {
    id: Arc<()>,
    revision: u64,
    source: String,
    start: usize,
}

impl SourceFindSnapshot {
    pub fn find(
        &self,
        needle: &str,
        case: SourceFindCase,
        cancelled: impl FnMut() -> bool,
    ) -> Result<SourceFindResults, SourceFindError> {
        find_snapshot(
            &self.id,
            self.revision,
            &self.source,
            self.start,
            needle,
            case,
            cancelled,
        )
    }
}

fn find_snapshot(
    id: &Arc<()>,
    revision: u64,
    source: &str,
    start: usize,
    needle: &str,
    case: SourceFindCase,
    mut cancelled: impl FnMut() -> bool,
) -> Result<SourceFindResults, SourceFindError> {
    if needle.len() > MAX_SOURCE_FIND_QUERY_BYTES {
        return Err(SourceFindError::QueryTooLong);
    }
    if cancelled() {
        return Err(SourceFindError::Cancelled);
    }
    let mut results = SourceFindResults {
        document: Arc::clone(id),
        revision,
        ranges: Vec::new(),
        truncated: false,
    };
    if needle.is_empty() {
        return Ok(results);
    }

    // KMP keeps mixed-case or repetitive documents linear without cloning
    // all source bytes to case-fold them.
    let fold = |byte: u8| match case {
        SourceFindCase::Exact => byte,
        SourceFindCase::AsciiInsensitive => byte.to_ascii_lowercase(),
    };
    let pattern: Vec<_> = needle.bytes().map(fold).collect();
    let mut fallback = vec![0; pattern.len()];
    let mut matched = 0;
    for i in 1..pattern.len() {
        while matched > 0 && pattern[matched] != pattern[i] {
            matched = fallback[matched - 1];
        }
        matched += usize::from(pattern[matched] == pattern[i]);
        fallback[i] = matched;
    }

    matched = 0;
    let body = &source[start..];
    // Both endpoints advance monotonically. Walking grapheme boundaries
    // once per endpoint avoids re-scanning long combining or RI runs.
    let mut starts = boundaries(body).peekable();
    let mut ends = boundaries(body).peekable();
    for (offset, byte) in body.bytes().enumerate() {
        if offset & 0x3fff == 0 && cancelled() {
            return Err(SourceFindError::Cancelled);
        }
        let byte = fold(byte);
        while matched > 0 && pattern[matched] != byte {
            matched = fallback[matched - 1];
        }
        matched += usize::from(pattern[matched] == byte);
        if matched == pattern.len() {
            let end = offset + 1;
            let begin = end - matched;
            if has_boundary(&mut starts, begin) && has_boundary(&mut ends, end) {
                if results.ranges.len() == MAX_SOURCE_FIND_MATCHES {
                    results.truncated = true;
                    break;
                }
                results.ranges.push(start + begin..start + end);
                matched = 0;
            } else {
                matched = fallback[matched - 1];
            }
        }
    }
    if cancelled() {
        return Err(SourceFindError::Cancelled);
    }
    Ok(results)
}

fn boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
}

fn has_boundary(points: &mut std::iter::Peekable<impl Iterator<Item = usize>>, at: usize) -> bool {
    while points.peek().is_some_and(|&point| point < at) {
        points.next();
    }
    points.peek() == Some(&at)
}

fn check_history_budget(old: usize, new: usize) -> Result<(), SourceFindError> {
    check_budget(old, new).map_err(|_| SourceFindError::ReplacementTooLarge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::history::MAX_HISTORY_BYTES;

    fn find(editor: &Editor, text: &str, case: SourceFindCase) -> SourceFindResults {
        editor.find_source(text, case, || false).unwrap()
    }

    #[test]
    fn source_find_is_literal_after_bom_and_ascii_fold_is_opt_in() {
        let source = "\u{feff}# Café CAFé CAFE\r\n**猫😀**\r\n";
        let editor = Editor::new(source.into());
        let exact = find(&editor, "Café", SourceFindCase::Exact);
        assert_eq!(exact.ranges().len(), 1);
        let fold = find(&editor, "Café", SourceFindCase::AsciiInsensitive);
        assert_eq!(
            fold.ranges()
                .iter()
                .map(|r| &source[r.clone()])
                .collect::<Vec<_>>(),
            ["Café", "CAFé"]
        );
        assert!(
            find(&editor, "\u{feff}", SourceFindCase::Exact)
                .ranges()
                .is_empty()
        );
        assert!(
            find(&editor, "\n", SourceFindCase::Exact)
                .ranges()
                .is_empty()
        );
        assert_eq!(
            find(&editor, "**猫😀**\r\n", SourceFindCase::Exact)
                .ranges()
                .len(),
            1
        );
    }

    #[test]
    fn rejects_partial_combining_or_zwj_matches_without_losing_later_complete_hits() {
        let source = "e\u{301} e 👩🏽‍💻 👩 😀 aaa";
        let editor = Editor::new(source.into());
        for term in ["e", "👩", "😀"] {
            let results = find(&editor, term, SourceFindCase::Exact);
            assert_eq!(results.ranges().len(), 1, "{term}");
            assert_eq!(&source[results.ranges()[0].clone()], term);
        }
        assert_eq!(find(&editor, "aa", SourceFindCase::Exact).ranges().len(), 1);
    }

    #[test]
    fn replace_all_preserves_raw_spans_and_is_one_observed_undo_entry() {
        use std::sync::Mutex;
        let original = "\u{feff}猫\r\n<!-- keep -->\r\n**猫** 😀\n";
        let next = "\u{feff}犬\r\n<!-- keep -->\r\n**犬** 😀\n";
        let mut editor = Editor::new(original.into());
        editor
            .set_selection(Selection {
                anchor: 6,
                focus: 3,
            })
            .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let observer = Arc::clone(&seen);
        editor.set_event_observer(Some(Box::new(move |event, _| {
            observer.lock().unwrap().push(event.clone());
        })));
        let results = find(&editor, "猫", SourceFindCase::Exact);
        assert_eq!(editor.replace_all_source_matches(&results, "犬"), Ok(2));
        assert_eq!(editor.source(), next);
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(
            seen.lock().unwrap()[0].edit.as_ref().unwrap().before_range,
            results.ranges()[0].start..results.ranges()[1].end
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
        assert_eq!(
            editor.selection(),
            Selection {
                anchor: 6,
                focus: 3
            }
        );
        assert!(!editor.can_undo());
        assert!(editor.redo());
        assert_eq!(editor.source(), next);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn worker_snapshot_keeps_live_identity_and_replace_remaps_selection() {
        let original = "\u{feff}needle\r\n**needle**\r\n";
        let mut editor = Editor::new(original.into());
        let selected = Selection {
            anchor: original.len(),
            focus: 3,
        };
        editor.set_selection(selected).unwrap();
        let snap = editor.source_find_snapshot();
        let hits = snap
            .find("needle", SourceFindCase::Exact, || false)
            .unwrap();
        assert!(hits.is_current(&editor));
        let mut foreign = Editor::new(original.into());
        assert_eq!(
            foreign.replace_source_matches_preserving_selection(&hits, None, "\u{732b}"),
            Err(EditError::Stale.into())
        );
        assert_eq!(
            editor.replace_source_matches_preserving_selection(&hits, None, "\u{732b}"),
            Ok(2)
        );
        assert_eq!(editor.source(), "\u{feff}\u{732b}\r\n**\u{732b}**\r\n");
        assert_eq!(
            editor.selection(),
            Selection {
                anchor: editor.source().len(),
                focus: 3
            }
        );
        assert!(editor.undo());
        assert_eq!(editor.selection(), selected);
        assert_eq!(editor.source(), original);
        assert!(!hits.is_current(&editor));
        assert!(!editor.can_undo());
    }

    #[test]
    fn stale_foreign_locked_noops_and_literal_eol() {
        let original = "猫\rX\n猫";
        let mut editor = Editor::new(original.into());
        let results = find(&editor, "X", SourceFindCase::Exact);
        let mut foreign = Editor::new(original.into());
        assert_eq!(
            foreign.replace_source_match(&results, 0, "Y"),
            Err(EditError::Stale.into())
        );
        editor.set_read_only(true);
        assert_eq!(
            editor.replace_source_match(&results, 0, "Y"),
            Err(EditError::ReadOnly.into())
        );
        editor.set_read_only(false);
        assert_eq!(
            editor.replace_source_match(&results, 1, "Y"),
            Err(SourceFindError::NoMatch)
        );
        assert_eq!(
            editor.replace_source_match(&results, 0, "\0"),
            Err(SourceFindError::InvalidReplacement)
        );
        assert_eq!(editor.replace_source_match(&results, 0, "X"), Ok(false));
        assert!(!editor.is_dirty());
        assert_eq!(editor.replace_source_match(&results, 0, ""), Ok(true));
        assert_eq!(editor.source(), "猫\r\n猫");
        assert_eq!(editor.selection(), Selection::caret(5));
        assert_eq!(
            editor.replace_source_match(&results, 0, "Z"),
            Err(EditError::Stale.into())
        );
    }

    #[test]
    fn truncation_cancellation_and_budget_never_leave_a_partial_edit() {
        let mut editor = Editor::new("x".repeat(MAX_SOURCE_FIND_MATCHES + 1));
        let results = find(&editor, "x", SourceFindCase::Exact);
        assert!(results.truncated());
        assert_eq!(results.ranges().len(), MAX_SOURCE_FIND_MATCHES);
        assert_eq!(
            editor.replace_all_source_matches(&results, "y"),
            Err(SourceFindError::Truncated)
        );
        assert!(!editor.can_undo());
        assert_eq!(
            editor
                .find_source("", SourceFindCase::Exact, || true)
                .unwrap_err(),
            SourceFindError::Cancelled
        );
        let mut visits = 0;
        assert_eq!(
            editor
                .find_source("z", SourceFindCase::Exact, || {
                    visits += 1;
                    visits == 3
                })
                .unwrap_err(),
            SourceFindError::Cancelled
        );
        assert_eq!(
            editor
                .find_source(
                    &"q".repeat(MAX_SOURCE_FIND_QUERY_BYTES + 1),
                    SourceFindCase::Exact,
                    || false
                )
                .unwrap_err(),
            SourceFindError::QueryTooLong
        );
        assert_eq!(
            editor.replace_source_match(&results, 0, &"q".repeat(MAX_HISTORY_BYTES)),
            Err(SourceFindError::ReplacementTooLarge)
        );

        let large = format!("x{}x", "y".repeat(MAX_HISTORY_BYTES / 2));
        let mut editor = Editor::new(large.clone());
        let results = find(&editor, "x", SourceFindCase::Exact);
        assert_eq!(
            editor.replace_all_source_matches(&results, "z"),
            Err(SourceFindError::ReplacementTooLarge)
        );
        assert_eq!(editor.source(), large);
        assert!(!editor.can_undo());
    }
}
