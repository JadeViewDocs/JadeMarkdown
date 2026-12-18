//! Host the generated document in a normal child HWND. No demo or extra toolkit.
use crate::view::View;
use jade_markdown::{
    accessibility::windows::{Provider, Request},
    windows::clipboard,
    Event,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::{c_char, c_void},
    mem,
    num::NonZeroIsize,
    panic::{catch_unwind, AssertUnwindSafe},
    ptr,
    sync::{Arc, Mutex},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, EndPaint, FillRect, GetSysColorBrush, InvalidateRect, COLOR_WINDOW, HDC,
        PAINTSTRUCT,
    },
    System::{
        LibraryLoader::{
            GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            GET_MODULE_HANDLE_EX_FLAG_PIN,
        },
        Threading::GetCurrentThreadId,
    },
    UI::{
        Accessibility::UiaReturnRawElementProvider, Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::*, WindowsAndMessaging::*,
    },
};

pub(crate) type Handler =
    unsafe extern "C" fn(*mut c_void, u32, *const c_char, usize, *const c_char, usize);

const STATIC_CLASS: [u16; 7] = [83, 84, 65, 84, 73, 67, 0];
const REQUEST: u32 = WM_APP + 0x5ad;
const LAYOUT_TIMER: usize = 1;
type Inbox = Mutex<Option<VecDeque<Request>>>;

pub(crate) struct Window {
    pub(crate) thread: u32,
    hwnd: Cell<HWND>,
    prior: Cell<WNDPROC>,
    dispatch_depth: Cell<u32>,
    index_timer: Cell<bool>,
    inbox: Arc<Inbox>,
    provider: RefCell<Option<Provider>>,
    pub(crate) view: RefCell<View>,
    pub(crate) callback: Cell<Option<(Handler, *mut c_void)>>,
}

impl Window {
    pub(crate) fn create(parent: HWND) -> Option<Box<Self>> {
        let wnd = Box::new(Self {
            thread: unsafe { GetCurrentThreadId() },
            hwnd: Cell::new(ptr::null_mut()),
            prior: Cell::new(None),
            dispatch_depth: Cell::new(0),
            index_timer: Cell::new(false),
            inbox: Arc::new(Mutex::new(Some(VecDeque::new()))),
            provider: RefCell::new(None),
            view: RefCell::new(View::new()),
            callback: Cell::new(None),
        });
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                STATIC_CLASS.as_ptr(),
                ptr::null(),
                WS_CHILD | WS_TABSTOP | WS_VSCROLL | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                parent,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        wnd.hwnd.set(hwnd);
        let native = NonZeroIsize::new(hwnd as isize)?;
        // UIA clients may retain COM objects after a child HWND closes.
        // Pin the DLL rather than let an external reference call unmapped code.
        let mut module = ptr::null_mut();
        if unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                wnd_proc as *const () as *const u16,
                &mut module,
            )
        } == 0
        {
            return None;
        }

        unsafe { SetLastError(0) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*wnd as *const Self) as _) };
        if unsafe { GetLastError() } != 0 {
            return None;
        }
        let prior = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wnd_proc as *const () as _) };
        if prior == 0 {
            return None;
        }
        wnd.prior
            .set(unsafe { mem::transmute::<isize, WNDPROC>(prior as isize) });
        let inbox = wnd.inbox.clone();
        let provider = unsafe {
            Provider::install(native, move |request| {
                let mut pending = inbox.lock().unwrap_or_else(|error| error.into_inner());
                if let Some(pending) = pending.as_mut() {
                    if pending.is_empty() && PostMessageW(native.get() as HWND, REQUEST, 0, 0) == 0
                    {
                        return;
                    }
                    pending.push_back(request);
                }
            })
        };
        *wnd.provider.borrow_mut() = Some(provider);
        Some(wnd)
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }
    pub(crate) fn busy(&self) -> bool {
        self.dispatch_depth.get() != 0
    }

    /// Keep the handle alive across a foreign callback, without preventing
    /// ordinary reentrant calls or holding a borrow of view state.
    pub(crate) fn guard_dispatch(&self) -> impl Drop + '_ {
        self.dispatch_depth.set(self.dispatch_depth.get() + 1);
        Dispatch(&self.dispatch_depth)
    }

    pub(crate) fn close(&self) -> bool {
        let hwnd = self.hwnd();
        hwnd.is_null() || unsafe { DestroyWindow(hwnd) } != 0
    }

    pub(crate) fn redraw(&self) {
        let hwnd = self.hwnd();
        if !hwnd.is_null() {
            unsafe { InvalidateRect(hwnd, ptr::null(), 0) };
        }
    }

    fn dispatch_event(&self, event: Event) {
        let (kind, target, alt) = match event {
            Event::CodeCopy { text, .. } => {
                if !self.hwnd().is_null() {
                    let _ = clipboard::copy_text(self.hwnd() as isize, &text);
                }
                return;
            }
            Event::LinkClick { url, .. } => (1, url, None),
            Event::ImageClick { dest, alt, .. } => (2, dest, Some(alt)),
            _ => return,
        };
        if let Some((handler, ctx)) = self.callback.get() {
            let (alt, len) = alt
                .as_ref()
                .map_or((ptr::null(), 0), |alt| (alt.as_ptr().cast(), alt.len()));
            // Host code can re-enter reading/configuring APIs here, never while the View is borrowed.
            unsafe { handler(ctx, kind, target.as_ptr().cast(), target.len(), alt, len) };
        }
    }

    fn dispatch_requests(&self) {
        let requests = self
            .inbox
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_mut()
            .map(mem::take)
            .unwrap_or_default();
        for request in requests {
            if self.hwnd().is_null() {
                break;
            }
            let (focus, event) = match self.view.try_borrow_mut() {
                Ok(mut view) => view.ui_request(request),
                Err(_) => break,
            };
            if focus {
                unsafe { SetFocus(self.hwnd()) };
            }
            if let Some(event) = event {
                self.dispatch_event(event);
            }
        }
        self.redraw();
    }

    fn paint(&self, dc: HDC, print: bool) {
        let hwnd = self.hwnd();
        let Ok(mut view) = self.view.try_borrow_mut() else {
            return;
        };
        let painted = view.paint(hwnd, dc);
        if print {
            return;
        }
        if !painted {
            let mut area = windows_sys::Win32::Foundation::RECT::default();
            if unsafe { GetClientRect(hwnd, &mut area) } != 0 {
                unsafe { FillRect(dc, &area, GetSysColorBrush(COLOR_WINDOW)) };
            }
        }
        view.scrollbar(hwnd);
        self.index_timer(view.index_pending());
        let frame = painted.then(|| view.frame()).flatten();
        drop(view);
        if let Some(frame) = frame {
            if let Ok(mut provider) = self.provider.try_borrow_mut() {
                if let Some(provider) = provider.as_mut() {
                    provider.submit_frame(frame);
                }
            }
        }
    }

    fn index_timer(&self, needs_index: bool) {
        let hwnd = self.hwnd();
        if needs_index && !self.index_timer.get() {
            self.index_timer
                .set(unsafe { SetTimer(hwnd, LAYOUT_TIMER, 15, None) } != 0);
        } else if !needs_index && self.index_timer.replace(false) {
            unsafe { KillTimer(hwnd, LAYOUT_TIMER) };
        }
    }

    fn wnd(&self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let hwnd = self.hwnd();
        match message {
            WM_DESTROY => {
                self.index_timer(false);
                if self
                    .provider
                    .try_borrow()
                    .is_ok_and(|provider| provider.is_some())
                {
                    // Release UIA's cached HWND provider without touching the host's other providers.
                    unsafe { UiaReturnRawElementProvider(hwnd, 0, 0, ptr::null_mut()) };
                }
                return None;
            }
            WM_NCDESTROY => {
                self.hwnd.set(ptr::null_mut());
                *self.inbox.lock().unwrap_or_else(|error| error.into_inner()) = None;
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                return None;
            }
            WM_PAINT => {
                let mut paint = Paint {
                    hwnd,
                    data: PAINTSTRUCT::default(),
                };
                let dc = unsafe { BeginPaint(hwnd, &mut paint.data) };
                if !dc.is_null() {
                    self.paint(dc, false);
                }
            }
            WM_PRINTCLIENT => self.paint(w as HDC, true),
            WM_ERASEBKGND => return Some(1),
            WM_NCHITTEST => return Some(HTCLIENT as LRESULT),
            WM_GETDLGCODE => return Some(DLGC_WANTARROWS as LRESULT),
            WM_SIZE | WM_SETFOCUS | WM_KILLFOCUS | WM_DPICHANGED_AFTERPARENT => self.redraw(),
            REQUEST => self.dispatch_requests(),
            WM_TIMER if w == LAYOUT_TIMER => {
                let Ok(mut view) = self.view.try_borrow_mut() else {
                    return Some(0);
                };
                if view.step() {
                    self.redraw();
                }
                self.index_timer(view.index_pending());
                view.scrollbar(hwnd);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                unsafe {
                    SetFocus(hwnd);
                    SetCapture(hwnd);
                }
                if let Ok(mut view) = self.view.try_borrow_mut() {
                    view.down(point(l), message == WM_LBUTTONDBLCLK);
                }
                self.redraw();
            }
            WM_LBUTTONUP => {
                let event = self
                    .view
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut view| view.up(point(l)));
                if unsafe { GetCapture() } == hwnd {
                    unsafe { ReleaseCapture() };
                }
                if let Some(event) = event {
                    self.dispatch_event(event);
                }
                self.redraw();
            }
            WM_CAPTURECHANGED => {
                if let Ok(mut view) = self.view.try_borrow_mut() {
                    view.release_capture();
                }
                self.redraw();
            }
            WM_MOUSEMOVE => {
                if let Ok(mut view) = self.view.try_borrow_mut() {
                    if view.move_pointer(point(l)) {
                        self.redraw();
                    }
                }
                let mut track = TRACKMOUSEEVENT {
                    cbSize: mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut track) };
            }
            WM_MOUSELEAVE => {
                if let Ok(mut view) = self.view.try_borrow_mut() {
                    if view.leave() {
                        self.redraw();
                    }
                }
            }
            WM_MOUSEWHEEL => {
                let mut lines = 3u32;
                unsafe {
                    SystemParametersInfoW(
                        SPI_GETWHEELSCROLLLINES,
                        0,
                        (&mut lines as *mut u32).cast(),
                        0,
                    )
                };
                if let Ok(mut view) = self.view.try_borrow_mut() {
                    let scroll = if lines == u32::MAX {
                        view.page()
                    } else {
                        view.line() * lines as f32
                    };
                    view.scroll_by(-f32::from((w >> 16) as i16) / WHEEL_DELTA as f32 * scroll);
                }
                self.redraw();
            }
            WM_VSCROLL => {
                if let Ok(mut view) = self.view.try_borrow_mut() {
                    let (line, page) = (view.line(), view.page());
                    match w as u16 as i32 {
                        SB_LINEUP => view.scroll_by(-line),
                        SB_LINEDOWN => view.scroll_by(line),
                        SB_PAGEUP => view.scroll_by(-page),
                        SB_PAGEDOWN => view.scroll_by(page),
                        SB_TOP => view.scroll_to(0.0),
                        SB_BOTTOM => view.end(),
                        SB_THUMBTRACK | SB_THUMBPOSITION => {
                            let mut info = SCROLLINFO {
                                cbSize: mem::size_of::<SCROLLINFO>() as u32,
                                fMask: SIF_TRACKPOS,
                                ..Default::default()
                            };
                            if unsafe { GetScrollInfo(hwnd, SB_VERT, &mut info) } != 0 {
                                view.thumb(info.nTrackPos);
                            }
                        }
                        _ => {}
                    }
                }
                self.redraw();
            }
            WM_KEYDOWN => {
                let Ok(mut view) = self.view.try_borrow_mut() else {
                    return Some(0);
                };
                let (line, page) = (view.line(), view.page());
                let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0;
                match w as u16 {
                    VK_UP => view.scroll_by(-line),
                    VK_DOWN => view.scroll_by(line),
                    VK_PRIOR => view.scroll_by(-page),
                    VK_NEXT => view.scroll_by(page),
                    VK_HOME => view.scroll_to(0.0),
                    VK_END => view.end(),
                    VK_A if ctrl => view.select_all(),
                    VK_C if ctrl => {
                        let _ = view.copy(hwnd);
                    }
                    _ => return None,
                }
                drop(view);
                self.redraw();
            }
            _ => return None,
        }
        Some(0)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

struct Paint {
    hwnd: HWND,
    data: PAINTSTRUCT,
}

impl Drop for Paint {
    fn drop(&mut self) {
        unsafe { EndPaint(self.hwnd, &self.data) };
    }
}

struct Dispatch<'a>(&'a Cell<u32>);

impl Drop for Dispatch<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window;
    let Some(view) = data.as_ref() else {
        return DefWindowProcW(hwnd, message, w, l);
    };
    view.dispatch_depth.set(view.dispatch_depth.get() + 1);
    let _active = Dispatch(&view.dispatch_depth);
    match catch_unwind(AssertUnwindSafe(|| view.wnd(message, w, l))) {
        Ok(Some(result)) => result,
        Ok(None) | Err(_) => CallWindowProcW(view.prior.get(), hwnd, message, w, l),
    }
}

fn point(l: LPARAM) -> [f32; 2] {
    [f32::from(l as i16), f32::from((l >> 16) as i16)]
}
