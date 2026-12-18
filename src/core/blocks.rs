//! Rich reader blocks wrap the shared Markdown parser rather than replace it.
use super::{html::standalone_table, table::{self, CellSources, Table}};
use crate::core::{ImageSpec, ParseOptions, SharedBlock};
use crate::Document;
use pulldown_cmark::{Alignment, Event, Options, Parser, Tag, TagEnd};
use std::{
    borrow::Cow,
    ops::Range,
    path::{Path, PathBuf},
};

/// Rich document wrapper covering tables, images and basic Markdown blocks.
pub struct ReaderDocument {
    pub(crate) nodes: Vec<ReaderBlock>,
    pub(crate) options: ParseOptions,
}

impl ReaderDocument {
    /// Return the parsed source body of a code block at a document block index.
    /// Fences and language markers are omitted; indentation and final newlines
    /// in the code body are retained, even when the final newline isn't painted.
    pub fn code_source(&self, index: usize) -> Option<Cow<'_, str>> {
        let ReaderBlock::Basic(block) = self.nodes.get(index)? else {
            return None;
        };
        if !matches!(block.kind, crate::core::Kind::Code) {
            return None;
        }
        let text = block.display_text().as_ref();
        if block.code_final_lf {
            let mut source = String::with_capacity(text.len() + 1);
            source.push_str(text);
            source.push('\n');
            Some(Cow::Owned(source))
        } else {
            Some(Cow::Borrowed(text))
        }
    }

    /// Number of blocks if the document is small enough for a navigation index
    /// and has no externally resolved image geometry.
    pub fn navigation_block_count(&self) -> Option<usize> {
        use crate::core::Kind;
        (self.nodes.len() <= crate::navigation::MAX_BLOCKS
            && !self.nodes.iter().any(|node| match node {
                ReaderBlock::Basic(block) => matches!(block.kind, Kind::Image(_)),
                ReaderBlock::Image(_) => true,
                ReaderBlock::Table(_) => false,
            }))
        .then_some(self.nodes.len())
    }

    /// Bound the CPU cost of an optional precise navigation preview. The full
    /// resumable layout remains responsible for larger or more complex targets.
    #[doc(hidden)]
    pub fn navigation_window_is_small(&self, range: std::ops::Range<usize>) -> bool {
        let Some(nodes) = self.nodes.get(range) else {
            return false;
        };
        if nodes.is_empty() || nodes.len() > 64 {
            return false;
        }
        let (mut bytes, mut cells) = (0usize, 0usize);
        for node in nodes {
            match node {
                ReaderBlock::Image(_) => return false,
                ReaderBlock::Basic(block) => {
                    let n = block.display_text().len();
                    if matches!(block.kind, crate::core::Kind::Image(_)) || n > 12 * 1024 {
                        return false;
                    }
                    bytes = bytes.saturating_add(n);
                }
                ReaderBlock::Table(table) => {
                    for row in &table.rows {
                        cells = cells.saturating_add(row.len());
                        if cells > 192 {
                            return false;
                        }
                        bytes = row
                            .iter()
                            .fold(bytes, |total, cell| total.saturating_add(cell.source_len()));
                    }
                }
            }
            if bytes > 96 * 1024 {
                return false;
            }
        }
        true
    }

    pub fn parse(markdown: &str) -> Self {
        Self::parse_with_options(markdown, ParseOptions::default())
    }

    /// 按指定选项解析富文档；`options.html` 同样作用于 Markdown 片段与表格单元格。
    pub fn parse_with_options(markdown: &str, options: ParseOptions) -> Self {
        Self {
            nodes: parse(markdown, options),
            options,
        }
    }

    #[cfg(feature = "editor")]
    pub(crate) fn parse_with_origins(markdown: &str, options: ParseOptions) -> (Self, Vec<Range<usize>>) {
        let (document, origins, _) = Self::parse_editor(markdown, options, false);
        (document, origins)
    }

    #[cfg(feature = "editor")]
    pub(crate) fn parse_editor(
        markdown: &str,
        options: ParseOptions,
        capture_islands: bool,
    ) -> (Self, Vec<Range<usize>>, Vec<Range<usize>>) {
        let mut collector = Blocks {
            nodes: Vec::new(),
            origins: Some(Vec::new()),
            html_islands: capture_islands.then(Vec::new),
        };
        collect(markdown, options, &mut collector);
        (
            Self { nodes: collector.nodes, options },
            collector.origins.unwrap(),
            collector.html_islands.unwrap_or_default(),
        )
    }
}

pub(crate) enum ReaderBlock {
    Basic(SharedBlock),
    Table(Table),
    Image(Image),
}

pub(crate) struct Image {
    pub spec: ImageSpec,
    pub align: Alignment,
}

pub(crate) fn parse(markdown: &str, options: ParseOptions) -> Vec<ReaderBlock> {
    let mut out = Blocks::default();
    collect(markdown, options, &mut out);
    out.nodes
}

#[derive(Default)]
struct Blocks {
    nodes: Vec<ReaderBlock>,
    #[cfg(feature = "editor")]
    origins: Option<Vec<Range<usize>>>,
    #[cfg(feature = "editor")]
    html_islands: Option<Vec<Range<usize>>>,
}

impl Blocks {
    fn push(&mut self, node: ReaderBlock, origin: Range<usize>) {
        #[cfg(feature = "editor")]
        if let Some(origins) = &mut self.origins {
            origins.push(origin);
        }
        #[cfg(not(feature = "editor"))]
        let _ = origin;
        self.nodes.push(node);
    }

    fn append_basic(
        &mut self,
        source: &str,
        origin: Range<usize>,
        trusted: Range<usize>,
        options: ParseOptions,
    ) {
        let markdown = &source[origin.clone()];
        let freeze = |mut block: crate::core::Block| {
            if let crate::core::Kind::Heading(heading) = &mut block.kind {
                heading.source_range = heading.source_range.take().and_then(|local| {
                    let global = origin.start + local.start..origin.start + local.end;
                    (global.start >= trusted.start && global.end <= trusted.end).then_some(global)
                });
            }
            #[cfg(feature = "editor")]
            if let Some(marker) = &mut block.marker {
                marker.source_item = marker.source_item.take().and_then(|local| {
                    let global = origin.start + local.start..origin.start + local.end;
                    (global.start >= trusted.start && global.end <= trusted.end).then_some(global)
                });
                marker.source_task_marker = marker
                    .source_task_marker
                    .map(|at| origin.start + at)
                    .filter(|&at| at >= trusted.start && at + 3 <= trusted.end);
            }
            #[cfg(feature = "editor")]
            block.inline_sources.retain_mut(|inline| {
                inline.raw.start += origin.start;
                inline.raw.end += origin.start;
                inline.raw.start >= trusted.start && inline.raw.end <= trusted.end
            });
            ReaderBlock::Basic(block.into())
        };
        #[cfg(feature = "editor")]
        if let Some(origins) = &mut self.origins {
            let (document, ranges) = Document::parse_with_origins(markdown, options);
            origins.extend(ranges.into_iter().map(|r| origin.start + r.start..origin.start + r.end));
            self.nodes.extend(document.blocks.into_iter().map(freeze));
            return;
        }
        self.nodes.extend(Document::parse_with_options(markdown, options).blocks.into_iter()
            .map(freeze));
    }
}

fn collect(markdown: &str, options: ParseOptions, out: &mut Blocks) {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut events = Parser::new_ext(markdown, opts).into_offset_iter();
    let mut cursor = 0;
    let mut cells = CellSources::default();
    let mut nesting = 0usize;
    let mut heading = None::<Range<usize>>;
    // Rich images may split a heading into fragments. The outline still
    // describes rendered blocks, but a fragment is not a source heading range.
    let mut source_trust_start = 0;
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::Table(align)) => {
                out.append_basic(markdown, cursor..range.start, source_trust_start..range.start, options);
                #[cfg(feature = "editor")]
                let track_origins = out.origins.is_some() && nesting == 0;
                #[cfg(not(feature = "editor"))]
                let track_origins = false;
                out.push(ReaderBlock::Table(table::parse(
                    align,
                    markdown,
                    &mut events,
                    &mut cells,
                    track_origins,
                )), range.clone());
                cursor = range.end;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let trusted_end = heading.as_ref().map_or(range.start, |r| r.start);
                out.append_basic(markdown, cursor..range.start, source_trust_start..trusted_end, options);
                source_trust_start = heading.as_ref().map_or(range.end, |r| r.end);
                let mut alt = String::new();
                for (event, _) in events.by_ref() {
                    match event {
                        Event::Text(text) | Event::Code(text) => alt.push_str(&text),
                        Event::End(TagEnd::Image) => break,
                        _ => {}
                    }
                }
                out.push(ReaderBlock::Image(Image {
                    spec: ImageSpec {
                        dest: dest_url.into_string(),
                        alt,
                        width: None,
                        height: None,
                    },
                    align: Alignment::None,
                }), range.clone());
                cursor = range.end;
            }
            Event::Start(Tag::HtmlBlock) if options.html && nesting == 0 => {
                #[cfg(feature = "editor")]
                if let Some(islands) = &mut out.html_islands {
                    islands.push(range.clone());
                }
                if let Some(table) = standalone_table(&markdown[range.clone()]) {
                    out.append_basic(markdown, cursor..range.start, source_trust_start..range.start, options);
                    out.push(ReaderBlock::Table(table), range.clone());
                    cursor = range.end;
                    for (event, _) in events.by_ref() {
                        if event == Event::End(TagEnd::HtmlBlock) {
                            break;
                        }
                    }
                } else {
                    nesting += 1;
                }
            }
            Event::Start(Tag::Heading { .. }) => {
                heading = Some(range);
                nesting += 1;
            }
            Event::End(TagEnd::Heading(_)) => {
                heading = None;
                nesting = nesting.saturating_sub(1);
            }
            Event::Start(_) => nesting += 1,
            Event::End(_) => nesting = nesting.saturating_sub(1),
            _ => {}
        }
    }
    out.append_basic(markdown, cursor..markdown.len(), source_trust_start..markdown.len(), options);
}

/// Read only images located under the document's directory, even through symlinks.
pub(crate) fn local_image(root: &Path, dest: &str) -> Option<PathBuf> {
    if dest.starts_with("//") || dest.contains(':') {
        return None;
    }
    let relative = Path::new(dest);
    if !relative.components().all(|c| {
        matches!(
            c,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    }) {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let path = root.join(relative).canonicalize().ok()?;
    (path.starts_with(&root) && path.is_file()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_source_keeps_body_bytes_not_fences() {
        let doc = ReaderDocument::parse(concat!(
            "before\n\n",
            "```rust\nlet x = 1;\n    println!(\"中\");\n\n```\n\n",
            "```\nsecond block\n```\n",
        ));
        assert_eq!(doc.code_source(0), None);
        assert_eq!(
            doc.code_source(1).as_deref(),
            Some("let x = 1;\n    println!(\"中\");\n\n")
        );
        assert_eq!(doc.code_source(2).as_deref(), Some("second block\n"));
        assert_eq!(doc.code_source(3), None);
    }

    #[test]
    fn rich_blocks_do_not_discard_adjacent_text() {
        let result = parse(
            "before\n\n| a | b |\n| --- | ---: |\n| 中 | **bold** |\n\n![示例](photo.png)\n\nafter\n\n---",
            ParseOptions::default(),
        );
        assert_eq!(result.len(), 5);
        let ReaderBlock::Table(table) = &result[1] else {
            panic!("missing table")
        };
        assert_eq!(
            table.rows[1].iter().map(|c| c.text()).collect::<Vec<_>>(),
            ["中", "**bold**"]
        );
        let ReaderBlock::Image(image) = &result[2] else {
            panic!("missing image")
        };
        assert_eq!(image.spec.alt, "示例");
        assert!(
            matches!(&result[4], ReaderBlock::Basic(x) if matches!(x.kind, crate::core::Kind::Rule))
        );
    }
}
