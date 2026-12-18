//! Optional Markdown authoring. Original UTF-8 remains the only saved document.
mod clipboard;
mod commands;
pub mod context_menu;
mod events;
mod find;
mod offsets;
mod presentation;
mod projection;
mod scroll;
mod scrollbar;
mod source;
#[cfg(feature = "editor-toolbar")]
pub mod toolbar;
mod views;

pub use clipboard::{ClipboardSurface, PreparedCut};
pub use commands::{FormatSurface, MarkdownCommand, VisualTyping};
pub use events::{EditorEdit, EditorEditKind, EditorEvent, EditorObserver, EditorState};
pub use find::{
    MAX_SOURCE_FIND_MATCHES, MAX_SOURCE_FIND_QUERY_BYTES, SourceFindCase, SourceFindError,
    SourceFindResults,
};
pub use offsets::{
    byte_to_utf16, normalized_diff, normalized_source, source_to_view, utf16_to_byte,
    view_to_source,
};
pub use presentation::EditorPresentation;
pub use projection::{Format, VisualDocument, VisualInput, VisualPosition};
pub use scroll::{ScrollAnchor, ScrollSpan, synchronized_edge};
pub use scrollbar::{EditorScrollbar, EditorScrollbarStyle};
pub use source::SourceDocument;
pub use views::{
    EditorLanguage, EditorView, EditorViewEvent, EditorViewFocus, EditorViewObserver,
    EditorViewState, EditorViewUpdates,
};

use std::{fmt, ops::Range, sync::Arc};

const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;
const MAX_HISTORY_ENTRIES: usize = 512;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Selection {
    pub anchor: usize,
    pub focus: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            focus: at,
        }
    }
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.focus)..self.anchor.max(self.focus)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditError {
    Stale,
    InvalidBoundary,
    ReadOnly,
    Unsupported,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stale => "The source has changed since this edit was prepared.",
            Self::InvalidBoundary => "The edit splits a UTF-8 character, CRLF, or byte-order mark.",
            Self::ReadOnly => "The editor is read-only.",
            Self::Unsupported => "Edit this Markdown construct in the Source / Preview view.",
        })
    }
}
impl std::error::Error for EditError {}

struct History {
    start: usize,
    before: String,
    after: String,
    previous: Selection,
    selection: Selection,
    before_version: u64,
    after_version: u64,
}

impl History {
    fn bytes(&self) -> usize {
        self.before.len().saturating_add(self.after.len())
    }
}

/// A document and its source-based history. Does not own files, widgets, or rendering.
pub struct Editor {
    id: Arc<()>,
    source: String,
    revision: u64,
    version: u64,
    saved_version: u64,
    selection: Selection,
    read_only: bool,
    edit_lock_generation: u64,
    visual_typing: VisualTyping,
    undo: Vec<History>,
    redo: Vec<History>,
    history_bytes: usize,
    observer: Option<EditorObserver>,
}

impl Editor {
    pub fn new(source: String) -> Self {
        let start = bom(&source);
        Self {
            id: Arc::new(()),
            source,
            revision: 0,
            version: 0,
            saved_version: 0,
            selection: Selection::caret(start),
            read_only: false,
            edit_lock_generation: 0,
            visual_typing: VisualTyping::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            history_bytes: 0,
            observer: None,
        }
    }

    pub fn from_utf8(bytes: Vec<u8>) -> Result<Self, std::string::FromUtf8Error> {
        String::from_utf8(bytes).map(Self::new)
    }

    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn editable_start(&self) -> usize {
        bom(&self.source)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn selection(&self) -> Selection {
        self.selection
    }
    pub fn is_dirty(&self) -> bool {
        self.version != self.saved_version
    }
    /// Read-only is per editor session, independent of its mounted view.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Preserve the document, revision, selection and history. Report the
    /// mode/lock change through the host's view observer, not a document edit.
    pub fn set_read_only(&mut self, read_only: bool) {
        if self.read_only != read_only {
            self.edit_lock_generation = self.edit_lock_generation.wrapping_add(1);
        }
        self.read_only = read_only;
        if read_only {
            self.clear_visual_typing();
        }
    }

    /// Pending formatting for the next insertion at the current visual caret.
    pub fn visual_typing(&self) -> VisualTyping {
        self.visual_typing
    }

    /// Call on a surface switch or to cancel a pending formatting choice.
    pub fn clear_visual_typing(&mut self) {
        self.visual_typing = VisualTyping::default();
    }

    /// History is retained when read-only, but cannot be executed until unlocked.
    pub fn can_undo(&self) -> bool {
        !self.read_only && !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.read_only && !self.redo.is_empty()
    }
    /// Current API-visible state; the host can read it before subscribing.
    pub fn state(&self) -> EditorState {
        EditorState {
            revision: self.revision(),
            selection: self.selection(),
            dirty: self.is_dirty(),
            can_undo: self.can_undo(),
            can_redo: self.can_redo(),
        }
    }

    /// Replace or remove this editor's observer without delivering an initial
    /// event. Observe a newly constructed editor separately.
    ///
    /// A headless host may bridge the callback to any of its own UI events:
    ///
    /// ```
    /// use jade_markdown::editor::{Editor, EditorEditKind, EditorEvent};
    /// use std::sync::mpsc;
    ///
    /// let (send, receive) = mpsc::channel::<EditorEvent>();
    /// let mut editor = Editor::new("# Draft\n".into());
    /// editor.set_event_observer(Some(Box::new(move |event, _source| {
    ///     let _ = send.send(event.clone());
    /// })));
    /// editor.insert_source("🍎").unwrap();
    /// let event = receive.recv().unwrap();
    /// let delta = event.edit.unwrap();
    /// assert_eq!(delta.kind, EditorEditKind::Replace);
    /// assert_eq!(&editor.source()[delta.after_range], "🍎");
    /// ```
    pub fn set_event_observer(&mut self, observer: Option<EditorObserver>) {
        self.observer = observer;
    }

    fn observed_state(&self) -> Option<EditorState> {
        self.observer.as_ref().map(|_| self.state())
    }

    fn notify(&mut self, before: Option<EditorState>, edit: Option<EditorEdit>) {
        if let Some(before) = before {
            let after = self.state();
            if before != after || edit.is_some() {
                if let Some(observer) = &mut self.observer {
                    observer(
                        &EditorEvent {
                            before,
                            after,
                            edit,
                        },
                        &self.source,
                    );
                }
            }
        }
    }

    /// Mark the current source as persisted. Call only after saving succeeds.
    /// Asynchronous writers should use [Self::mark_saved_at].
    pub fn mark_saved(&mut self) {
        let before = self.observed_state();
        self.saved_version = self.version;
        self.notify(before, None);
    }

    /// Mark a persisted snapshot as saved only if the source is still at that
    /// revision. A caret move does not invalidate a pending save.
    pub fn mark_saved_at(&mut self, expected: u64) -> Result<(), EditError> {
        if self.revision != expected {
            return Err(EditError::Stale);
        }
        self.mark_saved();
        Ok(())
    }

    pub fn set_selection(&mut self, selection: Selection) -> Result<(), EditError> {
        if !valid_selection(&self.source, selection) {
            return Err(EditError::InvalidBoundary);
        }
        let before = self.observed_state();
        if self.selection != selection {
            self.clear_visual_typing();
        }
        self.selection = selection;
        self.notify(before, None);
        Ok(())
    }

    /// Apply a replacement to exactly the expected revision; omitted text is never normalized.
    pub fn replace(
        &mut self,
        expected: u64,
        range: Range<usize>,
        text: &str,
        selection: Selection,
    ) -> Result<bool, EditError> {
        if self.read_only {
            return Err(EditError::ReadOnly);
        }
        if self.revision != expected {
            return Err(EditError::Stale);
        }
        if range.start > range.end
            || !valid_offset(&self.source, range.start)
            || !valid_offset(&self.source, range.end)
        {
            return Err(EditError::InvalidBoundary);
        }
        if self.source.get(range.clone()) == Some(text) {
            self.set_selection(selection)?;
            return Ok(false);
        }
        let observed = self.observed_state();
        let before = self.source[range.clone()].to_owned();
        self.source.replace_range(range.clone(), text);
        if !valid_selection(&self.source, selection) {
            self.source
                .replace_range(range.start..range.start + text.len(), &before);
            return Err(EditError::InvalidBoundary);
        }
        let after_version = self.revision.wrapping_add(1);
        self.history_bytes = self
            .history_bytes
            .saturating_sub(self.redo.iter().map(History::bytes).sum::<usize>());
        self.redo.clear();
        let entry = History {
            start: range.start,
            before,
            after: text.to_owned(),
            previous: self.selection,
            selection,
            before_version: self.version,
            after_version,
        };
        self.clear_visual_typing();
        self.revision = after_version;
        self.version = after_version;
        self.selection = selection;
        self.history_bytes = self.history_bytes.saturating_add(entry.bytes());
        self.undo.push(entry);
        while self.undo.len() > MAX_HISTORY_ENTRIES || self.history_bytes > MAX_HISTORY_BYTES {
            self.history_bytes -= self.undo.remove(0).bytes();
        }
        self.notify(
            observed,
            observed.map(|_| EditorEdit {
                kind: EditorEditKind::Replace,
                after_range: range.start..range.start + text.len(),
                before_range: range,
            }),
        );
        Ok(true)
    }

    pub fn undo(&mut self) -> bool {
        self.travel(false)
    }
    pub fn redo(&mut self) -> bool {
        self.travel(true)
    }

    fn travel(&mut self, redo: bool) -> bool {
        if self.read_only {
            return false;
        }
        let observed = self.observed_state();
        let entry = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        let Some(entry) = entry else { return false };
        let (before, after, selection, version) = if redo {
            (
                &entry.before,
                &entry.after,
                entry.selection,
                entry.after_version,
            )
        } else {
            (
                &entry.after,
                &entry.before,
                entry.previous,
                entry.before_version,
            )
        };
        self.source
            .replace_range(entry.start..entry.start + before.len(), after);
        self.clear_visual_typing();
        self.revision = self.revision.wrapping_add(1);
        self.version = version;
        self.selection = selection;
        let edit = observed.map(|_| EditorEdit {
            kind: if redo {
                EditorEditKind::Redo
            } else {
                EditorEditKind::Undo
            },
            before_range: entry.start..entry.start + before.len(),
            after_range: entry.start..entry.start + after.len(),
        });
        if redo {
            self.undo.push(entry);
        } else {
            self.redo.push(entry);
        }
        self.notify(observed, edit);
        true
    }

    /// Convert a normalized multiline control position and apply only the changed bytes.
    /// Existing CRLF/LF/CR and a BOM are never written back from the control wholesale.
    pub fn apply_source_view(
        &mut self,
        expected: u64,
        old: &str,
        new: &str,
        view_selection: Selection,
    ) -> Result<bool, EditError> {
        if self.read_only {
            return Err(EditError::ReadOnly);
        }
        if expected != self.revision || normalized_source(self.source()).as_ref() != old {
            return Err(EditError::Stale);
        }
        if view_selection.anchor > new.len()
            || view_selection.focus > new.len()
            || !new.is_char_boundary(view_selection.anchor)
            || !new.is_char_boundary(view_selection.focus)
        {
            return Err(EditError::InvalidBoundary);
        }
        let (range, replacement) = normalized_diff(old, new);
        let start = view_to_source(self.source(), range.start).ok_or(EditError::InvalidBoundary)?;
        let end = view_to_source(self.source(), range.end).ok_or(EditError::InvalidBoundary)?;
        let ending = preferred_eol(self.source(), start);
        let insert = if ending == "\n" {
            replacement.to_owned()
        } else {
            replacement.replace('\n', ending)
        };
        let position = |at: usize| -> Option<usize> {
            if at <= range.start {
                return view_to_source(self.source(), at);
            }
            let local = at - range.start;
            if local <= replacement.len() {
                return Some(
                    start
                        + local
                        + replacement
                            .get(..local)?
                            .bytes()
                            .filter(|b| *b == b'\n')
                            .count()
                            * (ending.len() - 1),
                );
            }
            let original = range.end + local - replacement.len();
            let raw = view_to_source(self.source(), original)?;
            Some(start + insert.len() + (raw - end))
        };
        let selection = Selection {
            anchor: position(view_selection.anchor).ok_or(EditError::InvalidBoundary)?,
            focus: position(view_selection.focus).ok_or(EditError::InvalidBoundary)?,
        };
        self.replace(expected, start..end, &insert, selection)
    }
}

fn bom(source: &str) -> usize {
    if source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    }
}

fn valid_offset(source: &str, offset: usize) -> bool {
    offset >= bom(source)
        && source.is_char_boundary(offset)
        && !(offset > 0
            && source.as_bytes().get(offset - 1) == Some(&b'\r')
            && source.as_bytes().get(offset) == Some(&b'\n'))
}
fn valid_selection(source: &str, selection: Selection) -> bool {
    valid_offset(source, selection.anchor) && valid_offset(source, selection.focus)
}

fn preferred_eol(source: &str, at: usize) -> &'static str {
    let b = source.as_bytes();
    let p = b[..at]
        .iter()
        .rposition(|c| matches!(c, b'\r' | b'\n'))
        .or_else(|| {
            b[at..]
                .iter()
                .position(|c| matches!(c, b'\r' | b'\n'))
                .map(|n| n + at)
        });
    match p {
        Some(i) if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') => "\r\n",
        Some(i) if b[i] == b'\n' && i > 0 && b[i - 1] == b'\r' => "\r\n",
        Some(i) if b[i] == b'\r' => "\r",
        _ => "\n",
    }
}

/// Find the next/previous user-perceived character boundary. CRLF is one boundary pair.
pub fn adjacent_grapheme(text: &str, from: usize, forward: bool) -> Option<usize> {
    if !text.is_char_boundary(from) {
        return None;
    }
    let mut cursor = unicode_segmentation::GraphemeCursor::new(from, text.len(), true);
    if forward {
        cursor.next_boundary(text, 0).ok().flatten()
    } else {
        cursor.prev_boundary(text, 0).ok().flatten()
    }
}

/// Clamp a UTF-8 character boundary to a whole grapheme before stepping or selecting.
pub fn snap_grapheme(text: &str, at: usize, forward: bool) -> Option<usize> {
    if !text.is_char_boundary(at) {
        return None;
    }
    let mut cursor = unicode_segmentation::GraphemeCursor::new(at, text.len(), true);
    if cursor.is_boundary(text, 0).ok()? {
        Some(at)
    } else {
        adjacent_grapheme(text, at, forward)
    }
}

#[cfg(test)]
mod tests;
