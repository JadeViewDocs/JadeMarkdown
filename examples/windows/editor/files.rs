//! The demo host owns file dialogs and atomic publication of edited UTF-8 bytes.
use jade_markdown::editor::Editor;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData,
};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FileIdInfo, GetFileInformationByHandleEx, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    ReplaceFileW,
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
struct FileVersion {
    len: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    volume: u64,
    id: [u8; 16],
}

impl FileIdentity {
    fn of(file: &File) -> io::Result<Self> {
        let mut info = FILE_ID_INFO::default();
        // Query the same handle used to read or publish these bytes.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            volume: info.VolumeSerialNumber,
            id: info.FileId.Identifier,
        })
    }

    fn at(path: &Path) -> io::Result<Option<Self>> {
        match OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .open(path)
        {
            Ok(file) => Self::of(&file).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileSnapshot {
    version: FileVersion,
    identity: FileIdentity,
}

impl FileSnapshot {
    pub(super) fn read(path: &Path) -> io::Result<(Vec<u8>, Self)> {
        let mut file = File::open(path)?;
        let identity = FileIdentity::of(&file)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let version = FileVersion::from_bytes(&bytes)?;
        Ok((bytes, Self { version, identity }))
    }

    fn matches_path(self, current: &Path, destination: &Path) -> io::Result<bool> {
        if current == destination {
            return Ok(true);
        }
        let same = match FileIdentity::at(destination)? {
            Some(destination) => {
                // An alias can name either the opened identity (hardlink) or
                // a new identity since published at the original path.
                destination == self.identity || FileIdentity::at(current)? == Some(destination)
            }
            None => {
                current.file_name() == destination.file_name()
                    && directory(current)
                        .is_ok_and(|dir| Some(dir.as_path()) == destination.parent())
            }
        };
        Ok(same)
    }

    fn open_destination(path: &Path) -> io::Result<Option<File>> {
        let file = match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !file.metadata()?.is_file() {
            return Err(io::Error::other(
                "不能直接覆盖链接或特殊文件，请另存为其他文件。",
            ));
        }
        Ok(Some(file))
    }

    fn observe(path: &Path) -> io::Result<Option<Self>> {
        Self::open_destination(path)?
            .map(|file| {
                Ok(Self {
                    identity: FileIdentity::of(&file)?,
                    version: FileVersion::from_reader(file)?,
                })
            })
            .transpose()
    }

    fn verify(self, path: &Path) -> io::Result<()> {
        let file = Self::open_destination(path)?.ok_or_else(save_conflict)?;
        if FileIdentity::of(&file)? != self.identity
            || file.metadata()?.len() != self.version.len
            || FileVersion::from_reader(file.take(self.version.len.saturating_add(1)))?
                != self.version
        {
            return Err(save_conflict());
        }
        Ok(())
    }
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
}

fn save_conflict() -> io::Error {
    io::Error::other("文件已在其他地方修改或删除。未覆盖，请另存为其他文件。")
}

fn directory(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(
        path.parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(".")),
    )
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide_path(from), wide_path(to));
    // No REPLACE_EXISTING: a new file that appeared after the picker is protected.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct SaveTarget {
    path: PathBuf,
    expected: Option<FileSnapshot>,
}

impl SaveTarget {
    fn prepare(path: &Path, current: Option<(&Path, FileSnapshot)>) -> io::Result<Self> {
        let name = path
            .file_name()
            .filter(|name| !name.encode_wide().any(|unit| matches!(unit, 0 | 58)))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "无效的保存文件名"))?;
        // Resolve directory aliases once without following a final file link.
        let path = directory(path)?.join(name);
        let expected = match current {
            Some((current, snapshot)) if snapshot.matches_path(current, &path)? => Some(snapshot),
            _ => FileSnapshot::observe(&path)?,
        };
        Ok(Self { path, expected })
    }

    fn publish(&self, pending: &Path, backup: &Path) -> io::Result<()> {
        let Some(expected) = self.expected else {
            return move_new(pending, &self.path);
        };
        // Late identity + content check narrows but does not eliminate the
        // window before ReplaceFile: Win32 has no compare-and-replace by ID.
        expected.verify(&self.path)?;
        let (to, new, old) = (wide_path(&self.path), wide_path(pending), wide_path(backup));
        // Do not ignore merge/ACL errors. The backup also protects the old
        // bytes from ReplaceFile's documented partial-failure cases.
        if unsafe { ReplaceFileW(to.as_ptr(), new.as_ptr(), old.as_ptr(), 0, null(), null()) } == 0
        {
            let error = io::Error::last_os_error();
            if backup.exists() && move_new(backup, &self.path).is_err() {
                return Err(io::Error::other(format!(
                    "保存失败：{error}。原文件恢复副本：{}",
                    backup.display(),
                )));
            }
            return Err(error);
        }
        let _ = fs::remove_file(backup);
        Ok(())
    }

    fn write_editor(self, editor: &mut Editor) -> io::Result<FileSnapshot> {
        let saved = self.write(editor.source())?;
        editor.mark_saved();
        Ok(saved)
    }

    fn write(self, text: &str) -> io::Result<FileSnapshot> {
        let version = FileVersion::from_bytes(text.as_bytes())?;
        let parent = self.path.parent().expect("prepared save path");
        static SEQUENCE: AtomicUsize = AtomicUsize::new(1);
        let scratch = (0..8)
            .find_map(|_| {
                let path = parent.join(format!(
                    ".jademarkdown-{}-{}.tmp",
                    std::process::id(),
                    SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => Some(Ok(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                    Err(error) => Some(Err(error)),
                }
            })
            .ok_or_else(|| io::Error::other("No unused adjacent save path."))??;
        let pending = scratch.join("pending.md");
        let backup = scratch.join("original.md");
        let result = (|| {
            let mut file = OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .open(&pending)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            let identity = FileIdentity::of(&file)?;
            drop(file);
            self.publish(&pending, &backup)?;
            Ok(FileSnapshot { version, identity })
        })();
        let _ = fs::remove_file(&pending);
        // Non-recursive cleanup leaves any retained recovery copy in place.
        let _ = fs::remove_dir(&scratch);
        result
    }
}

#[cfg(test)]
pub fn save(path: &Path, text: &str) -> io::Result<()> {
    SaveTarget::prepare(path, None)?.write(text).map(|_| ())
}

pub(super) fn save_document(
    editor: &mut Editor,
    path: &Path,
    current: Option<(&Path, FileSnapshot)>,
) -> io::Result<FileSnapshot> {
    SaveTarget::prepare(path, current)?.write_editor(editor)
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
        let snapshot = FileSnapshot::read(&file.0).unwrap().1;
        let mut editor = draft(original);
        assert!(
            UnsavedChoice::Save.may_leave(|| save_document(
                &mut editor,
                &file.0,
                Some((&file.0, snapshot))
            )
            .is_ok())
        );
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
        let snapshot = FileSnapshot::read(&file.0).unwrap().1;
        let mut editor = draft(original);
        let selection = editor.selection();
        let revision = editor.revision();
        fs::write(&file.0, "other\r\n").unwrap();
        assert!(
            !UnsavedChoice::Save.may_leave(|| save_document(
                &mut editor,
                &file.0,
                Some((&file.0, snapshot))
            )
            .is_ok())
        );
        assert_eq!(fs::read(&file.0).unwrap(), b"other\r\n");

        let invalid_destination = file.0.join("cannot-write-through-a-file.md");
        assert!(
            !UnsavedChoice::Save.may_leave(|| save_document(
                &mut editor,
                &invalid_destination,
                None
            )
            .is_ok())
        );
        assert!(editor.is_dirty());
        assert_eq!(editor.selection(), selection);
        assert_eq!(editor.revision(), revision);
        assert_eq!(editor.source(), "first\r\n未保存 🍎  ");
    }

    #[test]
    fn modified_file_is_not_overwritten_even_with_same_length() {
        let opened = "first\r\n";
        let file = TestFile::new(opened);
        let snapshot = FileSnapshot::read(&file.0).unwrap().1;
        fs::write(&file.0, "other\r\n").unwrap();
        assert!(
            SaveTarget::prepare(&file.0, Some((&file.0, snapshot)))
                .unwrap()
                .write("my local edits")
                .is_err()
        );
        assert_eq!(fs::read(&file.0).unwrap(), b"other\r\n");
    }

    #[test]
    fn deleted_file_stays_deleted_and_edits_can_be_saved_to_a_copy() {
        let opened = "original";
        let file = TestFile::new(opened);
        let snapshot = FileSnapshot::read(&file.0).unwrap().1;
        fs::remove_file(&file.0).unwrap();
        assert!(
            SaveTarget::prepare(&file.0, Some((&file.0, snapshot)))
                .unwrap()
                .write("my local edits")
                .is_err()
        );
        assert!(!file.0.exists());

        let copy = TestFile::new("");
        SaveTarget::prepare(&copy.0, None)
            .unwrap()
            .write("my local edits")
            .unwrap();
        assert_eq!(fs::read(&copy.0).unwrap(), b"my local edits");
    }

    #[test]
    fn successful_save_is_byte_exact_and_returns_the_new_baseline() {
        let opened = "\u{feff}# Jade\r\n";
        let file = TestFile::new(opened);
        let snapshot = FileSnapshot::read(&file.0).unwrap().1;
        let edited = "\u{feff}# Jade 🍎\r\nbar  \n\t";
        let updated = SaveTarget::prepare(&file.0, Some((&file.0, snapshot)))
            .unwrap()
            .write(edited)
            .unwrap();
        assert_ne!(updated.version, snapshot.version);
        assert_eq!(fs::read(&file.0).unwrap(), edited.as_bytes());
        SaveTarget::prepare(&file.0, Some((&file.0, updated)))
            .unwrap()
            .write(opened)
            .unwrap();
        assert_eq!(fs::read(&file.0).unwrap(), opened.as_bytes());
    }
    struct DestinationFixture(PathBuf);

    impl DestinationFixture {
        fn new() -> Self {
            let reserved = TestFile::new("");
            let path = reserved.0.with_extension("dir");
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn file(&self) -> PathBuf {
            self.0.join("destination.md")
        }

        fn no_scratch(&self) {
            assert!(
                fs::read_dir(&self.0).unwrap().all(|entry| {
                    !entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".jademarkdown-")
                }),
                "a routine conflict or success must remove the staging directory"
            );
        }
    }

    impl Drop for DestinationFixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.file());
            let _ = fs::remove_file(self.0.join("replacement.md"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn prepared_save_as_never_clobbers_a_new_or_changed_destination() {
        let fixture = DestinationFixture::new();
        let path = fixture.file();
        let mut editor = draft("source\r\n");
        let state = editor.state();

        let missing = SaveTarget::prepare(&path, None).unwrap();
        fs::write(&path, "external").unwrap();
        assert!(missing.write_editor(&mut editor).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external");

        let chosen = SaveTarget::prepare(&path, None).unwrap();
        fs::write(&path, "modified").unwrap(); // same byte length
        assert!(chosen.write_editor(&mut editor).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"modified");

        let chosen = SaveTarget::prepare(&path, None).unwrap();
        let replacement = fixture.0.join("replacement.md");
        fs::write(&replacement, "modified").unwrap(); // same bytes, different file ID
        fs::rename(replacement, &path).unwrap();
        assert!(chosen.write_editor(&mut editor).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"modified");

        let chosen = SaveTarget::prepare(&path, None).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(chosen.write_editor(&mut editor).is_err());
        assert!(!path.exists());
        assert_eq!(editor.state(), state);
        assert!(editor.can_undo());
        fixture.no_scratch();
    }

    #[test]
    fn replacement_preserves_ntfs_streams_and_sharing_failure_keeps_both_versions() {
        let fixture = DestinationFixture::new();
        let path = fixture.file();
        let stream = fixture.0.join("destination.md:jade-test-stream");
        fs::write(&path, b"original\r\n").unwrap();
        fs::write(&stream, b"metadata").unwrap();
        let chosen = SaveTarget::prepare(&path, None).unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ) // allows verification, denies ReplaceFile's DELETE access
            .open(&path)
            .unwrap();
        let mut editor = draft("source\r\n");
        let state = editor.state();
        assert!(chosen.write_editor(&mut editor).is_err());
        assert_eq!(editor.state(), state);
        assert_eq!(fs::read(&path).unwrap(), b"original\r\n");
        assert_eq!(fs::read(&stream).unwrap(), b"metadata");
        drop(lock);
        fixture.no_scratch();

        let updated = save_document(&mut editor, &path, None).unwrap();
        assert_eq!(FileSnapshot::read(&path).unwrap().1, updated);
        assert_eq!(fs::read(&path).unwrap(), editor.source().as_bytes());
        assert_eq!(fs::read(&stream).unwrap(), b"metadata");
        assert!(!editor.is_dirty());
        fixture.no_scratch();
    }
}
