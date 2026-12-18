//! Optional editor toolbar. Commands, bounds, hit testing, shortcuts and
//! localized semantic state come from the same definition on every platform.
//! A window host handles file dialogs and popup presentation, not this model.

#[path = "toolbar_paint.rs"]
mod paint;
pub use paint::{ToolbarPalette, paint_configured_toolbar, paint_toolbar};

#[path = "toolbar_config.rs"]
mod config;
pub use config::*;

use super::{Editor, EditorLanguage, EditorView, FormatSurface, MarkdownCommand};
use crate::skia::{Point, Rect};

/// Compatible shorthand for hosts using the original four-command palette.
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
                !editor.is_read_only()
                    && editable_visual_selection
                    && !editor.selection().range().is_empty()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum Button {
    Open = 1,
    Save,
    Undo,
    Redo,
    Heading,
    Bold,
    Italic,
    Link,
    Quote,
    BulletList,
    OrderedList,
    InlineCode,
    SourceAt,
    Overflow,
    ViewSource,
    ReadOnly,
    ViewSplit,
    ViewVisual,
    View,
    HeadingTwo,
    HeadingThree,
    Outline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolbarAction {
    OpenFile,
    SaveFile,
    Undo,
    Redo,
    Format(MarkdownCommand),
    SetView(EditorView),
    LocateSource,
    ViewMenu,
    OverflowMenu,
    OpenOutline,
    ToggleReadOnly,
}

const FORMATS: [Button; 10] = [
    Button::Heading,
    Button::Bold,
    Button::Italic,
    Button::Link,
    Button::Quote,
    Button::BulletList,
    Button::OrderedList,
    Button::InlineCode,
    Button::HeadingTwo,
    Button::HeadingThree,
];
const DIRECT: [Button; 12] = [
    Button::Open,
    Button::Save,
    Button::Undo,
    Button::Redo,
    Button::Heading,
    Button::Bold,
    Button::Italic,
    Button::Link,
    Button::Quote,
    Button::BulletList,
    Button::OrderedList,
    Button::InlineCode,
];
const VIEWS: [Button; 3] = [Button::ViewVisual, Button::ViewSource, Button::ViewSplit];

impl Button {
    pub fn action(self) -> ToolbarAction {
        use ToolbarAction as A;
        match self {
            Self::Open => A::OpenFile,
            Self::Save => A::SaveFile,
            Self::Undo => A::Undo,
            Self::Redo => A::Redo,
            Self::Heading => A::Format(MarkdownCommand::Heading(1)),
            Self::HeadingTwo => A::Format(MarkdownCommand::Heading(2)),
            Self::HeadingThree => A::Format(MarkdownCommand::Heading(3)),
            Self::Bold => A::Format(MarkdownCommand::Bold),
            Self::Italic => A::Format(MarkdownCommand::Italic),
            Self::Link => A::Format(MarkdownCommand::Link),
            Self::Quote => A::Format(MarkdownCommand::Quote),
            Self::BulletList => A::Format(MarkdownCommand::UnorderedList),
            Self::OrderedList => A::Format(MarkdownCommand::OrderedList),
            Self::InlineCode => A::Format(MarkdownCommand::InlineCode),
            Self::SourceAt => A::LocateSource,
            Self::Overflow => A::OverflowMenu,
            Self::Outline => A::OpenOutline,
            Self::View => A::ViewMenu,
            Self::ViewSource => A::SetView(EditorView::Source),
            Self::ReadOnly => A::ToggleReadOnly,
            Self::ViewSplit => A::SetView(EditorView::Split),
            Self::ViewVisual => A::SetView(EditorView::Visual),
        }
    }

    pub fn label(self, language: EditorLanguage) -> &'static str {
        use EditorLanguage::*;
        if let ToolbarAction::SetView(view) = self.action() {
            return view.label(language);
        }
        match (self, language) {
            (Self::Open, English) => "Open",
            (Self::Open, SimplifiedChinese) => "打开",
            (Self::Save, English) => "Save",
            (Self::Save, SimplifiedChinese) => "保存",
            (Self::Undo, English) => "Undo",
            (Self::Undo, SimplifiedChinese) => "撤销",
            (Self::Redo, English) => "Redo",
            (Self::Redo, SimplifiedChinese) => "重做",
            (Self::Heading, English) => "Heading 1",
            (Self::Heading, SimplifiedChinese) => "一级标题",
            (Self::HeadingTwo, English) => "Heading 2",
            (Self::HeadingTwo, SimplifiedChinese) => "二级标题",
            (Self::HeadingThree, English) => "Heading 3",
            (Self::HeadingThree, SimplifiedChinese) => "三级标题",
            (Self::Bold, English) => "Bold",
            (Self::Bold, SimplifiedChinese) => "加粗",
            (Self::Italic, English) => "Italic",
            (Self::Italic, SimplifiedChinese) => "斜体",
            (Self::Link, English) => "Link",
            (Self::Link, SimplifiedChinese) => "链接",
            (Self::Quote, English) => "Quote",
            (Self::Quote, SimplifiedChinese) => "引用",
            (Self::BulletList, English) => "Bulleted list",
            (Self::BulletList, SimplifiedChinese) => "项目符号列表",
            (Self::OrderedList, English) => "Numbered list",
            (Self::OrderedList, SimplifiedChinese) => "编号列表",
            (Self::InlineCode, English) => "Inline code",
            (Self::InlineCode, SimplifiedChinese) => "行内代码",
            (Self::SourceAt, English) => "Edit source",
            (Self::SourceAt, SimplifiedChinese) => "编辑源码",
            (Self::Overflow, English) => "More commands",
            (Self::Overflow, SimplifiedChinese) => "更多命令",
            (Self::ReadOnly, English) => "Read only",
            (Self::ReadOnly, SimplifiedChinese) => "只读",
            (Self::Outline, English) => "Outline",
            (Self::Outline, SimplifiedChinese) => "文档大纲",
            (Self::View, English) => "View",
            (Self::View, SimplifiedChinese) => "视图",
            _ => unreachable!(),
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Open => "Ctrl+O",
            Self::Save => "Ctrl+S",
            Self::Undo => "Ctrl+Z",
            Self::Redo => "Ctrl+Y",
            Self::Bold => "Ctrl+B",
            Self::Italic => "Ctrl+I",
            Self::Link => "Ctrl+K",
            Self::Overflow => "Alt+M",
            Self::View => "Alt+V",
            Self::Outline => "Ctrl+Shift+O",
            Self::ReadOnly => "Ctrl+Shift+L",
            button => match button.action() {
                ToolbarAction::SetView(mode) => mode.shortcut(),
                _ => "",
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FormatAvailability(u32);

impl FormatAvailability {
    /// Use the same safe planner as command execution. Hosts can cache this
    /// query by document/selection revision instead of planning on every paint.
    pub fn for_selection(editor: &Editor, surface: FormatSurface<'_>) -> Self {
        let flags = FORMATS.into_iter().fold(0, |flags, tool| {
            let ToolbarAction::Format(command) = tool.action() else {
                return flags;
            };
            if editor.can_format(surface, command) {
                flags | (1 << tool as u8)
            } else {
                flags
            }
        });
        Self(flags)
    }

    pub fn contains(self, tool: Button) -> bool {
        self.0 & (1 << tool as u8) != 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToolbarState {
    pub mode: EditorView,
    pub language: EditorLanguage,
    pub blocked: bool,
    pub read_only: bool,
    pub undo: bool,
    pub redo: bool,
    pub formats: FormatAvailability,
    /// Pending typing marks/block choice in the visual view.
    pub visual_typing: super::VisualTyping,
    pub hovered: Option<Button>,
    pub pressed: Option<Button>,
    pub focused: Option<Button>,
}

impl ToolbarState {
    pub fn new(mode: EditorView, language: EditorLanguage) -> Self {
        Self {
            mode,
            language,
            blocked: false,
            read_only: false,
            undo: false,
            redo: false,
            formats: FormatAvailability::default(),
            visual_typing: super::VisualTyping::default(),
            hovered: None,
            pressed: None,
            focused: None,
        }
    }

    pub fn enabled(self, button: Button) -> bool {
        match button.action() {
            ToolbarAction::OpenFile | ToolbarAction::SetView(_) | ToolbarAction::ViewMenu => true,
            ToolbarAction::SaveFile => !self.read_only,
            ToolbarAction::LocateSource => self.blocked,
            ToolbarAction::Undo => !self.read_only && self.undo,
            ToolbarAction::Redo => !self.read_only && self.redo,
            ToolbarAction::Format(_) => !self.read_only && self.formats.contains(button),
            ToolbarAction::OverflowMenu
            | ToolbarAction::OpenOutline
            | ToolbarAction::ToggleReadOnly => true,
        }
    }

    pub fn selected(self, button: Button) -> Option<bool> {
        match button.action() {
            ToolbarAction::SetView(view) => Some(self.mode == view),
            ToolbarAction::ToggleReadOnly => Some(self.read_only),
            ToolbarAction::Format(command) if self.mode == EditorView::Visual => match command {
                MarkdownCommand::Bold
                | MarkdownCommand::Italic
                | MarkdownCommand::Heading(_)
                | MarkdownCommand::UnorderedList
                | MarkdownCommand::OrderedList
                | MarkdownCommand::Quote => Some(self.visual_typing.contains(command)),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Group {
    File,
    Editing,
    Views,
}

#[derive(Clone, Copy, Debug)]
pub struct ToolbarItem {
    pub button: Button,
    pub group: Group,
    pub bounds: Rect,
    pub enabled: bool,
    pub selected: Option<bool>,
    pub label: &'static str,
    pub shortcut: &'static str,
    pub popup: bool,
}

#[derive(Debug)]
pub struct ToolbarLayout {
    pub items: Vec<ToolbarItem>,
    pub overflow: Vec<Button>,
    /// Anchor for the Views shortcut even when the segmented control is visible.
    pub view_anchor: Rect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusMove {
    First,
    Previous,
    Next,
    Last,
}

impl ToolbarLayout {
    pub fn hit(&self, [x, y]: [f32; 2]) -> Option<Button> {
        use skia_safe::Contains;
        self.items
            .iter()
            .find(|item| item.bounds.contains(Point::new(x, y)))
            .map(|item| item.button)
    }

    pub fn focus_target(&self, current: Option<Button>, movement: FocusMove) -> Option<Button> {
        let enabled = || self.items.iter().filter(|item| item.enabled);
        match movement {
            FocusMove::First => enabled().next(),
            FocusMove::Last => enabled().next_back(),
            FocusMove::Next => enabled()
                .skip_while(|item| Some(item.button) != current)
                .nth(1)
                .or_else(|| enabled().next()),
            FocusMove::Previous => enabled()
                .rev()
                .skip_while(|item| Some(item.button) != current)
                .nth(1)
                .or_else(|| enabled().next_back()),
        }
        .map(|item| item.button)
    }

    pub fn item(&self, button: Button) -> Option<&ToolbarItem> {
        self.items.iter().find(|item| item.button == button)
    }
}

/// Responsive, icon-first layout; narrow hosts move non-fitting commands into
/// a real overflow menu rather than shrinking labels or inventing unavailable tools.
pub fn layout_toolbar(width: f32, state: ToolbarState) -> ToolbarLayout {
    const PAD: f32 = 12.;
    const CELL: f32 = 28.;
    let width = width.max(0.);
    let right = (width - PAD).max(PAD);
    let raw_width = right - PAD;
    let segmented = raw_width >= CELL * 12.;
    let mode_width = if segmented {
        CELL * 3.
    } else {
        CELL.min(raw_width)
    };
    let lock_width = if raw_width >= CELL * 3. { CELL } else { 0. };
    let outline_width = if raw_width >= CELL * 4. { CELL } else { 0. };
    let mode_left = right - mode_width - lock_width - outline_width;
    let mut layout = ToolbarLayout {
        items: Vec::with_capacity(18),
        overflow: Vec::new(),
        view_anchor: Rect::from_xywh(mode_left, 8., mode_width, 28.),
    };
    let mut buttons = DIRECT.to_vec();
    if state.blocked {
        buttons.insert(4, Button::SourceAt);
    }
    let spacing = if outline_width > 0. { 2. } else { 8. };
    let slots = ((mode_left - PAD - spacing).max(0.) / CELL).floor() as usize;
    // Heading levels 2/3 are available through overflow, not separate primary tools.
    let direct = buttons.len().min(slots.saturating_sub(1));
    layout.overflow.extend_from_slice(&buttons[direct..]);
    layout
        .overflow
        .extend([Button::HeadingTwo, Button::HeadingThree]);
    if lock_width == 0. {
        layout.overflow.push(Button::ReadOnly);
    }
    if outline_width == 0. {
        layout.overflow.push(Button::Outline);
    }
    let overflow_enabled = layout.overflow.iter().any(|&button| state.enabled(button));
    let mut item = |button: Button, group, bounds| {
        layout.items.push(ToolbarItem {
            button,
            group,
            bounds,
            enabled: if button == Button::Overflow {
                overflow_enabled
            } else {
                state.enabled(button)
            },
            selected: state.selected(button),
            label: button.label(state.language),
            shortcut: button.shortcut(),
            popup: matches!(button, Button::View | Button::Overflow | Button::Outline),
        });
    };
    for (index, &button) in buttons[..direct].iter().enumerate() {
        let group = if index < 2 {
            Group::File
        } else {
            Group::Editing
        };
        item(
            button,
            group,
            Rect::from_xywh(PAD + index as f32 * CELL, 8., CELL, 28.),
        );
    }
    if slots > 0 {
        item(
            Button::Overflow,
            Group::Editing,
            Rect::from_xywh(PAD + direct as f32 * CELL, 8., CELL, 28.),
        );
    }
    if segmented {
        for (index, button) in VIEWS.into_iter().enumerate() {
            item(
                button,
                Group::Views,
                Rect::from_xywh(mode_left + index as f32 * CELL, 8., CELL, 28.),
            );
        }
    } else if mode_width > 0. {
        item(Button::View, Group::Views, layout.view_anchor);
    }
    if lock_width > 0. {
        item(
            Button::ReadOnly,
            Group::Editing,
            Rect::from_xywh(right - outline_width - lock_width, 8., lock_width, 28.),
        );
    }
    if outline_width > 0. {
        item(
            Button::Outline,
            Group::Editing,
            Rect::from_xywh(right - outline_width, 8., outline_width, 28.),
        );
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Selection;

    #[test]
    fn read_only_is_a_checked_action_not_a_content_view() {
        let editor = Editor::new("text".into());
        let mut state = ToolbarState::new(EditorView::Visual, EditorLanguage::English);
        state.undo = true;
        state.redo = true;
        state.formats = FormatAvailability::for_selection(&editor, FormatSurface::Source);
        state.read_only = true;
        let layout = layout_toolbar(550., state);
        assert_eq!(
            EditorView::CHOICES,
            [EditorView::Visual, EditorView::Source, EditorView::Split]
        );
        assert_eq!(
            EditorView::CHOICES.map(EditorView::shortcut),
            ["Ctrl+1", "Ctrl+2", "Ctrl+3"]
        );
        let views: Vec<_> = layout
            .items
            .iter()
            .filter(|item| item.group == Group::Views)
            .collect();
        assert_eq!(
            views.iter().map(|item| item.button).collect::<Vec<_>>(),
            VIEWS
        );
        assert_eq!(
            views
                .iter()
                .filter(|item| item.selected == Some(true))
                .count(),
            1
        );
        let lock = layout.item(Button::ReadOnly).unwrap();
        assert!(lock.enabled && !lock.popup && lock.group != Group::Views);
        assert_eq!(lock.selected, Some(true));
        assert!(lock.bounds.left >= layout.view_anchor.right);
        assert_eq!(lock.button.action(), ToolbarAction::ToggleReadOnly);
        for button in [
            Button::Save,
            Button::Undo,
            Button::Redo,
            Button::Heading,
            Button::Bold,
        ] {
            assert!(!layout.item(button).unwrap().enabled);
        }
        state.read_only = false;
        assert_eq!(state.selected(Button::ReadOnly), Some(false));
        assert!(
            state.enabled(Button::Save)
                && state.enabled(Button::Undo)
                && state.enabled(Button::Redo)
        );
    }

    #[test]
    fn wide_primary_commands_and_narrow_overflow_are_real_and_nonoverlapping() {
        let mut editor = Editor::new("内容😀".into());
        editor
            .set_selection(Selection {
                anchor: 0,
                focus: editor.source().len(),
            })
            .unwrap();
        let mut state = ToolbarState::new(EditorView::Split, EditorLanguage::SimplifiedChinese);
        state.formats = FormatAvailability::for_selection(&editor, FormatSurface::Source);
        let full = layout_toolbar(530., state);
        for button in FORMATS[..8].iter().copied() {
            assert!(
                full.item(button).is_some_and(|item| item.enabled),
                "{button:?}"
            );
        }
        assert_eq!(
            full.items
                .iter()
                .filter(|item| item.selected == Some(true))
                .map(|item| item.button)
                .collect::<Vec<_>>(),
            vec![Button::ViewSplit]
        );
        for width in [530., 440., 336., 224., 120.] {
            let layout = layout_toolbar(width, state);
            for pair in layout.items.windows(2) {
                assert!(pair[0].bounds.right <= pair[1].bounds.left);
            }
            for item in &layout.items {
                assert_eq!(
                    layout.hit([item.bounds.center_x(), item.bounds.center_y()]),
                    Some(item.button)
                );
            }
            for button in DIRECT {
                assert!(layout.item(button).is_some() || layout.overflow.contains(&button));
            }
        }
    }
}
