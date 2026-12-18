//! Standard editing context menu for platform hosts. The host supplies live capabilities.

use super::{DocumentToken, EditFlags, Editor, EditorInteractionToken, EditorLanguage, Selection};
use crate::{TextSelection, skia::Rect};
use std::ops::Range;

/// An editing intent, dispatched by the host through its existing editing commands.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EditorAction {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
    OpenLink,
    CopyLink,
    CopyCode,
}

impl EditorAction {
    pub fn label(self, language: EditorLanguage) -> &'static str {
        use EditorLanguage::{English, SimplifiedChinese};
        match (self, language) {
            (Self::Undo, English) => "Undo",
            (Self::Redo, English) => "Redo",
            (Self::Cut, English) => "Cut",
            (Self::Copy, English) => "Copy",
            (Self::Paste, English) => "Paste",
            (Self::Delete, English) => "Delete",
            (Self::SelectAll, English) => "Select all",
            (Self::OpenLink, English) => "Open link",
            (Self::CopyLink, English) => "Copy link address",
            (Self::CopyCode, English) => "Copy code",
            (Self::Undo, SimplifiedChinese) => "撤销",
            (Self::Redo, SimplifiedChinese) => "重做",
            (Self::Cut, SimplifiedChinese) => "剪切",
            (Self::Copy, SimplifiedChinese) => "复制",
            (Self::Paste, SimplifiedChinese) => "粘贴",
            (Self::Delete, SimplifiedChinese) => "删除",
            (Self::SelectAll, SimplifiedChinese) => "全选",
            (Self::OpenLink, SimplifiedChinese) => "打开链接",
            (Self::CopyLink, SimplifiedChinese) => "复制链接地址",
            (Self::CopyCode, SimplifiedChinese) => "复制代码",
        }
    }

    /// Default Windows-style shortcut hint. Hosts may display their own platform binding.
    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Undo => "Ctrl+Z",
            Self::Redo => "Ctrl+Y",
            Self::Cut => "Ctrl+X",
            Self::Copy => "Ctrl+C",
            Self::Paste => "Ctrl+V",
            Self::Delete => "Del",
            Self::SelectAll => "Ctrl+A",
            Self::OpenLink | Self::CopyLink | Self::CopyCode => "",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextMenuGroup {
    History,
    Clipboard,
    Selection,
    Target,
}

/// Capabilities for the pane that owns the popup, not necessarily the last active pane.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContextMenuState {
    pub read_only: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_cut: bool,
    pub can_copy: bool,
    pub can_paste: bool,
    pub can_delete: bool,
    pub can_select_all: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextMenuItem {
    pub action: EditorAction,
    pub group: ContextMenuGroup,
    pub enabled: bool,
}

/// Returns the visible actions in platform-neutral order. Hosts insert a separator only
/// between consecutive items whose groups differ. Dispatch should recheck live capabilities.
pub fn context_menu(state: ContextMenuState) -> impl Iterator<Item = ContextMenuItem> {
    use ContextMenuGroup::{Clipboard, History, Selection};
    use EditorAction::{Copy, Cut, Delete, Paste, Redo, SelectAll, Undo};

    [
        (Undo, History, state.can_undo, true),
        (Redo, History, state.can_redo, true),
        (Cut, Clipboard, state.can_cut, true),
        (Copy, Clipboard, state.can_copy, false),
        (Paste, Clipboard, state.can_paste, true),
        (Delete, Clipboard, state.can_delete, true),
        (SelectAll, Selection, state.can_select_all, false),
    ]
    .into_iter()
    .filter_map(move |(action, group, enabled, mutates)| {
        (!state.read_only || !mutates).then_some(ContextMenuItem {
            action,
            group,
            enabled,
        })
    })
}

/// What the hit or focused pane displays, independently of whether it is
/// writable. The legacy right Split pane is described as Visual; use the scoped event to distinguish Preview.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextContent {
    Source,
    Visual,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextMenuTrigger {
    Pointer,
    Keyboard,
}

/// A stable document target; geometry and native dispatch belong to the host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContextTarget {
    Text,
    Link {
        url: String,
        can_open: bool,
    },
    Code {
        block: usize,
    },
    /// A host can add its own image command. No default image command is offered.
    Image {
        block: usize,
    },
}

/// The focused selection, still in its original coordinate space. A host may
/// ask the matching editor copy API for text; this snapshot need not allocate it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextSelection {
    Source(Selection),
    Visual(TextSelection),
}

/// A host-supplied context event. Geometry is logical view coordinates, never
/// a native HWND or a renderer-owned popup. Invalidate on document, focus,
/// selection or lock changes before dispatching an action.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenuRequested {
    pub trigger: ContextMenuTrigger,
    pub content: ContextContent,
    pub editable: bool,
    pub editor_locked: bool,
    pub revision: u64,
    pub anchor: [f32; 2],
    pub selection_bounds: Option<Rect>,
    pub selection: Option<ContextSelection>,
    pub target: ContextTarget,
    pub edit_flags: ContextMenuState,
}

impl ContextMenuRequested {
    /// The same ordered action descriptors for native or host-provided menus.
    pub fn items(&self) -> impl Iterator<Item = ContextMenuItem> {
        use ContextMenuGroup::Target;
        use EditorAction::*;
        let contextual = match &self.target {
            ContextTarget::Link { can_open, .. } => [can_open.then_some(OpenLink), Some(CopyLink)],
            ContextTarget::Code { .. } => [Some(CopyCode), None],
            _ => [None, None],
        };
        let state = ContextMenuState {
            read_only: self.edit_flags.read_only || self.editor_locked,
            can_cut: self.editable && self.edit_flags.can_cut,
            can_paste: self.editable && self.edit_flags.can_paste,
            can_delete: self.editable && self.edit_flags.can_delete,
            ..self.edit_flags
        };
        contextual
            .into_iter()
            .flatten()
            .map(|action| ContextMenuItem {
                action,
                group: Target,
                enabled: true,
            })
            .chain(context_menu(state))
    }
}

/// The exact pane that requested the context menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextPane {
    Source,
    Visual,
    Preview,
}

/// Renderer-derived metadata of the exact object under the context hit.
/// Code/image ranges are raw UTF-8; links expose the shaped label rather than
/// guessing a raw interval from their display position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ContextObjectDetails {
    #[default]
    None,
    Link {
        label: String,
    },
    Code {
        language: Option<String>,
        source_range: Option<Range<usize>>,
    },
    Image {
        alt: String,
        source: String,
        source_range: Option<Range<usize>>,
    },
}

impl super::VisualDocument {
    /// Parsed image metadata without allocating or loading an image.
    pub fn image_metadata(&self, block: usize) -> Option<(&str, &str)> {
        let crate::core::blocks::ReaderBlock::Image(image) = self.reader().nodes.get(block)? else {
            return None;
        };
        Some((&image.spec.dest, &image.spec.alt))
    }
}
/// Identity- and selection-scoped event for custom menu hosts. The callback
/// receives a snapshot; dispatch must check the token and request ID again.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopedContextMenuRequested {
    pub document: DocumentToken,
    pub interaction: EditorInteractionToken,
    /// Monotonic within this host/window's context-menu stream.
    pub request_id: u64,
    pub pane: ContextPane,
    pub edit_flags: EditFlags,
    pub selection_text: Option<String>,
    pub object: ContextObjectDetails,
    pub request: ContextMenuRequested,
}

impl ScopedContextMenuRequested {
    /// Call with the latest request ID from this host/pane. Hosts still own
    /// preview selection and focus, so must invalidate the ID on those changes.
    pub fn is_current(&self, editor: &Editor, latest_request_id: u64) -> bool {
        self.request_id == latest_request_id && self.interaction.is_current(editor)
    }
}
/// An observer can leave the native default alone, or take over presentation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ContextMenuDecision {
    #[default]
    ShowDefault,
    Handled,
}

pub type ContextMenuHandler = Box<dyn FnMut(&ContextMenuRequested) -> ContextMenuDecision>;
pub type ScopedContextMenuHandler =
    Box<dyn FnMut(&ScopedContextMenuRequested) -> ContextMenuDecision>;

/// Optional view-layer hook for a host. It does not open a menu or execute a
/// command. Returning Handled prevents the caller from also showing the default.
#[derive(Default)]
pub struct ContextMenuRequests {
    handler: Option<ContextMenuHandler>,
    scoped_handler: Option<ScopedContextMenuHandler>,
}

impl ContextMenuRequests {
    pub fn set_handler(&mut self, handler: Option<ContextMenuHandler>) {
        self.handler = handler;
    }

    /// Set the richer hook without changing the compatibility callback. It
    /// runs first; Handled prevents the legacy handler and the default.
    pub fn set_scoped_handler(&mut self, handler: Option<ScopedContextMenuHandler>) {
        self.scoped_handler = handler;
    }

    pub fn has_scoped_handler(&self) -> bool {
        self.scoped_handler.is_some()
    }

    pub fn evaluate_scoped(&mut self, request: &ScopedContextMenuRequested) -> ContextMenuDecision {
        if self
            .scoped_handler
            .as_mut()
            .is_some_and(|handler| handler(request) == ContextMenuDecision::Handled)
        {
            return ContextMenuDecision::Handled;
        }
        self.evaluate(&request.request)
    }
    pub fn evaluate(&mut self, request: &ContextMenuRequested) -> ContextMenuDecision {
        self.handler
            .as_mut()
            .map_or(ContextMenuDecision::ShowDefault, |handler| handler(request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editable_keeps_standard_order_and_disabled_items() {
        use ContextMenuGroup::{Clipboard, History, Selection};
        use EditorAction::*;

        let items = context_menu(ContextMenuState {
            can_undo: true,
            can_cut: true,
            can_copy: true,
            can_select_all: true,
            ..Default::default()
        })
        .map(|item| (item.action, item.group, item.enabled))
        .collect::<Vec<_>>();
        assert_eq!(
            items,
            [
                (Undo, History, true),
                (Redo, History, false),
                (Cut, Clipboard, true),
                (Copy, Clipboard, true),
                (Paste, Clipboard, false),
                (Delete, Clipboard, false),
                (SelectAll, Selection, true),
            ],
        );
    }

    #[test]
    fn readonly_omits_all_mutating_actions_even_with_stale_capabilities() {
        let items = context_menu(ContextMenuState {
            read_only: true,
            can_undo: true,
            can_redo: true,
            can_cut: true,
            can_paste: true,
            can_delete: true,
            can_select_all: true,
            ..Default::default()
        })
        .collect::<Vec<_>>();
        assert_eq!(
            items,
            [
                ContextMenuItem {
                    action: EditorAction::Copy,
                    group: ContextMenuGroup::Clipboard,
                    enabled: false,
                },
                ContextMenuItem {
                    action: EditorAction::SelectAll,
                    group: ContextMenuGroup::Selection,
                    enabled: true,
                },
            ],
        );
        assert_eq!(EditorAction::Copy.label(EditorLanguage::English), "Copy");
        assert_eq!(
            EditorAction::Copy.label(EditorLanguage::SimplifiedChinese),
            "复制"
        );
        assert_eq!(EditorAction::Copy.shortcut(), "Ctrl+C");
    }
    #[test]
    fn protected_visual_hit_exposes_history_without_enabling_actions_through_it() {
        let mut editor = Editor::new("x".into());
        editor.insert_source("z").unwrap();
        let make = |editor: &Editor| {
            let interaction = editor.interaction_token();
            ScopedContextMenuRequested {
                document: interaction.document.clone(),
                interaction,
                request_id: 19,
                pane: ContextPane::Visual,
                edit_flags: EditFlags::default(),
                selection_text: None,
                object: ContextObjectDetails::None,
                request: ContextMenuRequested {
                    trigger: ContextMenuTrigger::Keyboard,
                    content: ContextContent::Visual,
                    editable: false,
                    editor_locked: editor.is_read_only(),
                    revision: editor.revision(),
                    anchor: [0., 0.],
                    selection_bounds: None,
                    selection: None,
                    target: ContextTarget::Text,
                    edit_flags: ContextMenuState {
                        can_undo: true,
                        can_cut: true,
                        can_delete: true,
                        can_paste: true,
                        ..Default::default()
                    },
                },
            }
        };
        let request = make(&editor);
        assert_eq!(request.request.trigger, ContextMenuTrigger::Keyboard);
        assert!(request.is_current(&editor, 19));
        assert!(!request.is_current(&editor, 20));
        let enabled = request
            .request
            .items()
            .filter(|i| i.enabled)
            .map(|i| i.action)
            .collect::<Vec<_>>();
        assert_eq!(enabled, [EditorAction::Undo]);
        editor.set_read_only(true);
        assert!(!request.is_current(&editor, 19));
        assert!(
            !make(&editor)
                .request
                .items()
                .any(|i| i.action == EditorAction::Undo)
        );
    }
}
