//! Bounded source patches; typing groups affect undo only, not document events.
use super::{EditError, Selection};
use std::time::Duration;

pub(super) const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;
const MAX_HISTORY_ENTRIES: usize = 512;
const TYPING_INTERVAL: Duration = Duration::from_millis(500);

pub(super) fn check_budget(before: usize, after: usize) -> Result<(), EditError> {
    if before.saturating_add(after) > MAX_HISTORY_BYTES {
        return Err(EditError::HistoryBudgetExceeded);
    }
    Ok(())
}

pub(super) struct HistoryEntry {
    pub(super) start: usize,
    pub(super) before: String,
    pub(super) after: String,
    pub(super) previous: Selection,
    pub(super) selection: Selection,
    pub(super) before_version: u64,
    pub(super) after_version: u64,
}

impl HistoryEntry {
    fn bytes(&self) -> usize {
        self.before.len() + self.after.len()
    }

    fn merge_typing(&mut self, next: &Self) -> bool {
        if !next.before.is_empty()
            || next.previous != Selection::caret(next.start)
            || self.selection != next.previous
            || check_budget(self.bytes(), next.bytes()).is_err()
        {
            return false;
        }
        let Some(offset) = next.start.checked_sub(self.start) else {
            return false;
        };
        if !self.after.is_char_boundary(offset) {
            return false;
        }
        // A first typed character can leave its caret inside newly inserted
        // closing delimiters (e.g. **a|**); retain those in the same undo patch.
        self.after.insert_str(offset, &next.after);
        self.selection = next.selection;
        self.after_version = next.after_version;
        true
    }
}

#[derive(Default)]
pub(super) struct History {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    bytes: usize,
    typed_at: Option<Duration>,
}

impl History {
    pub(super) fn has_entry(&self, redo: bool) -> bool {
        let stack = if redo { &self.redo } else { &self.undo };
        !stack.is_empty()
    }

    pub(super) fn end_typing(&mut self) {
        self.typed_at = None;
    }

    pub(super) fn record(&mut self, entry: HistoryEntry, now: Option<Duration>) {
        debug_assert!(check_budget(entry.before.len(), entry.after.len()).is_ok());
        self.bytes -= self.redo.iter().map(HistoryEntry::bytes).sum::<usize>();
        self.redo.clear();
        self.bytes += entry.bytes();

        let extend = now
            .zip(self.typed_at)
            .and_then(|(now, previous)| now.checked_sub(previous))
            .is_some_and(|age| age <= TYPING_INTERVAL);
        self.typed_at = now;
        if !extend
            || !self
                .undo
                .last_mut()
                .is_some_and(|last| last.merge_typing(&entry))
        {
            self.undo.push(entry);
        }
        // The newest entry always fits on its own; only older entries can be evicted.
        while self.undo.len() > MAX_HISTORY_ENTRIES || self.bytes > MAX_HISTORY_BYTES {
            self.bytes -= self.undo.remove(0).bytes();
        }
    }

    pub(super) fn pop(&mut self, redo: bool) -> Option<HistoryEntry> {
        self.end_typing();
        if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        }
    }

    pub(super) fn restore(&mut self, entry: HistoryEntry, redid: bool) {
        if redid {
            self.undo.push(entry);
        } else {
            self.redo.push(entry);
        }
    }
}
