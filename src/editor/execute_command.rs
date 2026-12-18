//! Optional checked execution facade. Native side effects do not belong here.
use super::{
    ClipboardSurface, CommandContext, CommandPane, EditError, Editor, EditorInteractionToken,
    FormatSurface, MarkdownCommand, PreparedCut, Selection, VisualInput, VisualTyping,
};
use crate::TextSelection;
use std::{fmt, time::Duration};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorCommand<'a> {
    Undo,
    Redo,
    /// Return the copy payload without touching the operating system.
    Copy,
    /// Plan a cut. Write its payload first, then call [Editor::commit_cut].
    PrepareCut,
    Paste(&'a str),
    /// Ordinary adjacent keyboard input. Other input should use Insert.
    Type {
        text: &'a str,
        at: Duration,
    },
    /// A standalone insertion. Use [Editor::with_edit_cause] if the caller
    /// knows a precise origin (for example an actual IME commit).
    Insert(&'a str),
    Delete {
        forward: bool,
    },
    SelectAll,
    Format(MarkdownCommand),
    VisualInput(VisualInput),
}

pub enum EditorCommandOutcome {
    Unchanged,
    DocumentChanged,
    SelectionChanged(Selection),
    PendingFormatChanged(VisualTyping),
    CopyText(String),
    CutPrepared(PreparedCut),
    /// Return an independent read-only pane selection for the host to apply.
    PreviewSelection(TextSelection),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorCommandError {
    /// The editor, revision, selection, lock or pending format no longer matches.
    Stale,
    /// An active composition owns the editable selection.
    Composing,
    /// The host hit an opaque/protected part of the current visual document.
    Protected,
    /// The command is not provided by this pane.
    Unsupported,
    /// A rendered pane exists, but does not yet have its parser projection.
    NotReady,
    ReadOnly,
    InvalidBoundary,
    HistoryBudgetExceeded,
}

impl From<EditError> for EditorCommandError {
    fn from(value: EditError) -> Self {
        match value {
            EditError::Stale => Self::Stale,
            EditError::ReadOnly => Self::ReadOnly,
            EditError::Unsupported => Self::Unsupported,
            EditError::InvalidBoundary => Self::InvalidBoundary,
            EditError::HistoryBudgetExceeded => Self::HistoryBudgetExceeded,
        }
    }
}

impl fmt::Display for EditorCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Stale => EditError::Stale.fmt(f),
            Self::ReadOnly => EditError::ReadOnly.fmt(f),
            Self::Unsupported | Self::Protected => EditError::Unsupported.fmt(f),
            Self::InvalidBoundary => EditError::InvalidBoundary.fmt(f),
            Self::HistoryBudgetExceeded => EditError::HistoryBudgetExceeded.fmt(f),
            Self::Composing => f.write_str("Finish text composition before editing the document."),
            Self::NotReady => f.write_str("The document projection is not ready."),
        }
    }
}

impl std::error::Error for EditorCommandError {}

impl Editor {
    /// Execute against the current editor and the host's current pane state.
    /// Revalidate delayed focus and independent Preview selection in the host
    /// as well; they are not owned by the editor's interaction token.
    pub fn execute_command(
        &mut self,
        token: &EditorInteractionToken,
        context: CommandContext<'_>,
        command: EditorCommand<'_>,
    ) -> Result<EditorCommandOutcome, EditorCommandError> {
        use EditorCommand as C;
        use EditorCommandError as E;
        use EditorCommandOutcome as O;

        if !token.is_current(self) {
            return Err(E::Stale);
        }
        // For history, a fresh rich projection is not needed. Else a stale
        // supplied projection must never be treated as a valid Empty result.
        if !matches!(command, C::Undo | C::Redo) {
            match context.pane {
                CommandPane::Visual {
                    document: Some(doc),
                    ..
                }
                | CommandPane::Preview {
                    document: Some(doc),
                    ..
                } => doc.check(self)?,
                _ => {}
            }
        }
        if command == C::Copy {
            let copied = match context.pane {
                CommandPane::Source => self.copy_selection(ClipboardSurface::Source)?,
                CommandPane::Visual {
                    document: Some(doc),
                    displayed_selection,
                } => {
                    if let Some(range) = displayed_selection {
                        self.copy_rendered_selection(doc, range)?
                    } else {
                        self.copy_selection(ClipboardSurface::Visual(doc))?
                    }
                }
                CommandPane::Preview {
                    document: Some(doc),
                    selection,
                } => {
                    if let Some(range) = selection {
                        self.copy_rendered_selection(doc, range)?
                    } else {
                        None
                    }
                }
                _ => return Err(E::NotReady),
            };
            return match copied {
                Some(text) if !text.contains('\0') => Ok(O::CopyText(text)),
                Some(_) => Err(E::Unsupported),
                None => Ok(O::Unchanged),
            };
        }
        if command == C::SelectAll {
            return if let CommandPane::Preview { document, .. } = context.pane {
                let doc = document.ok_or(E::NotReady)?;
                Ok(doc
                    .all_rendered_selection(self)?
                    .map_or(O::Unchanged, O::PreviewSelection))
            } else if context.composing {
                Err(E::Composing)
            } else {
                let changed = self.select_all()?;
                Ok(if changed {
                    O::SelectionChanged(self.selection())
                } else {
                    O::Unchanged
                })
            };
        }
        if matches!(context.pane, CommandPane::Preview { .. }) || self.is_read_only() {
            return Err(E::ReadOnly);
        }
        if context.composing {
            return Err(E::Composing);
        }
        if matches!(command, C::Undo | C::Redo) {
            let changed = if command == C::Redo {
                self.redo()
            } else {
                self.undo()
            };
            return Ok(if changed {
                O::DocumentChanged
            } else {
                O::Unchanged
            });
        }
        if context.protected_hit {
            return Err(E::Protected);
        }
        let (clipboard, format) = match context.pane {
            CommandPane::Source => (ClipboardSurface::Source, FormatSurface::Source),
            CommandPane::Visual {
                document: Some(doc),
                ..
            } => (ClipboardSurface::Visual(doc), FormatSurface::Visual(doc)),
            _ => return Err(E::NotReady),
        };
        if command == C::PrepareCut {
            return Ok(self
                .prepare_cut(clipboard)?
                .map_or(O::Unchanged, O::CutPrepared));
        }
        let prior_selection = self.selection();
        let prior_pending = self.visual_typing();
        let changed = match (command, clipboard) {
            (C::Paste(text), _) => self.paste_text(clipboard, text),
            (C::Format(command), _) => self.format(format, command),
            (C::Type { text, at }, ClipboardSurface::Source) => self.type_source(text, at),
            (C::Type { text, at }, ClipboardSurface::Visual(doc)) => doc.type_text(self, text, at),
            (C::Insert(text), ClipboardSurface::Source) => self.insert_source(text),
            (C::Insert(text), ClipboardSurface::Visual(doc)) => doc.insert(self, text),
            (C::Delete { forward }, ClipboardSurface::Source) => self.delete_source(forward),
            (C::Delete { forward }, ClipboardSurface::Visual(doc)) => doc.delete(self, forward),
            (C::VisualInput(action), ClipboardSurface::Visual(doc)) => {
                doc.apply_visual_input(self, action)
            }
            _ => return Err(E::Unsupported),
        }?;
        Ok(if changed {
            O::DocumentChanged
        } else if self.selection() != prior_selection {
            O::SelectionChanged(self.selection())
        } else if self.visual_typing() != prior_pending {
            O::PendingFormatChanged(self.visual_typing())
        } else {
            O::Unchanged
        })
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
            clipboard_has_text: false,
        }
    }

    #[test]
    fn execution_reuses_clipboard_safety_and_rejects_a_stale_ticket() {
        let mut e = Editor::new("abc".into());
        let initial = e.interaction_token();
        assert!(matches!(
            e.execute_command(&initial, source(), EditorCommand::SelectAll),
            Ok(EditorCommandOutcome::SelectionChanged(_))
        ));
        assert!(matches!(
            e.execute_command(&initial, source(), EditorCommand::PrepareCut),
            Err(EditorCommandError::Stale)
        ));
        let changed = e.interaction_token();
        let Ok(EditorCommandOutcome::CutPrepared(cut)) =
            e.execute_command(&changed, source(), EditorCommand::PrepareCut)
        else {
            panic!()
        };
        assert_eq!(cut.text(), "abc");
        assert_eq!(e.source(), "abc");
        assert!(e.commit_cut(cut).unwrap());
        assert_eq!(e.source(), "");
    }

    #[test]
    fn composing_and_preview_never_mutate_through_the_facade() {
        let mut e = Editor::new("abc".into());
        let token = e.interaction_token();
        let preview = CommandContext {
            pane: CommandPane::Preview {
                document: None,
                selection: None,
            },
            ..source()
        };
        assert!(matches!(
            e.execute_command(&token, preview, EditorCommand::Paste("new")),
            Err(EditorCommandError::ReadOnly)
        ));
        let composing = CommandContext {
            composing: true,
            ..source()
        };
        assert!(matches!(
            e.execute_command(&token, composing, EditorCommand::SelectAll),
            Err(EditorCommandError::Composing)
        ));
        assert!(matches!(
            e.execute_command(&token, source(), EditorCommand::Undo),
            Ok(EditorCommandOutcome::Unchanged)
        ));
        assert_eq!(e.source(), "abc");
    }
}
