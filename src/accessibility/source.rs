//! Derive semantic addresses on demand from the shared parsed source. No tree,
//! native handles, additional full-text buffers, or global per-node map.
use super::{
    AccessibilityAction as Action, AccessibilityContext, AccessibilityId as Id, AccessibilityNode,
    AccessibilityRole as Role, AccessibilityTextScript, AccessibilityTextStyle,
};
use crate::{
    core::{blocks::ReaderBlock, table::Table, Kind, Script, SharedBlock},
    search::SearchRegion,
    style::DEFAULT_COPY_LABEL, CodeTitleStyle, Event, ReaderDocument, Theme, ViewportAnchor,
};
use std::ops::Range;

pub(crate) const LABEL_BYTES: usize = 1024;
const COPY_PART: usize = 1;
// Part 2 is unused for a text span: offset 0 maps to the block root.
const TITLE_PART: usize = 2;
const TEXT_PART: usize = 2;
const LINK_PART: usize = 3;
// One cell address and up to 255 link children per cell. Ordinary paragraph
// links use byte addresses and do not have this per-cell ceiling.
const CELL_STRIDE: usize = 256;

pub(crate) struct SourceNode<'a> {
    pub node: AccessibilityNode<'a>,
    pub place: Place<'a>,
    url: Option<&'a str>,
}

#[derive(Clone)]
pub(crate) enum Place<'a> {
    Block,
    CodeTitle,
    CodeToolbar,
    Text {
        text: &'a str,
        bytes: Range<usize>,
        region: SearchRegion,
    },
    Cell {
        row: usize,
        column: usize,
    },
}

pub(crate) fn root(block: usize) -> Id {
    Id { block, part: 0 }
}

pub(crate) fn copy(block: usize) -> Id {
    Id {
        block,
        part: COPY_PART,
    }
}

pub(crate) fn title(block: usize) -> Id {
    Id { block, part: TITLE_PART }
}

fn code_order(part: usize) -> usize {
    match part {
        TITLE_PART => 0,
        COPY_PART => 1,
        0 => 2,
        _ => part,
    }
}

#[derive(Clone, Copy, Default)]
struct Toolbar<'a> {
    title: Option<&'a CodeTitleStyle>,
    copy: bool,
}

impl<'a> Toolbar<'a> {
    fn for_theme(theme: &'a Theme) -> Self {
        if !theme.code_toolbar_enabled {
            return Self::default();
        }
        Self {
            title: theme.code_title.enabled.then_some(&theme.code_title),
            copy: theme.code_copy.accessibility_label().is_some(),
        }
    }

    fn title_visible(self, body: &SharedBlock) -> bool {
        self.title
            .is_some_and(|style| !style.label(body.language.as_deref()).is_empty())
    }
}

pub(crate) fn text_id(block: usize, offset: usize) -> Option<Id> {
    Some(if offset == 0 {
        root(block)
    } else {
        Id {
            block,
            part: offset.checked_mul(4)?.checked_add(TEXT_PART)?,
        }
    })
}

pub(crate) fn link_id(block: usize, offset: usize) -> Option<Id> {
    Some(Id {
        block,
        part: offset.checked_mul(4)?.checked_add(LINK_PART)?,
    })
}

pub(crate) fn cell_id(block: usize, index: usize, child: usize) -> Option<Id> {
    if child >= CELL_STRIDE {
        return None;
    }
    Some(Id {
        block,
        part: index.checked_mul(CELL_STRIDE)?.checked_add(child + 1)?,
    })
}

pub(crate) fn cell_parts(table: &Table, id: Id) -> Option<(usize, usize, usize)> {
    let pos = id.part.checked_sub(1)?;
    let columns = table.align.len().max(1);
    let cell = pos / CELL_STRIDE;
    Some((cell / columns, cell % columns, pos % CELL_STRIDE))
}

pub(crate) fn boundary_after(text: &str, offset: usize) -> usize {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

pub(crate) fn chunk(text: &str, offset: usize) -> Range<usize> {
    boundary_after(text, offset)..boundary_after(text, offset.saturating_add(LABEL_BYTES))
}

fn label(text: &str) -> &str {
    &text[..boundary_after(text, LABEL_BYTES)]
}

pub(crate) struct Link<'a> {
    pub bytes: Range<usize>,
    pub url: &'a str,
}

pub(crate) fn links(body: &SharedBlock) -> impl Iterator<Item = Link<'_>> {
    let mut runs = body.styled_text().peekable();
    let mut offset = 0;
    std::iter::from_fn(move || loop {
        let (text, run) = runs.next()?;
        let start = offset;
        offset += text.len();
        let Some(url) = run.link.as_deref() else {
            continue;
        };
        while runs
            .peek()
            .is_some_and(|(_, r)| !r.link_start && r.link.as_deref() == Some(url))
        {
            offset += runs.next().unwrap().0.len();
        }
        if start < offset {
            return Some(Link {
                bytes: start..offset,
                url,
            });
        }
    })
}

fn basic_role(body: &SharedBlock) -> Role {
    match &body.kind {
        Kind::Heading(heading) => Role::Heading { level: heading.level },
        Kind::Code => Role::CodeBlock,
        Kind::Rule => Role::Separator,
        Kind::Image(_) => Role::Image,
        Kind::Paragraph => match &body.marker {
            Some(marker) => match marker.checked {
                Some(checked) => Role::Task { depth: body.depth, checked },
                None => Role::ListItem { depth: body.depth, ordinal: marker.ordinal },
            },
            None if body.quotes > 0 => Role::BlockQuote { depth: body.quotes },
            None => Role::Paragraph,
        },
    }
}

fn make<'a>(
    id: Id,
    parent: Option<Id>,
    role: Role,
    text: &'a str,
    place: Place<'a>,
    action: Option<Action>,
    url: Option<&'a str>,
) -> SourceNode<'a> {
    SourceNode {
        node: AccessibilityNode {
            id,
            parent,
            role,
            label: label(text),
            bounds: None,
            action,
        },
        place,
        url,
    }
}

impl ReaderDocument {
    pub(crate) fn accessibility_source(&self, id: Id) -> Option<SourceNode<'_>> {
        let top = root(id.block);
        Some(match self.nodes.get(id.block)? {
            ReaderBlock::Image(image) if id.part == 0 => make(
                id,
                None,
                Role::Image,
                image.spec.alt.trim(),
                Place::Block,
                None,
                None,
            ),
            ReaderBlock::Image(_) => return None,
            ReaderBlock::Basic(body) => {
                let text = body.display_text().as_ref();
                match id.part {
                    0 => match &body.kind {
                        Kind::Image(image) => {
                            make(id, None, Role::Image, image.alt.trim(), Place::Block, None, None)
                        }
                        Kind::Rule => make(id, None, Role::Separator, "", Place::Block, None, None),
                        _ => {
                            let bytes = chunk(text, 0);
                            make(
                                id,
                                None,
                                basic_role(body),
                                &text[bytes.clone()],
                                Place::Text {
                                    text,
                                    bytes,
                                    region: SearchRegion::Text,
                                },
                                None,
                                None,
                            )
                        }
                    },
                    TITLE_PART if matches!(body.kind, Kind::Code) => make(
                        id,
                        None,
                        Role::CodeTitle,
                        CodeTitleStyle::default_label(body.language.as_deref()),
                        Place::CodeTitle,
                        None,
                        None,
                    ),
                    COPY_PART if matches!(body.kind, Kind::Code) => make(
                        id,
                        None,
                        Role::CodeCopy,
                        DEFAULT_COPY_LABEL,
                        Place::CodeToolbar,
                        Some(Action::Copy),
                        None,
                    ),
                    part if part % 4 == TEXT_PART => {
                        let offset = part / 4;
                        if offset == 0 || offset % LABEL_BYTES != 0 || offset >= text.len() {
                            return None;
                        }
                        let bytes = chunk(text, offset);
                        make(
                            id,
                            Some(top),
                            Role::Paragraph,
                            &text[bytes.clone()],
                            Place::Text {
                                text,
                                bytes,
                                region: SearchRegion::Text,
                            },
                            None,
                            None,
                        )
                    }
                    part if part % 4 == LINK_PART => {
                        let link = links(body).find(|link| link.bytes.start == part / 4)?;
                        make(
                            id,
                            Some(top),
                            Role::Link,
                            &text[link.bytes.clone()],
                            Place::Text {
                                text,
                                bytes: link.bytes,
                                region: SearchRegion::Text,
                            },
                            Some(Action::Activate),
                            Some(link.url),
                        )
                    }
                    _ => return None,
                }
            }
            ReaderBlock::Table(table) if id.part == 0 => make(
                id,
                None,
                Role::Table {
                    rows: table.rows.len(),
                    columns: table.align.len(),
                },
                "",
                Place::Block,
                None,
                None,
            ),
            ReaderBlock::Table(table) => {
                let (row, column, child) = cell_parts(table, id)?;
                let cell = table.rows.get(row)?.get(column)?;
                let body = cell.block(self.options);
                let text = body.display_text().as_ref();
                if child == 0 {
                    make(
                        id,
                        Some(top),
                        Role::TableCell {
                            row,
                            column,
                            header: cell.header(),
                        },
                        text,
                        Place::Cell { row, column },
                        None,
                        None,
                    )
                } else {
                    let link = links(body).nth(child - 1)?;
                    let cell = Id {
                        block: id.block,
                        part: id.part - child,
                    };
                    make(
                        id,
                        Some(cell),
                        Role::Link,
                        &text[link.bytes.clone()],
                        Place::Text {
                            text,
                            bytes: link.bytes,
                            region: SearchRegion::TableCell { row, column },
                        },
                        Some(Action::Activate),
                        Some(link.url),
                    )
                }
            }
        })
    }

    /// Read an addressed semantic item without layout, bitmap, or tree materialization.
    /// An off-screen item has a label and role but no fabricated bounds.
    pub fn accessibility_read(&self, id: Id) -> Option<AccessibilityNode<'_>> {
        Some(self.accessibility_source(id)?.node)
    }

    /// Collection membership and task state for a source block. Adapters
    /// publish these on the item, not on each inline link or continuation.
    pub fn accessibility_context(&self, id: Id) -> AccessibilityContext {
        let Some(ReaderBlock::Basic(body)) = self.nodes.get(id.block) else {
            return AccessibilityContext::default();
        };
        let marker = body.marker.as_ref().filter(|_| id.part == 0);
        AccessibilityContext {
            quote_depth: body.quotes,
            list_depth: body.depth,
            list_ordinal: marker.and_then(|item| item.ordinal),
            position_in_set: marker.map(|item| item.position),
            set_size: marker.map(|item| item.size()),
            checked: marker.and_then(|item| item.checked),
        }
    }

    /// Formatting of a requested source span's bounded announced text.
    /// Never creates extra focus stops or scans a long link's whole label.
    pub fn accessibility_text_styles(&self, id: Id) -> Option<impl Iterator<Item = AccessibilityTextStyle> + '_> {
        let lookup_cell = |row: usize, column: usize| {
            let ReaderBlock::Table(table) = self.nodes.get(id.block)? else { return None };
            Some(table.rows.get(row)?.get(column)?.block(self.options))
        };
        let source = self.accessibility_source(id)?;
        let (body, span) = match source.place {
            Place::Text { bytes, region: SearchRegion::Text, .. } => {
                let ReaderBlock::Basic(body) = self.nodes.get(id.block)? else { return None };
                (body, bytes)
            }
            Place::Text { bytes, region: SearchRegion::TableCell { row, column }, .. } => {
                (lookup_cell(row, column)?, bytes)
            }
            Place::Cell { row, column } => {
                let body = lookup_cell(row, column)?;
                (body, 0..boundary_after(body.display_text(), LABEL_BYTES))
            }
            _ => return None,
        };
        let display = body.display_text().as_ref();
        let first = span.start;
        let last = boundary_after(display, first.saturating_add(LABEL_BYTES)).min(span.end);
        let mut utf16_offset = 0;
        Some(body.styled_spans(first)
            .take_while(move |(run, _)| run.start < last)
            .filter_map(move |(run, style)| {
                let bytes = run.start.max(first)..run.end.min(last);
                let len = display.get(bytes)?.encode_utf16().count();
                if len == 0 { return None }
                let start = utf16_offset;
                utf16_offset += len;
                Some(AccessibilityTextStyle {
                    range: start..utf16_offset,
                    bold: style.face.bold,
                    italic: style.face.italic,
                    inline_code: style.face.code && !matches!(body.kind, Kind::Code),
                    underline: style.face.underline,
                    highlight: style.face.highlight,
                    strike: style.strike,
                    script: match style.face.script {
                        Script::Normal => AccessibilityTextScript::Normal,
                        Script::Sub => AccessibilityTextScript::Subscript,
                        Script::Sup => AccessibilityTextScript::Superscript,
                    },
                })
            }))
    }

    fn is_accessibility_content(&self, block: usize) -> bool {
        match self.nodes.get(block) {
            Some(ReaderBlock::Image(image)) => !image.spec.alt.trim().is_empty(),
            Some(ReaderBlock::Basic(body)) => match &body.kind {
                Kind::Image(image) => !image.alt.trim().is_empty(),
                _ => true,
            },
            Some(ReaderBlock::Table(_)) => true,
            None => false,
        }
    }

    /// Actual display text in a semantic source span, without the label cap
    /// or a clone. Screen-reader adapters may choose a bounded slice when
    /// exporting, but text movement must not infer source boundaries from labels.
    pub fn accessibility_text(&self, id: Id) -> Option<&str> {
        Some(self.accessibility_text_source(id)?.0)
    }

    fn accessibility_text_source(&self, id: Id) -> Option<(&str, usize, &str)> {
        let source = self.accessibility_source(id)?;
        let cell_number = |row: usize, column: usize| match self.nodes.get(id.block)? {
            ReaderBlock::Table(table) => row.checked_mul(table.align.len())?.checked_add(column),
            _ => None,
        };
        match source.place {
            Place::Text {
                text,
                bytes,
                region,
            } => {
                let cell = match region {
                    SearchRegion::Text => match self.nodes.get(id.block)? {
                        ReaderBlock::Basic(body) if matches!(body.kind, Kind::Code) => {
                            crate::core::CODE_BODY_CELL
                        }
                        _ => 0,
                    },
                    SearchRegion::TableCell { row, column } => cell_number(row, column)?,
                };
                Some((text.get(bytes.clone())?, cell, text.get(..bytes.start)?))
            }
            Place::Cell { row, column } => {
                let ReaderBlock::Table(table) = self.nodes.get(id.block)? else {
                    return None;
                };
                let text = table
                    .rows
                    .get(row)?
                    .get(column)?
                    .block(self.options)
                    .display_text()
                    .as_ref();
                Some((text, cell_number(row, column)?, ""))
            }
            _ => None,
        }
    }

    /// Translate UTF-16 offsets in the canonical display span to the same source
    /// endpoints used for visible selection and clipboard extraction.
    /// Refuse offsets inside a surrogate pair or beyond the span.
    pub fn accessibility_text_position(
        &self,
        id: Id,
        offset: usize,
    ) -> Option<crate::TextPosition> {
        let (text, cell, prefix) = self.accessibility_text_source(id)?;
        let mut consumed = 0usize;
        for c in text.chars() {
            if consumed >= offset {
                break;
            }
            consumed += c.len_utf16();
        }
        if consumed != offset {
            return None;
        }
        Some(crate::TextPosition {
            block: id.block,
            cell,
            offset: prefix.encode_utf16().count().checked_add(offset)?,
        })
    }

    /// Resolve only an action advertised by the source node. Coordinates in a
    /// semantic link event are empty: there was no pointer hit. Embedders keep
    /// their usual URL-open policy and own the system clipboard.
    pub fn accessibility_action(&self, id: Id, action: Action) -> Option<Event> {
        let source = self.accessibility_source(id)?;
        if source.node.action != Some(action) {
            return None;
        }
        Some(match action {
            Action::Activate => Event::LinkClick {
                url: source.url?.to_owned(),
                bounds: crate::skia::Rect::default(),
            },
            Action::Copy => {
                let ReaderBlock::Basic(body) = self.nodes.get(id.block)? else {
                    return None;
                };
                Event::CodeCopy {
                    index: id.block,
                    language: body.language.clone(),
                    text: self.code_source(id.block)?.into_owned(),
                }
            }
        })
    }

    /// Borrow the link target behind a source semantic address. Platform adapters can apply their existing URL-open policy without copying it.
    pub fn accessibility_link_url(&self, id: Id) -> Option<&str> {
        let source = self.accessibility_source(id)?;
        (source.node.action == Some(Action::Activate)).then_some(source.url).flatten()
    }

    /// Resolve a user activation against the current toolbar state. Host
    /// adapters should also reject stale or unpresented platform nodes.
    pub fn accessibility_action_with_theme(&self, id: Id, action: Action, theme: &Theme) -> Option<Event> {
        if action == Action::Copy && !Toolbar::for_theme(theme).copy {
            return None;
        }
        self.accessibility_action(id, action)
    }

    /// An anchor at the source target. Ask the ordinary progressive layout to
    /// measure around it; this does not start layout, I/O, or callbacks.
    pub fn accessibility_anchor(&self, id: Id) -> Option<ViewportAnchor> {
        let source = self.accessibility_source(id)?;
        let (region, position) = match source.place {
            Place::Text {
                text,
                bytes,
                region,
            } => (Some(region), text[..bytes.start].encode_utf16().count()),
            Place::Cell { row, column } => (Some(SearchRegion::TableCell { row, column }), 0),
            _ => (None, 0),
        };
        Some(ViewportAnchor::for_accessibility(
            id.block, region, position,
        ))
    }

    /// First or last content item without assuming toolbar controls exist.
    pub fn accessibility_edge(&self, forward: bool) -> Option<Id> {
        self.accessibility_edge_with_toolbar(forward, Toolbar::default())
    }

    /// First or last reading-order item for the host's current toolbar theme.
    pub fn accessibility_edge_with_theme(&self, forward: bool, theme: &Theme) -> Option<Id> {
        self.accessibility_edge_with_toolbar(forward, Toolbar::for_theme(theme))
    }

    fn accessibility_edge_with_toolbar(&self, forward: bool, toolbar: Toolbar<'_>) -> Option<Id> {
        let mut blocks = 0..self.nodes.len();
        if forward {
            blocks.find(|&block| self.is_accessibility_content(block))
                .map(|block| self.first_accessibility_item(block, toolbar))
        } else {
            blocks.rfind(|&block| self.is_accessibility_content(block))
                .map(|block| self.last_accessibility_item(block, toolbar))
        }
    }

    /// Adjacent content focus without assuming toolbar controls exist. No
    /// semantic tree or off-screen layout is built.
    pub fn accessibility_neighbor(&self, id: Id, forward: bool) -> Option<Id> {
        self.accessibility_neighbor_with_toolbar(id, forward, Toolbar::default())
    }

    /// Adjacent focus including code controls allowed by the current theme.
    /// The target may still require normal layout before acquiring real bounds.
    pub fn accessibility_neighbor_with_theme(
        &self,
        id: Id,
        forward: bool,
        theme: &Theme,
    ) -> Option<Id> {
        self.accessibility_neighbor_with_toolbar(id, forward, Toolbar::for_theme(theme))
    }

    pub(crate) fn accessibility_order(&self, id: Id) -> (usize, usize) {
        let code = matches!(
            self.nodes.get(id.block),
            Some(ReaderBlock::Basic(body)) if matches!(body.kind, Kind::Code)
        );
        (id.block, if code { code_order(id.part) } else { id.part })
    }

    fn accessibility_neighbor_with_toolbar(&self, id: Id, forward: bool, toolbar: Toolbar<'_>) -> Option<Id> {
        let node = self.nodes.get(id.block)?;
        let within = match node {
            ReaderBlock::Basic(body) => basic_neighbor(id, body, forward, toolbar),
            ReaderBlock::Table(table) => self.table_neighbor(id, table, forward),
            ReaderBlock::Image(_) => None,
        };
        within.or_else(|| {
            if forward {
                let next = id.block.checked_add(1)?;
                (next..self.nodes.len()).find(|&block| self.is_accessibility_content(block))
                    .map(|block| self.first_accessibility_item(block, toolbar))
            } else {
                (0..id.block).rfind(|&block| self.is_accessibility_content(block))
                    .map(|block| self.last_accessibility_item(block, toolbar))
            }
        })
    }

    /// Jump between real headings, without walking each paragraph, link, or
    /// table cell as a separate accessibility node.
    pub fn accessibility_heading(&self, from: Option<Id>, forward: bool) -> Option<Id> {
        let is_heading = |node: &ReaderBlock| matches!(node, ReaderBlock::Basic(body) if matches!(body.kind, Kind::Heading(_)));
        let index = if forward {
            let start = from.map_or(0, |id| id.block.saturating_add(1));
            self.nodes.get(start..)?.iter().position(is_heading)? + start
        } else {
            let end = from.map_or(self.nodes.len(), |id| id.block.min(self.nodes.len()));
            self.nodes[..end].iter().rposition(is_heading)?
        };
        Some(root(index))
    }

    fn first_accessibility_item(&self, block: usize, toolbar: Toolbar<'_>) -> Id {
        if let ReaderBlock::Basic(body) = &self.nodes[block] {
            if matches!(body.kind, Kind::Code) {
                if toolbar.title_visible(body) {
                    return title(block);
                }
                if toolbar.copy {
                    return copy(block);
                }
            }
        }
        root(block)
    }

    fn last_accessibility_item(&self, block: usize, toolbar: Toolbar<'_>) -> Id {
        match &self.nodes[block] {
            ReaderBlock::Basic(body) => basic_neighbor(
                Id {
                    block,
                    part: usize::MAX,
                },
                body,
                false,
                toolbar,
            )
            .unwrap_or(root(block)),
            ReaderBlock::Table(table) => (0..table.rows.len())
                .rev()
                .find_map(|row| {
                    let columns = table.align.len().max(1);
                    let column = table.rows[row].len().min(columns).checked_sub(1)?;
                    let cell = row.checked_mul(columns)?.checked_add(column)?;
                    self.last_accessibility_cell(block, table, cell)
                })
                .unwrap_or(root(block)),
            ReaderBlock::Image(_) => root(block),
        }
    }

    fn last_accessibility_cell(&self, block: usize, table: &Table, cell: usize) -> Option<Id> {
        let columns = table.align.len().max(1);
        let body = table
            .rows
            .get(cell / columns)?
            .get(cell % columns)?
            .search_block(self.options);
        cell_id(block, cell, links(&body).take(CELL_STRIDE - 1).count())
    }

    fn table_neighbor(&self, id: Id, table: &Table, forward: bool) -> Option<Id> {
        let columns = table.align.len().max(1);
        if id.part == 0 {
            if !forward {
                return None;
            }
            return table
                .rows
                .iter()
                .position(|row| !row.is_empty())
                .and_then(|row| cell_id(id.block, row.checked_mul(columns)?, 0));
        }
        let (row, col, child) = cell_parts(table, id)?;
        let cell = row.checked_mul(columns)?.checked_add(col)?;
        if forward {
            let cells = table.rows.get(row)?;
            let body = cells.get(col)?.search_block(self.options);
            if child + 1 < CELL_STRIDE && links(&body).nth(child).is_some() {
                return cell_id(id.block, cell, child + 1);
            }
            if col + 1 < cells.len().min(columns) {
                return cell_id(id.block, cell + 1, 0);
            }
            let next = (row + 1..table.rows.len()).find(|r| !table.rows[*r].is_empty())?;
            cell_id(id.block, next.checked_mul(columns)?, 0)
        } else if child > 0 {
            cell_id(id.block, cell, child - 1)
        } else if col > 0 {
            self.last_accessibility_cell(id.block, table, cell - 1)
        } else {
            let previous = (0..row).rev().find_map(|r| {
                let last = table.rows.get(r)?.len().min(columns).checked_sub(1)?;
                self.last_accessibility_cell(
                    id.block,
                    table,
                    r.checked_mul(columns)?.checked_add(last)?,
                )
            });
            Some(previous.unwrap_or(root(id.block)))
        }
    }
}

fn basic_neighbor(id: Id, body: &SharedBlock, forward: bool, toolbar: Toolbar<'_>) -> Option<Id> {
    let mut best: Option<Id> = None;
    let code = matches!(body.kind, Kind::Code);
    let order = |part| if code { code_order(part) } else { part };
    let mut consider = |at: Id| {
        let at_order = order(at.part);
        let current = order(id.part);
        let better = if forward {
            at_order > current && best.is_none_or(|b| at_order < order(b.part))
        } else {
            at_order < current && best.is_none_or(|b| at_order > order(b.part))
        };
        if better {
            best = Some(at);
        }
    };
    consider(root(id.block));
    if matches!(body.kind, Kind::Rule | Kind::Image(_)) {
        return best;
    }
    if code {
        if toolbar.title_visible(body) {
            consider(title(id.block));
        }
        if toolbar.copy {
            consider(copy(id.block));
        }
    }
    let text = body.display_text();
    let chunk_offset = id.part / (4 * LABEL_BYTES) * LABEL_BYTES;
    let around = chunk_offset.min(text.len().saturating_sub(1) / LABEL_BYTES * LABEL_BYTES);
    for offset in [
        around.saturating_sub(LABEL_BYTES),
        around,
        around.saturating_add(LABEL_BYTES),
    ] {
        if offset > 0 && offset < text.len() {
            if let Some(at) = text_id(id.block, offset) {
                consider(at);
            }
        }
    }
    for link in links(body) {
        let Some(at) = link_id(id.block, link.bytes.start) else {
            break;
        };
        if !forward && at.part >= id.part {
            break;
        }
        consider(at);
        if forward && at.part > id.part {
            break;
        }
    }
    best
}
