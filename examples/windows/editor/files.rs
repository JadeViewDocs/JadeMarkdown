//! The demo host owns file dialogs and atomic publication of edited UTF-8 bytes.
use jade_markdown::editor::Editor;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
};
use windows_sys::Win32::Security::Cryptography::{
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCRYPT_HASH_HANDLE,
    BCRYPT_SHA256_ALG_HANDLE,
};

pub(super) enum UnsavedChoice {
    Save,
    Discard,
    Cancel,
}

impl UnsavedChoice {
    pub(super) fn may_leave(self, save: impl FnOnce() -> bool) -> bool {
        match self {
            Self::Save => save(),
            Self::Discard => true,
            Self::Cancel => false,
        }
    }
}

fn file_dialog(owner: Option<&winit::window::Window>) -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    match owner {
        Some(owner) => dialog.set_parent(owner),
        None => dialog,
    }
}

pub fn open_dialog(owner: Option<&winit::window::Window>) -> Option<PathBuf> {
    file_dialog(owner)
        .add_filter("Markdown", &["md", "markdown", "txt"])
        .pick_file()
}

pub fn save_dialog(owner: Option<&winit::window::Window>, path: Option<&Path>) -> Option<PathBuf> {
    file_dialog(owner)
        .add_filter("Markdown", &["md", "markdown"])
        .set_file_name(
            path.and_then(Path::file_name)
                .and_then(|x| x.to_str())
                .unwrap_or("untitled.md"),
        )
        .save_file()
}

/// Snapshot of the actual opened or saved bytes, including BOM and line endings.
/// A timestamp or length alone misses same-size rewrites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileVersion {
    len: u64,
    sha256: [u8; 32],
}

struct Hash(BCRYPT_HASH_HANDLE);

impl Drop for Hash {
    fn drop(&mut self) {
        // The pseudo algorithm handle is Windows-owned; only the hash is ours.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

fn check_hash(status: i32) -> io::Result<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Cannot fingerprint the Markdown file (CNG {status:#010x})."
        )))
    }
}

impl FileVersion {
    pub(super) fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        Self::from_reader(bytes)
    }

    fn from_reader(mut input: impl Read) -> io::Result<Self> {
        let mut handle = null_mut();
        // Passing a null object buffer lets the provider allocate and free it.
        check_hash(unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &mut handle,
                null_mut(),
                0,
                null(),
                0,
                0,
            )
        })?;
        let hash = Hash(handle);
        let mut buffer = [0_u8; 32 * 1024];
        let mut len = 0;
        loop {
            let count = match input.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count == 0 {
                break;
            }
            // The buffer stays live for this synchronous native call.
            check_hash(unsafe { BCryptHashData(hash.0, buffer.as_ptr(), count as u32, 0) })?;
            len += count as u64;
        }
        let mut sha256 = [0; 32];
        check_hash(unsafe {
            BCryptFinishHash(hash.0, sha256.as_mut_ptr(), sha256.len() as u32, 0)
        })?;
        Ok(Self { len, sha256 })
    }

    fn verify(self, path: &Path) -> io::Result<()> {
        let conflict =
            || io::Error::other("文件已在其他地方修改或删除。未覆盖，请另存为其他文件。");
        let classify = |e: io::Error| {
            if e.kind() == io::ErrorKind::NotFound {
                conflict()
            } else {
                e
            }
        };
        // Reading follows symlinks, while the final rename would replace the
        // link itself. Do not silently change where a link points or goes.
        if !fs::symlink_metadata(path).map_err(classify)?.is_file() {
            return Err(io::Error::other(
                "不能直接覆盖链接或特殊文件，请另存为其他文件。",
            ));
        }
        let file = File::open(path).map_err(classify)?;
        if file.metadata()?.len() != self.len
            || Self::from_reader(file.take(self.len.saturating_add(1)))? != self
        {
            return Err(conflict());
        }
        Ok(())
    }
}

#[cfg(test)]
pub fn save(path: &Path, text: &str) -> io::Result<()> {
    save_checked(path, text, None).map(|_| ())
}

pub(super) fn save_document(
    editor: &mut Editor,
    path: &Path,
    expected: Option<FileVersion>,
) -> io::Result<FileVersion> {
    let version = save_checked(path, editor.source(), expected)?;
    editor.mark_saved();
    Ok(version)
}

/// An ordinary save is pinned to the last observed file contents. Save As is
/// selected through the Windows save dialog (with its own overwrite prompt).
pub(super) fn save_checked(
    path: &Path,
    text: &str,
    expected: Option<FileVersion>,
) -> io::Result<FileVersion> {
    let updated = FileVersion::from_bytes(text.as_bytes())?;
    static SEQUENCE: AtomicUsize = AtomicUsize::new(1);
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let (tmp, mut file) = (0..8)
        .find_map(|_| {
            let tmp = directory.join(format!(
                ".jademarkdown-{}-{}.tmp",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new().create_new(true).write(true).open(&tmp) {
                Ok(file) => Some(Ok((tmp, file))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        })
        .ok_or_else(|| io::Error::other("No unused adjacent save path."))??;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    // Check after the pending save is flushed to narrow the interval between
    // observing other changes and replacing the destination via rename.
    let result = written.and_then(|()| {
        if let Some(expected) = expected {
            expected.verify(path)?;
        }
        fs::rename(&tmp, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map(|()| updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestFile(PathBuf);

    impl TestFile {
        fn new(initial: &str) -> Self {
            let base = std::env::temp_dir();
            let path = (0..10)
                .find_map(|id| {
                    let path = base.join(format!(
                        "jade-editor-save-{}-{}-{id}.md",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_nanos()
                    ));
                    let mut f = OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(&path)
                        .ok()?;
                    f.write_all(initial.as_bytes()).unwrap();
                    Some(path)
                })
                .expect("reserve a test file");
            Self(path)
        }
    }

    impl Drop for TestFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn draft(original: &str) -> Editor {
        let mut editor = Editor::new(original.into());
        let at = editor.source().len();
        editor
            .set_selection(jade_markdown::editor::Selection::caret(at))
            .unwrap();
        assert!(editor.insert_source("未保存 🍎  ").unwrap());
        assert!(editor.is_dirty());
        editor
    }

    #[test]
    fn discard_and_cancel_never_call_the_writer_or_clear_edits() {
        let editor = draft("original\r\n");
        assert!(UnsavedChoice::Discard.may_leave(|| panic!("discard must not save")));
        assert!(!UnsavedChoice::Cancel.may_leave(|| panic!("cancel must not save")));
        assert!(!UnsavedChoice::Save.may_leave(|| false)); // Save As picker cancelled.
        assert!(editor.is_dirty());
        assert_eq!(editor.source(), "original\r\n未保存 🍎  ");
    }

    #[test]
    fn save_decision_continues_only_after_the_guarded_bytes_are_persisted() {
        let original = "\u{feff}# Title\r\n";
        let file = TestFile::new(original);
        let version = FileVersion::from_bytes(original.as_bytes()).unwrap();
        let mut editor = draft(original);
        assert!(UnsavedChoice::Save.may_leave(|| save_document(
            &mut editor,
            &file.0,
            Some(version)
        )
        .is_ok()));
        assert!(!editor.is_dirty());
        assert_eq!(fs::read(&file.0).unwrap(), editor.source().as_bytes());

        let picked = TestFile::new("");
        let mut untitled = draft("# Untitled\r\n");
        assert!(
            UnsavedChoice::Save.may_leave(|| save_document(&mut untitled, &picked.0, None).is_ok())
        );
        assert!(!untitled.is_dirty());
        assert_eq!(fs::read(&picked.0).unwrap(), untitled.source().as_bytes());
    }

    #[test]
    fn conflict_or_io_error_blocks_leaving_and_preserves_the_buffer() {
        let original = "first\r\n";
        let file = TestFile::new(original);
        let version = FileVersion::from_bytes(original.as_bytes()).unwrap();
        let mut editor = draft(original);
        let selection = editor.selection();
        let revision = editor.revision();
        fs::write(&file.0, "other\r\n").unwrap();
        assert!(!UnsavedChoice::Save.may_leave(|| save_document(
            &mut editor,
            &file.0,
            Some(version)
        )
        .is_ok()));
        assert_eq!(fs::read(&file.0).unwrap(), b"other\r\n");

        let invalid_destination = file.0.join("cannot-write-through-a-file.md");
        assert!(!UnsavedChoice::Save.may_leave(|| save_document(
            &mut editor,
            &invalid_destination,
            None
        )
        .is_ok()));
        assert!(editor.is_dirty());
        assert_eq!(editor.selection(), selection);
        assert_eq!(editor.revision(), revision);
        assert_eq!(editor.source(), "first\r\n未保存 🍎  ");
    }

    #[test]
    fn modified_file_is_not_overwritten_even_with_same_length() {
        let opened = "first\r\n";
        let file = TestFile::new(opened);
        let version = FileVersion::from_bytes(opened.as_bytes()).unwrap();
        fs::write(&file.0, "other\r\n").unwrap();
        assert!(save_checked(&file.0, "my local edits", Some(version)).is_err());
        assert_eq!(fs::read(&file.0).unwrap(), b"other\r\n");
    }

    #[test]
    fn deleted_file_stays_deleted_and_edits_can_be_saved_to_a_copy() {
        let opened = "original";
        let file = TestFile::new(opened);
        let version = FileVersion::from_bytes(opened.as_bytes()).unwrap();
        fs::remove_file(&file.0).unwrap();
        assert!(save_checked(&file.0, "my local edits", Some(version)).is_err());
        assert!(!file.0.exists());

        let copy = TestFile::new("");
        save_checked(&copy.0, "my local edits", None).unwrap();
        assert_eq!(fs::read(&copy.0).unwrap(), b"my local edits");
    }

    #[test]
    fn successful_save_is_byte_exact_and_returns_the_new_baseline() {
        let opened = "\u{feff}# Jade\r\n";
        let file = TestFile::new(opened);
        let version = FileVersion::from_bytes(opened.as_bytes()).unwrap();
        let edited = "\u{feff}# Jade 🍎\r\nbar  \n\t";
        let updated = save_checked(&file.0, edited, Some(version)).unwrap();
        assert_ne!(updated, version);
        assert_eq!(fs::read(&file.0).unwrap(), edited.as_bytes());
        save_checked(&file.0, opened, Some(updated)).unwrap();
        assert_eq!(fs::read(&file.0).unwrap(), opened.as_bytes());
    }
}
