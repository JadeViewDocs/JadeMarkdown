//! Renderer-independent Markdown document model.
use pulldown_cmark::Alignment;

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
    Heading(u8),
    Code,
    Rule,
    Image(ImageSpec),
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
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Marker {
    Bullet,
    Ordered(u64),
    Task(bool),
}
