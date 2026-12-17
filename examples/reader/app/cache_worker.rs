//! A one-latest-request background reader/writer, separate from Skia's render executor.
use super::perf;
use jade_markdown::{
    file_cache::{CacheKey, CacheTicket},
    navigation::NavigationIndex,
};
use std::{
    io,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex, Weak,
    },
};
use windows_sys::Win32::Security::Cryptography::{BCryptHash, BCRYPT_MD5_ALG_HANDLE};

pub(super) enum Work {
    Read {
        source: Arc<String>,
        environment: String,
        width: f32,
    },
    Write {
        key: CacheKey,
        index: NavigationIndex,
    },
}

pub(super) enum Reply {
    Read(Option<CacheKey>, io::Result<Option<NavigationIndex>>),
    Write(io::Result<bool>),
}

struct Request {
    serial: u64,
    ticket: CacheTicket,
    task: Work,
}

#[derive(Default)]
struct Mailbox {
    serial: AtomicU64,
    next: Mutex<Option<Request>>,
    ready: Mutex<Option<(u64, CacheTicket, Reply)>>,
}

pub(super) struct Worker {
    mailbox: Arc<Mailbox>,
    send: mpsc::SyncSender<()>,
}

impl Worker {
    pub(super) fn new(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let mailbox = Arc::new(Mailbox::default());
        let thread = mailbox.clone();
        let (send, recv) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("jade-nav-cache".into())
            .spawn(move || {
                let mut hashed = (Weak::new(), [0; 16]);
                while recv.recv().is_ok() {
                    let request = thread.next.lock().unwrap().take();
                    let Some(Request {
                        serial,
                        ticket,
                        task,
                    }) = request
                    else {
                        continue;
                    };
                    let current =
                        || thread.serial.load(Ordering::Acquire) == serial && ticket.is_current();
                    if !current() {
                        continue;
                    }
                    let reply = match task {
                        Work::Read {
                            source,
                            environment,
                            width,
                        } => {
                            let key = identify(source, &environment, width, &mut hashed);
                            if !current() {
                                continue;
                            }
                            Reply::Read(key, key.map_or(Ok(None), |key| ticket.read(key)))
                        }
                        Work::Write { key, index } => Reply::Write(ticket.write(key, &index)),
                    };
                    let mut ready = thread.ready.lock().unwrap();
                    if current() {
                        *ready = Some((serial, ticket, reply));
                        drop(ready);
                        wake();
                    }
                }
            })?;
        Ok(Self { mailbox, send })
    }

    pub(super) fn submit(&self, ticket: CacheTicket, task: Work) -> u64 {
        let serial = self
            .mailbox
            .serial
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.mailbox.next.lock().unwrap().replace(Request {
            serial,
            ticket,
            task,
        });
        let _ = self.send.try_send(());
        serial
    }

    pub(super) fn cancel(&self) {
        self.mailbox.serial.fetch_add(1, Ordering::AcqRel);
        self.mailbox.next.lock().unwrap().take();
        self.mailbox.ready.lock().unwrap().take();
    }

    pub(super) fn take(&self) -> Option<(u64, Reply)> {
        let (serial, ticket, reply) = self.mailbox.ready.lock().unwrap().take()?;
        (self.mailbox.serial.load(Ordering::Acquire) == serial && ticket.is_current())
            .then_some((serial, reply))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn identify(
    source: Arc<String>,
    environment: &str,
    width: f32,
    previous: &mut (Weak<String>, [u8; 16]),
) -> Option<CacheKey> {
    let identity = Arc::downgrade(&source);
    if !identity.ptr_eq(&previous.0) {
        let start = perf::start();
        let fingerprint = md5(source.as_bytes())?;
        perf::duration("navigation_md5", start);
        *previous = (identity, fingerprint);
    }
    CacheKey::new(previous.1, md5(environment.as_bytes())?, width)
}

fn md5(bytes: &[u8]) -> Option<[u8; 16]> {
    let mut digest = [0; 16];
    // The CNG MD5 pseudo-handle is process-owned. A policy that disables MD5
    // degrades to no cache; this fingerprint is not an authentication check.
    let status = unsafe {
        BCryptHash(
            BCRYPT_MD5_ALG_HANDLE,
            std::ptr::null(),
            0,
            bytes.as_ptr(),
            bytes.len().try_into().ok()?,
            digest.as_mut_ptr(),
            16,
        )
    };
    (status >= 0).then_some(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_standard_md5_fingerprint() {
        assert_eq!(
            md5(b"abc").unwrap(),
            [
                0x90, 0x01, 0x50, 0x98, 0x3c, 0xd2, 0x4f, 0xb0, 0xd6, 0x96, 0x3f, 0x7d, 0x28, 0xe1,
                0x7f, 0x72
            ],
        );
    }
}
