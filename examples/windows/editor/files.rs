//! The demo host owns file dialogs and atomic publication of edited UTF-8 bytes.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

pub fn open_dialog() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Markdown", &["md", "markdown", "txt"])
        .pick_file()
}
pub fn save_dialog(path: Option<&Path>) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Markdown", &["md", "markdown"])
        .set_file_name(
            path.and_then(Path::file_name)
                .and_then(|x| x.to_str())
                .unwrap_or("untitled.md"),
        )
        .save_file()
}

pub fn save(path: &Path, text: &str) -> io::Result<()> {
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
    let result = written.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
