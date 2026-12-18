//! Windows' menu owns item navigation and announcement; the canvas only supplies the anchor.
use super::view::Button;
use super::{view, wide, App, Mode};
#[cfg(feature = "editor-toolbar")]
use jade_markdown::editor::MarkdownCommand;
use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{
        AppendMenuW, CheckMenuRadioItem, CreatePopupMenu, DestroyMenu, TrackPopupMenuEx, HMENU,
        MF_BYCOMMAND, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    },
};

const FIRST: u32 = 101;

#[cfg(feature = "editor-toolbar")]
const FORMAT_FIRST: u32 = 201;

#[cfg(feature = "editor-toolbar")]
pub(super) const FORMAT_COMMANDS: [(MarkdownCommand, &str); 8] = [
    (MarkdownCommand::Heading(1), "一级标题"),
    (MarkdownCommand::Heading(2), "二级标题"),
    (MarkdownCommand::Heading(3), "三级标题"),
    (MarkdownCommand::UnorderedList, "项目符号列表"),
    (MarkdownCommand::OrderedList, "编号列表"),
    (MarkdownCommand::Quote, "引用"),
    (MarkdownCommand::Link, "链接\tCtrl+K"),
    (MarkdownCommand::InlineCode, "行内代码"),
];

struct PopupMenu(HMENU);

impl PopupMenu {
    fn new() -> io::Result<Self> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    fn push(&self, id: u32, caption: &str, enabled: bool) -> io::Result<()> {
        let flags = MF_STRING
            | if enabled {
                0
            } else {
                windows_sys::Win32::UI::WindowsAndMessaging::MF_GRAYED
            };
        let text = wide(caption);
        if unsafe { AppendMenuW(self.0, flags, id as usize, text.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn for_views(current: Mode) -> io::Result<Self> {
        let menu = Self::new()?;
        let mut selected = FIRST;
        for (i, view) in Mode::CHOICES.into_iter().enumerate() {
            let id = FIRST + i as u32;
            menu.push(id, &format!("{}\tCtrl+{}", view.label(), i + 1), true)?;
            if view == current {
                selected = id;
            }
        }
        if unsafe { CheckMenuRadioItem(menu.0, FIRST, FIRST + 3, selected, MF_BYCOMMAND) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(menu)
    }

    #[cfg(feature = "editor-toolbar")]
    fn for_formats(available: impl Fn(MarkdownCommand) -> bool) -> io::Result<Self> {
        let menu = Self::new()?;
        for (i, (command, caption)) in FORMAT_COMMANDS.into_iter().enumerate() {
            menu.push(FORMAT_FIRST + i as u32, caption, available(command))?;
        }
        Ok(menu)
    }

    fn popup(&self, hwnd: HWND, mut point: POINT) -> Option<u32> {
        if unsafe { ClientToScreen(hwnd, &mut point) } == 0 {
            return None;
        }
        let id = unsafe {
            TrackPopupMenuEx(
                self.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                hwnd,
                ptr::null(),
            )
        } as u32;
        (id != 0).then_some(id)
    }
}

impl Drop for PopupMenu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

impl App {
    fn popup_command(
        &mut self,
        menu: io::Result<PopupMenu>,
        button: Button,
        bounds: jade_markdown::skia::Rect,
    ) -> Option<u32> {
        if self.preedit.is_some() {
            self.notice = "请先完成输入法选词。".into();
            self.redraw();
            return None;
        }
        let v = self.viewport()?;
        let point = POINT {
            x: (bounds.left * v.scale).round() as i32,
            y: ((bounds.bottom + 3.) * v.scale).round() as i32,
        };
        // The view menu temporarily owns keyboard input; restore the caret on redraw.
        self.clear_caret();
        self.open_menu = Some(button);
        self.present_accessibility(v);
        let result = match menu {
            Ok(menu) => menu.popup(self.hwnd as HWND, point),
            Err(error) => {
                self.notice = error.to_string();
                None
            }
        };
        self.open_menu = None;
        self.redraw();
        result
    }

    pub(super) fn show_view_menu(&mut self) {
        let selected = self
            .popup_command(
                PopupMenu::for_views(self.mode),
                Button::View,
                view::view_menu_bounds(),
            )
            .and_then(|id| id.checked_sub(FIRST))
            .and_then(|index| Mode::CHOICES.get(index as usize).copied());
        if let Some(mode) = selected {
            self.switch(mode);
        }
    }

    #[cfg(feature = "editor-toolbar")]
    pub(super) fn show_format_menu(&mut self) {
        let Some((_, bounds)) = view::buttons(self.blocked.is_some())
            .into_iter()
            .find(|(button, _)| *button == Button::Formats)
        else {
            return;
        };
        if !self.toolbar_state().enabled(Button::Formats) {
            return;
        }
        let menu = PopupMenu::for_formats(|cmd| self.format_available(cmd));
        let selected = self
            .popup_command(menu, Button::Formats, bounds)
            .and_then(|id| id.checked_sub(FORMAT_FIRST))
            .and_then(|index| FORMAT_COMMANDS.get(index as usize).map(|&(cmd, _)| cmd));
        if let Some(command) = selected {
            self.format(command);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuItemInfoW, GetMenuStringW, MENUITEMINFOW, MFS_CHECKED,
        MFT_RADIOCHECK, MIIM_FTYPE, MIIM_STATE,
    };

    #[cfg(feature = "editor-toolbar")]
    #[test]
    fn formatting_menu_preserves_commands_and_the_planner_availability() {
        use windows_sys::Win32::UI::WindowsAndMessaging::MFS_DISABLED;
        let menu = PopupMenu::for_formats(|cmd| cmd == MarkdownCommand::Quote).unwrap();
        assert_eq!(
            unsafe { GetMenuItemCount(menu.0) },
            FORMAT_COMMANDS.len() as i32
        );
        for (i, (cmd, expected)) in FORMAT_COMMANDS.into_iter().enumerate() {
            let id = FORMAT_FIRST + i as u32;
            let mut text = [0u16; 64];
            let count = unsafe {
                GetMenuStringW(
                    menu.0,
                    id,
                    text.as_mut_ptr(),
                    text.len() as i32,
                    MF_BYCOMMAND,
                )
            };
            assert_eq!(
                String::from_utf16(&text[..count as usize]).unwrap(),
                expected
            );
            let mut item = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_STATE,
                ..Default::default()
            };
            assert_ne!(unsafe { GetMenuItemInfoW(menu.0, id, 0, &mut item) }, 0);
            assert_eq!(
                item.fState & MFS_DISABLED == 0,
                cmd == MarkdownCommand::Quote
            );
        }
    }

    #[test]
    fn native_items_are_ordered_named_and_exclusively_checked() {
        for current in Mode::CHOICES {
            let menu = PopupMenu::for_views(current).unwrap();
            assert_eq!(unsafe { GetMenuItemCount(menu.0) }, 4);
            for (index, mode) in Mode::CHOICES.into_iter().enumerate() {
                let id = FIRST + index as u32;
                let mut text = [0u16; 64];
                let len = unsafe {
                    GetMenuStringW(
                        menu.0,
                        id,
                        text.as_mut_ptr(),
                        text.len() as i32,
                        MF_BYCOMMAND,
                    )
                };
                assert_eq!(
                    String::from_utf16(&text[..len as usize]).unwrap(),
                    format!("{}\tCtrl+{}", mode.label(), index + 1)
                );
                let mut item = MENUITEMINFOW {
                    cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_STATE | MIIM_FTYPE,
                    ..Default::default()
                };
                assert_ne!(unsafe { GetMenuItemInfoW(menu.0, id, 0, &mut item) }, 0);
                assert_eq!(item.fState & MFS_CHECKED != 0, mode == current);
                assert_eq!(item.fType & MFT_RADIOCHECK != 0, mode == current);
            }
        }
    }
}
