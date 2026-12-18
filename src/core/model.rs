//! Renderer-independent Markdown document model.
use pulldown_cmark::Alignment;
use std::{ops::Range, sync::{atomic::{AtomicUsize, Ordering}, Arc}};

/// Owned Markdown document. Parse again only when the source changes.
#[derive(Clone, Debug, Default)]
pub struct Document {
    pub(crate) blocks: Vec<Block>,
}

/// 解析选项；默认开启内嵌 HTML 白名单转译。
#[derive(Clone, Copy, Debug)]
pub struct ParseOptions {
    /// 关闭后内嵌 HTML 不再转译，而是按原始文本显示。
    pub html: bool,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self { html: true }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Script {
    #[default]
    Normal,
    Sub,
    Sup,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Face {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub underline: bool,
    pub highlight: bool,
    pub script: Script,
}

#[derive(Clone, Debug)]
pub(crate) struct Run {
    pub text: String,
    pub face: Face,
    pub link: Option<String>,
    pub link_start: bool,
    pub strike: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ImageSpec {
    pub dest: String,
    pub alt: String,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub(crate) enum Kind {
    #[default]
    Paragraph,
    Heading(Heading),
    Code,
    Rule,
    Image(ImageSpec),
}

#[derive(Clone, Debug)]
pub(crate) struct Heading {
    pub level: u8,
    pub source_range: Option<Range<usize>>,
}

#[cfg(feature = "editor")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InlineSourceKind {
    Code,
    InlineLink,
    Link,
    Html,
    Footnote,
}

#[cfg(feature = "editor")]
#[derive(Clone, Debug)]
pub(crate) struct InlineSource {
    pub(crate) kind: InlineSourceKind,
    pub(crate) raw: Range<usize>,
    pub(crate) displayed: Range<usize>,
}

#[derive(Clone, Debug)]
pub(crate) struct Block {
    pub kind: Kind,
    pub language: Option<String>,
    pub runs: Vec<Run>,
    pub depth: usize,
    pub quotes: usize,
    pub marker: Option<Marker>,
    pub align: Alignment,
    #[cfg(feature = "editor")]
    pub(crate) inline_sources: Vec<InlineSource>,
}

impl Default for Block {
    fn default() -> Self {
        Self {
            kind: Kind::default(),
            language: None,
            runs: Vec::new(),
            depth: 0,
            quotes: 0,
            marker: None,
            align: Alignment::None,
            #[cfg(feature = "editor")]
            inline_sources: Vec::new(),
        }
    }
}

/// Parsed list facts, independent of wrapping and the visible window.
#[derive(Clone, Debug)]
pub(crate) struct Marker {
    pub ordinal: Option<u64>,
    pub checked: Option<bool>,
    pub position: usize,
    #[cfg(feature = "editor")]
    pub(crate) source_single_line: bool,
    #[cfg(feature = "editor")]
    pub(crate) source_task_marker: Option<usize>,
    #[cfg(feature = "editor")]
    pub(crate) source_item: Option<Range<usize>>,
    count: Arc<AtomicUsize>,
}

#[derive(Default)]
pub(crate) struct ListState {
    pub next: Option<u64>,
    count: Arc<AtomicUsize>,
}

impl ListState {
    pub fn new(next: Option<u64>) -> Self {
        Self { next, ..Self::default() }
    }

    pub fn item(&mut self) -> Marker {
        let ordinal = self.next;
        self.next = ordinal.map(|value| value.saturating_add(1));
        Marker {
            ordinal,
            checked: None,
            position: self.count.fetch_add(1, Ordering::Relaxed) + 1,
            #[cfg(feature = "editor")]
            source_single_line: false,
            #[cfg(feature = "editor")]
            source_task_marker: None,
            #[cfg(feature = "editor")]
            source_item: None,
            count: Arc::clone(&self.count),
        }
    }
}

impl Marker {
    pub fn size(&self) -> usize {
        // Source lists finish parsing before the document can be published.
        self.count.load(Ordering::Relaxed)
    }

    pub fn set_task(previous: &mut Option<Self>, checked: bool) -> &mut Self {
        let marker = previous.get_or_insert_with(|| ListState::default().item());
        marker.checked = Some(checked);
        marker
    }
}
