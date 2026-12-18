//! A draft-only modal property editor. Native controls own focus, IME and UIA.
use std::{cell::Cell, io};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{Controls::EM_SETLIMITTEXT, WindowsAndMessaging::*},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Properties {
    Link {
        destination: String,
    },
    Image {
        alt: String,
        destination: String,
        title: Option<String>,
    },
    Html {
        source: String,
    },
    FencedCode {
        language: String,
    },
}

impl Properties {
    fn labels(&self, chinese: bool) -> (&'static str, &'static [&'static str]) {
        match (self, chinese) {
            (Self::Link { .. }, true) => ("链接属性", &["链接地址："]),
            (Self::Link { .. }, false) => ("Link properties", &["Destination:"]),
            (Self::Image { .. }, true) => {
                ("图片属性", &["替代文本：", "图片地址：", "标题（可选）："])
            }
            (Self::Image { .. }, false) => (
                "Image properties",
                &["Alternative text:", "Image address:", "Title (optional):"],
            ),
            (Self::Html { .. }, true) => ("编辑 HTML 片段", &["HTML 源码（不会执行）："]),
            (Self::Html { .. }, false) => ("Edit HTML block", &["HTML source (not executed):"]),
            (Self::FencedCode { .. }, true) => ("代码块属性", &["语言（可选）："]),
            (Self::FencedCode { .. }, false) => {
                ("Code block properties", &["Language (optional):"])
            }
        }
    }

    fn initial(&self) -> ([&str; 3], usize) {
        match self {
            Self::Link { destination } => ([destination, "", ""], 1),
            Self::Image {
                alt,
                destination,
                title,
            } => ([alt, destination, title.as_deref().unwrap_or("")], 3),
            Self::Html { source } => ([source, "", ""], 1),
            Self::FencedCode { language } => ([language, "", ""], 1),
        }
    }

    fn from_draft(&self, [first, second, third]: [String; 3]) -> Self {
        match self {
            Self::Link { .. } => Self::Link { destination: first },
            Self::Image { title, .. } => Self::Image {
                alt: first,
                destination: second,
                title: (!third.is_empty() || title.as_deref() == Some("")).then_some(third),
            },
            Self::Html { .. } => Self::Html { source: first },
            Self::FencedCode { .. } => Self::FencedCode { language: first },
        }
    }
}

const FIRST_FIELD: i32 = 100;
const STATUS: i32 = 104;
const MAX_FIELD_UNITS: usize = 32_767;
const MAX_HTML_UNITS: usize = 128 * 1024;

fn native_html(source: &str) -> String {
    source
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

impl Properties {
    fn multiline(&self) -> bool {
        matches!(self, Self::Html { .. })
    }

    fn field_limit(&self) -> usize {
        if self.multiline() {
            MAX_HTML_UNITS
        } else {
            MAX_FIELD_UNITS
        }
    }
}
// winuser.h defines DWLP_USER as sizeof(LRESULT) + sizeof(DLGPROC).
const DIALOG_USER: i32 = (2 * std::mem::size_of::<isize>()) as i32;

/// Open only after an explicit native menu choice and after the menu returns.
/// None means canceled, unchanged, or no visible owner. The host must
/// revalidate the original document/object token before committing a draft.
pub(super) fn edit(owner: HWND, form: Properties, chinese: bool) -> io::Result<Option<Properties>> {
    if owner.is_null() || unsafe { IsWindowVisible(owner) } == 0 {
        return Ok(None);
    }
    let (initial, count) = form.initial();
    if initial[..count].iter().any(|value| {
        value.contains('\0')
            || if form.multiline() {
                native_html(value).encode_utf16().count() > form.field_limit()
            } else {
                value.contains(['\r', '\n']) || value.encode_utf16().count() > form.field_limit()
            }
    }) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Object property cannot fit its editor",
        ));
    }
    let (caption, labels) = form.labels(chinese);
    let template = template(caption, labels, chinese, form.multiline());
    let state = Draft {
        form,
        chinese,
        output: Cell::new(None),
    };
    let result = unsafe {
        DialogBoxIndirectParamW(
            GetWindowLongPtrW(owner, GWLP_HINSTANCE) as _,
            template.as_ptr().cast(),
            owner,
            Some(dialog),
            (&state as *const Draft) as LPARAM,
        )
    };
    if result <= 0 {
        return Err(io::Error::last_os_error());
    }
    state.output.take().transpose().map(|value| {
        value.filter(|value| match (value, &state.form) {
            (Properties::Html { source: new }, Properties::Html { source: old }) => {
                native_html(new) != native_html(old)
            }
            _ => value != &state.form,
        })
    })
}

struct Draft {
    form: Properties,
    chinese: bool,
    output: Cell<Option<io::Result<Properties>>>,
}

unsafe extern "system" fn dialog(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if message == WM_INITDIALOG {
        let Some(draft) = (unsafe { (lp as *const Draft).as_ref() }) else {
            unsafe { EndDialog(window, IDCANCEL as isize) };
            return 1;
        };
        unsafe { SetWindowLongPtrW(window, DIALOG_USER, lp) };
        let (values, count) = draft.form.initial();
        for (index, &value) in values[..count].iter().enumerate() {
            let field = unsafe { GetDlgItem(window, FIRST_FIELD + index as i32) };
            let normalized;
            let value: &str = if draft.form.multiline() {
                normalized = native_html(value);
                &normalized
            } else {
                value
            };
            if field.is_null() || unsafe { SetWindowTextW(field, wide(value).as_ptr()) } == 0 {
                draft.output.set(Some(Err(io::Error::last_os_error())));
                unsafe { EndDialog(window, IDCANCEL as isize) };
                return 1;
            }
            unsafe { SendMessageW(field, EM_SETLIMITTEXT, draft.form.field_limit(), 0) };
        }
        // A real dialog manager handles tab stops, IME and default buttons.
        return 1;
    }
    if message == WM_CLOSE || (message == WM_COMMAND && (wp & 0xffff) as i32 == IDCANCEL) {
        unsafe { EndDialog(window, IDCANCEL as isize) };
        return 1;
    }
    if message != WM_COMMAND || (wp & 0xffff) as i32 != IDOK {
        return 0;
    }
    let storage = unsafe { GetWindowLongPtrW(window, DIALOG_USER) };
    let Some(draft) = (unsafe { (storage as *const Draft).as_ref() }) else {
        return 0;
    };
    match read_fields(window, &draft.form) {
        Ok(mut fields) => {
            if draft.form.multiline() {
                fields[0] = fields[0].replace("\r\n", "\n").replace('\r', "\n");
            }
            draft.output.set(Some(Ok(draft.form.from_draft(fields))));
            unsafe { EndDialog(window, IDOK as isize) };
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            let text = if draft.form.multiline() && draft.chinese {
                "请输入有效的 HTML 文本。未保存。"
            } else if draft.form.multiline() {
                "Enter valid HTML source. Nothing was saved."
            } else if draft.chinese {
                "输入不是有效的单行文本，未保存。"
            } else {
                "Enter valid single-line text. Nothing was saved."
            };
            unsafe { SetDlgItemTextW(window, STATUS, wide(text).as_ptr()) };
        }
        Err(error) => {
            draft.output.set(Some(Err(error)));
            unsafe { EndDialog(window, IDCANCEL as isize) };
        }
    }
    1
}

fn read_fields(window: HWND, form: &Properties) -> io::Result<[String; 3]> {
    let mut values = [String::new(), String::new(), String::new()];
    for (index, output) in values.iter_mut().take(form.initial().1).enumerate() {
        let field = unsafe { GetDlgItem(window, FIRST_FIELD + index as i32) };
        if field.is_null() {
            return Err(io::Error::last_os_error());
        }
        let len = unsafe { GetWindowTextLengthW(field) } as usize;
        if len > form.field_limit() || (form.multiline() && len == form.field_limit()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut text = vec![0u16; len + 1];
        let read = unsafe { GetWindowTextW(field, text.as_mut_ptr(), text.len() as i32) } as usize;
        if read != len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        *output = String::from_utf16(&text[..read]).map_err(|_| io::ErrorKind::InvalidData)?;
        if output.contains('\0') || (!form.multiline() && output.contains(['\r', '\n'])) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(values)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn template(caption: &str, labels: &[&str], chinese: bool, multiline: bool) -> Vec<u32> {
    fn dword(words: &mut Vec<u16>, value: u32) {
        words.extend([value as u16, (value >> 16) as u16]);
    }
    fn control(
        words: &mut Vec<u16>,
        style: u32,
        extended: u32,
        dimensions: [u16; 4],
        id: u16,
        class: u16,
        name: &str,
    ) {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        dword(words, style);
        dword(words, extended);
        words.extend(dimensions);
        words.extend([id, 0xffff, class]);
        words.extend(wide(name));
        words.push(0);
    }
    let [button, edit, static_text] = [0x0080, 0x0081, 0x0082];
    let child = WS_CHILD | WS_VISIBLE;
    let end = if multiline {
        169
    } else {
        13 + labels.len() as u16 * 22
    };
    let mut words = Vec::new();
    dword(
        &mut words,
        WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_MODALFRAME | DS_SETFONT | DS_CENTER) as u32,
    );
    dword(&mut words, WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT);
    words.extend([(labels.len() * 2 + 3) as u16, 0, 0, 282, end + 35, 0, 0]);
    words.extend(wide(caption));
    words.push(9);
    words.extend(wide("MS Shell Dlg"));
    for (index, label) in labels.iter().enumerate() {
        let y = 12 + index as u16 * 22;
        // Adjacent labels in dialog order give native EDIT controls a name.
        control(
            &mut words,
            child,
            0,
            if multiline {
                [9, y, 263, 12]
            } else {
                [9, y + 3, 69, 14]
            },
            u16::MAX,
            static_text,
            label,
        );
        control(
            &mut words,
            child
                | WS_TABSTOP
                | if multiline {
                    WS_HSCROLL
                        | WS_VSCROLL
                        | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32
                } else {
                    ES_AUTOHSCROLL as u32
                },
            WS_EX_CLIENTEDGE,
            if multiline {
                [9, 27, 263, 138]
            } else {
                [80, y, 192, 16]
            },
            FIRST_FIELD as u16 + index as u16,
            edit,
            "",
        );
    }
    control(
        &mut words,
        child,
        0,
        [9, end, 263, 12],
        STATUS as u16,
        static_text,
        "",
    );
    let (ok, cancel) = if chinese {
        ("确定", "取消")
    } else {
        ("OK", "Cancel")
    };
    control(
        &mut words,
        child | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        0,
        [164, end + 16, 50, 14],
        IDOK as u16,
        button,
        ok,
    );
    control(
        &mut words,
        child | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        [220, end + 16, 52, 14],
        IDCANCEL as u16,
        button,
        cancel,
    );
    // The native header and every DLGITEMTEMPLATE require DWORD alignment.
    words
        .chunks(2)
        .map(|chunk| u32::from(chunk[0]) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 16))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_template_and_line_endings_remain_literal() {
        let source = "<div>\n一句 😀\r\n</div>";
        assert_eq!(native_html(source), "<div>\r\n一句 😀\r\n</div>");
        let form = Properties::Html {
            source: source.into(),
        };
        let (caption, labels) = form.labels(false);
        assert_eq!(template(caption, labels, false, true)[2] & 0xffff, 5);
        assert_eq!(form.initial(), ([source, "", ""], 1));
    }

    #[test]
    fn unchanged_optional_title_and_non_bmp_are_lossless() {
        let form = Properties::Image {
            alt: "🧑‍💻".into(),
            destination: "image.png".into(),
            title: Some(String::new()),
        };
        assert_eq!(
            form.from_draft(["🧑‍💻".into(), "image.png".into(), String::new()]),
            form
        );
        assert_eq!(wide("😀"), [0xd83d, 0xde00, 0]);
        assert_eq!(
            template(
                "图片属性",
                &["替代文本：", "图片地址：", "标题："],
                true,
                false
            )[2] & 0xffff,
            9
        );
    }
}
