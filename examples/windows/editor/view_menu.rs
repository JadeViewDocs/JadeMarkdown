//! Windows' menu owns item navigation and announcement; the canvas only supplies the anchor.
use super::{view, wide, App, Mode};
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

pub(super) struct ViewMenu(HMENU);

impl ViewMenu {
    pub(super) fn new(current: Mode) -> io::Result<Self> {
        let handle = unsafe { CreatePopupMenu() };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let menu = Self(handle);
        let mut selected = FIRST;
        for (i, view) in Mode::CHOICES.into_iter().enumerate() {
            let id = FIRST + i as u32;
            let caption = wide(&format!("{}\tCtrl+{}", view.label(), i + 1));
            if unsafe { AppendMenuW(handle, MF_STRING, id as usize, caption.as_ptr()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if view == current {
                selected = id;
            }
        }
        if unsafe { CheckMenuRadioItem(handle, FIRST, FIRST + 3, selected, MF_BYCOMMAND) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(menu)
    }

    fn popup(&self, hwnd: HWND, mut point: POINT) -> Option<Mode> {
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
        id.checked_sub(FIRST)
            .and_then(|index| Mode::CHOICES.get(index as usize).copied())
    }
}

impl Drop for ViewMenu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

impl App {
    pub(super) fn show_view_menu(&mut self) {
        if self.preedit.is_some() {
            self.notice = "请先完成输入法选词。".into();
            self.redraw();
            return;
        }
        let Some(v) = self.viewport() else {
            return;
        };
        let bounds = view::view_menu_bounds();
        let point = POINT {
            x: (bounds.left * v.scale).round() as i32,
            y: ((bounds.bottom + 3.) * v.scale).round() as i32,
        };
        // The view menu temporarily owns keyboard input; restore the caret on redraw.
        self.clear_caret();
        match ViewMenu::new(self.mode) {
            Ok(menu) => {
                if let Some(mode) = menu.popup(self.hwnd as HWND, point) {
                    self.switch(mode);
                }
                self.redraw();
            }
            Err(error) => {
                self.notice = error.to_string();
                self.redraw();
            }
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

    #[test]
    fn native_items_are_ordered_named_and_exclusively_checked() {
        for current in Mode::CHOICES {
            let menu = ViewMenu::new(current).unwrap();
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
