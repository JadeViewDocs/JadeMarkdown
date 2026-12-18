//! Find keeps source bytes separate from rendered block/cell UTF-16 positions.
use super::{App, Target, Wake, find_native::FindWindow, split_scroll::scroll_max, view::Viewport};
use jade_markdown::{
    ReaderDocument,
    editor::{
        EditError, SourceFindCase, SourceFindError, SourceFindResults, SourceFindSnapshot,
        VisualDocument,
    },
    search::{SearchHit, SearchOverlay, SearchRegion, SearchResults},
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use winit::event_loop::EventLoopProxy;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FindKey {
    document: u64,
    revision: u64,
    target: Target,
}

enum Scan {
    Source(Arc<SourceFindSnapshot>),
    Rendered(Arc<ReaderDocument>),
}

pub enum Found {
    Source(SourceFindResults),
    Rendered(SearchResults),
}

impl Found {
    fn len(&self) -> usize {
        match self {
            Self::Source(found) => found.ranges().len(),
            Self::Rendered(results) => results.hits.len(),
        }
    }
    fn truncated(&self) -> bool {
        match self {
            Self::Source(found) => found.truncated(),
            Self::Rendered(results) => results.truncated,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ReplaceTicket {
    request: u64,
    active: usize,
    context: u64,
    query_epoch: u64,
    pub(super) replacement_epoch: u64,
}

#[derive(Clone, Copy)]
enum Resume {
    Source(usize),
    Rendered(usize, usize),
}

pub enum FindAction {
    Changed,
    Step(bool),
    Replace(bool, ReplaceTicket),
    Show(bool),
    Close,
    Ready(u64, Found),
    #[cfg(test)]
    TestUia(Result<(), String>),
    #[cfg(test)]
    TestTimeout,
}

#[cfg(test)]
#[path = "find_test.rs"]
pub(super) mod tests;

struct Job {
    id: u64,
    scan: Scan,
    query: String,
}

impl Job {
    fn run(self, cancelled: impl FnMut() -> bool) -> Option<Found> {
        match self.scan {
            Scan::Source(editor) => {
                let found = editor
                    .find(&self.query, SourceFindCase::AsciiInsensitive, cancelled)
                    .ok()?;
                Some(Found::Source(found))
            }
            Scan::Rendered(doc) => doc.find_text(&self.query, cancelled).map(Found::Rendered),
        }
    }
}

struct Worker {
    todo: mpsc::Sender<Job>,
    latest: Arc<AtomicU64>,
}

impl Worker {
    fn start(proxy: EventLoopProxy<Wake>) -> std::io::Result<Self> {
        let (todo, jobs) = mpsc::channel::<Job>();
        let latest = Arc::new(AtomicU64::new(0));
        let check = latest.clone();
        std::thread::Builder::new()
            .name("jade-editor-find".into())
            .spawn(move || {
                while let Ok(mut job) = jobs.recv() {
                    for queued in jobs.try_iter() {
                        job = queued;
                    }
                    let id = job.id;
                    let cancelled = || check.load(Ordering::Relaxed) != id;
                    if !cancelled() {
                        if let Some(found) = job.run(cancelled).filter(|_| !cancelled()) {
                            let _ = proxy.send_event(Wake::Find(FindAction::Ready(id, found)));
                        }
                    }
                }
            })?;
        Ok(Self { todo, latest })
    }
    fn cancel(&self) -> u64 {
        self.latest.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
pub(super) struct FindUi {
    panel: Option<FindWindow>,
    worker: Option<Worker>,
    key: Option<FindKey>,
    source: Option<(FindKey, Arc<SourceFindSnapshot>)>,
    replace_status: String,
    resume: Option<Resume>,
    rendered: Option<Arc<VisualDocument>>,
    replaceable_visual: Vec<bool>,
    query: String,
    query_epoch: u64,
    found: Option<Found>,
    source_hits: Option<Vec<SearchHit>>,
    active: usize,
    reveal: bool,
}

impl FindUi {
    pub(super) fn is_open(&self) -> bool {
        self.panel.is_some()
    }

    fn reset(&mut self) {
        self.found = None;
        self.source_hits = None;
        self.rendered = None;
        self.replaceable_visual.clear();
        self.active = 0;
        self.reveal = false;
        if let Some(worker) = &self.worker {
            worker.cancel();
        }
    }

    fn show_count(&self) {
        let Some(panel) = &self.panel else { return };
        let label = match self.key.map(|k| k.target) {
            Some(Target::Source) => "查找源码：",
            _ => "查找正文：",
        };
        let count = match &self.found {
            Some(found) if found.len() != 0 => {
                format!(
                    "{} / {}{}",
                    self.active + 1,
                    found.len(),
                    if found.truncated() { "+" } else { "" }
                )
            }
            Some(_) => "0 处匹配".into(),
            None if self.query.is_empty() => String::new(),
            None => "查找中…".into(),
        };
        panel.show_count(
            label,
            &count,
            self.found.as_ref().is_some_and(|f| f.len() != 0),
        );
    }

    pub(super) fn overlay(&self, target: Target) -> Option<SearchOverlay<'_>> {
        self.key.filter(|k| k.target == target)?;
        let hits = match self.found.as_ref()? {
            Found::Source(..) => self.source_hits.as_deref()?,
            Found::Rendered(results) => &results.hits,
        };
        Some(SearchOverlay {
            hits,
            active: Some(self.active),
            first_block: 0,
        })
    }
}

impl App {
    fn find_key(&self) -> FindKey {
        FindKey {
            document: self.document_serial,
            revision: self.editor.revision(),
            target: if self.source_focused() {
                Target::Source
            } else {
                Target::Rich
            },
        }
    }

    pub(super) fn show_find(&mut self, replacing: bool) {
        if self.preedit.is_some() {
            return;
        }
        let Some(view) = self.viewport() else { return };
        if let Some(panel) = &self.find.panel {
            panel.set_replacing(replacing, view.scale);
            panel.focus();
            self.update_replace_controls();
            return;
        }
        match FindWindow::new(self.hwnd as _, self.proxy.clone(), view.scale) {
            Ok(panel) => {
                self.editor.end_typing_group();
                self.clear_caret();
                panel.set_text(&self.find.query);
                self.find.query_epoch = panel.query_epoch();
                panel.set_replacing(replacing, view.scale);
                panel.focus();
                self.find.panel = Some(panel);
                self.sync_find();
            }
            Err(error) => self.notice = format!("无法打开查找：{error}"),
        }
        self.redraw();
    }

    pub(super) fn place_find(&self) {
        if let (Some(panel), Some(view)) = (&self.find.panel, self.viewport()) {
            panel.place(view.scale);
        }
    }

    pub(super) fn find_action(&mut self, action: FindAction) {
        if !self.find.is_open() {
            return;
        }
        match action {
            FindAction::Changed => {
                let panel = self.find.panel.as_ref().unwrap();
                let query = panel.text();
                let epoch = panel.query_epoch();
                if query != self.find.query || epoch != self.find.query_epoch {
                    self.find.query_epoch = epoch;
                    self.find.replace_status.clear();
                    self.find.resume = None;
                    self.find.query = query;
                    self.find.key = None;
                    self.sync_find();
                }
            }
            FindAction::Step(forward) => {
                self.sync_find();
                if let Some(len) = self
                    .find
                    .found
                    .as_ref()
                    .map(Found::len)
                    .filter(|len| *len != 0)
                {
                    self.find.active = if forward {
                        (self.find.active + 1) % len
                    } else {
                        (self.find.active + len - 1) % len
                    };
                    self.find.reveal = true;
                    self.find.show_count();
                }
            }
            FindAction::Replace(all, ticket) => self.apply_find_replacement(all, ticket),
            FindAction::Show(replacing) => self.show_find(replacing),
            FindAction::Close => {
                self.find.panel.take().unwrap().close();
                self.find.reset();
                self.find.key = None;
                self.find.source = None;
                self.find.resume = None;
                self.find.replace_status.clear();
                self.focus_accessible_document();
            }
            #[cfg(test)]
            FindAction::TestUia(_) | FindAction::TestTimeout => unreachable!(),
            FindAction::Ready(id, found) => {
                if self.find.key != Some(self.find_key())
                    || self
                        .find
                        .panel
                        .as_ref()
                        .is_none_or(|panel| panel.query_epoch() != self.find.query_epoch)
                    || self
                        .find
                        .worker
                        .as_ref()
                        .is_none_or(|worker| worker.latest.load(Ordering::Relaxed) != id)
                {
                    return;
                }
                if let (Found::Rendered(results), Some(projection)) = (&found, &self.find.rendered)
                {
                    self.find.replaceable_visual = results
                        .hits
                        .iter()
                        .map(|hit| {
                            projection.visual_match_has_exact_range(
                                &self.editor,
                                projection.reader(),
                                *hit,
                            )
                        })
                        .collect();
                }
                self.find.active = match (self.find.resume.take(), &found) {
                    (Some(Resume::Source(at)), Found::Source(found)) => found
                        .ranges()
                        .iter()
                        .position(|hit| hit.start >= at)
                        .unwrap_or(0),
                    (Some(Resume::Rendered(block, at)), Found::Rendered(found)) => found
                        .hits
                        .iter()
                        .position(|hit| (hit.block, hit.start) >= (block, at))
                        .unwrap_or(0),
                    _ => 0,
                };
                self.find.reveal = found.len() != 0;
                self.find.found = Some(found);
                self.find.show_count();
            }
        }
        self.update_replace_controls();
        self.redraw();
    }

    fn update_replace_controls(&self) {
        let Some(panel) = &self.find.panel else {
            return;
        };
        if !panel.is_replacing() {
            return;
        }
        let rendered = !self.source_focused();
        let allowed = self.can_replace_here();
        let found = self.find.found.as_ref();
        let fresh = self.find.key == Some(self.find_key());
        let any = allowed && fresh && found.is_some_and(|f| f.len() > 0);
        let truncated = found.is_some_and(Found::truncated);
        let active_exact = !rendered
            || self
                .find
                .replaceable_visual
                .get(self.find.active)
                .copied()
                .unwrap_or(false);
        let all_exact = !rendered || self.find.replaceable_visual.iter().all(|exact| *exact);
        let status = if self.editor.is_read_only() || rendered && self.mode != super::Mode::Visual {
            "此视图只读，不能替换。"
        } else if self.preedit.is_some() {
            "请先完成输入法选词。"
        } else if !self.find.replace_status.is_empty() {
            self.find.replace_status.as_str()
        } else if any && truncated {
            "匹配太多，不能全部替换。请缩小查找范围。"
        } else if any && !active_exact {
            "此处不能安全替换，请切换到源码。"
        } else if any && !all_exact {
            "部分匹配不能安全替换；全部替换请切换到源码。"
        } else {
            ""
        };
        panel.show_replace(
            allowed,
            (any && active_exact && !(rendered && truncated))
                .then(|| self.replace_ticket())
                .flatten(),
            (any && all_exact && !truncated)
                .then(|| self.replace_ticket())
                .flatten(),
            status,
        );
    }

    fn can_replace_here(&self) -> bool {
        !self.editor.is_read_only()
            && self.preedit.is_none()
            && (self.source_focused() || self.mode == super::Mode::Visual)
    }

    fn replace_ticket(&self) -> Option<ReplaceTicket> {
        Some(ReplaceTicket {
            request: self.find.worker.as_ref()?.latest.load(Ordering::Relaxed),
            active: self.find.active,
            context: self.context_epoch,
            query_epoch: self.find.query_epoch,
            replacement_epoch: self.find.panel.as_ref()?.replacement_epoch(),
        })
    }

    fn apply_find_replacement(&mut self, all: bool, ticket: ReplaceTicket) {
        let Some(panel) = &self.find.panel else {
            return;
        };
        // Never retarget a queued click to different text, a newly loaded
        // document, an edited revision, or another pane.
        if !panel.is_replacing() || !self.can_replace_here() {
            return;
        }
        if !replacement_request_is_current(
            self.find.key,
            self.find_key(),
            self.replace_ticket(),
            ticket,
            panel.text() == self.find.query && panel.query_epoch() == self.find.query_epoch,
        ) {
            self.find.replace_status =
                "文档、窗格或输入内容已变更，未替换。请核对当前结果后重试。".into();
            self.sync_find();
            return;
        }
        let replacement = panel.replacement();
        let resume = if all {
            None
        } else {
            match self.find.found.as_ref() {
                Some(Found::Source(found)) => found
                    .ranges()
                    .get(self.find.active)
                    .map(|hit| Resume::Source(hit.start + replacement.len())),
                Some(Found::Rendered(found)) => found.hits.get(self.find.active).map(|hit| {
                    Resume::Rendered(hit.block, hit.start + replacement.encode_utf16().count())
                }),
                _ => None,
            }
        };
        let result = match self.find.found.as_ref() {
            Some(Found::Source(found)) if self.source_focused() => {
                self.editor.replace_source_matches_preserving_selection(
                    found,
                    (!all).then_some(self.find.active),
                    &replacement,
                )
            }
            Some(Found::Rendered(found)) if self.mode == super::Mode::Visual => {
                let Some(projection) = &self.find.rendered else {
                    return;
                };
                let hits = if all {
                    found.hits.as_slice()
                } else {
                    let Some(hit) = found.hits.get(self.find.active) else {
                        return;
                    };
                    std::slice::from_ref(hit)
                };
                projection.replace_visual_matches(
                    &mut self.editor,
                    projection.reader(),
                    hits,
                    found.truncated,
                    &replacement,
                )
            }
            _ => return,
        };
        match result {
            Ok(0) => self.find.replace_status = "没有产生更改。".into(),
            Ok(n) => {
                self.find.replace_status = format!("已替换 {n} 处。");
                self.find.resume = resume;
                self.changed();
                self.sync_find();
            }
            Err(error) => self.find.replace_status = replacement_error(error).into(),
        }
    }

    pub(super) fn sync_find(&mut self) {
        if !self.find.is_open() {
            return;
        }
        let key = self.find_key();
        if self.find.key == Some(key) {
            self.update_replace_controls();
            return;
        }
        self.find.reset();
        self.find.key = Some(key);
        if self
            .find
            .source
            .as_ref()
            .is_some_and(|(prior, _)| *prior != key)
        {
            self.find.source = None;
        }
        self.find.show_count();
        self.update_replace_controls();
        if self.find.query.is_empty() {
            return;
        }
        if self.find.worker.is_none() {
            match Worker::start(self.proxy.clone()) {
                Ok(worker) => self.find.worker = Some(worker),
                Err(error) => {
                    self.notice = format!("无法启动查找：{error}");
                    if let Some(panel) = &self.find.panel {
                        panel.show_count("查找：", "不可用", false);
                    }
                    return;
                }
            }
        }
        let scan = match key.target {
            Target::Source => {
                let snapshot = self
                    .find
                    .source
                    .get_or_insert_with(|| (key, Arc::new(self.editor.source_find_snapshot())));
                Scan::Source(snapshot.1.clone())
            }
            Target::Rich => {
                let projection = self.ensure_visual_projection();
                let reader = projection.reader().clone();
                self.find.rendered = Some(projection);
                Scan::Rendered(reader)
            }
        };
        let worker = self.find.worker.as_ref().unwrap();
        let id = worker.cancel();
        let _ = worker.todo.send(Job {
            id,
            scan,
            query: self.find.query.clone(),
        });
    }

    pub(super) fn reveal_find(&mut self, v: Viewport) {
        let Some(key) = self.find.key else { return };
        if let Some(Found::Source(found)) = &self.find.found {
            if self.find.source_hits.is_none() {
                if let Some(page) = &self.source_page {
                    self.find.source_hits = Some(
                        found
                            .ranges()
                            .iter()
                            .filter_map(|range| {
                                let a = page.projection.position_at(range.start)?;
                                let b = page.projection.position_at(range.end)?;
                                (a.block == b.block).then_some(SearchHit {
                                    block: a.block,
                                    region: SearchRegion::Text,
                                    start: a.utf16,
                                    end: b.utf16,
                                })
                            })
                            .collect(),
                    );
                }
            }
        }
        if !self.find.reveal {
            return;
        }
        let Some(hit) = self
            .find
            .overlay(key.target)
            .and_then(|overlay| overlay.hits.get(self.find.active).copied())
        else {
            return;
        };
        let geometry = match key.target {
            Target::Source => self
                .source_page
                .as_ref()
                .zip(v.source)
                .and_then(|(page, area)| Some((page.layout()?, area.height(), page.ready()))),
            Target::Rich => self
                .page
                .as_ref()
                .and_then(|page| Some((page.layout()?, v.area.height(), page.ready()))),
        };
        let Some((layout, height, ready)) = geometry else {
            return;
        };
        let Some(top) = layout
            .document_match_rects(hit, 0)
            .and_then(|r| r.first().map(|r| r.top))
            .or_else(|| ready.then(|| layout.block_top(hit.block)).flatten())
        else {
            if ready {
                self.find.reveal = false;
            }
            return;
        };
        // Center a revealed hit below the floating search controls.
        let y = (top - height * 0.32).max(0.);
        let max = scroll_max(layout, height);
        if !ready && y > max {
            return;
        }
        match key.target {
            Target::Source => self.source_scroll = y.min(max),
            Target::Rich => self.rich_scroll = y.min(max),
        }
        self.find.reveal = false;
        self.reveal = None;
        self.scroll_to_end = None;
        self.request_scroll_sync(key.target);
        self.apply_scroll_sync(v);
    }
}

fn replacement_request_is_current(
    result_key: Option<FindKey>,
    live_key: FindKey,
    current: Option<ReplaceTicket>,
    submitted: ReplaceTicket,
    native_query_current: bool,
) -> bool {
    native_query_current && result_key == Some(live_key) && current == Some(submitted)
}

fn replacement_error(error: SourceFindError) -> &'static str {
    match error {
        SourceFindError::Truncated => "匹配太多，不能全部替换。请缩小查找范围。",
        SourceFindError::ReplacementTooLarge
        | SourceFindError::Edit(EditError::HistoryBudgetExceeded) => {
            "这次替换超出可撤销大小，未修改文档。请分批替换。"
        }
        SourceFindError::Edit(EditError::Unsupported | EditError::InvalidBoundary) => {
            "替换会影响格式或跨越受保护的内容，未修改文档。请切换到源码。"
        }
        SourceFindError::InvalidReplacement => "替换内容不能包含空字符，未修改文档。",
        SourceFindError::Edit(EditError::ReadOnly) => "此视图只读，未修改文档。",
        SourceFindError::Edit(EditError::Stale)
        | SourceFindError::NoMatch
        | SourceFindError::Cancelled
        | SourceFindError::QueryTooLong => "查找结果不可用，未替换。请核对当前结果后重试。",
    }
}
