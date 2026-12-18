//! A real UIA client in a separate COM MTA queries the example's hidden HWND.
//! No focus acquisition, popup, keyboard injection or desktop input occurs.
use super::{Mode, Wake};
use std::{
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_uia::{
    core::BSTR,
    Win32::{
        Foundation::HWND,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED,
        },
        UI::Accessibility::*,
    },
};
use winit::event_loop::EventLoopProxy;

pub(super) const EDITED: &str = "## 新标题\n\n新的正文😀。\n";

pub enum Probe {
    Visual,
    ReadOnly,
    Finish,
}

pub(super) fn start(hwnd: isize, proxy: EventLoopProxy<Wake>, expected: String) -> JoinHandle<()> {
    thread::spawn(move || {
        // Always arrange window teardown, including when a UIA assertion fails.
        struct Finish(EventLoopProxy<Wake>);
        impl Drop for Finish {
            fn drop(&mut self) {
                let _ = self.0.send_event(Wake::Probe(Probe::Finish));
            }
        }
        let signal = Finish(proxy.clone());
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            struct Com;
            impl Drop for Com {
                fn drop(&mut self) {
                    unsafe { CoUninitialize() };
                }
            }
            let _com = Com;
            let uia: IUIAutomation =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
            probe(&uia, HWND(hwnd as _), &proxy, &expected);
        }
        drop(signal);
    })
}

fn wait<T>(for_what: &str, mut query: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(result) = query() {
            return result;
        }
        assert!(Instant::now() < deadline, "UIA did not expose {for_what}");
        thread::sleep(Duration::from_millis(20));
    }
}

unsafe fn find(uia: &IUIAutomation, hwnd: HWND, name: &str) -> Option<IUIAutomationElement> {
    let root = unsafe { uia.ElementFromHandle(hwnd) }.ok()?;
    let walker = unsafe { uia.RawViewWalker() }.ok()?;
    let mut queue = vec![root];
    while let Some(node) = queue.pop() {
        if unsafe { node.CurrentName() }
            .ok()
            .as_ref()
            .is_some_and(|n| n == name)
        {
            return Some(node);
        }
        let mut child = unsafe { walker.GetFirstChildElement(&node) }.ok();
        while let Some(item) = child {
            child = unsafe { walker.GetNextSiblingElement(&item) }.ok();
            queue.push(item);
        }
    }
    None
}

unsafe fn text(element: &IUIAutomationElement) -> IUIAutomationTextPattern {
    unsafe { element.GetCurrentPatternAs(UIA_TextPatternId) }.unwrap()
}

unsafe fn selection(pattern: &IUIAutomationTextPattern) -> IUIAutomationTextRange {
    let arr = unsafe { pattern.GetSelection() }.unwrap();
    assert_eq!(unsafe { arr.Length() }.unwrap(), 1);
    unsafe { arr.GetElement(0) }.unwrap()
}

unsafe fn probe(uia: &IUIAutomation, hwnd: HWND, proxy: &EventLoopProxy<Wake>, expected: &str) {
    // Query from COM, which must itself trigger WM_GETOBJECT/activation.
    let source = wait("both panes, including the editable Source", || unsafe {
        find(uia, hwnd, "Markdown 源码")
    });
    let preview = unsafe { find(uia, hwnd, "只读预览") }.unwrap();
    assert_eq!(
        unsafe { preview.CurrentControlType() }.unwrap(),
        UIA_DocumentControlTypeId
    );
    assert_eq!(
        unsafe { source.CurrentControlType() }.unwrap(),
        UIA_EditControlTypeId
    );
    let value: IUIAutomationValuePattern =
        unsafe { source.GetCurrentPatternAs(UIA_ValuePatternId) }.unwrap();
    assert!(!unsafe { value.CurrentIsReadOnly() }.unwrap().as_bool());
    assert_eq!(
        unsafe { value.CurrentValue() }.unwrap().to_string(),
        expected
    );
    let source_text = unsafe { text(&source) };
    let selected = unsafe { selection(&source_text) };
    assert_eq!(
        unsafe { selected.GetText(-1) }.unwrap().to_string(),
        "普通😀"
    );
    let shown = unsafe { text(&preview).DocumentRange().unwrap().GetText(-1) }.unwrap();
    assert!(shown.to_string().contains("普通😀") && !shown.to_string().contains("**"));
    assert!(unsafe {
        preview.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
    }
    .map_or(true, |pattern| unsafe { pattern.CurrentIsReadOnly() }
        .unwrap()
        .as_bool()));
    let view = unsafe { find(uia, hwnd, "视图，当前双栏") }.unwrap();
    let popup: IUIAutomationExpandCollapsePattern =
        unsafe { view.GetCurrentPatternAs(UIA_ExpandCollapsePatternId) }.unwrap();
    assert_eq!(
        unsafe { popup.CurrentExpandCollapseState() }.unwrap(),
        ExpandCollapseState_Collapsed
    );
    #[cfg(feature = "editor-toolbar")]
    {
        let bold = unsafe { find(uia, hwnd, "加粗") }.unwrap();
        let format = unsafe { find(uia, hwnd, "更多格式") }.unwrap();
        assert!(unsafe { bold.CurrentIsEnabled() }.unwrap().as_bool());
        assert!(unsafe { format.CurrentIsEnabled() }.unwrap().as_bool());
        let action: IUIAutomationInvokePattern =
            unsafe { bold.GetCurrentPatternAs(UIA_InvokePatternId) }.unwrap();
        unsafe { action.Invoke() }.unwrap();
        wait("actual toolbar action changed the raw file buffer", || {
            unsafe { value.CurrentValue() }
                .ok()
                .filter(|s| s.to_string().contains("**普通😀**"))
        });
    }
    #[cfg(not(feature = "editor-toolbar"))]
    {
        assert!(unsafe { find(uia, hwnd, "加粗") }.is_none());
        assert!(unsafe { find(uia, hwnd, "更多格式") }.is_none());
    }

    unsafe { value.SetValue(&BSTR::from(EDITED)) }.unwrap();
    wait("source after native ValuePattern edit", || {
        unsafe { value.CurrentValue() }.ok().filter(|s| s == EDITED)
    });
    proxy.send_event(Wake::Probe(Probe::Visual)).ok().unwrap();
    let visual = wait("visual editable document", || unsafe {
        find(uia, hwnd, "可视化编辑")
    });
    assert_eq!(
        unsafe { visual.CurrentControlType() }.unwrap(),
        UIA_EditControlTypeId
    );
    assert!(unsafe { find(uia, hwnd, "Markdown 源码") }.is_none());
    let heading = unsafe { find(uia, hwnd, "新标题") }.unwrap();
    // A formatting-aware document doesn't flatten the layout's heading into its input label.
    assert_ne!(
        unsafe { heading.CurrentControlType() }.unwrap(),
        UIA_EditControlTypeId
    );
    let visual_text = unsafe { text(&visual) };
    let visible = unsafe { visual_text.DocumentRange().unwrap().GetText(-1) }.unwrap();
    assert!(visible.to_string().contains("新的正文😀。") && !visible.to_string().contains("##"));
    let caret = unsafe { selection(&visual_text) };
    assert!(unsafe { caret.GetText(-1) }.unwrap().is_empty());
    unsafe { caret.ExpandToEnclosingUnit(TextUnit_Line) }.unwrap();
    assert!(unsafe { caret.GetText(-1) }
        .unwrap()
        .to_string()
        .contains("新的正文😀。"));
    assert!(
        unsafe { visual.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            .is_err()
    );

    proxy.send_event(Wake::Probe(Probe::ReadOnly)).ok().unwrap();
    let preview = wait("standalone ReadOnly view", || unsafe {
        find(uia, hwnd, "只读预览")
    });
    assert_eq!(
        unsafe { preview.CurrentControlType() }.unwrap(),
        UIA_DocumentControlTypeId
    );
    assert!(unsafe { find(uia, hwnd, "可视化编辑") }.is_none());
    assert!(unsafe {
        preview.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
    }
    .map_or(true, |pattern| unsafe { pattern.CurrentIsReadOnly() }
        .unwrap()
        .as_bool()));
    assert!(unsafe { find(uia, hwnd, &format!("视图，当前{}", Mode::ReadOnly.label())) }.is_some());
    #[cfg(feature = "editor-toolbar")]
    {
        let bold = unsafe { find(uia, hwnd, "加粗") }.unwrap();
        assert!(!unsafe { bold.CurrentIsEnabled() }.unwrap().as_bool());
    }
}
