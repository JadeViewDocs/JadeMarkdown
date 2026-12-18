//! User-configurable descriptors shared by drawing, input and accessibility.

use super::{layout_toolbar, Button, FocusMove, Group, ToolbarAction, ToolbarState};
use crate::skia::{Contains, Point, Rect};
use std::{collections::HashSet, fmt};

pub const TOOLBAR_HEIGHT: f32 = 46.;

/// A host-owned command identity, separate from the library's built-in buttons.
/// Keep it stable when rebuilding a toolbar to preserve host focus and state.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CustomButtonId(pub u32);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ToolbarItemId {
    Builtin(Button),
    Custom(CustomButtonId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfiguredToolbarAction {
    Builtin(ToolbarAction),
    Custom(CustomButtonId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CustomButton {
    pub id: CustomButtonId,
    /// Accessible name and the visible text when no library icon is specified.
    pub label: String,
    pub tooltip: Option<String>,
    /// A library glyph only. This never inherits that button's action.
    pub icon: Option<Button>,
    pub enabled: bool,
    /// `None` is a momentary button; a boolean exposes a toggle's state.
    /// The host remains responsible for changing this state upon activation.
    pub checked: Option<bool>,
}

impl CustomButton {
    pub fn new(id: CustomButtonId, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            tooltip: None,
            icon: None,
            enabled: true,
            checked: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolbarEntry {
    Builtin(Button),
    Custom(CustomButton),
    /// Keep these entries together in the configured sequence. The toolbar
    /// may overflow individual entries if the viewport is too narrow.
    Group(Vec<ToolbarEntry>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolbarConfigError {
    DuplicateId(ToolbarItemId),
    ReservedOverflow,
    UnnamedButton(CustomButtonId),
}

impl fmt::Display for ToolbarConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateId(id) => write!(f, "duplicate toolbar ID: {id:?}"),
            Self::ReservedOverflow => f.write_str("Overflow is reserved for the toolbar layout"),
            Self::UnnamedButton(id) => write!(
                f,
                "custom toolbar button {:?} needs an accessible label",
                id
            ),
        }
    }
}

impl std::error::Error for ToolbarConfigError {}

/// `default()` selects the standard editor chrome. `new(vec![])` hides it
/// entirely; it does not restore defaults. Build a new list to update states.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ToolbarConfig {
    // None is the built-in preset, Some is the flattened host sequence.
    entries: Option<Vec<(Entry, Option<usize>)>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Entry {
    Builtin(Button),
    Custom(CustomButton),
}

impl ToolbarConfig {
    /// Validate all identities, including those in nested groups.
    /// The overflow control is always synthesized and cannot be configured.
    pub fn new(entries: Vec<ToolbarEntry>) -> Result<Self, ToolbarConfigError> {
        let mut known = HashSet::new();
        let mut flat = Vec::new();
        let mut stack = vec![(entries.into_iter(), None)];
        let mut next_group = 0;
        while let Some((entries, group)) = stack.last_mut() {
            let group = *group;
            let (entry, id) = match entries.next() {
                Some(ToolbarEntry::Builtin(Button::Overflow)) => {
                    return Err(ToolbarConfigError::ReservedOverflow)
                }
                Some(ToolbarEntry::Builtin(button)) => {
                    (Entry::Builtin(button), ToolbarItemId::Builtin(button))
                }
                Some(ToolbarEntry::Custom(button)) => {
                    if button.label.trim().is_empty() {
                        return Err(ToolbarConfigError::UnnamedButton(button.id));
                    }
                    let id = ToolbarItemId::Custom(button.id);
                    (Entry::Custom(button), id)
                }
                Some(ToolbarEntry::Group(children)) => {
                    let group = group.unwrap_or_else(|| {
                        next_group += 1;
                        next_group
                    });
                    stack.push((children.into_iter(), Some(group)));
                    continue;
                }
                None => {
                    stack.pop();
                    continue;
                }
            };
            if !known.insert(id) {
                return Err(ToolbarConfigError::DuplicateId(id));
            }
            flat.push((entry, group));
        }
        Ok(Self {
            entries: Some(flat),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.as_ref().is_some_and(Vec::is_empty)
    }

    /// Logical pixels reserved by the toolbar, including its bottom divider.
    pub fn height(&self) -> f32 {
        if self.is_empty() {
            0.
        } else {
            TOOLBAR_HEIGHT
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ToolbarInteraction {
    pub hovered: Option<ToolbarItemId>,
    pub pressed: Option<ToolbarItemId>,
    pub focused: Option<ToolbarItemId>,
}

impl From<ToolbarState> for ToolbarInteraction {
    fn from(state: ToolbarState) -> Self {
        Self {
            hovered: state.hovered.map(ToolbarItemId::Builtin),
            pressed: state.pressed.map(ToolbarItemId::Builtin),
            focused: state.focused.map(ToolbarItemId::Builtin),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ConfiguredToolbarItem<'a> {
    pub id: ToolbarItemId,
    pub group: Group,
    /// Ordered grouping of host-supplied controls, independent of their roles.
    pub group_index: Option<usize>,
    /// Overflow items do not occupy toolbar geometry.
    pub bounds: Rect,
    pub enabled: bool,
    /// Selection for view buttons or checked state for custom toggle buttons.
    pub selected: Option<bool>,
    pub label: &'a str,
    pub tooltip: Option<&'a str>,
    pub shortcut: &'static str,
    pub icon: Option<Button>,
    pub popup: bool,
    /// The typed operation. Check `enabled` or call the layout's `action()`
    /// before dispatching.
    pub action: ConfiguredToolbarAction,
}

#[derive(Debug)]
pub struct ConfiguredToolbarLayout<'a> {
    pub items: Vec<ConfiguredToolbarItem<'a>>,
    pub overflow: Vec<ConfiguredToolbarItem<'a>>,
    /// Only present when there is a visible native View-popup anchor. The
    /// default preset also anchors this popup at the segmented View control.
    pub view_anchor: Option<Rect>,
    height: f32,
}

impl<'a> ConfiguredToolbarLayout<'a> {
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Identify the visible descriptor under the pointer, even if disabled
    /// (a host may still show its tooltip).
    pub fn hit(&self, [x, y]: [f32; 2]) -> Option<ToolbarItemId> {
        self.items
            .iter()
            .find(|item| item.bounds.contains(Point::new(x, y)))
            .map(|item| item.id)
    }

    pub fn focus_target(
        &self,
        current: Option<ToolbarItemId>,
        movement: FocusMove,
    ) -> Option<ToolbarItemId> {
        let enabled = || self.items.iter().filter(|item| item.enabled);
        match movement {
            FocusMove::First => enabled().next(),
            FocusMove::Last => enabled().next_back(),
            FocusMove::Next => enabled()
                .skip_while(|item| Some(item.id) != current)
                .nth(1)
                .or_else(|| enabled().next()),
            FocusMove::Previous => enabled()
                .rev()
                .skip_while(|item| Some(item.id) != current)
                .nth(1)
                .or_else(|| enabled().next_back()),
        }
        .map(|item| item.id)
    }

    /// Resolve a descriptor in either the inline or overflow list.
    pub fn item(&self, id: ToolbarItemId) -> Option<&ConfiguredToolbarItem<'a>> {
        self.items
            .iter()
            .chain(&self.overflow)
            .find(|item| item.id == id)
    }

    /// Works identically for a visible button or a chosen overflow item.
    pub fn action(&self, id: ToolbarItemId) -> Option<ConfiguredToolbarAction> {
        self.item(id)
            .filter(|item| item.enabled)
            .map(|item| item.action)
    }
}

fn builtin(
    button: Button,
    state: ToolbarState,
    group_index: Option<usize>,
) -> ConfiguredToolbarItem<'static> {
    ConfiguredToolbarItem {
        id: ToolbarItemId::Builtin(button),
        group: match button.action() {
            ToolbarAction::OpenFile | ToolbarAction::SaveFile => Group::File,
            ToolbarAction::SetView(_) | ToolbarAction::ViewMenu => Group::Views,
            _ => Group::Editing,
        },
        group_index,
        bounds: Rect::default(),
        enabled: state.enabled(button),
        selected: state.selected(button),
        label: button.label(state.language),
        tooltip: None,
        shortcut: button.shortcut(),
        icon: Some(button),
        popup: matches!(button, Button::View | Button::Overflow | Button::Outline),
        action: ConfiguredToolbarAction::Builtin(button.action()),
    }
}

/// Generate one ordered description for rendering, hit testing, keyboard focus,
/// accessibility, and host popup menus. No host callbacks are called here.
pub fn layout_configured_toolbar(
    width: f32,
    state: ToolbarState,
    config: &ToolbarConfig,
) -> ConfiguredToolbarLayout<'_> {
    let Some(entries) = &config.entries else {
        let layout = layout_toolbar(width, state);
        return ConfiguredToolbarLayout {
            items: layout
                .items
                .iter()
                .map(|item| ConfiguredToolbarItem {
                    group: item.group,
                    bounds: item.bounds,
                    enabled: item.enabled,
                    ..builtin(item.button, state, None)
                })
                .collect(),
            overflow: layout
                .overflow
                .iter()
                .map(|&button| builtin(button, state, None))
                .collect(),
            view_anchor: (layout.view_anchor.width() > 0.).then_some(layout.view_anchor),
            height: TOOLBAR_HEIGHT,
        };
    };
    let mut layout = ConfiguredToolbarLayout {
        items: Vec::new(),
        overflow: Vec::new(),
        view_anchor: None,
        height: config.height(),
    };
    if entries.is_empty() {
        return layout;
    }

    const PAD: f32 = 12.;
    const CELL: f32 = 28.;
    const GROUP_GAP: f32 = 6.;
    let width = if width.is_finite() { width.max(0.) } else { 0. };
    let pad = PAD.min(width * 0.125);
    let available = (width - 2. * pad).max(0.);
    let mut descriptors = entries
        .iter()
        .map(|(entry, group_index)| match entry {
            Entry::Builtin(button) => builtin(*button, state, *group_index),
            Entry::Custom(button) => ConfiguredToolbarItem {
                id: ToolbarItemId::Custom(button.id),
                group: Group::Editing,
                group_index: *group_index,
                bounds: Rect::default(),
                enabled: button.enabled,
                selected: button.checked,
                label: &button.label,
                tooltip: button.tooltip.as_deref(),
                shortcut: "",
                icon: button.icon,
                popup: false,
                action: ConfiguredToolbarAction::Custom(button.id),
            },
        })
        .collect::<Vec<_>>();
    let item_width = |item: &ConfiguredToolbarItem<'_>| {
        if item.icon.is_some() {
            CELL
        } else {
            // Reserve a bounded text cell independently of the host's current font.
            // The shared painter clips the visual label; AX always gets the full name.
            (12. + 8. * item.label.chars().take(14).count() as f32).max(CELL)
        }
    };
    let group_gap = |i: usize| {
        if i > 0 && descriptors[i - 1].group_index != descriptors[i].group_index {
            GROUP_GAP
        } else {
            0.
        }
    };
    let mut used = 0.;
    let required: Vec<_> = descriptors
        .iter()
        .enumerate()
        .map(|(i, item)| {
            used += item_width(item) + group_gap(i);
            used
        })
        .collect();
    let needs_overflow = used > available;
    let overflow_width = if needs_overflow {
        CELL.min(available)
    } else {
        0.
    };
    let visible = required.partition_point(|edge| *edge <= available - overflow_width);
    layout.overflow = descriptors.split_off(visible);
    for (i, item) in descriptors.iter_mut().enumerate() {
        let w = item_width(item);
        item.bounds = Rect::from_xywh(pad + required[i] - w, 8., w, CELL);
        if item.id == ToolbarItemId::Builtin(Button::View) {
            layout.view_anchor = Some(item.bounds);
        }
    }
    layout.items = descriptors;
    if overflow_width > 0. {
        layout.items.push(ConfiguredToolbarItem {
            bounds: Rect::from_xywh(
                pad + visible.checked_sub(1).map_or(0., |i| required[i]),
                8.,
                overflow_width,
                CELL,
            ),
            enabled: layout.overflow.iter().any(|item| item.enabled),
            ..builtin(Button::Overflow, state, None)
        });
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{EditorLanguage, EditorView};

    fn state() -> ToolbarState {
        let mut state = ToolbarState::new(EditorView::Split, EditorLanguage::English);
        state.undo = true;
        state
    }

    #[test]
    fn explicit_order_and_custom_metadata_drive_pointer_and_keyboard_dispatch() {
        let custom = CustomButton {
            id: CustomButtonId(99),
            label: "Share note".into(),
            tooltip: Some("Copy a share link".into()),
            icon: Some(Button::Link),
            enabled: true,
            checked: Some(true),
        };
        let id = ToolbarItemId::Custom(custom.id);
        let config = ToolbarConfig::new(vec![
            ToolbarEntry::Builtin(Button::Save),
            ToolbarEntry::Group(vec![
                ToolbarEntry::Builtin(Button::Bold), // Disabled, not skipped by drawing/hit.
                ToolbarEntry::Custom(custom),
            ]),
            ToolbarEntry::Builtin(Button::Undo),
        ])
        .unwrap();
        let layout = layout_configured_toolbar(500., state(), &config);
        assert_eq!(
            layout.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            [
                ToolbarItemId::Builtin(Button::Save),
                ToolbarItemId::Builtin(Button::Bold),
                id,
                ToolbarItemId::Builtin(Button::Undo),
            ]
        );
        let item = layout.item(id).unwrap();
        assert_eq!(
            layout.hit([item.bounds.center_x(), item.bounds.center_y()]),
            Some(id)
        );
        assert_eq!(
            layout.focus_target(Some(ToolbarItemId::Builtin(Button::Save)), FocusMove::Next),
            Some(id)
        );
        assert_eq!(
            layout.focus_target(Some(id), FocusMove::Previous),
            Some(ToolbarItemId::Builtin(Button::Save))
        );
        assert_eq!(
            layout.action(id),
            Some(ConfiguredToolbarAction::Custom(CustomButtonId(99)))
        );
        assert_eq!(layout.action(ToolbarItemId::Builtin(Button::Bold)), None);
        assert_eq!(
            (item.label, item.tooltip, item.selected),
            ("Share note", Some("Copy a share link"), Some(true))
        );
        assert_eq!(item.group_index, layout.items[1].group_index);
        assert_ne!(item.group_index, layout.items[0].group_index);
        assert!(layout.view_anchor.is_none());
    }

    #[test]
    fn overflow_preserves_custom_commands_and_only_focuses_its_real_anchor() {
        let custom = CustomButton::new(CustomButtonId(7), "A custom action");
        let id = ToolbarItemId::Custom(custom.id);
        let config = ToolbarConfig::new(vec![
            ToolbarEntry::Builtin(Button::Undo),
            ToolbarEntry::Custom(custom),
        ])
        .unwrap();
        let layout = layout_configured_toolbar(85., state(), &config);
        assert_eq!(
            layout
                .overflow
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            [id]
        );
        assert_eq!(
            layout.action(id),
            Some(ConfiguredToolbarAction::Custom(CustomButtonId(7)))
        );
        assert_eq!(
            layout.focus_target(None, FocusMove::Last),
            Some(ToolbarItemId::Builtin(Button::Overflow))
        );
        assert!(layout.item(id).unwrap().bounds.is_empty());
    }

    #[test]
    fn independent_lock_stays_a_checked_builtin_in_custom_layout() {
        let mut state = state();
        state.read_only = true;
        let config = ToolbarConfig::new(vec![
            ToolbarEntry::Builtin(Button::ReadOnly),
            ToolbarEntry::Builtin(Button::Save),
        ])
        .unwrap();
        let layout = layout_configured_toolbar(500., state, &config);
        let lock = ToolbarItemId::Builtin(Button::ReadOnly);
        assert_eq!(layout.item(lock).unwrap().selected, Some(true));
        assert_eq!(
            layout.action(lock),
            Some(ConfiguredToolbarAction::Builtin(
                ToolbarAction::ToggleReadOnly
            ))
        );
        assert_eq!(layout.action(ToolbarItemId::Builtin(Button::Save)), None);
        assert!(layout.view_anchor.is_none());
    }

    #[test]
    fn empty_toolbar_has_no_layout_focus_action_or_fallback() {
        let config = ToolbarConfig::new(vec![ToolbarEntry::Group(vec![])]).unwrap();
        assert!(config.is_empty());
        assert_eq!(config.height(), 0.);
        let layout = layout_configured_toolbar(960., state(), &config);
        assert_eq!(layout.height(), 0.);
        assert!(layout.items.is_empty() && layout.overflow.is_empty());
        assert!(layout.view_anchor.is_none());
        assert_eq!(layout.hit([18., 22.]), None);
        assert_eq!(layout.focus_target(None, FocusMove::First), None);
        assert_eq!(layout.action(ToolbarItemId::Builtin(Button::View)), None);
        assert!(!ToolbarConfig::default().is_empty());
    }

    #[test]
    fn refuses_duplicate_reserved_and_unnamed_controls() {
        let duplicate = CustomButton::new(CustomButtonId(8), "Copy");
        assert_eq!(
            ToolbarConfig::new(vec![
                ToolbarEntry::Custom(duplicate.clone()),
                ToolbarEntry::Group(vec![ToolbarEntry::Custom(duplicate)])
            ]),
            Err(ToolbarConfigError::DuplicateId(ToolbarItemId::Custom(
                CustomButtonId(8)
            ))),
        );
        assert_eq!(
            ToolbarConfig::new(vec![ToolbarEntry::Builtin(Button::Overflow)]),
            Err(ToolbarConfigError::ReservedOverflow)
        );
        assert_eq!(
            ToolbarConfig::new(vec![ToolbarEntry::Custom(CustomButton::new(
                CustomButtonId(4),
                " "
            ))]),
            Err(ToolbarConfigError::UnnamedButton(CustomButtonId(4)))
        );
    }
}
