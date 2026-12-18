//! Width-independent table cells, shared by live and full layouts.
use super::{Block, Document, Face, ParseOptions, SharedBlock};
use pulldown_cmark::{Alignment, Event, Tag, TagEnd};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, OnceLock},
};

pub(crate) struct Table {
    pub align: Vec<Alignment>,
    pub rows: Vec<Vec<Arc<TableCell>>>,
    #[cfg(feature = "editor")]
    pub(crate) source_rows: Option<Vec<TableSourceRow>>,
}

#[cfg(feature = "editor")]
pub(crate) struct TableSourceRow {
    pub(crate) raw: Range<usize>,
    pub(crate) cells: Vec<Option<TableSourceCell>>,
}

#[cfg(feature = "editor")]
pub(crate) struct TableSourceCell {
    pub(crate) raw: Range<usize>,
    pub(crate) plain: bool,
}

pub(crate) struct TableCell {
    source: Box<str>,
    header: bool,
    parsed: OnceLock<SharedBlock>,
}

impl TableCell {
    fn new(source: &str, header: bool) -> Self {
        Self {
            source: source.into(),
            header,
            parsed: OnceLock::new(),
        }
    }

    pub(super) fn from_html(block: Block, header: bool) -> Arc<Self> {
        Arc::new(Self {
            source: Box::default(),
            header,
            parsed: OnceLock::from(Self::style_block(block, header)),
        })
    }

    pub(crate) fn header(&self) -> bool {
        self.header
    }

    pub(crate) fn source_len(&self) -> usize {
        if self.source.is_empty() {
            self.parsed.get().map_or(0, |block| block.display_text().len())
        } else {
            self.source.len()
        }
    }

    pub(crate) fn block(&self, options: ParseOptions) -> &SharedBlock {
        self.parsed.get_or_init(|| self.parse_block(options))
    }

    // A search must not populate the layout cache for every offscreen cell.
    pub(crate) fn search_block(&self, options: ParseOptions) -> SharedBlock {
        self.parsed.get().cloned().unwrap_or_else(|| self.parse_block(options))
    }

    fn parse_block(&self, options: ParseOptions) -> SharedBlock {
        let block = Document::parse_with_options(&self.source, options)
            .blocks
            .into_iter()
            .next()
            .unwrap_or_default();
        Self::style_block(block, self.header)
    }

    fn style_block(mut block: Block, header: bool) -> SharedBlock {
        if header {
            for run in &mut block.runs {
                run.face = Face { bold: true, ..run.face };
            }
        }
        block.into()
    }

    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        &self.source
    }
}

#[derive(Default)]
pub(crate) struct CellSources<'a> {
    cells: HashMap<(&'a str, bool), Arc<TableCell>>,
}

impl<'a> CellSources<'a> {
    pub(crate) fn cell(&mut self, text: &'a str, header: bool) -> Arc<TableCell> {
        if let Some(cell) = self.cells.get(&(text, header)) {
            return Arc::clone(cell);
        }
        let cell = Arc::new(TableCell::new(text, header));
        if self.cells.len() < 4096 && text.len() <= 1024 {
            self.cells.insert((text, header), Arc::clone(&cell));
        }
        cell
    }
}

pub(crate) fn parse<'a>(
    align: Vec<Alignment>,
    source: &'a str,
    events: &mut impl Iterator<Item = (Event<'a>, Range<usize>)>,
    cells: &mut CellSources<'a>,
    track_origins: bool,
) -> Table {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    #[cfg(not(feature = "editor"))]
    let _ = track_origins;
    #[cfg(feature = "editor")]
    let mut source_rows = (track_origins && align.len() <= 256).then(Vec::new);
    #[cfg(feature = "editor")]
    let (mut source_row, mut in_cell) = (None::<TableSourceRow>, false);
    for (event, range) in events {
        match event {
            #[cfg(feature = "editor")]
            Event::Start(Tag::TableHead | Tag::TableRow) if source_rows.is_some() => {
                source_row = Some(TableSourceRow { raw: range, cells: Vec::new() });
            }
            Event::Start(Tag::TableCell) => {
                row.push(cells.cell(source[range.clone()].trim(), rows.is_empty()));
                #[cfg(feature = "editor")]
                if let Some(row) = &mut source_row {
                    // GFM synthesizes missing cells at the row's end. They
                    // have no source-owned slot to edit, unlike explicit `||`.
                    row.cells.push((range.start < row.raw.end && range.end <= row.raw.end)
                        .then_some(TableSourceCell { raw: range, plain: true }));
                    in_cell = true;
                }
            }
            #[cfg(feature = "editor")]
            Event::End(TagEnd::TableCell) => in_cell = false,
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                rows.push(std::mem::take(&mut row));
                #[cfg(feature = "editor")]
                if let (Some(all), Some(row)) = (&mut source_rows, source_row.take()) {
                    all.push(row);
                }
            }
            Event::End(TagEnd::Table) => break,
            #[cfg(feature = "editor")]
            event if in_cell && !matches!(event, Event::Text(_)) => {
                if let Some(Some(cell)) = source_row.as_mut().and_then(|row| row.cells.last_mut()) {
                    cell.plain = false;
                }
            }
            _ => {}
        }
    }
    Table {
        align,
        rows,
        #[cfg(feature = "editor")]
        source_rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_cells_share_source_but_header_styles_do_not() {
        let mut sources = CellSources::default();
        let a = sources.cell("sample", false);
        let b = sources.cell("sample", false);
        let header = sources.cell("sample", true);
        let options = ParseOptions::default();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(std::ptr::eq(a.block(options), b.block(options)));
        assert!(!Arc::ptr_eq(&a, &header));
        assert!(!a.block(options).styled_text().next().unwrap().1.face.bold);
        assert!(
            header
                .block(options)
                .styled_text()
                .next()
                .unwrap()
                .1
                .face
                .bold
        );
    }
}
