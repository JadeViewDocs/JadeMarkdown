//! Relay the example's window and bitmap requests to the shared Win32 clipboard.
use super::Reader;
use std::io;

pub(super) use jade_markdown::windows::clipboard::write;

impl Reader {
    pub(super) fn clipboard_owner(&self) -> Option<isize> {
        self.native.as_ref().map(|window| window.hwnd)
    }

    pub(super) fn copy_text(&self, text: &str) -> io::Result<()> {
        let owner = self.clipboard_owner().ok_or_else(|| io::Error::other("window not available"))?;
        jade_markdown::windows::clipboard::copy_text(owner, text)
    }
}
