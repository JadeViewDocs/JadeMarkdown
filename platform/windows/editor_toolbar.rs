//! Win32 menu presentation and UI Automation mapping for editor hosts.
use std::{io, num::NonZeroIsize, ptr};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{
        AppendMenuW, CheckMenuRadioItem, CreatePopupMenu, DestroyMenu, HMENU, MF_BYCOMMAND,
        MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenuEx,
    },
};

pub struct MenuItem<'a> {
    pub label: &'a str,
    pub enabled: bool,
}

struct NativeMenu(HMENU);

impl NativeMenu {
    fn new(
        items: &[MenuItem<'_>],
        radio: Option<usize>,
        group_starts: &[usize],
    ) -> io::Result<Self> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let menu = Self(handle);
        for (index, item) in items.iter().enumerate() {
            if index > 0 && group_starts.contains(&index) {
                if unsafe { AppendMenuW(menu.0, MF_SEPARATOR, 0, ptr::null()) } == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            let flags = MF_STRING | if item.enabled { 0 } else { MF_GRAYED };
            let escaped = item.label.replace('&', "&&");
            let text = escaped.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
            if unsafe { AppendMenuW(menu.0, flags, index + 1, text.as_ptr()) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        if let Some(index) = radio.filter(|&index| index < items.len()) {
            if unsafe {
                CheckMenuRadioItem(
                    menu.0,
                    1,
                    items.len() as u32,
                    index as u32 + 1,
                    MF_BYCOMMAND,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(menu)
    }
}

impl Drop for NativeMenu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

/// Open a native popup at a physical *client* coordinate. Windows owns keyboard
/// navigation, screen-reader menu announcements and radio check marks.
///
/// # Safety
/// The HWND must be live and owned by the calling UI thread; do not hold locks
/// that may be needed by the nested Windows menu message loop.
pub unsafe fn popup_menu(
    hwnd: NonZeroIsize,
    at: [i32; 2],
    items: &[MenuItem<'_>],
    radio: Option<usize>,
) -> io::Result<Option<usize>> {
    unsafe { popup_grouped_menu(hwnd, at, items, radio, &[]) }
}

/// Like [popup_menu], but adds a native separator before each supplied item
/// index without changing action indices. Invalid and duplicate indices are ignored.
///
/// # Safety
/// Same UI-thread and live-window requirements as [popup_menu].
pub unsafe fn popup_grouped_menu(
    hwnd: NonZeroIsize,
    at: [i32; 2],
    items: &[MenuItem<'_>],
    radio: Option<usize>,
    group_starts: &[usize],
) -> io::Result<Option<usize>> {
    let menu = NativeMenu::new(items, radio, group_starts)?;
    let hwnd = hwnd.get() as HWND;
    let mut point = POINT { x: at[0], y: at[1] };
    if unsafe { ClientToScreen(hwnd, &mut point) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = unsafe {
        TrackPopupMenuEx(
            menu.0,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            hwnd,
            ptr::null(),
        )
    } as usize;
    Ok(index
        .checked_sub(1)
        .filter(|&index| items.get(index).is_some_and(|item| item.enabled)))
}

#[cfg(feature = "editor-toolbar")]
pub mod automation {
    use crate::editor::{
        EditorLanguage, EditorView,
        toolbar::{
            Button, ConfiguredToolbarAction, ConfiguredToolbarLayout, ToolbarAction, ToolbarItemId,
        },
    };
    use accesskit::{Action, HasPopup, Node, NodeId, Rect, Role, Toggled, TreeUpdate};

    const COMMANDS: NodeId = NodeId(u64::MAX - 64);
    const VIEWS: u64 = u64::MAX - 128;
    const CUSTOM: u64 = u64::MAX - (1u64 << 33);

    pub fn item_id(item: ToolbarItemId) -> NodeId {
        match item {
            ToolbarItemId::Builtin(button) => NodeId(COMMANDS.0 + 1 + button as u64),
            ToolbarItemId::Custom(id) => NodeId(CUSTOM + u64::from(id.0)),
        }
    }

    /// Append precisely the painted configured controls. Empty and inaccessible
    /// overflow items never create fake toolbar nodes.
    pub fn attach_toolbar(
        update: &mut TreeUpdate,
        layout: &ConfiguredToolbarLayout<'_>,
        language: EditorLanguage,
        mode: EditorView,
        scale: f32,
        expanded: Option<ToolbarItemId>,
    ) {
        if layout.height() == 0. || layout.items.is_empty() {
            return;
        }
        let Some(root_id) = update.tree.as_ref().map(|tree| tree.root) else {
            return;
        };
        let Some((_, root)) = update.nodes.iter_mut().find(|(id, _)| *id == root_id) else {
            return;
        };
        let mut root_children = root.children().to_vec();
        root_children.insert(0, COMMANDS);
        root.set_children(root_children);
        let mut bar = Node::new(Role::Toolbar);
        bar.set_label(match language {
            EditorLanguage::English => "Editor toolbar",
            EditorLanguage::SimplifiedChinese => "编辑器工具栏",
        });
        let mut children = Vec::new();
        let mut view_groups: Vec<(NodeId, Vec<NodeId>)> = Vec::new();
        let mut last_view = false;
        let px = |n: f32| f64::from(n * scale);
        for item in &layout.items {
            let id = item_id(item.id);
            let view_tab = matches!(
                item.action,
                ConfiguredToolbarAction::Builtin(ToolbarAction::SetView(_))
            );
            let mut node = Node::new(if view_tab { Role::Tab } else { Role::Button });
            if item.id == ToolbarItemId::Builtin(Button::View) {
                node.set_label(format!("{}: {}", item.label, mode.label(language)));
            } else {
                node.set_label(item.label);
            }
            if let Some(text) = item.tooltip {
                node.set_description(text);
            }
            if let Some(selected) = item.selected {
                if view_tab {
                    node.set_selected(selected);
                } else {
                    node.set_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    });
                }
            }
            if item.popup {
                node.set_has_popup(HasPopup::Menu);
                node.set_expanded(expanded == Some(item.id));
            }
            if item.enabled {
                node.add_action(Action::Focus);
                node.add_action(if item.popup {
                    Action::Expand
                } else {
                    Action::Click
                });
            } else {
                node.set_disabled();
            }
            if !item.shortcut.is_empty() {
                node.set_keyboard_shortcut(item.shortcut);
            }
            let r = item.bounds;
            node.set_bounds(Rect::new(px(r.left), px(r.top), px(r.right), px(r.bottom)));
            if view_tab {
                if !last_view {
                    let group_id = NodeId(VIEWS + view_groups.len() as u64);
                    view_groups.push((group_id, Vec::new()));
                    children.push(group_id);
                }
                view_groups.last_mut().unwrap().1.push(id);
            } else {
                children.push(id);
            }
            last_view = view_tab;
            update.nodes.push((id, node));
        }
        for (id, children) in view_groups {
            let mut views = Node::new(Role::TabList);
            views.set_label(match language {
                EditorLanguage::English => "Views",
                EditorLanguage::SimplifiedChinese => "视图",
            });
            views.set_children(children);
            update.nodes.push((id, views));
        }
        bar.set_children(children);
        update.nodes.push((COMMANDS, bar));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuState, MF_CHECKED, MF_DISABLED,
    };

    #[test]
    fn native_menu_exposes_real_radio_and_disabled_state() {
        let items = [
            MenuItem {
                label: "源码",
                enabled: true,
            },
            MenuItem {
                label: "只读",
                enabled: true,
            },
            MenuItem {
                label: "不可用命令",
                enabled: false,
            },
        ];
        let menu = NativeMenu::new(&items, Some(1), &[0, 2, 2, 9]).unwrap();
        assert_eq!(unsafe { GetMenuItemCount(menu.0) }, 4);
        assert_eq!(
            unsafe { GetMenuState(menu.0, 1, MF_BYCOMMAND) } & MF_CHECKED,
            0
        );
        assert_ne!(
            unsafe { GetMenuState(menu.0, 2, MF_BYCOMMAND) } & MF_CHECKED,
            0
        );
        assert_ne!(
            unsafe { GetMenuState(menu.0, 3, MF_BYCOMMAND) } & (MF_DISABLED | MF_GRAYED),
            0
        );
    }
}
