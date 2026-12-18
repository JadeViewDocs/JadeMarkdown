//! Win32 menu presentation and UI Automation mapping for editor hosts.
use std::{io, num::NonZeroIsize, ptr};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{
        AppendMenuW, CheckMenuRadioItem, CreatePopupMenu, DestroyMenu, TrackPopupMenuEx, HMENU,
        MF_BYCOMMAND, MF_GRAYED, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    },
};

pub struct MenuItem<'a> {
    pub label: &'a str,
    pub enabled: bool,
}

struct NativeMenu(HMENU);

impl NativeMenu {
    fn new(items: &[MenuItem<'_>], radio: Option<usize>) -> io::Result<Self> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let menu = Self(handle);
        for (index, item) in items.iter().enumerate() {
            let flags = MF_STRING | if item.enabled { 0 } else { MF_GRAYED };
            let text = item.label.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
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
    let menu = NativeMenu::new(items, radio)?;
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
        toolbar::{Button, Group, ToolbarLayout},
        EditorLanguage, EditorView,
    };
    use accesskit::{Action, HasPopup, Node, NodeId, Rect, Role, TreeUpdate};

    const COMMANDS: NodeId = NodeId(u64::MAX - 64);
    const VIEWS: NodeId = NodeId(u64::MAX - 63);

    pub fn button_id(button: Button) -> NodeId {
        NodeId(COMMANDS.0 + 2 + button as u64)
    }

    /// Append the exact painted controls to the host editor's committed tree.
    pub fn attach_toolbar(
        update: &mut TreeUpdate,
        layout: &ToolbarLayout,
        language: EditorLanguage,
        mode: EditorView,
        scale: f32,
        expanded: Option<Button>,
    ) {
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
        let mut view_children = Vec::new();
        let px = |n: f32| f64::from(n * scale);
        for item in &layout.items {
            let id = button_id(item.button);
            let mut node = Node::new(if item.selected.is_some() {
                Role::Tab
            } else {
                Role::Button
            });
            if item.button == Button::View {
                node.set_label(format!("{}: {}", item.label, mode.label(language)));
            } else {
                node.set_label(item.label);
            }
            if let Some(selected) = item.selected {
                node.set_selected(selected);
            }
            if item.popup {
                node.set_has_popup(HasPopup::Menu);
                node.set_expanded(expanded == Some(item.button));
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
            if item.group == Group::Views && item.selected.is_some() {
                view_children.push(id);
            } else {
                children.push(id);
            }
            update.nodes.push((id, node));
        }
        if !view_children.is_empty() {
            let mut views = Node::new(Role::TabList);
            views.set_label(match language {
                EditorLanguage::English => "Views",
                EditorLanguage::SimplifiedChinese => "视图",
            });
            views.set_children(view_children);
            children.push(VIEWS);
            update.nodes.push((VIEWS, views));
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
        let menu = NativeMenu::new(&items, Some(1)).unwrap();
        assert_eq!(unsafe { GetMenuItemCount(menu.0) }, 3);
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
