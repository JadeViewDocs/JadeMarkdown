use jade_markdown::{
    file_cache::{CacheConfig, CacheKey, CacheMode, CachePolicy, FileCache},
    navigation::NavigationIndex,
    ReaderDocument, Renderer, Theme,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jade-nav-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        // Only this test's uniquely-created root and immediate children.
        fn clean(dir: &Path) {
            if let Ok(items) = fs::read_dir(dir) {
                for item in items.flatten() {
                    if item.file_type().is_ok_and(|ty| ty.is_file()) {
                        let _ = fs::remove_file(item.path());
                    }
                }
            }
            let _ = fs::remove_dir(dir);
        }
        clean(&self.cache().join("nested"));
        clean(&self.cache());
        clean(&self.0);
    }
}

fn key(id: u8, width: f32) -> CacheKey {
    CacheKey::new([id; 16], [9; 16], width).unwrap()
}

fn index() -> NavigationIndex {
    Renderer::default()
        .layout_reader(
            &ReaderDocument::parse("# Heading\n\nA paragraph.\n\n## Next\n\nA link."),
            None,
            444.,
            &Theme::dark(),
        )
        .navigation_index()
        .unwrap()
}

fn configured(dir: &Dir, policy: CachePolicy) -> FileCache {
    let cache = FileCache::default();
    cache
        .configure(CacheConfig {
            directory: Some(dir.cache()),
            mode: CacheMode::ReadWrite,
            policy,
        })
        .unwrap();
    cache
}

fn entries(dir: &Dir) -> Vec<PathBuf> {
    fs::read_dir(dir.cache())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "bin"))
        .collect()
}

#[test]
fn only_complete_image_free_layout_exports_navigation() {
    let r = Renderer::default();
    let d = Arc::new(ReaderDocument::parse(&"# Row\n\nhello\n\n".repeat(400)));
    let theme = Theme::dark();
    let mut job = r.start_layout_job(d.clone(), None, 444., theme.clone());
    assert!(r.layout_job_through(&mut job, 300.).is_none());
    assert!(job.measured().unwrap().navigation_index().is_none());
    assert!(r
        .layout_reader_window(&d, None, 444., &theme, 0..1)
        .navigation_index()
        .is_none());
    let finished = r.advance_layout_job(&mut job, Duration::MAX).unwrap();
    let actual = finished.navigation_index().unwrap();
    let expected = r
        .layout_reader(&d, None, 444., &theme)
        .navigation_index()
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), d.navigation_block_count().unwrap());
    let images = ReaderDocument::parse("![test](absent.png)");
    assert!(images.navigation_block_count().is_none());
    assert!(r
        .layout_reader(&images, None, 444., &theme)
        .navigation_index()
        .is_none());
}

#[test]
fn disabled_and_readonly_do_not_create_or_touch_a_directory() {
    let dir = Dir::new();
    let cache = FileCache::default();
    cache.set_directory(Some(dir.cache())).unwrap();
    assert!(cache.ticket().is_none());
    assert!(!dir.cache().exists());
    cache.set_mode(CacheMode::ReadOnly);
    let ticket = cache.ticket().unwrap();
    assert!(ticket.read(key(1, 400.)).unwrap().is_none());
    assert!(!ticket.write(key(1, 400.), &index()).unwrap());
    ticket.prune().unwrap();
    assert!(!dir.cache().exists());
    assert!(cache.set_directory(Some("relative".into())).is_err());
    assert!(ticket.is_current());
}

#[test]
fn verifies_key_corruption_and_changes_configuration_without_migration() {
    let dir = Dir::new();
    let cache = configured(&dir, CachePolicy::default());
    let old = cache.ticket().unwrap();
    let coords = index();
    let original = key(7, 444.);
    assert!(old.write(original, &coords).unwrap());
    assert_eq!(old.read(original).unwrap(), Some(coords.clone()));
    assert!(old.read(key(8, 444.)).unwrap().is_none());
    assert!(old.read(key(7, 445.)).unwrap().is_none());
    assert!(old
        .read(CacheKey::new([7; 16], [10; 16], 444.).unwrap())
        .unwrap()
        .is_none());

    let path = entries(&dir).pop().unwrap();
    let mut bad = fs::read(&path).unwrap();
    *bad.last_mut().unwrap() ^= 1;
    fs::write(&path, bad).unwrap();
    assert_eq!(
        old.read(original).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(old.write(original, &coords).unwrap());

    let new_path = dir.0.join("elsewhere");
    cache.set_directory(Some(new_path.clone())).unwrap();
    assert!(!old.is_current());
    assert!(!old.write(original, &coords).unwrap());
    assert!(old.read(original).unwrap().is_none());
    old.prune().unwrap();
    assert!(path.is_file());
    cache.set_mode(CacheMode::Disabled);
    assert!(cache.ticket().is_none());
    assert!(!new_path.exists());
}

#[test]
fn prunes_only_managed_regular_files_within_time_entry_and_width_budgets() {
    let dir = Dir::new();
    let cache = configured(
        &dir,
        CachePolicy {
            max_entries: 3,
            max_age: Duration::from_secs(60 * 60),
            ..CachePolicy::default()
        },
    );
    let ticket = cache.ticket().unwrap();
    let coords = index();
    let old = key(1, 444.);
    ticket.write(old, &coords).unwrap();
    let first = entries(&dir).pop().unwrap();
    let now = SystemTime::now();
    fs::OpenOptions::new()
        .write(true)
        .open(&first)
        .unwrap()
        .set_modified(now - Duration::from_secs(100))
        .unwrap();
    ticket.write(key(1, 445.), &coords).unwrap();
    ticket.write(key(1, 446.), &coords).unwrap();
    assert!(ticket.read(old).unwrap().is_none());
    assert!(ticket.read(key(1, 445.)).unwrap().is_some());
    ticket.write(key(2, 444.), &coords).unwrap();
    ticket.write(key(3, 444.), &coords).unwrap();
    assert_eq!(entries(&dir).len(), 3);
    let one = entries(&dir).pop().unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&one)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(86_400))
        .unwrap();
    fs::write(dir.cache().join("do-not-delete.bin"), "personal").unwrap();
    fs::create_dir(dir.cache().join("nested")).unwrap();
    fs::write(
        dir.cache().join("nested/jmd-nav-v1-aa-ff-bb.tmp"),
        "personal",
    )
    .unwrap();
    fs::write(
        dir.cache().join("jmd-nav-v1-aa-ff-bb.tmp"),
        "abandoned stage",
    )
    .unwrap();
    cache.set_mode(CacheMode::ReadOnly);
    cache.ticket().unwrap().prune().unwrap();
    assert!(
        one.is_file(),
        "read-only prune cannot touch expired entries"
    );
    cache.set_mode(CacheMode::ReadWrite);
    cache.ticket().unwrap().prune().unwrap();
    assert!(!one.exists());
    assert!(dir.cache().join("do-not-delete.bin").is_file());
    assert!(dir.cache().join("nested/jmd-nav-v1-aa-ff-bb.tmp").is_file());
    assert!(!dir.cache().join("jmd-nav-v1-aa-ff-bb.tmp").exists());
}

#[test]
fn contention_skips_write_and_oversize_stays_off_disk() {
    let dir = Dir::new();
    let cache = configured(&dir, CachePolicy::default());
    let ticket = cache.ticket().unwrap();
    let coords = index();
    assert!(ticket.write(key(1, 444.), &coords).unwrap());
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.cache().join("jmd-nav-v1.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let other = configured(&dir, CachePolicy::default()).ticket().unwrap();
    assert_eq!(
        other.write(key(2, 444.), &coords).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(other.read(key(1, 444.)).unwrap(), Some(coords.clone()));
    drop(lock);
    assert_eq!(entries(&dir).len(), 1);

    let tiny = configured(
        &dir,
        CachePolicy {
            max_entry_bytes: 32,
            ..CachePolicy::default()
        },
    );
    assert!(!tiny.ticket().unwrap().write(key(2, 444.), &coords).unwrap());
    assert_eq!(entries(&dir).len(), 1);
}

#[cfg(windows)]
#[test]
fn windows_replace_failure_preserves_previous_snapshot() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Dir::new();
    let ticket = configured(&dir, CachePolicy::default()).ticket().unwrap();
    let coords = index();
    let primary = key(4, 444.);
    assert!(ticket.write(primary, &coords).unwrap());
    let file = entries(&dir).pop().unwrap();
    let protected = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&file)
        .unwrap();
    let replacement = Renderer::default()
        .layout_reader(
            &ReaderDocument::parse("Replacement"),
            None,
            444.,
            &Theme::dark(),
        )
        .navigation_index()
        .unwrap();
    assert!(ticket.write(primary, &replacement).is_err());
    drop(protected);
    assert_eq!(ticket.read(primary).unwrap(), Some(coords));
    assert!(ticket.write(primary, &replacement).unwrap());
    assert_eq!(ticket.read(primary).unwrap(), Some(replacement));
}
