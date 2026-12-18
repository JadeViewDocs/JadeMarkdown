//! Optional presentation model. Commands can also be invoked without a toolbar.
use super::Editor;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Undo,
    Redo,
    Bold,
    Italic,
}

pub const COMMANDS: [Command; 4] = [Command::Undo, Command::Redo, Command::Bold, Command::Italic];

impl Command {
    pub fn label(self) -> &'static str {
        match self {
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Bold => "Bold",
            Self::Italic => "Italic",
        }
    }

    pub fn enabled(self, editor: &Editor, editable_visual_selection: bool) -> bool {
        match self {
            Self::Undo => editor.can_undo(),
            Self::Redo => editor.can_redo(),
            Self::Bold | Self::Italic => {
                editable_visual_selection && !editor.selection().range().is_empty()
            }
        }
    }
}
