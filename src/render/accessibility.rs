//! Relate bounded source semantics to geometry in the already measured layout.
mod text_geometry;
use super::{
    layout::{BlockPaint, Layout},
    paragraph::Content,
    supplement::Extra,
};
use crate::{
    accessibility::{
        source::{self, Place, SourceNode, LABEL_BYTES},
        AccessibilityId, AccessibilityNode, AccessibilityRole, ACCESSIBILITY_MAX_NODES,
    },
    core::blocks::ReaderBlock,
    search::{SearchHit, SearchRegion},
    ReaderDocument,
};
use skia_safe::{
    textlayout::{RectHeightStyle, RectWidthStyle},
    Rect,
};
use std::{cell::Cell, ops::Range};

const NEARBY: f32 = 64.0;

#[derive(Clone, Copy)]
struct VisibleText {
    start: usize,
    end: usize,
    utf16_start: usize,
}

#[derive(Clone, Copy)]
struct CachedText {
    block: usize,
    region: SearchRegion,
    band: [u32; 2],
    visible: Option<VisibleText>,
}

impl Layout {
    /// Exact painted Copy bounds for an already measured semantic code block.
    ///
    /// Uses the host's actual toolbar font, never measures a block or allocates,
    /// and leaves viewport clipping and platform coordinate conversion to callers.
    pub fn accessibility_code_copy_bounds(
        &self,
        id: AccessibilityId,
        first_block: usize,
        visible: Range<f32>,
        theme: &crate::Theme,
        font: &skia_safe::Font,
    ) -> Option<[f32; 4]> {
        let index = id.block.checked_sub(first_block)?;
        let block = self.blocks.get(index)?;
        if !theme.code_toolbar_enabled
            || !block.is_code
            || block.content.is_none()
            || block.bottom <= visible.start
            || block.top >= visible.end
        {
            return None;
        }
        let rect = theme.code_copy.bounds(block.panel?, font)?;
        Some([rect.left, rect.top, rect.right, rect.bottom])
    }

    /// Optional leaf projection for consumers that focus text and links as
    /// siblings. The default semantic tree and text APIs are unchanged.
    pub fn accessibility_reading_window<'a>(
        &'a self,
        document: &'a ReaderDocument,
        first_block: usize,
        visible: Range<f32>,
        focus: Option<crate::accessibility::AccessibilityReadingId>,
    ) -> Vec<crate::accessibility::AccessibilityReadingNode<'a>> {
        use crate::accessibility::AccessibilityReadingNode as ReadingNode;
        let semantic = self.accessibility_window_with_focus(
            document, first_block, visible.clone(), focus.map(|id| id.owner),
        );
        let geometry = SemanticWindow {
            layout: self, document, first_block,
            nodes: Vec::new(), limit: ACCESSIBILITY_MAX_NODES, text: Cell::new(None),
        };
        let mut nodes = Vec::with_capacity(ACCESSIBILITY_MAX_NODES);
        let mut requested = None;
        for original in semantic {
            let Some(pieces) = document.reading_pieces(original.id) else { continue };
            for mut piece in pieces {
                if piece.id.fragment == 0 && original.role != AccessibilityRole::Link {
                    // Keep actual measured toolbar labels, collection geometry
                    // and platform-independent legacy actions for uncut nodes.
                    piece.source.node = original;
                } else {
                    let Some(local) = original.id.block.checked_sub(first_block) else { continue };
                    let Some(paint) = self.blocks.get(local) else { continue };
                    // ArkUI can focus one rectangle. Use a real visible line
                    // fragment, not the union across other text on wrapped or
                    // bidirectional lines. A link remains one spoken stop.
                    piece.source.node.bounds = geometry.text_focus_bounds(
                        &piece.source, paint, local, &visible, true,
                    ).map(|rect| [rect.left, rect.top, rect.right, rect.bottom]);
                    if piece.source.node.bounds.is_none() { continue; }
                }
                let node = ReadingNode { id: piece.id, node: piece.source.node };
                if Some(node.id) == focus {
                    requested = Some(node);
                } else if nodes.len() < ACCESSIBILITY_MAX_NODES {
                    nodes.push(node);
                } else if node.node.action.is_some() {
                    // Fragment expansion must not crowd a visible real
                    // link or Copy action out of the original budget.
                    if let Some(passive) = nodes.iter().rposition(|n| n.node.action.is_none()) {
                        nodes[passive] = node;
                    }
                }
            }
        }
        if let Some(node) = requested {
            if nodes.len() == ACCESSIBILITY_MAX_NODES {
                let free = nodes.iter().rposition(|n| n.node.action.is_none()).unwrap_or(nodes.len() - 1);
                nodes.remove(free);
            }
            nodes.push(node);
        }
        nodes.sort_by_cached_key(|node| document.reading_order(node.id));
        nodes
    }

    /// Source semantics in the measured visible vertical range and a small
    /// nearby margin. Use the same document and source block base used to build
    /// this layout. This does not parse/measure off-screen blocks or emit events.
    pub fn accessibility_window<'a>(
        &'a self,
        document: &'a ReaderDocument,
        first_block: usize,
        visible: Range<f32>,
    ) -> Vec<AccessibilityNode<'a>> {
        self.accessibility_window_with_focus(document, first_block, visible, None)
    }

    /// As above, but reserve a slot for an already measured, nearby target even
    /// when the window reached its node limit (for example a wide table).
    pub fn accessibility_window_with_focus<'a>(
        &'a self,
        document: &'a ReaderDocument,
        first_block: usize,
        visible: Range<f32>,
        focus: Option<AccessibilityId>,
    ) -> Vec<AccessibilityNode<'a>> {
        if !visible.start.is_finite() || !visible.end.is_finite() || visible.start >= visible.end {
            return Vec::new();
        }
        let band = visible.start.max(0.0)..visible.end.max(0.0);
        let nearby = (band.start - NEARBY).max(0.0)..(band.end + NEARBY).min(self.size()[1]);
        let first = self.block_at(band.start);
        let last = self
            .block_at(band.end)
            .saturating_add(1)
            .min(self.blocks.len());
        let near_first = self.block_at(nearby.start);
        let near_last = self
            .block_at(nearby.end)
            .saturating_add(1)
            .min(self.blocks.len());
        let mut window = SemanticWindow {
            layout: self,
            document,
            first_block,
            nodes: Vec::new(),
            limit: ACCESSIBILITY_MAX_NODES,
            text: Cell::new(None),
        };
        // Visible content wins the budget. Nearby blocks are supplemental.
        window.blocks(first..last, &band);
        window.blocks(near_first..first, &nearby);
        window.blocks(last..near_last, &nearby);
        // For a table or one long paragraph, also include nearby subitems in
        // the same block if space remains. Duplicates use their source IDs.
        window.blocks(first..last, &nearby);
        if let Some(focus) = focus.filter(|id| !window.nodes.iter().any(|node| node.id == *id)) {
            let mut requested = SemanticWindow {
                layout: self,
                document,
                first_block,
                nodes: Vec::new(),
                limit: 1,
                text: Cell::new(None),
            };
            requested.push(focus, &nearby);
            if let Some(node) = requested.nodes.pop() {
                if window.nodes.len() == ACCESSIBILITY_MAX_NODES {
                    window.nodes.pop();
                }
                window.nodes.push(node);
            }
        }
        // The layout's visible-first admission order isn't the reading order.
        // Toolbar IDs preserve the old body address but have visual reading order.
        window.nodes.sort_unstable_by_key(|node| document.accessibility_order(node.id));
        window.nodes
    }
}

struct SemanticWindow<'doc> {
    layout: &'doc Layout,
    document: &'doc ReaderDocument,
    first_block: usize,
    nodes: Vec<AccessibilityNode<'doc>>,
    limit: usize,
    text: Cell<Option<CachedText>>,
}

impl<'doc> SemanticWindow<'doc> {
    fn is_full(&self) -> bool {
        self.nodes.len() >= self.limit
    }

    fn blocks(&mut self, range: Range<usize>, band: &Range<f32>) {
        if band.start >= band.end {
            return;
        }
        for local in range {
            if self.is_full() {
                return;
            }
            let Some(id) = self.first_block.checked_add(local) else {
                break;
            };
            let Some(block) = self.document.nodes.get(id) else {
                break;
            };
            let Some(paint) = self.layout.blocks.get(local) else {
                break;
            };
            if paint.top >= band.end || paint.bottom <= band.start {
                continue;
            }
            match block {
                ReaderBlock::Table(table) => {
                    self.push(source::root(id), band);
                    let Some(Extra::Table(rows)) = &paint.extra else {
                        continue;
                    };
                    let columns = table.align.len().max(1);
                    let first =
                        rows.partition_point(|row| paint.origin[1] + row.rect.bottom <= band.start);
                    for (row, measured) in rows.iter().enumerate().skip(first) {
                        if self.is_full() || paint.origin[1] + measured.rect.top >= band.end {
                            break;
                        }
                        let Some(cells) = table.rows.get(row) else {
                            break;
                        };
                        for (column, cell) in cells
                            .iter()
                            .enumerate()
                            .take(measured.cells.len().min(columns))
                        {
                            if self.is_full() {
                                break;
                            }
                            let Some(n) =
                                row.checked_mul(columns).and_then(|n| n.checked_add(column))
                            else {
                                break;
                            };
                            if let Some(cell_id) = source::cell_id(id, n, 0) {
                                self.push(cell_id, band);
                            }
                            let body = cell.block(self.document.options);
                            for (child, _) in source::links(body).enumerate() {
                                if self.is_full() {
                                    break;
                                }
                                let Some(link) = source::cell_id(id, n, child + 1) else {
                                    break;
                                };
                                self.push(link, band);
                            }
                        }
                    }
                }
                ReaderBlock::Basic(body) if paint.content.is_some() => {
                    let content = paint.content.as_ref().unwrap();
                    let text = body.display_text().as_ref();
                    let visible =
                        self.visible_text(id, SearchRegion::Text, content, paint.origin[1], band);
                    if text.is_empty() {
                        self.push(source::root(id), band);
                    } else if let Some(visible) = visible {
                        let start = visible.start / LABEL_BYTES * LABEL_BYTES;
                        for offset in (start..visible.end.min(text.len())).step_by(LABEL_BYTES) {
                            if self.is_full() {
                                break;
                            }
                            if let Some(node) = source::text_id(id, offset) {
                                self.push(node, band);
                            }
                        }
                        for link in source::links(body) {
                            if self.is_full() || link.bytes.start >= visible.end {
                                break;
                            }
                            if link.bytes.end > visible.start {
                                if let Some(node) = source::link_id(id, link.bytes.start) {
                                    self.push(node, band);
                                }
                            }
                        }
                    }
                    if paint.is_code {
                        if paint.title.is_some() {
                            self.push(source::title(id), band);
                        }
                        if self.layout.accessibility_code_copy.is_some() {
                            self.push(source::copy(id), band);
                        }
                    }
                }
                _ => self.push(source::root(id), band),
            }
        }
    }

    fn push(&mut self, id: AccessibilityId, band: &Range<f32>) {
        if self.is_full() || self.nodes.iter().any(|node| node.id == id) {
            return;
        }
        let Some(mut source) = self.document.accessibility_source(id) else {
            return;
        };
        let Some(local) = id.block.checked_sub(self.first_block) else {
            return;
        };
        let Some(paint) = self.layout.blocks.get(local) else {
            return;
        };
        if paint.top >= band.end || paint.bottom <= band.start {
            return;
        }
        match source.node.role {
            AccessibilityRole::Image if source.node.label.is_empty() => return,
            AccessibilityRole::CodeTitle => {
                let Some((title, _)) = paint.title.as_deref() else { return };
                source.node.label = &title.plain;
                if source.node.label.is_empty() { return }
            }
            AccessibilityRole::CodeCopy => {
                let Some(label) = self.layout.accessibility_code_copy.as_deref() else { return };
                source.node.label = label;
            }
            _ => {}
        }
        let mut bounds = self.bounds(&source, paint, local, band);
        // The focus outline includes the real gutter marker for a list item's
        // first span. The text label and clipboard still contain only content.
        if id.part == 0 && matches!(source.node.role, AccessibilityRole::ListItem { .. } | AccessibilityRole::Task { .. }) {
            let marker = paint.marker.as_deref().map(|(label, [left, top])| {
                Rect::from_xywh(*left, *top, label.intrinsic_width(), label.height())
            }).or_else(|| paint.task.map(|(mark, _)| mark));
            if let (Some(text), Some(mark)) = (bounds, marker) {
                let top = mark.top.max(band.start);
                let bottom = mark.bottom.min(band.end);
                if mark.left < mark.right && top < bottom {
                    bounds = Some(Rect::from_ltrb(
                        text.left.min(mark.left), text.top.min(top),
                        text.right.max(mark.right), text.bottom.max(bottom),
                    ));
                }
            }
        }
        // A source image alt is useful even if a loader declined the image. For
        // text and buttons, don't publish offscreen children with fake bounds.
        if bounds.is_none() && source.node.role != AccessibilityRole::Image {
            return;
        }
        source.node.bounds = bounds.map(|r| [r.left, r.top, r.right, r.bottom]);
        self.nodes.push(source.node);
    }

    fn visible_text(
        &self,
        block: usize,
        region: SearchRegion,
        content: &Content,
        y: f32,
        band: &Range<f32>,
    ) -> Option<VisibleText> {
        let key = [band.start.to_bits(), band.end.to_bits()];
        if let Some(cached) = self.text.get() {
            if cached.block == block && cached.region == region && cached.band == key {
                return cached.visible;
            }
        }
        let visible = visible_bytes(content, y, band);
        self.text.set(Some(CachedText {
            block,
            region,
            band: key,
            visible,
        }));
        visible
    }

    fn bounds(
        &self,
        source: &SourceNode<'_>,
        paint: &BlockPaint,
        local: usize,
        band: &Range<f32>,
    ) -> Option<Rect> {
        self.text_focus_bounds(source, paint, local, band, false)
    }

    fn text_focus_bounds(
        &self,
        source: &SourceNode<'_>,
        paint: &BlockPaint,
        local: usize,
        band: &Range<f32>,
        single_text_rect: bool,
    ) -> Option<Rect> {
        let clip = |r: Rect| {
            let top = r.top.max(band.start);
            let bottom = r.bottom.min(band.end);
            (r.left.is_finite() && r.right.is_finite() && r.left < r.right && top < bottom)
                .then(|| Rect::from_ltrb(r.left, top, r.right, bottom))
        };
        let [x, y] = paint.origin;
        let block_rect = || {
            Rect::from_ltrb(
                x,
                paint.top,
                self.layout.size()[0].max(x + 1.0),
                paint.bottom,
            )
        };
        match &source.place {
            Place::Block => {
                let rect = match paint.extra.as_ref() {
                    Some(Extra::Picture(_, _)) => self.layout.picture(local)?.bounds,
                    Some(Extra::Table(rows)) => {
                        let first = rows.first()?.rect;
                        Rect::from_ltrb(
                            x + first.left,
                            y + first.top,
                            x + first.right,
                            y + rows.last()?.rect.bottom,
                        )
                    }
                    None => paint.accent.unwrap_or_else(block_rect),
                };
                clip(rect)
            }
            Place::CodeTitle => {
                let (title, [left, top]) = paint.title.as_deref()?;
                let panel = paint.panel?;
                let line = paint.code_header_line?;
                clip(Rect::from_ltrb(
                    *left,
                    *top,
                    (left + title.intrinsic_width()).min(panel.right),
                    (top + title.height()).min(line.top),
                ))
            }
            Place::CodeToolbar => {
                let panel = paint.panel?;
                let line = paint.code_header_line?;
                // Only the measured toolbar band. A host can refine this using
                // the exact CopyStyle bounds with its actual font and theme.
                clip(Rect::from_ltrb(
                    panel.left,
                    panel.top,
                    panel.right,
                    line.top,
                ))
            }
            Place::Cell { row, column } => {
                let Some(Extra::Table(rows)) = &paint.extra else {
                    return None;
                };
                let (r, _) = rows.get(*row)?.cells.get(*column)?;
                clip(r.with_offset((x, y)))
            }
            Place::Text {
                text,
                bytes,
                region,
            } => {
                if bytes.is_empty() {
                    return clip(paint.task.map(|(r, _)| r).unwrap_or_else(block_rect));
                }
                // Cut long links/chunks to the nearby lines before shaping
                // bounding boxes. The label still comes from the complete
                // source item and remains width-independent.
                let (content, origin) = match *region {
                    SearchRegion::Text => (paint.content.as_ref()?, paint.origin),
                    SearchRegion::TableCell { row, column } => {
                        let Some(Extra::Table(rows)) = &paint.extra else {
                            return None;
                        };
                        let row = rows.get(row)?;
                        let (r, content) = row.cells.get(column)?;
                        (
                            content.as_ref(),
                            [x + r.left + row.pad, y + r.top + row.pad],
                        )
                    }
                };
                let visible =
                    self.visible_text(source.node.id.block, *region, content, origin[1], band)?;
                let from = bytes.start.max(visible.start);
                let to = bytes.end.min(visible.end);
                if from >= to {
                    return None;
                }
                let start =
                    visible.utf16_start + text.get(visible.start..from)?.encode_utf16().count();
                let end = start + text.get(from..to)?.encode_utf16().count();
                if single_text_rect && source.node.role == AccessibilityRole::Link {
                    // Skia gives each style/font run its own box. Normalize the
                    // height to its line before joining touching link runs.
                    let from = content.layout_offset(start, true);
                    let to = content.layout_offset(end, false);
                    let boxes = content.with_text(|p| {
                        p.get_rects_for_range(from..to.max(from), RectHeightStyle::Max, RectWidthStyle::Tight)
                    });
                    if let Some(rect) = widest_link_segment(
                        boxes.into_iter().filter_map(|b| clip(b.rect.with_offset((origin[0], origin[1])))).collect(),
                    ) {
                        return Some(rect);
                    }
                }
                let hit = SearchHit {
                    block: source.node.id.block,
                    region: *region,
                    start,
                    end,
                };
                let rects = self.layout.document_match_rects(hit, self.first_block)?
                    .into_iter().filter_map(clip);
                if single_text_rect {
                    rects.max_by(|a, b| {
                        (a.width() * a.height()).total_cmp(&(b.width() * b.height()))
                            .then_with(|| b.top.total_cmp(&a.top))
                    })
                } else {
                    rects.reduce(union)
                }
            }
        }
    }
}

fn widest_link_segment(mut boxes: Vec<Rect>) -> Option<Rect> {
    boxes.sort_unstable_by(|a, b| a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left)));
    let wider = |a: Rect, b: Rect| {
        if b.width() * b.height() > a.width() * a.height() { b } else { a }
    };
    let mut widest = None;
    let mut current: Option<Rect> = None;
    for rect in boxes {
        if let Some(last) = current {
            // A disconnected rectangle may cover intervening text in a
            // bidi line. Never bridge those gaps or join separate lines.
            if last.top == rect.top && last.bottom == rect.bottom && rect.left <= last.right + 0.01 {
                current = Some(union(last, rect));
                continue;
            }
            widest = Some(widest.map_or(last, |best| wider(best, last)));
        }
        current = Some(rect);
    }
    current.map(|last| widest.map_or(last, |best| wider(best, last)))
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect::from_ltrb(
        a.left.min(b.left),
        a.top.min(b.top),
        a.right.max(b.right),
        a.bottom.max(b.bottom),
    )
}

fn visible_bytes(content: &Content, origin_y: f32, band: &Range<f32>) -> Option<VisibleText> {
    // Locate the two visible line boundaries without allocating all metrics.
    let line = |edge: f32, trailing: bool| {
        content.with_text(|p| {
            let (mut low, mut high) = (0, p.line_number());
            while low < high {
                let middle = (low + high) / 2;
                let m = p.get_line_metrics_at(middle)?;
                let line_edge = origin_y
                    + if trailing {
                        (m.baseline - m.ascent) as f32
                    } else {
                        (m.baseline + m.descent) as f32
                    };
                if line_edge <= edge {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            if trailing {
                if low == 0 {
                    return Some(0);
                }
                Some(content.source_offset(p.get_line_metrics_at(low - 1)?.end_index))
            } else {
                Some(content.source_offset(p.get_line_metrics_at(low)?.start_index))
            }
        })
    };
    let a = line(band.start, false)?;
    let b = line(band.end, true)?;
    let from = byte_at_utf16(&content.plain, a);
    let to = byte_at_utf16(&content.plain, b);
    (from < to).then_some(VisibleText {
        start: from,
        end: to,
        utf16_start: a,
    })
}

fn byte_at_utf16(text: &str, mut units: usize) -> usize {
    if text
        .as_bytes()
        .get(..units)
        .is_some_and(|part| part.is_ascii())
    {
        return units;
    }
    for (byte, c) in text.char_indices() {
        if units == 0 {
            return byte;
        }
        units = units.saturating_sub(c.len_utf16());
    }
    text.len()
}
