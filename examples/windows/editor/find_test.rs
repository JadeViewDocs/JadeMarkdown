//! Native edit messages and real UIA, without activating the test windows.
use super::{
    FindAction, FindKey, Found, ReplaceTicket, SearchRegion, replacement_request_is_current,
};
use crate::app::{App, Editor, Mode, Target, Wake};
use std::{thread, time::Duration};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{IsWindowEnabled, VK_ESCAPE, VK_F3, VK_RETURN},
    WindowsAndMessaging::{GetParent, SendMessageW, WM_COMMAND, WM_KEYDOWN, WM_SETTEXT},
};
use winit::{
    event_loop::{ActiveEventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState},
};

#[test]
fn replacement_ticket_never_follows_a_new_query_document_or_pane() {
    let key = FindKey {
        document: 17,
        revision: 3,
        target: Target::Source,
    };
    let ticket = ReplaceTicket {
        request: 25,
        active: 2,
        context: 1,
        query_epoch: 4,
        replacement_epoch: 7,
    };
    let accepts = |current, live, native| {
        replacement_request_is_current(Some(key), live, Some(current), ticket, native)
    };
    assert!(accepts(ticket, key, true));
    assert!(!accepts(ticket, key, false));
    for current in [
        ReplaceTicket {
            request: 26,
            ..ticket
        },
        ReplaceTicket {
            active: 1,
            ..ticket
        },
        ReplaceTicket {
            context: 2,
            ..ticket
        },
        ReplaceTicket {
            query_epoch: 5,
            ..ticket
        },
        ReplaceTicket {
            replacement_epoch: 8,
            ..ticket
        },
    ] {
        assert!(!accepts(current, key, true));
    }
    for live in [
        FindKey {
            document: 18,
            ..key
        },
        FindKey { revision: 4, ..key },
        FindKey {
            target: Target::Rich,
            ..key
        },
    ] {
        assert!(!accepts(ticket, live, true));
    }
}

pub(crate) struct FindTest {
    app: App,
    original: String,
    stage: u8,
}

impl FindTest {
    pub(crate) fn new(el: &ActiveEventLoop, proxy: EventLoopProxy<Wake>) -> Self {
        let original =
            "\u{feff}# Find test\r\n\r\nA **needle** and [label](https://hidden.invalid).\r\n\r\n"
                .to_owned()
                + &"Before the table.\r\n\r\n".repeat(60)
                + "| The cell |\r\n| --- |\r\n| needle |\r\n\r\n```text\r\nneedle\r\n```\r\n";
        let mut app = App::new(Editor::new(original.clone()), None, proxy.clone());
        app.initialize(el, false).unwrap();
        app.switch(Mode::Source);
        app.draw().unwrap();
        app.mods = ModifiersState::CONTROL;
        app.key_pressed(Key::Character("f".into()), None);
        app.mods = ModifiersState::empty();
        app.find.panel.as_ref().unwrap().set_text("hidden.invalid");
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(10));
            let _ = proxy.send_event(Wake::Find(FindAction::TestTimeout));
        });
        Self {
            app,
            original,
            stage: 0,
        }
    }

    pub(crate) fn action(&mut self, action: FindAction) -> bool {
        let signal = match &action {
            FindAction::Ready(..) => 1,
            FindAction::Step(_) => 2,
            FindAction::Close => 3,
            FindAction::Replace(..) => 5,
            FindAction::TestUia(result) => {
                result.as_ref().unwrap();
                4
            }
            FindAction::TestTimeout => {
                panic!("native find test did not finish at step {}", self.stage)
            }
            _ => 0,
        };
        let app = &mut self.app;
        if signal != 4 {
            app.find_action(action);
        }
        app.draw().unwrap();
        match (self.stage, signal) {
            (0, 1) => {
                let hits = app.find.overlay(Target::Source).unwrap();
                assert_eq!(hits.hits.len(), 1, "source includes the hidden link URL");
                assert_eq!(hits.hits[0].region, SearchRegion::Text);
                self.stage = 1;
                app.switch(Mode::Visual);
                app.draw().unwrap();
            }
            (1, 1) => {
                assert!(
                    matches!(app.find.found, Some(Found::Rendered(ref result)) if result.hits.is_empty())
                );
                self.stage = 2;
                app.find.panel.as_ref().unwrap().set_text("needle");
            }
            (2, 1) => {
                let overlay = app.find.overlay(Target::Rich).unwrap();
                assert_eq!(overlay.hits.len(), 3);
                assert!(matches!(
                    overlay.hits[1].region,
                    SearchRegion::TableCell { row: 1, column: 0 }
                ));
                // Split renders the same search hits on its always-read-only right side.
                app.switch(Mode::Split);
                app.set_active(Target::Rich);
                app.set_read_only(true);
                app.draw().unwrap();
                assert!(app.find.overlay(Target::Source).is_none());
                assert_eq!(app.find.overlay(Target::Rich).unwrap().active, Some(0));
                self.stage = 3;
                let field = app.find.panel.as_ref().unwrap().handles()[0];
                unsafe { SendMessageW(field, WM_KEYDOWN, VK_F3 as _, 0) };
            }
            (3, 2) => {
                for _ in 0..128 {
                    app.draw().unwrap();
                    if !app.find.reveal {
                        break;
                    }
                }
                let overlay = app.find.overlay(Target::Rich).unwrap();
                assert_eq!(overlay.active, Some(1));
                assert!(!app.find.reveal);
                assert!(
                    app.rich_scroll > 100.,
                    "far table search result was not revealed"
                );
                let handles = app
                    .find
                    .panel
                    .as_ref()
                    .unwrap()
                    .handles()
                    .map(|hwnd| hwnd as isize);
                let proxy = app.proxy.clone();
                thread::spawn(move || {
                    let _ = proxy.send_event(Wake::Find(FindAction::TestUia(native_uia(handles))));
                });
                self.stage = 4;
            }
            (4, 4) => {
                self.stage = 5;
                let field = app.find.panel.as_ref().unwrap().handles()[0];
                unsafe { SendMessageW(field, WM_KEYDOWN, VK_ESCAPE as _, 0) };
            }
            (5, 3) => {
                assert!(!app.find.is_open());
                assert!(app.find.overlay(Target::Rich).is_none());
                assert_eq!(app.editor.source(), self.original);
                assert_eq!(app.editor.revision(), 0);
                assert!(!app.editor.can_undo());
                app.set_read_only(false);
                app.switch(Mode::Source);
                app.mods = ModifiersState::CONTROL;
                app.key_pressed(Key::Character("h".into()), None);
                app.mods = ModifiersState::empty();
                assert!(app.find.panel.as_ref().unwrap().is_replacing());
                self.stage = 6;
            }
            (6, 1) => {
                let found = app.find.overlay(Target::Source).unwrap();
                assert_eq!(found.hits.len(), 3);
                let panel = app.find.panel.as_ref().unwrap();
                let [replacement, one, all] = panel.replacement_handles();
                assert_ne!(unsafe { IsWindowEnabled(one) }, 0);
                assert_ne!(unsafe { IsWindowEnabled(all) }, 0);
                let new: Vec<u16> = "fixed".encode_utf16().chain(Some(0)).collect();
                // A result from a different query cannot commit even before
                // the parent loop dispatches its queued EN_CHANGE.
                let ticket = app.replace_ticket().unwrap();
                panel.set_text("plainly different");
                app.find_action(FindAction::Replace(false, ticket));
                assert_eq!(app.editor.source(), self.original);
                app.find.panel.as_ref().unwrap().set_text("NEEDLE");
                self.stage = 7;
                unsafe {
                    SendMessageW(replacement, WM_SETTEXT, 0, new.as_ptr() as _);
                }
            }
            (7, 1) => {
                let replacement = app.find.panel.as_ref().unwrap().replacement_handles()[0];
                self.stage = 8;
                unsafe { SendMessageW(replacement, WM_KEYDOWN, VK_RETURN as _, 0) };
            }
            (8, 5) => {
                assert_eq!(
                    app.editor.source(),
                    self.original.replacen("needle", "fixed", 1)
                );
                assert_eq!(
                    app.editor.selection(),
                    jade_markdown::editor::Selection::caret(3)
                );
                assert_eq!(app.editor.revision(), 1);
                self.stage = 9;
            }
            (9, 1) => {
                assert_eq!(app.find.overlay(Target::Source).unwrap().hits.len(), 2);
                let all = app.find.panel.as_ref().unwrap().replacement_handles()[2];
                self.stage = 10;
                // Native replacement button has ID 107 and BN_CLICKED=0.
                unsafe { SendMessageW(GetParent(all), WM_COMMAND, 107, all as _) };
            }
            (10, 5) => {
                assert_eq!(
                    app.editor.source(),
                    self.original.replace("needle", "fixed")
                );
                assert_eq!(app.editor.revision(), 2);
                assert!(app.editor.undo());
                assert_eq!(
                    app.editor.source(),
                    self.original.replacen("needle", "fixed", 1)
                );
                assert!(app.editor.undo());
                assert_eq!(app.editor.source(), self.original);
                assert!(!app.editor.can_undo());
                app.switch(Mode::Split);
                app.set_active(Target::Rich);
                app.draw().unwrap();
                let [replace, one, all] = app.find.panel.as_ref().unwrap().replacement_handles();
                for hwnd in [replace, one, all] {
                    assert_eq!(unsafe { IsWindowEnabled(hwnd) }, 0, "preview can't replace");
                }
                return true;
            }
            _ => {}
        }
        false
    }
}

fn native_uia(handles: [isize; 4]) -> Result<(), String> {
    use windows_uia::Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::*,
    };
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.to_string())?;
    let outcome = (|| -> windows_uia::core::Result<()> {
        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }?;
        let [field, previous, next, close] =
            handles.map(|handle| unsafe { uia.ElementFromHandle(HWND(handle as _)) });
        let field = field?;
        assert_eq!(
            unsafe { field.CurrentControlType() }?,
            UIA_EditControlTypeId
        );
        let value: IUIAutomationValuePattern =
            unsafe { field.GetCurrentPatternAs(UIA_ValuePatternId) }?;
        assert_eq!(unsafe { value.CurrentValue() }?, "needle");
        for (node, name) in [(previous?, "上一处"), (next?, "下一处"), (close?, "关闭")] {
            assert_eq!(
                unsafe { node.CurrentControlType() }?,
                UIA_ButtonControlTypeId
            );
            assert_eq!(unsafe { node.CurrentName() }?, name);
        }
        Ok(())
    })();
    unsafe { CoUninitialize() };
    outcome.map_err(|error| error.to_string())
}
