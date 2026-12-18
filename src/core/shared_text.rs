//! Freeze one UTF-8 text buffer per block; style runs only carry its offsets.
use super::{Block, Face, Kind, Marker};
use pulldown_cmark::Alignment;
use std::{ops::Deref, sync::Arc};

#[derive(Clone)]
pub(crate) struct SharedBlock(Arc<BlockSource>);

pub(crate) struct BlockSource {
    pub kind: Kind,
    pub language: Option<String>,
    pub depth: usize,
    pub quotes: usize,
    pub marker: Option<Marker>,
    pub align: Alignment,
    text: Arc<str>,
    pub(crate) code_final_lf: bool,
    #[cfg(feature = "editor")]
    pub(crate) inline_sources: Box<[super::model::InlineSource]>,
    styles: Box<[StyleRun]>,
}

pub(crate) struct StyleRun {
    end: usize,
    pub face: Face,
    pub link: Option<String>,
    pub link_start: bool,
    pub strike: bool,
}

impl From<Block> for SharedBlock {
    fn from(block: Block) -> Self {
        let Block {
            kind,
            language,
            mut runs,
            depth,
            quotes,
            marker,
            align,
            #[cfg(feature = "editor")]
            inline_sources,
        } = block;
        // The structural final newline does not create an extra painted line, but
        // must still be present when a host copies the input code.
        let code_final_lf =
            matches!(kind, Kind::Code) && runs.last().is_some_and(|run| run.text.ends_with('\n'));
        if code_final_lf {
            runs.last_mut().unwrap().text.pop();
        }
        let mut styles = Vec::with_capacity(runs.len());
        let mut freeze_style = |run: super::Run, end| {
            styles.push(StyleRun {
                end,
                face: run.face,
                link: run.link,
                link_start: run.link_start,
                strike: run.strike,
            });
        };
        let text = if runs.len() == 1 {
            let mut run = runs.pop().unwrap();
            let text = std::mem::take(&mut run.text);
            freeze_style(run, text.len());
            text.into()
        } else {
            let mut text = String::with_capacity(runs.iter().map(|r| r.text.len()).sum());
            for run in runs {
                text.push_str(&run.text);
                freeze_style(run, text.len());
            }
            text.into()
        };
        Self(Arc::new(BlockSource {
            kind,
            language,
            depth,
            quotes,
            marker,
            align,
            text,
            code_final_lf,
            #[cfg(feature = "editor")]
            inline_sources: inline_sources.into_boxed_slice(),
            styles: styles.into_boxed_slice(),
        }))
    }
}

impl Deref for SharedBlock {
    type Target = BlockSource;

    fn deref(&self) -> &BlockSource {
        &self.0
    }
}

impl SharedBlock {
    pub(crate) fn display_text(&self) -> &Arc<str> {
        &self.text
    }

    pub(crate) fn styled_text(&self) -> impl Iterator<Item = (&str, &StyleRun)> {
        let mut start = 0;
        self.styles.iter().map(move |style| {
            let text = &self.text[start..style.end];
            start = style.end;
            (text, style)
        })
    }

    pub(crate) fn styled_spans(&self, offset: usize) -> impl Iterator<Item = (std::ops::Range<usize>, &StyleRun)> {
        let first = self.styles.partition_point(|style| style.end <= offset);
        let mut start = if first == 0 { 0 } else { self.styles[first - 1].end };
        self.styles[first..].iter().map(move |style| {
            let span = start..style.end;
            start = style.end;
            (span, style)
        })
    }
}
