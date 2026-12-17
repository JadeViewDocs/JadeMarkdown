//! Optional flat reading order for native virtual-node providers.
//! This operates on parsed style ranges, never Markdown strings or platform glyphs.
use super::{
    source::{self, Place, SourceNode, LABEL_BYTES},
    AccessibilityId as Id, AccessibilityReadingId as Key, AccessibilityRole as Role,
};
use crate::{
    core::{blocks::ReaderBlock, Kind, SharedBlock},
    search::SearchRegion,
    ReaderDocument, Theme, ViewportAnchor,
};
use std::ops::Range;

// Keep the table-cell action ceiling identical to the existing shared IDs.
const CELL_LINK_LIMIT: usize = 255;

#[derive(Clone, Copy)]
struct Region<'a> {
    body: &'a SharedBlock,
    block: usize,
    cell: Option<(usize, usize, usize)>,
}

impl Region<'_> {
    fn scope(self) -> SearchRegion {
        match self.cell {
            Some((row, column, _)) => SearchRegion::TableCell { row, column },
            None => SearchRegion::Text,
        }
    }

    fn plain_owner(self, offset: usize) -> Option<Id> {
        if let Some((_, _, cell)) = self.cell {
            return source::cell_id(self.block, cell, 0);
        }
        let text = self.body.display_text();
        let mut chunk = offset / LABEL_BYTES * LABEL_BYTES;
        if offset < source::boundary_after(text, chunk) {
            chunk = chunk.saturating_sub(LABEL_BYTES);
        }
        source::text_id(self.block, chunk)
    }

    fn link_owner(self, byte: usize, ordinal: usize) -> Option<Id> {
        if let Some((_, _, cell)) = self.cell {
            source::cell_id(self.block, cell, ordinal.checked_add(1)?)
        } else {
            source::link_id(self.block, byte)
        }
    }

    fn boundary_owner(self, forward: bool) -> Option<Id> {
        match self.cell {
            Some((_, _, cell)) => source::cell_id(self.block, cell, if forward { CELL_LINK_LIMIT } else { 0 }),
            None => Some(if forward {
                Id { block: self.block, part: usize::MAX }
            } else {
                source::root(self.block)
            }),
        }
    }
}

pub(crate) struct Piece<'a> {
    pub id: Key,
    pub source: SourceNode<'a>,
}

fn text_range(source: &SourceNode<'_>, region: Region<'_>) -> Option<Range<usize>> {
    match &source.place {
        Place::Text { bytes, .. } => Some(bytes.clone()),
        // Preserve the existing table cell's spoken text cap. Explicit cell
        // links retain their original full source range even past that cap.
        Place::Cell { .. } => Some(0..source::boundary_after(region.body.display_text(), LABEL_BYTES)),
        _ => None,
    }
}

fn plain_ranges(region: Region<'_>, covered: Range<usize>) -> Vec<Range<usize>> {
    let mut from = covered.start;
    let mut output = Vec::new();
    let mut omit = |link: Range<usize>| {
        let left = link.start.max(covered.start);
        let right = link.end.min(covered.end);
        if left < right {
            if from < left { output.push(from..left); }
            from = from.max(right);
        }
    };
    if region.cell.is_some() {
        for link in source::links(region.body).take(CELL_LINK_LIMIT) {
            if link.bytes.start >= covered.end { break; }
            omit(link.bytes);
        }
    } else {
        // Seek to the owner range. Adjacent styled parts of a link need not
        // be reconstructed here: they only subtract a contiguous interval.
        for (range, style) in region.body.styled_spans(covered.start) {
            if range.start >= covered.end { break; }
            if style.link.is_some() { omit(range); }
        }
    }
    if from < covered.end { output.push(from..covered.end); }
    output
}

impl ReaderDocument {
    fn reading_region(&self, owner: Id) -> Option<Region<'_>> {
        let (body, cell) = match self.nodes.get(owner.block)? {
            ReaderBlock::Basic(body) if matches!(body.kind, Kind::Paragraph | Kind::Heading(_)) => (body, None),
            ReaderBlock::Table(table) if owner.part != 0 => {
                let (row, column, _) = source::cell_parts(table, owner)?;
                let index = row.checked_mul(table.align.len().max(1))?.checked_add(column)?;
                (table.rows.get(row)?.get(column)?.block(self.options), Some((row, column, index)))
            }
            _ => return None,
        };
        Some(Region { body, block: owner.block, cell })
    }

    pub(crate) fn reading_pieces(&self, owner: Id) -> Option<Vec<Piece<'_>>> {
        let original = self.accessibility_source(owner)?;
        let single = || self.accessibility_source(owner)
            .map(|source| Piece { id: owner.into(), source });
        if original.node.role == Role::Link {
            return Some(vec![Piece { id: owner.into(), source: original }]);
        }
        let Some(region) = self.reading_region(owner) else {
            return Some(vec![Piece { id: owner.into(), source: original }]);
        };
        let covered = text_range(&original, region)?;
        if covered.is_empty() {
            return Some(vec![Piece { id: owner.into(), source: original }]);
        }
        let parts = plain_ranges(region, covered.clone());
        if parts.len() == 1 && parts[0] == covered {
            return Some(vec![Piece { id: owner.into(), source: original }]);
        }
        let text = region.body.display_text().as_ref();
        let mut result = Vec::new();
        for span in parts.into_iter() {
            if text.get(span.clone())?.trim().is_empty() { continue; }
            let mut piece = single()?;
            piece.id.fragment = span.start.checked_sub(covered.start)?.checked_add(1)?;
            piece.source.node.label = text.get(span.clone())?;
            if !result.is_empty() {
                // Heading level, list ordinal, task state and cell metadata
                // belong to the owner, not to each text fragment.
                piece.source.node.role = Role::Paragraph;
            }
            piece.source.place = Place::Text { text, bytes: span, region: region.scope() };
            result.push(piece);
        }
        if result.is_empty() && matches!(original.node.role, Role::Task { .. }) {
            // A link-only task still has a real read-only check mark, but
            // must not speak the link label a second time.
            let mut mark = single()?;
            mark.id.fragment = 1;
            mark.source.node.label = "";
            mark.source.place = Place::Text {
                text, bytes: covered.start..covered.start, region: region.scope(),
            };
            result.push(mark);
        }
        Some(result)
    }

    pub(crate) fn reading_piece(&self, key: Key) -> Option<Piece<'_>> {
        if key.fragment == 0 {
            return Some(Piece { id: key, source: self.accessibility_source(key.owner)? });
        }
        self.reading_pieces(key.owner)?.into_iter().find(|piece| piece.id == key)
    }

    pub(crate) fn reading_order(&self, key: Key) -> (usize, usize, usize, usize) {
        if let Some(region) = self.reading_region(key.owner) {
            let group = region.plain_owner(0).map_or(0, |id| id.part);
            if let Some(piece) = self.reading_piece(key) {
                if let Some(bytes) = text_range(&piece.source, region) {
                    // A zero-length structural task mark precedes a link at the same address.
                    return (key.owner.block, group, bytes.start, usize::from(piece.source.node.role == Role::Link));
                }
            }
        }
        let (block, order) = self.accessibility_order(key.owner);
        (block, order, 0, 0)
    }

    pub fn accessibility_reading_anchor(&self, key: Key) -> Option<ViewportAnchor> {
        if key.fragment == 0 { return self.accessibility_anchor(key.owner); }
        let piece = self.reading_piece(key)?;
        let Place::Text { text, bytes, region } = piece.source.place else { return None };
        let position = text.get(..bytes.start)?.encode_utf16().count();
        Some(ViewportAnchor::for_accessibility(key.owner.block, Some(region), position))
    }

    fn reading_at(&self, region: Region<'_>, mut point: usize, forward: bool) -> Option<Key> {
        let text = region.body.display_text().as_ref();
        let cap = if region.cell.is_some() { CELL_LINK_LIMIT } else { usize::MAX };
        // Empty gaps do not become focus stops. Any work here is on the
        // current source region, with a bound on how many gaps can be skipped.
        for _ in 0..128 {
            let probe = if forward {
                if point >= text.len() { return None; }
                point
            } else {
                text.get(..point)?.char_indices().next_back()?.0
            };
            // Source styled spans are seekable; only scan the original link
            // starts if this byte belongs to a link or the table is capped.
            if region.body.styled_spans(probe).next().is_some_and(|(_, style)| style.link.is_some()) {
                for (index, link) in source::links(region.body).take(cap).enumerate() {
                    if link.bytes.start > probe { break; }
                    if link.bytes.contains(&probe) {
                        return Some(region.link_owner(link.bytes.start, index)?.into());
                    }
                }
            }
            let owner = region.plain_owner(probe)?;
            let old = self.accessibility_source(owner)?;
            let covered = text_range(&old, region)?;
            if !covered.contains(&probe) {
                // The pre-existing table text label is capped, but its
                // explicit actionable links beyond that cap remain reachable.
                return if forward {
                    source::links(region.body).take(cap).enumerate()
                        .find(|(_, link)| link.bytes.start >= probe)
                        .and_then(|(index, link)| region.link_owner(link.bytes.start, index))
                        .map(Key::from)
                } else {
                    source::links(region.body).take(cap).enumerate()
                        .take_while(|(_, link)| link.bytes.start < point)
                        .filter(|(_, link)| link.bytes.end <= point && link.bytes.start >= covered.end)
                        .last()
                        .and_then(|(index, link)| region.link_owner(link.bytes.start, index))
                        .map(Key::from)
                        .or_else(|| self.reading_at(region, covered.end, false))
                };
            }
            for piece in self.reading_pieces(owner)? {
                let range = text_range(&piece.source, region)?;
                if range.contains(&probe) && !piece.source.node.label.trim().is_empty() {
                    return Some(piece.id);
                }
            }
            let step = plain_ranges(region, covered.clone()).into_iter().find(|r| r.contains(&probe));
            point = match (step, forward) {
                (Some(range), true) => range.end,
                (Some(range), false) => range.start,
                (None, true) => covered.end,
                (None, false) => covered.start,
            };
        }
        None
    }

    /// Actual neighboring spoken stop. Uses the source display range at the
    /// current stop, so a fragment after a link cannot reveal that link again.
    pub fn accessibility_reading_neighbor(
        &self, from: Key, forward: bool, theme: &Theme,
    ) -> Option<Key> {
        let mut edge = from.owner;
        if let (Some(region), Some(piece)) = (self.reading_region(from.owner), self.reading_piece(from)) {
            if let Some(range) = text_range(&piece.source, region) {
                let point = if forward { range.end } else { range.start };
                if let Some(next) = self.reading_at(region, point, forward) {
                    return Some(next);
                }
                if !forward && piece.source.node.role == Role::Link {
                    if let Some(mark) = self.reading_pieces(region.plain_owner(0)?)?.into_iter()
                        .find(|item| matches!(item.source.node.role, Role::Task { .. }) &&
                            item.source.node.label.is_empty())
                    {
                        return Some(mark.id);
                    }
                }
            }
            edge = region.boundary_owner(forward)?;
        }
        for _ in 0..128 {
            let legacy = self.accessibility_neighbor_with_theme(edge, forward, theme)?;
            let Some(region) = self.reading_region(legacy) else { return Some(legacy.into()); };
            let point = if forward { 0 } else { region.body.display_text().len() };
            if forward {
                let first = region.plain_owner(0)?;
                if let Some(mark) = self.reading_pieces(first)?.into_iter().find(|piece|
                    matches!(piece.source.node.role, Role::Task { .. }) && piece.source.node.label.is_empty())
                {
                    return Some(mark.id);
                }
            }
            if let Some(next) = self.reading_at(region, point, forward) {
                return Some(next);
            }
            // Empty cells and tasks are actual semantic states, not decoration.
            let first = region.plain_owner(0)?;
            if let Some(piece) = self.reading_pieces(first)?.into_iter().find(|piece| {
                matches!(piece.source.node.role, Role::Task { .. } | Role::TableCell { .. }) &&
                    piece.source.node.label.is_empty()
            }) {
                return Some(piece.id);
            }
            edge = region.boundary_owner(forward)?;
        }
        None
    }
}
