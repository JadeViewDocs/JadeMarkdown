//! Standard editing context menu for platform hosts. The host supplies live capabilities.

use super::{EditorLanguage, Selection};
use crate::{TextSelection, skia::Rect};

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
/// writable. In Split, the left pane is Source and the right pane is Visual.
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
            read_only: self.edit_flags.read_only || !self.editable || self.editor_locked,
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

/// An observer can leave the native default alone, or take over presentation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ContextMenuDecision {
    #[default]
    ShowDefault,
    Handled,
}

pub type ContextMenuHandler = Box<dyn FnMut(&ContextMenuRequested) -> ContextMenuDecision>;

/// Optional view-layer hook for a host. It does not open a menu or execute a
/// command. Returning Handled prevents the caller from also showing the default.
#[derive(Default)]
pub struct ContextMenuRequests {
    handler: Option<ContextMenuHandler>,
}

impl ContextMenuRequests {
    pub fn set_handler(&mut self, handler: Option<ContextMenuHandler>) {
        self.handler = handler;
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
}
