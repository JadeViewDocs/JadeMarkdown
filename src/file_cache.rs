//! Optional host-owned storage for navigation hints. Nothing runs or touches the
//! filesystem until a host configures a directory, selects a mode, and uses a ticket.
mod pruning;
mod storage;

use crate::navigation::{NavigationIndex, MAX_ENTRY_BYTES};
use std::{
    io,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const MAX_WIDTHS: usize = 2;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CacheMode {
    #[default]
    Disabled,
    ReadOnly,
    ReadWrite,
}

/// The defaults are also the hard ceilings. A host may lower any of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CachePolicy {
    pub max_bytes: u64,
    pub max_entries: usize,
    pub max_entry_bytes: usize,
    pub max_age: Duration,
    pub widths_per_content: usize,
}

impl Default for CachePolicy {
    fn default() -> Self {
        Self {
            max_bytes: MAX_BYTES,
            max_entries: MAX_ENTRIES,
            max_entry_bytes: MAX_ENTRY_BYTES,
            max_age: MAX_AGE,
            widths_per_content: MAX_WIDTHS,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CacheConfig {
    /// Absolute, dedicated directory; never traversed recursively.
    pub directory: Option<PathBuf>,
    pub mode: CacheMode,
    pub policy: CachePolicy,
}

/// A content fingerprint plus a layout-environment fingerprint and exact layout
/// width. MD5 is suitable for accidental-change detection, not authentication.
/// The caller must include the parser, renderer, options, typography, font
/// environment and DPI (or other coordinate scale) in the environment fingerprint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheKey {
    content: [u8; 16],
    environment: [u8; 16],
    width: u32,
}

impl CacheKey {
    pub fn new(content: [u8; 16], environment: [u8; 16], width: f32) -> Option<Self> {
        (96.0..=8192.0).contains(&width).then_some(Self {
            content,
            environment,
            width: width.to_bits(),
        })
    }
}

#[derive(Default)]
struct State {
    config: Mutex<CacheConfig>,
    revision: AtomicU64,
}

/// Shared configuration, not a queue or background service.
///
/// Configuration changes immediately invalidate older tickets without waiting
/// for the disk. Each mutation is admitted against a generation. A syscall
/// admitted earlier may still finish in the old directory. No later operation
/// is admitted; cancellation may only clean up its own unpublished staging file.
/// Stale results are never delivered to a new ticket.
#[derive(Clone, Default)]
pub struct FileCache(Arc<State>);

impl FileCache {
    pub fn configure(&self, mut config: CacheConfig) -> io::Result<()> {
        check_directory(&config.directory)?;
        let policy = &mut config.policy;
        policy.max_bytes = policy.max_bytes.min(MAX_BYTES);
        policy.max_entries = policy.max_entries.min(MAX_ENTRIES);
        policy.max_entry_bytes = policy.max_entry_bytes.min(MAX_ENTRY_BYTES);
        policy.max_age = policy.max_age.min(MAX_AGE);
        policy.widths_per_content = policy.widths_per_content.min(MAX_WIDTHS);
        self.update(move |current| *current = config);
        Ok(())
    }

    pub fn set_directory(&self, directory: Option<PathBuf>) -> io::Result<()> {
        check_directory(&directory)?;
        self.update(move |config| config.directory = directory);
        Ok(())
    }

    pub fn set_mode(&self, mode: CacheMode) {
        self.update(|config| config.mode = mode);
    }

    fn update(&self, apply: impl FnOnce(&mut CacheConfig)) {
        let mut config = self.0.config.lock().unwrap_or_else(|e| e.into_inner());
        let before = config.clone();
        apply(&mut config);
        if before != *config {
            self.0.revision.fetch_add(1, Ordering::Release);
        }
    }

    pub fn ticket(&self) -> Option<CacheTicket> {
        let config = self.0.config.lock().unwrap_or_else(|e| e.into_inner());
        if config.mode == CacheMode::Disabled {
            return None;
        }
        Some(CacheTicket {
            owner: self.clone(),
            revision: self.0.revision.load(Ordering::Acquire),
            directory: config.directory.clone()?,
            mode: config.mode,
            policy: config.policy,
        })
    }
}

/// Capture a configuration before dispatching work. Check is_current again when
/// accepting results on the caller's thread; also check its document generation.
#[derive(Clone)]
pub struct CacheTicket {
    owner: FileCache,
    revision: u64,
    directory: PathBuf,
    mode: CacheMode,
    policy: CachePolicy,
}

impl CacheTicket {
    pub fn mode(&self) -> CacheMode {
        self.mode
    }

    pub fn is_current(&self) -> bool {
        self.owner.0.revision.load(Ordering::Acquire) == self.revision
    }

    // Admission, not completion of the syscall, is ordered with reconfiguration.
    // Already-admitted I/O may finish in its old directory; the next mutation is
    // refused and its result is discarded. Configuration never waits on disk.
    fn admit_io<T>(&self, action: impl FnOnce() -> T) -> Option<T> {
        self.owner
            .0
            .revision
            .compare_exchange(
                self.revision,
                self.revision,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .ok()
            .map(|_| action())
    }

    /// No disk mutations. Missing, expired or canceled entries are misses;
    /// malformed data gives InvalidData, and I/O failure gives its normal error.
    pub fn read(&self, key: CacheKey) -> io::Result<Option<NavigationIndex>> {
        if !self.is_current() || !self.policy.can_store(1) {
            return Ok(None);
        }
        let data = storage::read(self, key);
        if self.is_current() {
            data
        } else {
            Ok(None)
        }
    }

    /// Publish an entry atomically. Disabled/stale, read-only and over-budget
    /// operations return false. On lock contention the caller can skip this write.
    pub fn write(&self, key: CacheKey, index: &NavigationIndex) -> io::Result<bool> {
        if self.mode != CacheMode::ReadWrite || !self.is_current() {
            return Ok(false);
        }
        let written = storage::write(self, key, index);
        if self.is_current() {
            written
        } else {
            Ok(false)
        }
    }

    /// Prune only this adapter's own format in the explicitly selected directory.
    /// Read-only/stale tickets and missing directories never modify anything.
    pub fn prune(&self) -> io::Result<()> {
        if self.mode == CacheMode::ReadWrite && self.is_current() {
            let result = storage::prune(self);
            if self.is_current() {
                return result;
            }
        }
        Ok(())
    }
}

impl CachePolicy {
    fn can_store(self, bytes: usize) -> bool {
        self.max_entries > 0
            && self.widths_per_content > 0
            && !self.max_age.is_zero()
            && bytes <= self.max_entry_bytes
            && bytes as u64 <= self.max_bytes
    }
}

fn check_directory(directory: &Option<PathBuf>) -> io::Result<()> {
    if directory.as_ref().is_some_and(|path| !path.is_absolute()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cache directory must be absolute",
        ));
    }
    Ok(())
}
