//! Safe scheme dispatch for an explicit user hyperlink activation.

/// Whether a link can be offered for explicit opening in a native menu.
pub fn can_open_http(url: &str) -> bool {
    let url = url.trim();
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_control())
}

/// Open a user-activated HTTP(S) link with the system association.
/// Local files, custom protocols, and embedded control characters are rejected.
pub fn open_http(url: &str) -> Result<(), &'static str> {
    let url = url.trim();
    if !can_open_http(url) {
        return Err("Only HTTP and HTTPS links are opened");
    }
    let verb: Vec<_> = "open".encode_utf16().chain([0]).collect();
    let url: Vec<_> = url.encode_utf16().chain([0]).collect();
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            verb: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    // UTF-16 terminated URL, no command line or custom executable target.
    let code = unsafe {
        ShellExecuteW(
            0,
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    if code > 32 {
        Ok(())
    } else {
        Err("The browser could not open this link")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operating_system_never_receives_custom_or_control_character_targets() {
        for url in [
            "file:///C:/Windows",
            "mailto:a@example.com",
            "javascript:alert(1)",
            "https://example.com\u{0}",
        ] {
            assert!(open_http(url).is_err());
        }
    }
}
