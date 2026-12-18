//! Optional Markdown authoring. Original UTF-8 remains the only saved document.
mod clipboard;
mod command_state;
mod commands;
pub mod context_menu;
mod events;
mod execute_command;
mod find;
mod history;
mod offsets;
mod presentation;
mod projection;
mod scroll;
mod scrollbar;
mod source;
mod task;
mod targets;
#[cfg(feature = "editor-toolbar")]
pub mod toolbar;
mod views;

pub use clipboard::{ClipboardSurface, PreparedCut};
pub use command_state::{CommandContext, CommandPane, CommandState, DocumentToken, EditFlags, EditorInteractionToken};
pub use commands::{FormatSurface, MarkdownCommand, VisualTyping};
pub use events::{EditCause, EditorChangeEvent, EditorChangeObserver, EditorEdit, EditorEditKind, EditorEvent, EditorObserver, EditorState};
pub use execute_command::{EditorCommand, EditorCommandError, EditorCommandOutcome};
pub use find::{
    MAX_SOURCE_FIND_MATCHES, MAX_SOURCE_FIND_QUERY_BYTES, SourceFindCase, SourceFindError,
    SourceFindResults, SourceFindSnapshot,
};
pub use offsets::{
    byte_to_utf16, normalized_diff, normalized_source, source_to_view, utf16_to_byte,
    view_to_source, word_edge,
};
pub use presentation::{EditorPreeditStyle, EditorPresentation};
pub use projection::{VisualHtmlKind, VisualHtmlObject, MAX_VISUAL_HTML_BYTES};
pub use projection::{VisualObject, VisualObjectEdit, VisualObjectKind};
pub use projection::{Format, VisualDocument, VisualInput, VisualPosition, VisualSourceTarget, VisualSourceTargetKind, VisualTableEdit};
pub use scroll::{ScrollAnchor, ScrollSpan, synchronized_edge};
pub use scrollbar::{EditorScrollbar, EditorScrollbarStyle};
pub use source::SourceDocument;
pub use targets::{CaretAffinity, EditorHeadingAnchor, EditorOutline, SourceOffset, VisualHit, VisualHitOutcome};
pub use views::{
    EditorLanguage, EditorView, EditorViewCommit, EditorViewCommitObserver, EditorViewEvent, EditorViewFocus, EditorViewObserver, EditorViewSnapshot,
    EditorViewState, EditorViewUpdates,
};

use history::{History, HistoryEntry};
use std::{fmt, ops::Range, sync::Arc, time::Duration};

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
    /// The original and replacement bytes exceed the per-edit undo budget.
    HistoryBudgetExceeded,
    Unsupported,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stale => "The source has changed since this edit was prepared.",
            Self::InvalidBoundary => "The edit splits a UTF-8 character, CRLF, or byte-order mark.",
            Self::ReadOnly => "The editor is read-only.",
            Self::HistoryBudgetExceeded => "This edit is too large to undo. No text was changed.",
            Self::Unsupported => "Edit this Markdown construct in the Source / Preview view.",
        })
    }
}
impl std::error::Error for EditError {}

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
    selection_epoch: u64,
    visual_typing: VisualTyping,
    history: History,
    observer: Option<EditorObserver>,
    change_observer: Option<EditorChangeObserver>,
    change_sequence: u64,
    edit_cause: Option<EditCause>,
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
            selection_epoch: 0,
            visual_typing: VisualTyping::default(),
            history: History::default(),
            observer: None,
            change_observer: None,
            change_sequence: 0,
            edit_cause: None,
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
            self.end_typing_group();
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

    /// End the current keyboard typing group without changing the document.
    /// Hosts should call this when the editor loses focus or changes surface.
    pub fn end_typing_group(&mut self) {
        self.history.end_typing();
    }

    /// History is retained when read-only, but cannot be executed until unlocked.
    pub fn can_undo(&self) -> bool {
        !self.read_only && self.history.has_entry(false)
    }
    pub fn can_redo(&self) -> bool {
        !self.read_only && self.history.has_entry(true)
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

    /// Subscribe independently of the compatibility event observer. A new
    /// subscription does not emit an event for the initial document state.
    pub fn set_change_observer(&mut self, observer: Option<EditorChangeObserver>) {
        self.change_observer = observer;
    }

    /// Explicitly label a synchronous edit operation that delegates to a
    /// lower-level planner. This never groups edits or creates an event by
    /// itself. A rejected/no-op command does not emit a source event.
    pub fn with_edit_cause<R>(&mut self, cause: EditCause, apply: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.edit_cause.replace(cause);
        // A client callback may panic; do not attach this obsolete cause to
        // a later unrelated edit if the client catches that panic.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply(self)));
        self.edit_cause = previous;
        result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }

    fn observed_state(&self) -> Option<EditorState> {
        (self.observer.is_some() || self.change_observer.is_some()).then(|| self.state())
    }

    fn notify(
        &mut self,
        before: Option<EditorState>,
        edit: Option<EditorEdit>,
        default_cause: EditCause,
    ) {
        if let Some(before) = before {
            let after = self.state();
            if before != after || edit.is_some() {
                let event = EditorEvent { before, after, edit };
                if let Some(observer) = &mut self.observer {
                    observer(&event, &self.source);
                }
                if self.change_observer.is_some() {
                    let cause = event.edit.as_ref().map(|edit| match edit.kind {
                        EditorEditKind::Undo => EditCause::Undo,
                        EditorEditKind::Redo => EditCause::Redo,
                        EditorEditKind::Replace => self.edit_cause.unwrap_or(default_cause),
                    });
                    self.change_sequence = self.change_sequence.wrapping_add(1);
                    let change = EditorChangeEvent {
                        document: self.document_token(),
                        sequence: self.change_sequence,
                        cause,
                        event,
                    };
                    self.change_observer.as_mut().unwrap()(&change, &self.source);
                }
            }
        }
    }
    /// Mark the current source as persisted. Call only after saving succeeds.
    /// Asynchronous writers should use [Self::mark_saved_at].
    pub fn mark_saved(&mut self) {
        let before = self.observed_state();
        self.saved_version = self.version;
        self.end_typing_group();
        self.notify(before, None, EditCause::Unspecified);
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
        self.end_typing_group();
        if self.selection != selection {
            self.clear_visual_typing();
        }
        if self.selection != selection {
            self.selection_epoch = self.selection_epoch.wrapping_add(1);
        }
        self.selection = selection;
        self.notify(before, None, EditCause::Unspecified);
        Ok(())
    }

    /// Apply a standalone replacement to exactly the expected revision.
    /// Omitted text is never normalized. An edit whose original and replacement
    /// together exceed 4 MiB is rejected before changing source, selection or history.
    pub fn replace(
        &mut self,
        expected: u64,
        range: Range<usize>,
        text: &str,
        selection: Selection,
    ) -> Result<bool, EditError> {
        self.replace_inner(expected, range, text, selection, None, EditCause::Unspecified)
    }

    pub(super) fn replace_typed(
        &mut self,
        expected: u64,
        range: Range<usize>,
        text: &str,
        selection: Selection,
        now: Duration,
    ) -> Result<bool, EditError> {
        let can_group = selection.anchor == selection.focus
            && selection.focus > range.start
            && selection.focus - range.start <= text.len()
            && !text.chars().any(char::is_control);
        self.replace_inner(expected, range, text, selection, can_group.then_some(now), EditCause::Typing)
    }

    fn replace_inner(
        &mut self,
        expected: u64,
        range: Range<usize>,
        text: &str,
        selection: Selection,
        typed_at: Option<Duration>,
        default_cause: EditCause,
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
        history::check_budget(range.len(), text.len())?;
        let observed = self.observed_state();
        let before = self.source[range.clone()].to_owned();
        self.source.replace_range(range.clone(), text);
        if !valid_selection(&self.source, selection) {
            self.source
                .replace_range(range.start..range.start + text.len(), &before);
            return Err(EditError::InvalidBoundary);
        }
        let after_version = self.revision.wrapping_add(1);
        let entry = HistoryEntry {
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
        if self.selection != selection {
            self.selection_epoch = self.selection_epoch.wrapping_add(1);
        }
        self.selection = selection;
        self.history.record(entry, typed_at);
        self.notify(
            observed,
            observed.map(|_| EditorEdit {
                kind: EditorEditKind::Replace,
                after_range: range.start..range.start + text.len(),
                before_range: range,
            }),
            default_cause,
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
        let Some(entry) = self.history.pop(redo) else { return false };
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
        if self.selection != selection {
            self.selection_epoch = self.selection_epoch.wrapping_add(1);
        }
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
        self.history.restore(entry, redo);
        self.notify(observed, edit, EditCause::Unspecified);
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
