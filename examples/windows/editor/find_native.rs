//! A modeless Win32 find surface. Native controls own text input, IME and UIA.
use super::{
    Wake,
    find_panel::{FindAction, ReplaceTicket},
};
use std::{
    cell::{Cell, RefCell},
    io, ptr,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{DEFAULT_GUI_FONT, GetStockObject},
    UI::{
        Controls::{EM_SETLIMITTEXT, EM_SETSEL},
        HiDpi::AdjustWindowRectExForDpi,
        Input::KeyboardAndMouse::{
            EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_ESCAPE,
            VK_F3, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
        },
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};
use winit::event_loop::EventLoopProxy;

pub(super) const QUERY_UNITS: usize = 256;
const ID_EDIT: usize = 101;
const ID_PREVIOUS: usize = 102;
const ID_NEXT: usize = 103;
const ID_CLOSE: usize = 104;
const ID_REPLACEMENT: usize = 105;
const ID_REPLACE: usize = 106;
const ID_REPLACE_ALL: usize = 107;
const REPLACEMENT_UNITS: usize = 1024;
const REPLACEMENT: usize = 4;
const REPLACE_ONE: usize = 5;
const REPLACE_ALL: usize = 6;

struct Signals {
    proxy: EventLoopProxy<Wake>,
    controls: [HWND; 7],
    replacing: Cell<bool>,
    query_epoch: Cell<u64>,
    replacement_epoch: Cell<u64>,
    one_ticket: Cell<Option<ReplaceTicket>>,
    all_ticket: Cell<Option<ReplaceTicket>>,
}

impl Signals {
    fn bump_replacement(&self) {
        self.replacement_epoch
            .set(self.replacement_epoch.get().wrapping_add(1));
    }

    fn replace(&self, all: bool) -> Option<FindAction> {
        let mut ticket = if all {
            self.all_ticket.get()?
        } else {
            self.one_ticket.get()?
        };
        // Bind the native action to the replacement text visible when this
        // control was invoked, not whatever happens to be in it at dispatch.
        ticket.replacement_epoch = self.replacement_epoch.get();
        Some(FindAction::Replace(all, ticket))
    }
}

pub(super) struct FindWindow {
    hwnd: HWND,
    owner: HWND,
    label: HWND,
    count: HWND,
    replacement_label: HWND,
    replacement_status: HWND,
    rendered_replace_state: RefCell<Option<(bool, bool, bool, String)>>,
    signals: Box<Signals>,
}

impl FindWindow {
    pub(super) fn new(owner: HWND, proxy: EventLoopProxy<Wake>, scale: f32) -> io::Result<Self> {
        let hwnd = create(
            owner,
            0,
            "STATIC",
            "查找",
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            WS_EX_TOOLWINDOW | WS_EX_CONTROLPARENT,
        )?;
        let mut panel = Self {
            hwnd,
            owner,
            label: ptr::null_mut(),
            count: ptr::null_mut(),
            replacement_label: ptr::null_mut(),
            replacement_status: ptr::null_mut(),
            rendered_replace_state: RefCell::new(None),
            signals: Box::new(Signals {
                proxy,
                controls: [ptr::null_mut(); 7],
                replacing: Cell::new(false),
                query_epoch: Cell::new(0),
                replacement_epoch: Cell::new(0),
                one_ticket: Cell::new(None),
                all_ticket: Cell::new(None),
            }),
        };
        let child = WS_CHILD | WS_VISIBLE;
        panel.label = create(hwnd, 0, "STATIC", "查找：", child, 0)?;
        panel.signals.controls[0] = create(
            hwnd,
            ID_EDIT,
            "EDIT",
            "",
            child | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            WS_EX_CLIENTEDGE,
        )?;
        panel.signals.controls[1] =
            create(hwnd, ID_PREVIOUS, "BUTTON", "上一处", child | WS_TABSTOP, 0)?;
        panel.signals.controls[2] =
            create(hwnd, ID_NEXT, "BUTTON", "下一处", child | WS_TABSTOP, 0)?;
        panel.signals.controls[3] =
            create(hwnd, ID_CLOSE, "BUTTON", "关闭", child | WS_TABSTOP, 0)?;
        panel.count = create(hwnd, 0, "STATIC", "", child, 0)?;
        panel.replacement_label = create(hwnd, 0, "STATIC", "替换为：", WS_CHILD, 0)?;
        panel.signals.controls[REPLACEMENT] = create(
            hwnd,
            ID_REPLACEMENT,
            "EDIT",
            "",
            WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            WS_EX_CLIENTEDGE,
        )?;
        panel.signals.controls[REPLACE_ONE] = create(
            hwnd,
            ID_REPLACE,
            "BUTTON",
            "替换当前",
            WS_CHILD | WS_TABSTOP,
            0,
        )?;
        panel.signals.controls[REPLACE_ALL] = create(
            hwnd,
            ID_REPLACE_ALL,
            "BUTTON",
            "全部替换",
            WS_CHILD | WS_TABSTOP,
            0,
        )?;
        panel.replacement_status = create(hwnd, 0, "STATIC", "", WS_CHILD, 0)?;
        let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) } as WPARAM;
        let context = (&*panel.signals as *const Signals) as usize;
        unsafe {
            SendMessageW(panel.signals.controls[0], EM_SETLIMITTEXT, QUERY_UNITS, 0);
            SendMessageW(
                panel.signals.controls[REPLACEMENT],
                EM_SETLIMITTEXT,
                REPLACEMENT_UNITS,
                0,
            );
            for control in panel.signals.controls.into_iter().chain([
                panel.label,
                panel.count,
                panel.replacement_label,
                panel.replacement_status,
            ]) {
                SendMessageW(control, WM_SETFONT, font, 0);
            }
            if SetWindowSubclass(hwnd, Some(container), 1, context) == 0 {
                return Err(io::Error::last_os_error());
            }
            for control in panel.signals.controls {
                if SetWindowSubclass(control, Some(keyboard), 1, context) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        panel.place(scale);
        Ok(panel)
    }

    pub(super) fn place(&self, scale: f32) {
        let dip = |value: i32| (value as f32 * scale).round() as i32;
        let mut owner = RECT::default();
        let mut outer = RECT {
            left: 0,
            top: 0,
            right: dip(530),
            bottom: dip(if self.is_replacing() { 105 } else { 42 }),
        };
        unsafe {
            if GetWindowRect(self.owner, &mut owner) == 0 {
                return;
            }
            let dpi = dip(96) as u32;
            // Actual captions and edges follow the user's Windows DPI/settings.
            AdjustWindowRectExForDpi(
                &mut outer,
                WS_POPUP | WS_CAPTION | WS_SYSMENU,
                0,
                WS_EX_TOOLWINDOW,
                dpi,
            );
            let width = outer.right - outer.left;
            let height = outer.bottom - outer.top;
            SetWindowPos(
                self.hwnd,
                ptr::null_mut(),
                (owner.right - width - dip(14)).max(owner.left),
                owner.top + dip(77),
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            for (handle, [x, y, w, h]) in [
                (self.label, [8, 13, 69, 22]),
                (self.signals.controls[0], [79, 8, 185, 26]),
                (self.count, [272, 13, 81, 22]),
                (self.signals.controls[1], [356, 7, 57, 28]),
                (self.signals.controls[2], [415, 7, 57, 28]),
                (self.signals.controls[3], [474, 7, 49, 28]),
                (self.replacement_label, [8, 49, 69, 22]),
                (self.signals.controls[REPLACEMENT], [79, 44, 185, 26]),
                (self.signals.controls[REPLACE_ONE], [356, 43, 77, 28]),
                (self.signals.controls[REPLACE_ALL], [438, 43, 85, 28]),
                (self.replacement_status, [8, 78, 515, 22]),
            ] {
                MoveWindow(handle, dip(x), dip(y), dip(w), dip(h), 1);
            }
        }
    }

    pub(super) fn focus(&self) {
        unsafe {
            // The existing integration harness must not activate its hidden HWND.
            if IsWindowVisible(self.owner) != 0 {
                ShowWindow(self.hwnd, SW_SHOW);
                SetFocus(self.signals.controls[0]);
                SendMessageW(self.signals.controls[0], EM_SETSEL, 0, -1);
            }
        }
    }

    pub(super) fn set_text(&self, text: &str) {
        unsafe { SetWindowTextW(self.signals.controls[0], wide(text).as_ptr()) };
    }

    pub(super) fn set_replacing(&self, replace: bool, scale: f32) {
        if self.signals.replacing.replace(replace) != replace {
            self.signals.bump_replacement();
        }
        unsafe {
            SetWindowTextW(
                self.hwnd,
                wide(if replace { "查找和替换" } else { "查找" }).as_ptr(),
            );
            let visibility = if replace { SW_SHOWNA } else { SW_HIDE };
            for handle in self.signals.controls[REPLACEMENT..]
                .iter()
                .copied()
                .chain([self.replacement_label, self.replacement_status])
            {
                ShowWindow(handle, visibility);
            }
        }
        self.place(scale);
    }

    pub(super) fn is_replacing(&self) -> bool {
        self.signals.replacing.get()
    }

    pub(super) fn query_epoch(&self) -> u64 {
        self.signals.query_epoch.get()
    }

    pub(super) fn replacement_epoch(&self) -> u64 {
        self.signals.replacement_epoch.get()
    }

    pub(super) fn replacement(&self) -> String {
        let mut text = [0u16; REPLACEMENT_UNITS + 1];
        let len = unsafe {
            GetWindowTextW(
                self.signals.controls[REPLACEMENT],
                text.as_mut_ptr(),
                text.len() as i32,
            )
        };
        String::from_utf16_lossy(&text[..len.max(0) as usize])
    }

    pub(super) fn show_replace(
        &self,
        input: bool,
        one: Option<ReplaceTicket>,
        all: Option<ReplaceTicket>,
        status: &str,
    ) {
        self.signals.one_ticket.set(one);
        self.signals.all_ticket.set(all);
        let flags = (input, one.is_some(), all.is_some());
        if self
            .rendered_replace_state
            .borrow()
            .as_ref()
            .is_some_and(|(i, o, a, s)| (*i, *o, *a) == flags && s == status)
        {
            return;
        }
        self.rendered_replace_state
            .replace(Some((flags.0, flags.1, flags.2, status.into())));
        unsafe {
            EnableWindow(self.signals.controls[REPLACEMENT], i32::from(input));
            EnableWindow(self.signals.controls[REPLACE_ONE], i32::from(one.is_some()));
            EnableWindow(self.signals.controls[REPLACE_ALL], i32::from(all.is_some()));
            SetWindowTextW(self.replacement_status, wide(status).as_ptr());
        }
    }

    #[cfg(test)]
    pub(super) fn replacement_handles(&self) -> [HWND; 3] {
        self.signals.controls[REPLACEMENT..].try_into().unwrap()
    }

    pub(super) fn text(&self) -> String {
        let mut text = [0u16; QUERY_UNITS + 1];
        let len = unsafe {
            GetWindowTextW(
                self.signals.controls[0],
                text.as_mut_ptr(),
                text.len() as i32,
            )
        };
        String::from_utf16_lossy(&text[..len.max(0) as usize])
    }

    pub(super) fn show_count(&self, label: &str, count: &str, enabled: bool) {
        unsafe {
            SetWindowTextW(self.label, wide(label).as_ptr());
            SetWindowTextW(self.count, wide(count).as_ptr());
            EnableWindow(self.signals.controls[1], i32::from(enabled));
            EnableWindow(self.signals.controls[2], i32::from(enabled));
        }
    }

    pub(super) fn close(self) {
        let focus = unsafe { GetFocus() };
        let restore = self.signals.controls.contains(&focus);
        let owner = self.owner;
        drop(self);
        if restore {
            unsafe { SetFocus(owner) };
        }
    }

    #[cfg(test)]
    pub(super) fn handles(&self) -> [HWND; 4] {
        self.signals.controls[..REPLACEMENT].try_into().unwrap()
    }
}

impl Drop for FindWindow {
    fn drop(&mut self) {
        // All subclasses see live Signals through destruction of their HWNDs.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn create(
    parent: HWND,
    id: usize,
    class: &str,
    title: &str,
    style: u32,
    extended: u32,
) -> io::Result<HWND> {
    let hwnd = unsafe {
        CreateWindowExW(
            extended,
            wide(class).as_ptr(),
            wide(title).as_ptr(),
            style,
            0,
            0,
            1,
            1,
            parent,
            id as _,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(hwnd)
    }
}

unsafe extern "system" fn container(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let signals = unsafe { &*(data as *const Signals) };
    let action = match msg {
        WM_CLOSE => Some(FindAction::Close),
        WM_COMMAND => match (w & 0xffff, (w >> 16) as u32) {
            (ID_EDIT, EN_CHANGE) => {
                signals
                    .query_epoch
                    .set(signals.query_epoch.get().wrapping_add(1));
                Some(FindAction::Changed)
            }
            (ID_REPLACEMENT, EN_CHANGE) => {
                signals.bump_replacement();
                None
            }
            (ID_PREVIOUS, BN_CLICKED) => Some(FindAction::Step(false)),
            (ID_NEXT, BN_CLICKED) => Some(FindAction::Step(true)),
            (ID_CLOSE, BN_CLICKED) => Some(FindAction::Close),
            (ID_REPLACE, BN_CLICKED) if signals.replacing.get() => signals.replace(false),
            (ID_REPLACE_ALL, BN_CLICKED) if signals.replacing.get() => signals.replace(true),
            _ => None,
        },
        _ => None,
    };
    if let Some(action) = action {
        let _ = signals.proxy.send_event(Wake::Find(action));
        return 0;
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

unsafe extern "system" fn keyboard(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let signals = unsafe { &*(data as *const Signals) };
    if msg == WM_KEYDOWN {
        let backward = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
        if w == VK_TAB as usize {
            if let Some(i) = signals.controls.iter().position(|child| *child == hwnd) {
                for off in 1..signals.controls.len() {
                    let next = signals.controls[(i + if backward {
                        signals.controls.len() - off
                    } else {
                        off
                    }) % signals.controls.len()];
                    if (signals.replacing.get() || !signals.controls[REPLACEMENT..].contains(&next))
                        && unsafe { IsWindowEnabled(next) } != 0
                    {
                        unsafe { SetFocus(next) };
                        break;
                    }
                }
            }
            return 0;
        }
        let control = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        let alt = unsafe { GetKeyState(VK_MENU as i32) } < 0;
        let action = match w {
            0x46 | 0x48 if control && !alt => Some(FindAction::Show(w == 0x48)),
            key if key == VK_RETURN as usize && hwnd == signals.controls[REPLACEMENT] => {
                signals.replace(false)
            }
            key if key == VK_F3 as usize
                || (key == VK_RETURN as usize && hwnd == signals.controls[0]) =>
            {
                Some(FindAction::Step(!backward))
            }
            key if key == VK_ESCAPE as usize => Some(FindAction::Close),
            _ => None,
        };
        if let Some(action) = action {
            let _ = signals.proxy.send_event(Wake::Find(action));
            return 0;
        }
        if w == VK_RETURN as usize {
            if hwnd != signals.controls[REPLACEMENT] {
                unsafe { SendMessageW(hwnd, BM_CLICK, 0, 0) };
            }
            return 0;
        }
    }
    // TranslateMessage can enqueue a character even when the key was handled.
    if msg == WM_CHAR
        && (matches!(w, 6 | 9 | 13 | 27) || w == 8 && unsafe { GetKeyState(VK_CONTROL as i32) } < 0)
    {
        return 0;
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}
