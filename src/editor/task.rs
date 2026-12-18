use super::{EditError, Editor, VisualDocument};
use crate::core::blocks::ReaderBlock;

impl VisualDocument {
    fn task_marker(&self, editor: &Editor, block: usize) -> Option<(usize, &'static str)> {
        let ReaderBlock::Basic(item) = self.reader().nodes.get(block)? else {
            return None;
        };
        let marker = item.marker.as_ref()?;
        let start = editor.editable_start() + marker.source_task_marker?;
        match (
            editor.source().as_bytes().get(start..start + 3)?,
            marker.checked?,
        ) {
            (b"[ ]", false) => Some((start + 1, "x")),
            (b"[x]" | b"[X]", true) => Some((start + 1, " ")),
            _ => None,
        }
    }

    /// Whether a rendered task is backed by an exact current Markdown marker.
    pub fn can_toggle_task(&self, editor: &Editor, block: usize) -> bool {
        !editor.is_read_only()
            && self.check(editor).is_ok()
            && self.task_marker(editor, block).is_some()
    }

    /// Toggle exactly one parsed task marker and keep the document selection.
    pub fn toggle_task(&self, editor: &mut Editor, block: usize) -> Result<bool, EditError> {
        if editor.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        self.check(editor)?;
        let (at, next) = self
            .task_marker(editor, block)
            .ok_or(EditError::Unsupported)?;
        editor.replace(self.revision(), at..at + 1, next, editor.selection())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParseOptions, editor::Selection};

    #[test]
    fn parsed_task_marker_changes_one_byte_and_preserves_selection_and_history() {
        let original = "\u{feff}| a | b |\r\n| - | - |\r\n| a | b |\r\n\r\n- [ ] outer [X] literal\r\n  - [X] nested\r\n\r\n> 1. [ ] quoted\r\n";
        let mut editor = Editor::new(original.into());
        let selection = Selection {
            anchor: original.find("literal").unwrap(),
            focus: original.find("nested").unwrap(),
        };
        editor.set_selection(selection).unwrap();
        let visual = VisualDocument::new(&editor, ParseOptions::default());
        let tasks: Vec<_> = (0..visual.reader().nodes.len())
            .filter(|&i| visual.can_toggle_task(&editor, i))
            .collect();
        assert_eq!(tasks.len(), 3);
        assert!(!visual.can_toggle_task(&editor, 0));
        editor.set_read_only(true);
        assert!(!visual.can_toggle_task(&editor, tasks[1]));
        assert_eq!(
            visual.toggle_task(&mut editor, tasks[1]),
            Err(EditError::ReadOnly)
        );
        editor.set_read_only(false);
        assert_eq!(visual.toggle_task(&mut editor, tasks[1]), Ok(true));
        assert_eq!(
            editor.source(),
            original.replace("[X] nested", "[ ] nested")
        );
        assert_eq!(editor.selection(), selection);
        assert_eq!(
            visual.toggle_task(&mut editor, tasks[0]),
            Err(EditError::Stale)
        );
        assert!(editor.undo());
        assert!(!editor.can_undo());
        assert_eq!(editor.source(), original);
        assert_eq!(editor.selection(), selection);
    }
}
