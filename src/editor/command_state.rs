//! Shared pane-aware editing policy. Platform widgets query this instead of
//! interpreting composition, preview, lock and protected spans independently.
use super::{
    ClipboardSurface, Editor, FormatSurface, MarkdownCommand, VisualDocument, VisualTyping,
};
use crate::TextSelection;
use std::sync::Arc;

/// A particular source snapshot, including identity across editor instances.
#[derive(Clone, Debug)]
pub struct DocumentToken {
    editor: Arc<()>,
    revision: u64,
}

impl PartialEq for DocumentToken {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision && Arc::ptr_eq(&self.editor, &other.editor)
    }
}
impl Eq for DocumentToken {}

impl DocumentToken {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// A later revision of this editor still belongs to the same document.
    pub fn same_document(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.editor, &other.editor)
    }

    pub fn is_current(&self, editor: &Editor) -> bool {
        self.revision == editor.revision() && Arc::ptr_eq(&self.editor, &editor.id)
    }
}

/// Invalidate a deferred edit after the user changes the selection, lock or
/// pending formatting; moving away and back is still an intervening action.
/// Hosts additionally invalidate their own pane/focus/preview state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditorInteractionToken {
    pub document: DocumentToken,
    selection_epoch: u64,
    lock_epoch: u64,
    pending_format: VisualTyping,
}

impl EditorInteractionToken {
    pub fn is_current(&self, editor: &Editor) -> bool {
        self.document.is_current(editor)
            && self.selection_epoch == editor.selection_epoch
            && self.lock_epoch == editor.edit_lock_generation
            && self.pending_format == editor.visual_typing()
    }
}
/// Logical context, not a native window or focus operation. A rendered
/// pane without a current projection is still a pane, but not ready to edit.
#[derive(Clone, Copy)]
pub enum CommandPane<'a> {
    Source,
    Visual {
        document: Option<&'a VisualDocument>,
        /// Independent visible selection over a protected span.
        displayed_selection: Option<TextSelection>,
    },
    Preview {
        document: Option<&'a VisualDocument>,
        selection: Option<TextSelection>,
    },
}

/// Transient UI input that the shared editor does not own.
#[derive(Clone, Copy)]
pub struct CommandContext<'a> {
    pub pane: CommandPane<'a>,
    /// A visual hit that cannot be edited; history remains usable.
    pub protected_hit: bool,
    /// Don't interrupt an active IME composition with document mutations.
    pub composing: bool,
    /// The native clipboard has a plain-text format available. The payload
    /// must still be validated by the paste API before applying it.
    pub clipboard_has_text: bool,
}

/// Flags for the pane in the context, not necessarily the last active pane.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EditFlags {
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_cut: bool,
    pub can_copy: bool,
    pub can_paste: bool,
    /// Delete the current selection. A bare Delete key may instead delete the
    /// next grapheme or apply the structural rules of the active surface.
    pub can_delete_selection: bool,
    pub can_select_all: bool,
    /// Rich text insertion is supported at this particular selection.
    pub can_edit_richly: bool,
}

/// One snapshot for toolbar, context menu, accessibility and keyboard hosts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandState {
    pub document: DocumentToken,
    pub locked: bool,
    pub edits: EditFlags,
    pub pending_format: VisualTyping,
}

impl<'a> CommandContext<'a> {
    fn editor_mutations(self, editor: &Editor) -> bool {
        !editor.is_read_only()
            && !self.composing
            && !matches!(self.pane, CommandPane::Preview { .. })
    }

    pub fn history_available(self, editor: &Editor, redo: bool) -> bool {
        self.editor_mutations(editor)
            && if redo {
                editor.can_redo()
            } else {
                editor.can_undo()
            }
    }

    pub fn format_available(self, editor: &Editor, command: MarkdownCommand) -> bool {
        self.format_surface(editor)
            .is_some_and(|surface| editor.can_format(surface, command))
    }

    /// Shared guard for a synchronous formatter dispatch. A protected caret
    /// can undo/redo, but cannot enter this path or start a mutation.
    pub fn format_surface(self, editor: &Editor) -> Option<FormatSurface<'a>> {
        if !self.editor_mutations(editor) || self.protected_hit {
            return None;
        }
        match self.pane {
            CommandPane::Source => Some(FormatSurface::Source),
            CommandPane::Visual {
                document: Some(document),
                ..
            } if document.check(editor).is_ok() => Some(FormatSurface::Visual(document)),
            _ => None,
        }
    }
}

impl Editor {
    pub fn document_token(&self) -> DocumentToken {
        DocumentToken {
            editor: Arc::clone(&self.id),
            revision: self.revision(),
        }
    }

    pub fn interaction_token(&self) -> EditorInteractionToken {
        EditorInteractionToken {
            document: self.document_token(),
            selection_epoch: self.selection_epoch,
            lock_epoch: self.edit_lock_generation,
            pending_format: self.visual_typing(),
        }
    }
    fn can_delete_range(&self, range: &std::ops::Range<usize>) -> bool {
        super::history::check_budget(range.len(), 0).is_ok()
            && super::clipboard::checked_cut_range(self.source(), range).is_ok()
    }
    pub fn command_state(&self, context: CommandContext<'_>) -> CommandState {
        let selection = self.selection().range();
        let selected = !selection.is_empty();
        let has_source = self.editable_start() < self.source().len();
        let mut edits = EditFlags {
            can_undo: context.history_available(self, false),
            can_redo: context.history_available(self, true),
            ..EditFlags::default()
        };
        let editable = context.editor_mutations(self) && !context.protected_hit;
        match context.pane {
            CommandPane::Source => {
                edits.can_copy = selected && !self.source()[selection.clone()].contains('\0');
                edits.can_select_all = has_source;
                if editable {
                    edits.can_delete_selection =
                        selected && Self::can_delete_range(self, &selection);
                    edits.can_cut = edits.can_delete_selection && edits.can_copy;
                    edits.can_paste = context.clipboard_has_text;
                }
            }
            CommandPane::Visual {
                document: Some(document),
                displayed_selection,
            } if document.check(self).is_ok() => {
                let rendered = displayed_selection
                    .or_else(|| document.rendered_selection(self).ok().flatten());
                edits.can_copy = rendered.is_some_and(|range| {
                    self.copy_rendered_selection(document, range)
                        .is_ok_and(|text| text.is_some_and(|s| !s.contains('\0')))
                });
                edits.can_select_all = has_source;
                if editable {
                    edits.can_delete_selection = selected
                        && document
                            .selected_delete_range(self, selection)
                            .is_ok_and(|range| Self::can_delete_range(self, &range));
                    edits.can_cut = edits.can_delete_selection && edits.can_copy;
                    edits.can_edit_richly = [
                        MarkdownCommand::Bold,
                        MarkdownCommand::Italic,
                        MarkdownCommand::Link,
                        MarkdownCommand::InlineCode,
                    ]
                    .into_iter()
                    .any(|command| context.format_available(self, command));
                    edits.can_paste = context.clipboard_has_text
                        && self.can_paste(ClipboardSurface::Visual(document));
                }
            }
            CommandPane::Visual { .. } => edits.can_select_all = has_source,
            CommandPane::Preview {
                document: Some(document),
                selection,
            } if document.check(self).is_ok() => {
                edits.can_select_all = document.reader().full_selection().is_some();
                edits.can_copy = selection
                    .filter(|range| !range.is_empty())
                    .is_some_and(|range| {
                        self.copy_rendered_selection(document, range)
                            .is_ok_and(|text| text.is_some_and(|s| !s.contains('\0')))
                    });
            }
            CommandPane::Preview { .. } => {}
        }
        let pending_format = if matches!(context.pane, CommandPane::Visual { .. }) {
            self.visual_typing()
        } else {
            VisualTyping::default()
        };
        CommandState {
            document: self.document_token(),
            locked: self.is_read_only(),
            edits,
            pending_format,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> CommandContext<'static> {
        CommandContext {
            pane: CommandPane::Source,
            protected_hit: false,
            composing: false,
            clipboard_has_text: true,
        }
    }

    #[test]
    fn document_identity_is_distinct_from_equal_revision_and_selection() {
        let mut editor = Editor::new("a".into());
        let other = Editor::new("a".into());
        let first = editor.document_token();
        let ticket = editor.interaction_token();
        assert_ne!(first, other.document_token());
        editor.select_all().unwrap();
        assert!(first.is_current(&editor));
        editor
            .set_selection(super::super::Selection::caret(0))
            .unwrap();
        assert!(!ticket.is_current(&editor));
        editor.insert_source("z").unwrap();
        assert!(!first.is_current(&editor));
        assert!(first.same_document(&editor.document_token()));
    }

    #[test]
    fn history_ignores_protected_visual_hits_but_respects_lock_and_composition() {
        let mut editor = Editor::new("a".into());
        editor.insert_source("z").unwrap();
        let mut context = CommandContext {
            pane: CommandPane::Visual {
                document: None,
                displayed_selection: None,
            },
            protected_hit: true,
            ..source()
        };
        let flags = editor.command_state(context).edits;
        assert!(flags.can_undo && !flags.can_cut && !flags.can_paste);
        context.composing = true;
        assert!(!editor.command_state(context).edits.can_undo);
        context.composing = false;
        editor.set_read_only(true);
        let state = editor.command_state(context);
        assert!(state.locked && !state.edits.can_undo);
    }

    #[test]
    fn delete_no_longer_depends_on_clipboard_encoding() {
        let mut editor = Editor::new("a\0".into());
        editor.select_all().unwrap();
        let flags = editor.command_state(source()).edits;
        assert!(flags.can_delete_selection);
        assert!(!flags.can_cut && !flags.can_copy);
    }

    #[test]
    fn preview_never_inherits_document_mutations_in_split() {
        let mut editor = Editor::new("a".into());
        editor.insert_source("z").unwrap();
        let context = CommandContext {
            pane: CommandPane::Preview {
                document: None,
                selection: None,
            },
            ..source()
        };
        assert_eq!(editor.command_state(context).edits, EditFlags::default());
        assert!(!context.format_available(&editor, MarkdownCommand::Bold));
        editor.select_all().unwrap();
        assert!(source().format_available(&editor, MarkdownCommand::Bold));
    }
}
