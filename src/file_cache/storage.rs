//! Validate a bounded entry and publish a same-directory replacement.
use super::{pruning, CacheKey, CacheTicket, NavigationIndex};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const LOCK: &str = "jmd-nav-v1.lock";
const PREFIX: &str = "jmd-nav-v1-";
const SUFFIX: &str = ".bin";
const KEY_BYTES: usize = 36;
static SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) fn read(ticket: &CacheTicket, key: CacheKey) -> io::Result<Option<NavigationIndex>> {
    let path = ticket.directory.join(key.name());
    let Some(metadata) = ticket.admit_io(|| fs::symlink_metadata(&path)) else {
        return Ok(None);
    };
    let meta = match metadata {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => return Ok(None),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if expired(meta.modified()?, ticket.policy.max_age, SystemTime::now()) {
        return Ok(None);
    }
    let limit = ticket
        .policy
        .max_entry_bytes
        .min(ticket.policy.max_bytes as usize);
    if meta.len() > limit as u64 {
        return Err(invalid());
    }
    let Some(opened) = ticket.admit_io(|| File::open(&path)) else {
        return Ok(None);
    };
    let file = match opened {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    if ticket
        .admit_io(|| file.take(limit as u64 + 1).read_to_end(&mut bytes))
        .transpose()?
        .is_none()
    {
        return Ok(None);
    }
    if bytes.len() > limit || bytes.get(..KEY_BYTES) != Some(&key.header()) {
        return Err(invalid());
    }
    NavigationIndex::decode(&bytes[KEY_BYTES..])
        .map(Some)
        .map_err(|_| invalid())
}

pub(super) fn write(
    ticket: &CacheTicket,
    key: CacheKey,
    index: &NavigationIndex,
) -> io::Result<bool> {
    write_with_stage(ticket, key, index, || {})
}

fn write_with_stage(
    ticket: &CacheTicket,
    key: CacheKey,
    index: &NavigationIndex,
    staged_hook: impl FnOnce(),
) -> io::Result<bool> {
    let bytes = index.encode();
    let len = bytes.len() + KEY_BYTES;
    if !ticket.policy.can_store(len)
        || ticket
            .admit_io(|| fs::create_dir_all(&ticket.directory))
            .transpose()?
            .is_none()
    {
        return Ok(false);
    }
    let Some(_lock) = lock(ticket)? else {
        return Ok(false);
    };
    let name = key.name();
    if !pruning::run(ticket, Some((&name, key.content, len as u64)))? {
        return Ok(false);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = ticket.directory.join(format!(
        "{PREFIX}{:x}-{now:x}-{seq:x}.tmp",
        std::process::id()
    ));
    let Some(mut file) = ticket.admit_io(|| File::create_new(&path)).transpose()? else {
        return Ok(false);
    };
    let temporary = Temporary(path);
    let staged: io::Result<bool> = (|| {
        for content in [&key.header()[..], &bytes] {
            if ticket
                .admit_io(|| file.write_all(content))
                .transpose()?
                .is_none()
            {
                return Ok(false);
            }
        }
        Ok(ticket.admit_io(|| file.sync_all()).transpose()?.is_some())
    })();
    drop(file);
    if !staged? {
        return Ok(false);
    }
    staged_hook();
    // Do not remove an old entry first, including if Windows refuses to replace it.
    Ok(ticket
        .admit_io(|| fs::rename(&temporary.0, ticket.directory.join(name)))
        .transpose()?
        .is_some())
}

pub(super) fn prune(ticket: &CacheTicket) -> io::Result<()> {
    let Some(_lock) = lock(ticket)? else {
        return Ok(());
    };
    pruning::run(ticket, None)?;
    Ok(())
}

fn lock(ticket: &CacheTicket) -> io::Result<Option<File>> {
    let file = ticket.admit_io(|| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(ticket.directory.join(LOCK))
    });
    match file {
        Some(Ok(file)) => {
            let locked = ticket
                .admit_io(|| file.try_lock().map_err(io::Error::from))
                .transpose()?;
            Ok(locked.map(|_| file))
        }
        Some(Err(err)) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(None),
    }
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        // The owner may clean up its unpublished staging file even after cancellation.
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) fn expired(modified: SystemTime, age: std::time::Duration, now: SystemTime) -> bool {
    match now.duration_since(modified) {
        Ok(elapsed) => elapsed >= age,
        Err(error) => error.duration() > std::time::Duration::from_secs(60),
    }
}

pub(super) fn managed_content(name: &str) -> Option<[u8; 16]> {
    let name = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let (content, rest) = name.split_once('-')?;
    let (environment, width) = rest.split_once('-')?;
    if environment.len() != 32 || width.len() != 8 {
        return None;
    }
    decode_hex::<16>(environment)?;
    let width = f32::from_bits(u32::from_str_radix(width, 16).ok()?);
    (96.0..=8192.0).contains(&width).then_some(())?;
    decode_hex(content)
}

pub(super) fn is_temporary(name: &str) -> bool {
    let Some(body) = name
        .strip_prefix(PREFIX)
        .and_then(|s| s.strip_suffix(".tmp"))
    else {
        return false;
    };
    let mut parts = body.split('-');
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|ch| ch.is_ascii_hexdigit());
    (0..3).all(|_| parts.next().is_some_and(hex)) && parts.next().is_none()
}

fn decode_hex<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != N * 2 || !hex.is_ascii() {
        return None;
    }
    let mut bytes = [0; N];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

impl CacheKey {
    fn header(self) -> [u8; KEY_BYTES] {
        let mut header = [0; KEY_BYTES];
        header[..16].copy_from_slice(&self.content);
        header[16..32].copy_from_slice(&self.environment);
        header[32..].copy_from_slice(&self.width.to_le_bytes());
        header
    }

    fn name(self) -> String {
        use std::fmt::Write;
        let mut out = String::with_capacity(90);
        out.push_str(PREFIX);
        for byte in self.content {
            let _ = write!(out, "{byte:02x}");
        }
        out.push('-');
        for byte in self.environment {
            let _ = write!(out, "{byte:02x}");
        }
        let _ = write!(out, "-{:08x}{SUFFIX}", self.width);
        out
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "bad navigation cache entry")
}

pub(super) fn remove(ticket: &CacheTicket, path: &Path) -> io::Result<bool> {
    match ticket.admit_io(|| fs::remove_file(path)) {
        Some(Ok(())) => Ok(true),
        Some(Err(err)) if err.kind() == io::ErrorKind::NotFound => Ok(true),
        Some(Err(err)) => Err(err),
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_cache::{CacheMode, FileCache};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn cancelling_after_staging_does_not_admit_the_publish() {
        let root = std::env::temp_dir().join(format!(
            "jade-slow-stage-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let old = root.join("old");
        let new = root.join("next");
        let config = FileCache::default();
        config.set_directory(Some(old.clone())).unwrap();
        config.set_mode(CacheMode::ReadWrite);
        let ticket = config.ticket().unwrap();
        let stale = ticket.clone();
        let k = CacheKey::new([1; 16], [2; 16], 500.).unwrap();
        let index = NavigationIndex::new(80., [[10., 70.]].into_iter()).unwrap();
        let (staged, wait_staged) = mpsc::channel();
        let (resume, wait_resume) = mpsc::channel();
        let task = std::thread::spawn(move || {
            write_with_stage(&ticket, k, &index, || {
                staged.send(()).unwrap();
                wait_resume.recv().unwrap();
            })
        });
        wait_staged.recv_timeout(Duration::from_secs(2)).unwrap();
        config.set_directory(Some(new.clone())).unwrap();
        assert!(!stale.is_current());
        assert_eq!(config.ticket().unwrap().directory, new);
        resume.send(()).unwrap();
        assert!(!task.join().unwrap().unwrap());
        assert!(fs::read_dir(&old)
            .unwrap()
            .all(|item| item.unwrap().file_name() == LOCK));
        assert!(!new.exists());
        fs::remove_file(old.join(LOCK)).unwrap();
        fs::remove_dir(old).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn config_and_ticket_do_not_wait_for_an_admitted_disk_call() {
        let config = FileCache::default();
        let dir = std::env::temp_dir();
        config.set_directory(Some(dir)).unwrap();
        config.set_mode(CacheMode::ReadWrite);
        let ticket = config.ticket().unwrap();
        let old = ticket.clone();
        let (entered, wait_entered) = mpsc::channel();
        let (resume, wait_resume) = mpsc::channel();
        let disk = std::thread::spawn(move || {
            ticket.admit_io(|| {
                entered.send(()).unwrap();
                wait_resume.recv().unwrap();
            })
        });
        wait_entered.recv_timeout(Duration::from_secs(2)).unwrap();
        let (done, wait_done) = mpsc::channel();
        let revision = std::thread::spawn(move || {
            assert!(config.ticket().unwrap().is_current());
            config.set_mode(CacheMode::Disabled);
            done.send(config.ticket().is_none() && old.admit_io(|| unreachable!()).is_none())
                .unwrap();
        });
        let short_path = wait_done.recv_timeout(Duration::from_secs(2));
        resume.send(()).unwrap();
        disk.join().unwrap();
        revision.join().unwrap();
        assert_eq!(short_path, Ok(true));
    }
}
