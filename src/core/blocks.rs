//! Rich reader blocks wrap the shared Markdown parser rather than replace it.
use super::table::{self, CellSources, Table};
use crate::core::{ImageSpec, ParseOptions, SharedBlock};
use crate::Document;
use pulldown_cmark::{Alignment, Event, Options, Parser, Tag, TagEnd};
use std::path::{Path, PathBuf};

/// Rich document wrapper covering tables, images and basic Markdown blocks.
pub struct ReaderDocument {
    pub(crate) nodes: Vec<ReaderBlock>,
    pub(crate) options: ParseOptions,
}

impl ReaderDocument {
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
        let Some(nodes) = self.nodes.get(range) else { return false };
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
                        bytes = row.iter().fold(bytes, |total, cell| total.saturating_add(cell.source_len()));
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
    let opts = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut events = Parser::new_ext(markdown, opts).into_offset_iter();
    let mut cursor = 0;
    let mut out = Vec::new();
    let mut cells = CellSources::default();
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::Table(align)) => {
                append_basic(&mut out, &markdown[cursor..range.start], options);
                out.push(ReaderBlock::Table(table::parse(
                    align,
                    markdown,
                    &mut events,
                    &mut cells,
                )));
                cursor = range.end;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                append_basic(&mut out, &markdown[cursor..range.start], options);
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
                }));
                cursor = range.end;
            }
            _ => {}
        }
    }
    append_basic(&mut out, &markdown[cursor..], options);
    out
}

fn append_basic(out: &mut Vec<ReaderBlock>, markdown: &str, options: ParseOptions) {
    out.extend(
        Document::parse_with_options(markdown, options)
            .blocks
            .into_iter()
            .map(|block| ReaderBlock::Basic(block.into())),
    );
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
