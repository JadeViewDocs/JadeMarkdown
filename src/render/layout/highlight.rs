//! Bounded, cancellable work for one published layout; Skia stays on the caller thread.
use crate::{
    render::{
        event::{Event, EventHandler},
        syntax::{self, HighlightSpans},
    },
    Theme,
};
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex, OnceLock, Weak,
    },
};

const MAX_JOBS: usize = 64;
const MAX_READY_PER_LAYOUT: usize = 64;
const SOURCE_BUDGET: usize = 8 * 1024 * 1024;
const READY_BUDGET: usize = 4 * 1024 * 1024;
const WORKERS: usize = 2;
const MAX_PREFETCH_PER_VIEW: usize = 2;
static PREFETCH_RUNNING: AtomicBool = AtomicBool::new(false);
static SOURCES: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicUsize = AtomicUsize::new(0);

pub(super) fn bytes() -> (usize, usize) {
    (
        SOURCES.load(Ordering::Relaxed),
        READY.load(Ordering::Relaxed),
    )
}

pub(super) fn oversize_source(bytes: usize) -> bool {
    bytes > SOURCE_BUDGET
}

type Ticket = Arc<AtomicBool>;

pub(super) struct Inbox {
    inner: Arc<Mailbox>,
}

struct Mailbox {
    state: Mutex<InboxState>,
    events: Option<EventHandler>,
    closed: AtomicBool,
}

#[derive(Default)]
struct InboxState {
    visible: Range<usize>,
    pending: HashMap<usize, Ticket>,
    completed: Vec<Completion>,
}

pub(super) struct Completion {
    pub(super) block: usize,
    pub(super) spans: Option<HighlightSpans>,
    _charge: Charge,
}

struct Job {
    target: Weak<Mailbox>,
    block: usize,
    canceled: Ticket,
    prefetch: bool,
    code: Arc<str>,
    language: Option<String>,
    theme: Arc<Theme>,
    _charge: Charge,
}

struct Charge {
    counter: &'static AtomicUsize,
    bytes: usize,
}

impl Charge {
    fn reserve(counter: &'static AtomicUsize, bytes: usize, limit: usize) -> Option<Self> {
        counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(bytes).filter(|&sum| sum <= limit)
            })
            .ok()?;
        Some(Self { counter, bytes })
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

// The queue lives for the process, but jobs only weakly reference their layout.
static QUEUE: OnceLock<(Arc<Mutex<VecDeque<Job>>>, Arc<Condvar>, usize)> = OnceLock::new();

fn queue() -> &'static (Arc<Mutex<VecDeque<Job>>>, Arc<Condvar>, usize) {
    QUEUE.get_or_init(|| {
        let jobs = Arc::new(Mutex::new(VecDeque::new()));
        let ready = Arc::new(Condvar::new());
        let mut workers = 0;
        for index in 0..WORKERS {
            let (jobs, ready) = (jobs.clone(), ready.clone());
            if std::thread::Builder::new()
                .name(format!("jade-highlight-{index}"))
                .spawn(move || worker(jobs, ready))
                .is_ok()
            {
                workers += 1;
            }
        }
        (jobs, ready, workers)
    })
}

impl Inbox {
    pub(super) fn new(events: Option<EventHandler>) -> Self {
        Self {
            inner: Arc::new(Mailbox {
                state: Mutex::default(),
                events,
                closed: AtomicBool::new(false),
            }),
        }
    }

    pub(super) fn enter(&self, visible: Range<usize>) -> Vec<Completion> {
        let (found, changed) = {
            let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let changed = state.visible != visible;
            if changed {
                state.visible = visible.clone();
                state.pending.retain(|block, ticket| {
                    let keep = visible.contains(block);
                    if !keep {
                        ticket.store(true, Ordering::Relaxed);
                    }
                    keep
                });
                state
                    .completed
                    .retain(|result| visible.contains(&result.block));
            }
            (std::mem::take(&mut state.completed), changed)
        };
        if changed {
            prune();
        }
        found
    }

    pub(super) fn cancel(&self, block: usize) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ticket) = state.pending.remove(&block) {
            ticket.store(true, Ordering::Relaxed);
            drop(state);
            prune();
        }
    }

    /// True means there is already a result or the worker owns the request.
    /// False asks the caller to paint this block without retaining an oversized job.
    pub(super) fn request(
        &self,
        block: usize,
        code: &Arc<str>,
        language: Option<&str>,
        theme: impl FnOnce() -> Arc<Theme>,
    ) -> bool {
        self.enqueue(block, code, language, theme, false)
    }

    pub(super) fn prefetch(
        &self,
        block: usize,
        code: &Arc<str>,
        language: Option<&str>,
        theme: impl FnOnce() -> Arc<Theme>,
    ) -> bool {
        self.enqueue(block, code, language, theme, true)
    }

    fn enqueue(
        &self,
        block: usize,
        code: &Arc<str>,
        language: Option<&str>,
        theme: impl FnOnce() -> Arc<Theme>,
        prefetch: bool,
    ) -> bool {
        let (jobs, ready, workers) = queue();
        // Queue operations never acquire a mailbox after any mailbox->queue lock is held.
        let mut jobs = jobs.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.pending.contains_key(&block)
            || state.completed.iter().any(|result| result.block == block)
        {
            return true;
        }
        let bytes = code.len().saturating_add(language.map_or(0, str::len));
        if *workers == 0
            || (prefetch && (*workers < 2 || state.pending.len() >= MAX_PREFETCH_PER_VIEW))
            || oversize_source(bytes)
        {
            return false;
        }
        let charge = (jobs.len() < MAX_JOBS)
            .then(|| Charge::reserve(&SOURCES, bytes, SOURCE_BUDGET))
            .flatten();
        let Some(charge) = charge else {
            // A completion already due for this layout will let it retry.
            return !prefetch && (!state.pending.is_empty() || !state.completed.is_empty());
        };
        let canceled = Arc::new(AtomicBool::new(false));
        state.pending.insert(block, canceled.clone());
        let job = Job {
            target: Arc::downgrade(&self.inner),
            block,
            canceled,
            prefetch,
            code: code.clone(),
            language: language.map(str::to_owned),
            theme: theme(),
            _charge: charge,
        };
        if prefetch {
            jobs.push_back(job);
        } else {
            jobs.push_front(job);
        }
        drop(state);
        drop(jobs);
        ready.notify_one();
        true
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        // In-flight completion checks its canceled ticket before publishing.
        self.inner.closed.store(true, Ordering::Release);
        drop(self.enter(0..0));
    }
}

fn prune() {
    if let Some((jobs, _, _)) = QUEUE.get() {
        jobs.lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|job| !job.is_canceled());
    }
}

fn worker(jobs: Arc<Mutex<VecDeque<Job>>>, ready: Arc<Condvar>) {
    loop {
        let job = {
            let mut queue = jobs.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                // Always leave a worker for visible requests.
                if queue.front().is_some_and(|job| {
                    !job.prefetch || !PREFETCH_RUNNING.swap(true, Ordering::Relaxed)
                }) {
                    break queue.pop_front().expect("not empty");
                }
                queue = ready.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        let prefetch = job.prefetch;
        job.run();
        if prefetch {
            let _queue = jobs.lock().unwrap_or_else(|e| e.into_inner());
            PREFETCH_RUNNING.store(false, Ordering::Relaxed);
            ready.notify_all();
        }
    }
}

impl Job {
    fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::Relaxed)
    }

    fn run(self) {
        let spans = syntax::highlight_spans_until(
            &self.code,
            self.language.as_deref(),
            &self.theme,
            &|| self.is_canceled(),
        );
        let (Some(spans), Some(target)) = (spans, self.target.upgrade()) else {
            return;
        };
        let count = {
            let mut state = target.state.lock().unwrap_or_else(|e| e.into_inner());
            // A block may have been canceled and enqueued again before we finished.
            if self.is_canceled()
                || target.closed.load(Ordering::Acquire)
                || !state
                    .pending
                    .get(&self.block)
                    .is_some_and(|ticket| Arc::ptr_eq(ticket, &self.canceled))
            {
                return;
            }
            state.pending.remove(&self.block);
            // Prefetch only fills the width-independent span cache: no repaint
            // and no duplicate span allocation linked to the current layout.
            if self.prefetch {
                return;
            }
            if state.completed.len() == MAX_READY_PER_LAYOUT {
                state.completed.remove(0);
            }
            let (charge, value) =
                match Charge::reserve(&READY, syntax::span_bytes(&spans), READY_BUDGET) {
                    Some(charge) => (Some(charge), Some(spans)),
                    None => (Charge::reserve(&READY, 0, READY_BUDGET), None),
                };
            state.completed.push(Completion {
                block: self.block,
                spans: value,
                _charge: charge.expect("zero bytes can always be reserved"),
            });
            state.completed.len()
        };
        // Callbacks are outside the mailbox lock. A repaint already posted is harmless.
        if !self.is_canceled() && !target.closed.load(Ordering::Acquire) {
            if let Some(handler) = &target.events {
                handler(&Event::HighlightUpdated { blocks: count });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise the same admission bookkeeping without depending on a worker's timing.
    fn pending(inbox: &Inbox, block: usize, budget: &'static AtomicUsize) -> Job {
        let code: Arc<str> = "let visible = true;".into();
        let canceled = Arc::new(AtomicBool::new(false));
        let mut state = inbox.inner.state.lock().unwrap();
        assert!(state.pending.insert(block, canceled.clone()).is_none());
        Job {
            target: Arc::downgrade(&inbox.inner),
            block,
            canceled,
            prefetch: false,
            code: code.clone(),
            language: Some("rust".into()),
            theme: Arc::new(Theme::dark()),
            _charge: Charge::reserve(budget, code.len(), 1000).unwrap(),
        }
    }

    #[test]
    fn closed_layout_discards_results_even_if_a_worker_keeps_the_mailbox_alive() {
        static SOURCE: AtomicUsize = AtomicUsize::new(0);
        let (tx, rx) = std::sync::mpsc::channel();
        let inbox = Inbox::new(Some(Arc::new(move |_| {
            let _ = tx.send(());
        })));
        inbox.enter(2..3);
        let job = pending(&inbox, 2, &SOURCE);
        let mailbox = inbox.inner.clone();
        drop(inbox);
        assert!(job.is_canceled());
        job.run();
        assert_eq!(SOURCE.load(Ordering::Relaxed), 0);
        assert!(mailbox.state.lock().unwrap().completed.is_empty());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn stale_ticket_cannot_complete_a_new_request_for_the_same_block() {
        static SOURCE: AtomicUsize = AtomicUsize::new(0);
        let inbox = Inbox::new(None);
        inbox.enter(2..3);
        let old = pending(&inbox, 2, &SOURCE);
        inbox.enter(9..10);
        inbox.enter(2..3);
        let new = pending(&inbox, 2, &SOURCE);
        old.run();
        assert!(inbox.inner.state.lock().unwrap().pending.contains_key(&2));
        new.run();
        let ready = inbox.enter(2..3);
        assert_eq!(ready.len(), 1);
        assert!(ready[0].spans.is_some());
        assert_eq!(SOURCE.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn prefetch_populates_width_independent_colors_without_repainting() {
        static SOURCE: AtomicUsize = AtomicUsize::new(0);
        let (tx, rx) = std::sync::mpsc::channel();
        let inbox = Inbox::new(Some(Arc::new(move |_| {
            let _ = tx.send(());
        })));
        inbox.enter(2..3);
        let mut job = pending(&inbox, 2, &SOURCE);
        job.prefetch = true;
        let source = job.code.clone();
        let language = job.language.clone();
        let theme = job.theme.clone();
        job.run();
        let checks = std::cell::Cell::new(0);
        let spans = syntax::highlight_spans_until(&source, language.as_deref(), &theme, &|| {
            checks.set(checks.get() + 1);
            false
        });
        assert!(spans.is_some());
        // Both checks belong to the cache-hit path; no syntax pass was needed.
        assert_eq!(checks.get(), 2);
        assert!(inbox.enter(2..3).is_empty());
        assert!(rx.try_recv().is_err());
        assert_eq!(SOURCE.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn guarded_memory_reservation_is_strict_and_reusable() {
        static BUDGET: AtomicUsize = AtomicUsize::new(0);
        let first = Charge::reserve(&BUDGET, 70, 100).unwrap();
        assert!(Charge::reserve(&BUDGET, 31, 100).is_none());
        let second = Charge::reserve(&BUDGET, 30, 100).unwrap();
        drop(first);
        assert!(Charge::reserve(&BUDGET, 70, 100).is_some());
        drop(second);
        assert_eq!(BUDGET.load(Ordering::Relaxed), 0);
    }
}
