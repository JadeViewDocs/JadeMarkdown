//! Latest-only, text-only document search. The platform worker owns view jumps.
use crate::worker::Inbox;
use jade_markdown::{
    search::{SearchHit, SearchOverlay, SearchResults},
    ReaderDocument,
};
use std::sync::{Arc, Condvar, Mutex, Weak};

pub(super) struct Request {
    pub id: u32,
    pub generation: u64,
    pub query: String,
}

pub(super) struct Reply {
    pub id: u32,
    pub generation: u64,
    pub results: SearchResults,
}

struct Job {
    request: Request,
    source: Arc<ReaderDocument>,
}

#[derive(Default)]
struct Slot {
    pending: Option<Job>,
    closed: bool,
}

struct Scanner(Arc<(Mutex<Slot>, Condvar)>);

impl Scanner {
    fn new(inbox: Weak<Inbox>) -> std::io::Result<Self> {
        let queue = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let worker = queue.clone();
        std::thread::Builder::new()
            .name("jademarkdown-ohos-find".into())
            .spawn(move || {
                let (slot, wake) = &*worker;
                loop {
                    let job = {
                        let mut slot = wake
                            .wait_while(slot.lock().unwrap(), |s| !s.closed && s.pending.is_none())
                            .unwrap();
                        if slot.closed {
                            return;
                        }
                        slot.pending.take().unwrap()
                    };
                    let Some(inbox) = inbox.upgrade() else { return };
                    let Request {
                        id,
                        generation,
                        query,
                    } = job.request;
                    let current = || inbox.current_find() == generation;
                    if let Some(results) = job.source.find_text(&query, || !current()) {
                        inbox.update(false, |work| {
                            if current() {
                                work.find_reply = Some(Reply {
                                    id,
                                    generation,
                                    results,
                                });
                            }
                        });
                    }
                }
            })?;
        Ok(Self(queue))
    }

    fn start(&self, job: Job) {
        self.0 .0.lock().unwrap().pending = Some(job);
        self.0 .1.notify_one();
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        let mut slot = self.0 .0.lock().unwrap();
        slot.pending = None;
        slot.closed = true;
        self.0 .1.notify_one();
    }
}

#[derive(Default)]
pub(super) struct Find {
    scanner: Option<Scanner>,
    id: u32,
    generation: u64,
    results: SearchResults,
    index: usize,
    pub seeking: bool,
    pub waits_for_index: bool,
}

impl Find {
    pub fn reset(&mut self) {
        self.results = SearchResults::default();
        self.index = 0;
        self.seeking = false;
        self.waits_for_index = false;
    }

    /// True is an immediate empty result; false means a reply will follow.
    pub fn start(
        &mut self,
        request: Request,
        source: Option<Arc<ReaderDocument>>,
        inbox: &Arc<Inbox>,
    ) -> std::io::Result<bool> {
        self.reset();
        self.id = request.id;
        self.generation = request.generation;
        let Some(source) = source.filter(|_| !request.query.is_empty()) else {
            return Ok(true);
        };
        if self.scanner.is_none() {
            self.scanner = Some(Scanner::new(Arc::downgrade(inbox))?);
        }
        self.scanner
            .as_ref()
            .unwrap()
            .start(Job { request, source });
        Ok(false)
    }

    pub fn accept(&mut self, reply: Reply, current: u64) -> bool {
        if reply.id != self.id || reply.generation != self.generation || reply.generation != current
        {
            return false;
        }
        self.results = reply.results;
        self.index = 0;
        self.seeking = !self.results.hits.is_empty();
        self.waits_for_index = false;
        true
    }

    pub fn step(&mut self, id: u32, delta: i32, current: u64) -> bool {
        if id != self.id || current != self.generation || self.results.hits.is_empty() {
            return false;
        }
        self.index =
            (self.index as i32 + delta).rem_euclid(self.results.hits.len() as i32) as usize;
        self.seeking = true;
        self.waits_for_index = false;
        true
    }

    pub fn active(&self, current: u64) -> Option<SearchHit> {
        (self.generation == current)
            .then(|| self.results.hits.get(self.index).copied())
            .flatten()
    }

    pub fn overlay(&self, generation: u64, first_block: usize) -> SearchOverlay<'_> {
        let current = generation == self.generation;
        SearchOverlay {
            hits: if current { &self.results.hits } else { &[] },
            active: current.then_some(self.index),
            first_block,
        }
    }

    pub fn wants_viewport(&self, waiting_on_resize: bool) -> bool {
        // When the final indexing slice just ended, run one more seek instead
        // of sleeping with the last table row still marked as pending.
        self.seeking && (!self.waits_for_index || !waiting_on_resize)
    }

    pub fn wire(&self) -> String {
        let total = self.results.hits.len();
        let position = if total == 0 { 0 } else { self.index + 1 };
        format!(
            "{},{},{},{},{}",
            self.id,
            position,
            total,
            u8::from(self.results.truncated),
            u8::from(self.seeking)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jade_markdown::search::SearchRegion;

    #[test]
    fn waiting_seek_wakes_once_layout_can_be_finished() {
        let find = Find {
            seeking: true,
            waits_for_index: true,
            ..Find::default()
        };
        assert!(!find.wants_viewport(true));
        assert!(find.wants_viewport(false));
    }

    #[test]
    fn newer_generation_wins_and_steps_wrap() {
        let mut find = Find {
            id: 7,
            generation: 3,
            ..Find::default()
        };
        let hits = || {
            (0..2)
                .map(|block| SearchHit {
                    block,
                    region: SearchRegion::Text,
                    start: 0,
                    end: 1,
                })
                .collect()
        };
        let reply = |generation| Reply {
            id: 7,
            generation,
            results: SearchResults {
                hits: hits(),
                truncated: false,
            },
        };
        assert!(!find.accept(reply(2), 3));
        assert!(find.accept(reply(3), 3));
        assert_eq!(find.active(3).unwrap().block, 0);
        assert!(find.step(7, -1, 3));
        assert_eq!(find.active(3).unwrap().block, 1);
        assert!(!find.step(7, 1, 4));
        assert!(find.active(4).is_none());
    }
}
