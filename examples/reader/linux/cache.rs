//! Linux reader's opt-in disk worker. The render queue receives only validated
//! numeric bounds; no disk or hashing happens before the first paint.
use jade_markdown::{
    file_cache::{CacheConfig, CacheKey, CacheMode, CacheTicket, FileCache},
    navigation::NavigationIndex,
    Theme,
};
use std::{
    io,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
};

#[derive(Default)]
pub(super) struct Options {
    pub directory: Option<PathBuf>,
    pub mode: CacheMode,
    pub font_key: Option<String>,
}

/// Keep the immutable parsed input only until the background hash is known.
/// Resizing reuses the hash, rather than keeping another full document copy.
pub(super) struct Source {
    pending: Mutex<Option<String>>,
    fingerprint: OnceLock<[u8; 16]>,
    blocks: usize,
}

impl Source {
    pub fn new(text: String, blocks: usize) -> Arc<Self> {
        Arc::new(Self {
            pending: Mutex::new(Some(text)),
            fingerprint: OnceLock::new(),
            blocks,
        })
    }

    fn hash(&self) -> [u8; 16] {
        *self.fingerprint.get_or_init(|| {
            let bytes = self.pending.lock().unwrap().take().unwrap();
            md5::compute(bytes.as_bytes()).0
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Geometry {
    pub width: f32,
    pub dpi: f32,
    pub zoom: f32,
}

pub(super) struct Session {
    store: FileCache,
    mode: CacheMode,
    font: String,
    work: WorkQueue,
    geometry: Option<Geometry>,
    phase: Phase,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Reading(u64),
    CanWrite(CacheKey),
    Done,
}

enum Operation {
    Read(Arc<Source>, Geometry, [u8; 16]),
    Write(CacheKey, NavigationIndex),
}

struct Request {
    serial: u64,
    ticket: CacheTicket,
    op: Operation,
}

#[derive(Default)]
struct Shared {
    serial: AtomicU64,
    request: Mutex<Option<Request>>,
    result: Mutex<Option<(u64, Option<CacheKey>, Option<NavigationIndex>)>>,
}

struct WorkQueue {
    state: Arc<Shared>,
    wake: mpsc::SyncSender<()>,
}

impl Session {
    pub fn new(options: Options, ready: impl Fn() + Send + 'static) -> io::Result<Option<Self>> {
        let Some(font) = options.font_key.filter(|key| !key.is_empty()) else {
            return Ok(None);
        };
        if options.mode == CacheMode::Disabled || options.directory.is_none() {
            return Ok(None);
        }
        let store = FileCache::default();
        store.configure(CacheConfig {
            directory: options.directory,
            mode: options.mode,
            ..Default::default()
        })?;
        Ok(Some(Self {
            store,
            mode: options.mode,
            font,
            work: WorkQueue::new(ready)?,
            geometry: None,
            phase: Phase::Idle,
        }))
    }

    pub fn reset(&mut self) {
        self.store.set_mode(CacheMode::Disabled); // The ticket cancels stale I/O admission.
        self.work.cancel();
        self.store.set_mode(self.mode);
        self.geometry = None;
        self.phase = Phase::Idle;
    }

    // Invalidates a previous geometry without doing I/O or queuing a hash.
    pub fn check_geometry(&mut self, geometry: Geometry) {
        if self.geometry.is_some_and(|last| last != geometry) {
            self.reset();
        }
    }

    pub fn schedule_read(&mut self, source: Arc<Source>, geometry: Geometry, theme: &Theme) {
        if self.geometry == Some(geometry) {
            return;
        }
        self.reset();
        let Some(ticket) = self.store.ticket() else {
            return;
        };
        let env = environment(geometry, &self.font, theme);
        let serial = self
            .work
            .put(ticket, Operation::Read(source, geometry, env));
        self.geometry = Some(geometry);
        self.phase = Phase::Reading(serial);
    }

    pub fn take_hint(&mut self) -> Option<NavigationIndex> {
        let Phase::Reading(expected) = self.phase else {
            return None;
        };
        let (serial, key, hint) = self.work.state.result.lock().unwrap().take()?;
        if serial != expected || serial != self.work.state.serial.load(Ordering::Acquire) {
            return None;
        }
        self.phase = if self.mode == CacheMode::ReadWrite && hint.is_none() {
            key.map_or(Phase::Done, Phase::CanWrite)
        } else {
            Phase::Done
        };
        hint
    }

    pub fn waiting_for_index(&self) -> bool {
        matches!(self.phase, Phase::CanWrite(_))
    }

    pub fn schedule_write(&mut self, index: Option<NavigationIndex>) {
        let Phase::CanWrite(key) = self.phase else {
            return;
        };
        self.phase = Phase::Done;
        if let (Some(ticket), Some(index)) = (self.store.ticket(), index) {
            self.work.put(ticket, Operation::Write(key, index));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.store.set_mode(CacheMode::Disabled);
        self.work.cancel();
    }
}

fn environment(geometry: Geometry, fonts: &str, theme: &Theme) -> [u8; 16] {
    let config = format!(
        "linux-reader-nav-v1/jade:{}/skia:0.159.0/arch:{}/html:default/dpi:{:08x}/zoom:{:08x}/fonts:{fonts:?}/theme:{theme:?}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH,
        geometry.dpi.to_bits(),
        geometry.zoom.to_bits()
    );
    md5::compute(config.as_bytes()).0
}

impl WorkQueue {
    fn new(notify: impl Fn() + Send + 'static) -> io::Result<Self> {
        let state = Arc::new(Shared::default());
        let worker = state.clone();
        let (wake, recv) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("jade-linux-nav-cache".into())
            .spawn(move || {
                while recv.recv().is_ok() {
                    let request = worker.request.lock().unwrap().take();
                    let Some(Request { serial, ticket, op }) = request else {
                        continue;
                    };
                    let current =
                        || worker.serial.load(Ordering::Acquire) == serial && ticket.is_current();
                    if !current() {
                        continue;
                    }
                    match op {
                        Operation::Read(source, geometry, environment) => {
                            let key = CacheKey::new(source.hash(), environment, geometry.width);
                            if !current() {
                                continue;
                            }
                            let hint = key
                                .and_then(|key| ticket.read(key).ok().flatten())
                                .filter(|index| index.len() == source.blocks);
                            let mut result = worker.result.lock().unwrap();
                            if current() {
                                *result = Some((serial, key, hint));
                                drop(result);
                                notify();
                            }
                        }
                        Operation::Write(key, index) => {
                            let _ = ticket.write(key, &index);
                        }
                    }
                }
            })?;
        Ok(Self { state, wake })
    }

    fn put(&self, ticket: CacheTicket, op: Operation) -> u64 {
        let serial = self
            .state
            .serial
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        *self.state.request.lock().unwrap() = Some(Request { serial, ticket, op });
        let _ = self.wake.try_send(());
        serial
    }

    fn cancel(&self) {
        self.state.serial.fetch_add(1, Ordering::AcqRel);
        self.state.request.lock().unwrap().take();
        self.state.result.lock().unwrap().take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::page::Page;
    use jade_markdown::Renderer;
    use std::time::{Duration, Instant};

    #[test]
    fn positioned_reopen_reuses_verified_bounds_but_wrong_width_or_text_misses() {
        let dir = std::env::temp_dir().join(format!(
            "jade-linux-nav-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let markdown = dir.join("sample.md");
        let text = (0..800)
            .map(|row| format!("Row {row:04}: {}\n\n", "文本 source words. ".repeat(7)))
            .collect::<String>();
        std::fs::write(&markdown, &text).unwrap();
        let theme = Theme::dark();
        let renderer = Renderer::default();
        let geometry = Geometry {
            width: 900.0,
            dpi: 1.0,
            zoom: 1.0,
        };
        let options = |mode| Options {
            directory: Some(dir.join("coords")),
            mode,
            font_key: Some("known-fixture-fonts".into()),
        };
        let (notify, ready) = mpsc::channel();
        let mut writer = Session::new(options(CacheMode::ReadWrite), move || {
            let _ = notify.send(());
        })
        .unwrap()
        .unwrap();
        let mut page = Page::open(&markdown, true).unwrap();
        page.fit(&renderer, &theme, [900.0, 680.0]);
        writer.schedule_read(page.cache_source().unwrap(), geometry, &theme);
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(writer.take_hint().is_none());
        assert!(writer.waiting_for_index());
        while page.advance(&renderer, &theme).0 {}
        let index = page.navigation_index().unwrap();
        let y = index.block_bounds(316).unwrap().start + 3.0;
        assert_eq!(index.encode().len(), 800 * 8 + 20);
        writer.schedule_write(Some(index));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !std::fs::read_dir(dir.join("coords")).is_ok_and(|entries| {
            entries
                .filter_map(Result::ok)
                .any(|e| e.path().extension().is_some_and(|e| e == "bin"))
        }) {
            assert!(Instant::now() < deadline, "cache write did not publish");
            std::thread::sleep(Duration::from_millis(10));
        }
        let (notify, ready) = mpsc::channel();
        let mut reader = Session::new(options(CacheMode::ReadOnly), move || {
            let _ = notify.send(());
        })
        .unwrap()
        .unwrap();
        let mut reopened = Page::open(&markdown, true).unwrap();
        reopened.position_at(Some(y));
        reopened.fit(&renderer, &theme, [900.0, 680.0]);
        assert!(!reopened.settled());
        reader.schedule_read(reopened.cache_source().unwrap(), geometry, &theme);
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        reopened.accept_hint(
            reader.take_hint().expect("persisted bounds"),
            &renderer,
            &theme,
        );
        let source_block = |p: &Page| {
            let view = p.view().unwrap();
            view.first + view.layout.block_at(view.scroll)
        };
        assert_eq!(source_block(&reopened), 316);
        assert!(
            !reopened.settled(),
            "bounded view must precede full indexing"
        );
        let hot = reopened.view().unwrap();
        assert!(hot.layout.block_top(64).is_none());
        reopened.scroll(-400.0, &renderer, &theme);
        let after_scroll = source_block(&reopened);
        assert!(after_scroll < 316);
        while reopened.advance(&renderer, &theme).0 {}
        assert_eq!(source_block(&reopened), after_scroll);

        let source = reopened.cache_source().unwrap();
        assert!(
            source.pending.lock().unwrap().is_none(),
            "do not retain raw source after hash"
        );
        reader.schedule_read(
            source,
            Geometry {
                width: 903.0,
                ..geometry
            },
            &theme,
        );
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(reader.take_hint().is_none(), "different width");
        std::fs::write(&markdown, text.replace("Row 0316", "Row 5316")).unwrap();
        let changed = Page::open(&markdown, true).unwrap();
        reader.schedule_read(changed.cache_source().unwrap(), geometry, &theme);
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            reader.take_hint().is_none(),
            "same-length source edit is not a hit"
        );
    }
}
