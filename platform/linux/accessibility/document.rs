//! Render-owner projection of a successfully presented Markdown view.
use super::Demand;
use crate::{
    skia::Font, AccessibilityAction, AccessibilityId, AccessibilityNode, AccessibilityRole, Event,
    Layout, ReaderDocument, Theme, ViewportAnchor,
};
use accesskit::{Action, Node, NodeId, Rect, Role, Toggled, TreeId, Uuid};
use std::{collections::BTreeMap, sync::{Arc, atomic::{AtomicU64, Ordering}}};
use unicode_segmentation::UnicodeSegmentation;

pub(super) const DOCUMENT: NodeId = NodeId(0);
const TEXT_RUN: u64 = 1 << 63;
const LOGICAL_TEXT_LIMIT: usize = 1024;
static NEXT_DOCUMENT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub enum Navigation {
    Next,
    Previous,
    NextHeading,
    PreviousHeading,
}

#[derive(Clone, Copy)]
pub enum Command {
    Focus(TreeId, AccessibilityId),
    Reveal(TreeId, AccessibilityId),
    RevealReading(TreeId, ViewportAnchor),
    FocusDocument(TreeId),
    Click(TreeId, AccessibilityId),
    Navigate(Navigation),
}

/// Host integration at the boundary of one actually painted frame. Positions
/// are in drawable logical coordinates; factor maps them into the X11 client.
pub struct Presented<'a> {
    pub source: &'a Arc<ReaderDocument>,
    pub layout: &'a Layout,
    pub first_block: usize,
    pub scroll: f32,
    pub viewport: [f32; 2],
    pub factor: f32,
    pub theme: &'a Theme,
    /// The actual font of the painted code-copy button, only if usable.
    pub copy_font: Option<&'a Font>,
    /// Keep the same scheme policy as a pointer click in the host.
    pub allow_link: fn(&str) -> bool,
}

pub struct Frame {
    pub(super) stamp: u64,
    pub(super) document: TreeId,
    pub(super) nodes: BTreeMap<NodeId, Node>,
    pub(super) focus: NodeId,
    pub(super) source: Arc<ReaderDocument>,
    pub(super) theme: Theme,
}

pub struct DocumentAccess {
    document: TreeId,
    demand: Option<Demand>,
    focus: Option<AccessibilityId>,
    pending: Option<Pending>,
    exposed: BTreeMap<AccessibilityId, Exposure>,
    visible_edges: [Option<AccessibilityId>; 2],
    key: Option<PresentationKey>,
}

#[derive(Clone, Copy, PartialEq)]
struct Pending {
    target: AccessibilityId,
    focus: bool,
}

#[derive(Clone, Copy)]
struct Exposure {
    visible: bool,
    click: Option<AccessibilityAction>,
}

#[derive(PartialEq)]
struct PresentationKey {
    layout: usize,
    first_block: usize,
    layout_size: [f32; 2],
    measured_end: f32,
    scroll: f32,
    viewport: [f32; 2],
    factor: f32,
    focus: Option<AccessibilityId>,
    pending: Option<Pending>,
}

impl Default for DocumentAccess {
    fn default() -> Self {
        Self {
            document: TreeId::ROOT,
            demand: None,
            focus: None,
            pending: None,
            exposed: BTreeMap::new(),
            visible_edges: [None, None],
            key: None,
        }
    }
}

impl DocumentAccess {
    pub fn active(&self) -> bool {
        self.demand.as_ref().is_some_and(Demand::is_current)
    }

    /// Called when the host receives an explicit demand change. None cancels
    /// pending work without creating a semantic snapshot.
    pub fn set_demand(&mut self, demand: Option<Demand>) {
        self.demand = demand.filter(Demand::is_current);
        self.focus = None;
        self.cancel_reveal();
        self.exposed.clear();
        self.visible_edges = [None, None];
        self.invalidate();
    }

    /// Call after a successful document replacement, never after a failed open.
    pub fn replace_document(&mut self) {
        self.document = TreeId::ROOT;
        self.focus = None;
        self.cancel_reveal();
        self.exposed.clear();
        self.visible_edges = [None, None];
        self.invalidate();
    }

    /// If the host changes semantic styling without changing layout (e.g.
    /// toolbar availability), invalidate the cached projection before painting.
    pub fn invalidate(&mut self) {
        self.key = None;
    }

    /// Cancel a requested jump on deliberate user scroll; retain actual focus
    /// until the system or the reader asks to move it.
    pub fn cancel_reveal(&mut self) {
        if self.pending.take().is_some() {
            self.invalidate();
        }
    }

    /// Produce the existing document action only for the last painted,
    /// available node. A request from a previously opened file is rejected.
    pub fn click(
        &self,
        source: &ReaderDocument,
        theme: &Theme,
        document: TreeId,
        target: AccessibilityId,
    ) -> Option<Event> {
        if !self.active() || document != self.document {
            return None;
        }
        let state = self.exposed.get(&target)?;
        if !state.visible {
            return None;
        }
        source.accessibility_action_with_theme(target, state.click?, theme)
    }

    /// Resolve focus/navigation by existing source indexes. Some(None) means
    /// the target is already visible: cancel the old jump and paint to commit
    /// focus without moving the viewport. None means the request was rejected.
    pub fn reveal(
        &mut self,
        source: &ReaderDocument,
        theme: &Theme,
        command: Command,
    ) -> Option<Option<ViewportAnchor>> {
        if !self.active() {
            return None;
        }
        let (target, focus) = match command {
            Command::FocusDocument(document) if document == self.document => {
                self.focus = None;
                self.cancel_reveal();
                self.invalidate();
                return Some(None);
            }
            Command::RevealReading(document, anchor) if document == self.document => {
                self.cancel_reveal();
                return Some(Some(anchor));
            },
            Command::Focus(document, id) | Command::Reveal(document, id)
                if document == self.document && self.exposed.contains_key(&id) =>
            {
                (id, matches!(command, Command::Focus(..)))
            }
            Command::Navigate(direction) => {
                let current = self.pending.map(|pending| pending.target).or(self.focus);
                let forward = matches!(direction, Navigation::Next | Navigation::NextHeading);
                let id = match direction {
                    Navigation::Next | Navigation::Previous => {
                        let candidate = match current {
                            Some(id) => source.accessibility_neighbor_with_theme(id, forward, theme),
                            None => self.visible_edges[if forward { 0 } else { 1 }]
                                .or_else(|| source.accessibility_edge_with_theme(forward, theme)),
                        };
                        sequential_reader_stop(source, theme, candidate, forward)
                    },
                    Navigation::NextHeading | Navigation::PreviousHeading => {
                        source.accessibility_heading(current.or(self.visible_edges[0]), forward)
                    }
                }?;
                (id, true)
            }
            _ => return None,
        };
        let anchor = source.accessibility_anchor(target)?;
        self.pending = Some(Pending { target, focus });
        self.invalidate();
        Some((!self.exposed.get(&target).is_some_and(|item| item.visible)).then_some(anchor))
    }

    /// Read shared semantics from the renderer's bounded viewport. No text
    /// geometry, whole-document enumeration or provider update occurs when
    /// off. Publish must happen only after this same frame was presented.
    pub fn presented(&mut self, view: Presented<'_>) -> Option<Frame> {
        let demand = self.demand.as_ref().filter(|d| d.is_current())?;
        let stamp = demand.stamp();
        if !view.viewport.iter().all(|v| v.is_finite() && *v > 0.0)
            || !view.factor.is_finite() || view.factor <= 0.0
        {
            return None;
        }

        let mut key = PresentationKey {
            layout: view.layout as *const Layout as usize,
            first_block: view.first_block,
            layout_size: view.layout.size(),
            measured_end: view.layout.content_bottom(),
            scroll: view.scroll,
            viewport: view.viewport,
            factor: view.factor,
            focus: self.focus,
            pending: self.pending,
        };
        if self.key.as_ref() == Some(&key) {
            return None;
        }
        if self.document == TreeId::ROOT {
            // The native path includes this document tree. IDs from a closed
            // document never point into a new one, even at the same offset.
            let id = NEXT_DOCUMENT.fetch_add(1, Ordering::Relaxed);
            self.document = TreeId(Uuid::from_u128(
                0x4071_3571_ee60_4000_0000_0000_0000_0000u128 | u128::from(id),
            ));
        }

        let band = view.scroll..view.scroll + view.viewport[1];
        let pin = self.pending.map(|p| p.target).or(self.focus);
        let snapshot = view.layout.accessibility_window_with_focus(
            view.source, view.first_block, band.clone(), pin,
        );
        let mut projected: Vec<(NodeId, Option<NodeId>, Node, Option<Node>)> =
            Vec::with_capacity(snapshot.len().saturating_add(1));
        let mut last_text: Option<(usize, usize, bool)> = None;
        let mut exposed = BTreeMap::new();
        let mut visible_edges = [None, None];
        for item in snapshot {
            let Some(id) = native_id(item.id) else { continue };
            let bounds = if item.role == AccessibilityRole::CodeCopy {
                view.copy_font.and_then(|font| view.layout.accessibility_code_copy_bounds(
                    item.id, view.first_block, band.clone(), view.theme, font,
                ))
            } else {
                item.bounds
            };
            let bounds = bounds.and_then(|rect| physical_bounds(rect, &view));
            // Nearby text remains available for traversal. Do not expose a
            // Copy button with no painted, clickable rectangle.
            if bounds.is_none() && item.role == AccessibilityRole::CodeCopy {
                continue;
            }
            let link = if item.role == AccessibilityRole::Link {
                view.source.accessibility_link_url(item.id).filter(|s| (view.allow_link)(s))
            } else {
                None
            };
            let click = match item.action {
                Some(AccessibilityAction::Activate) if bounds.is_some() && link.is_some() => item.action,
                Some(AccessibilityAction::Copy) if bounds.is_some() => item.action,
                _ => None,
            };
            let mut node = semantic_node(&view, &item, bounds);
            if click.is_some() {
                node.add_action(Action::Click);
            }
            if let Some(url) = link.filter(|url| url.len() <= 8192) {
                node.set_url(url);
            }
            let text = match item.role {
                AccessibilityRole::Paragraph | AccessibilityRole::BlockQuote { .. }
                | AccessibilityRole::Heading { .. } | AccessibilityRole::ListItem { .. }
                | AccessibilityRole::Task { .. } | AccessibilityRole::TableCell { .. }
                | AccessibilityRole::CodeBlock => {
                    view.source.accessibility_text(item.id).and_then(logical_run)
                }
                _ => None,
            };
            if bounds.is_some() {
                visible_edges[0].get_or_insert(item.id);
                visible_edges[1] = Some(item.id);
            }
            if text.is_some() {
                let cell = matches!(item.role, AccessibilityRole::TableCell { .. });
                if let Some((index, block, previous_cell)) = last_text {
                    if block != item.id.block || (cell && previous_cell) {
                        if let Some(previous) = projected[index].3.as_mut() {
                            add_read_break(previous);
                        }
                    }
                }
                last_text = Some((projected.len(), item.id.block, cell));
            }
            exposed.insert(item.id, Exposure { visible: bounds.is_some(), click });
            projected.push((id, item.parent.and_then(native_id), node, text));
        }

        if let Some(pending) = self.pending.filter(|p| {
            exposed.get(&p.target).is_some_and(|item| item.visible)
        }) {
            if pending.focus {
                self.focus = Some(pending.target);
            }
            self.pending = None;
        }
        if let Some(focus) = self.focus.filter(|id| !exposed.contains_key(id)) {
            if let (Some(id), Some(item)) = (native_id(focus), view.source.accessibility_read(focus)) {
                // Keep true accessibility focus as a small source-only pin.
                // It has no geometry or operable action until painted again.
                projected.push((id, None, semantic_node(&view, &item, None), None));
                exposed.insert(focus, Exposure { visible: false, click: None });
            }
        }

        // A clipped child's parent may not be in the output. Do not invent a
        // table row or reconstruct the shared list hierarchy in the adapter.
        let mut nodes: BTreeMap<_, _> = projected.iter()
            .map(|(id, _, _, _)| (*id, Vec::<NodeId>::new()))
            .collect();
        nodes.insert(DOCUMENT, Vec::new());
        for (id, parent, _, text) in &projected {
            let parent = parent.filter(|p| *p != *id && nodes.contains_key(p)).unwrap_or(DOCUMENT);
            nodes.get_mut(&parent).unwrap().push(*id);
            if text.is_some() {
                nodes.get_mut(id).unwrap().push(NodeId(id.0 | TEXT_RUN));
            }
        }
        let mut root = Node::new(Role::Document);
        root.set_label("Markdown document");
        root.add_action(Action::Focus);
        root.set_bounds(Rect::new(
            0.0, 0.0, f64::from(view.viewport[0]) * f64::from(view.factor),
            f64::from(view.viewport[1]) * f64::from(view.factor),
        ));
        root.set_children(nodes.remove(&DOCUMENT).unwrap());
        let mut result = BTreeMap::from([(DOCUMENT, root)]);
        for (id, _, mut node, text) in projected {
            node.set_children(nodes.remove(&id).unwrap_or_default());
            result.insert(id, node);
            if let Some(text) = text {
                result.insert(NodeId(id.0 | TEXT_RUN), text);
            }
        }

        let focus = self.focus.and_then(native_id)
            .filter(|id| result.contains_key(id)).unwrap_or(DOCUMENT);
        self.exposed = exposed;
        self.visible_edges = visible_edges;
        key.focus = self.focus;
        key.pending = self.pending;
        self.key = Some(key);
        Some(Frame { stamp, document: self.document, nodes: result, focus, source: view.source.clone(), theme: view.theme.clone() })
    }
}

fn sequential_reader_stop(
    source: &ReaderDocument,
    theme: &Theme,
    candidate: Option<AccessibilityId>,
    forward: bool,
) -> Option<AccessibilityId> {
    let mut id = candidate?;
    // Keep table structure in AT-SPI, but the pinned adapter has no Table
    // interface. Orca treats its unnamed container as layout-only and silent.
    // The reader's next/previous command should visit its actual cells.
    while source.accessibility_read(id).is_some_and(|node| {
        matches!(node.role, AccessibilityRole::Table { .. })
    }) {
        id = source.accessibility_neighbor_with_theme(id, forward, theme)?;
    }
    Some(id)
}

fn native_id(id: AccessibilityId) -> Option<NodeId> {
    let block = u64::from(u32::try_from(id.block).ok()?);
    let part = u64::from(u32::try_from(id.part).ok()?);
    let data = ((block << 32) | part).checked_add(1)?;
    (data < TEXT_RUN).then_some(NodeId(data))
}

pub(super) fn source_id(NodeId(id): NodeId) -> Option<AccessibilityId> {
    if id & TEXT_RUN != 0 {
        return None;
    }
    let data = id.checked_sub(1)?;
    Some(AccessibilityId {
        block: usize::try_from(data >> 32).ok()?,
        part: usize::try_from(data & u64::from(u32::MAX)).ok()?,
    })
}

pub(super) fn action_source_id(action: Action, id: NodeId) -> Option<AccessibilityId> {
    // AT-SPI ScrollSubstringTo targets the internal text run, whose semantic
    // owner provides the actual source anchor (including a table cell).
    let id = if action == Action::ScrollIntoView {
        NodeId(id.0 & !TEXT_RUN)
    } else {
        id
    };
    source_id(id)
}

fn semantic_node(view: &Presented<'_>, item: &AccessibilityNode<'_>, bounds: Option<Rect>) -> Node {
    let role = match item.role {
        AccessibilityRole::Paragraph => Role::Paragraph,
        AccessibilityRole::BlockQuote { .. } => Role::Blockquote,
        AccessibilityRole::Heading { .. } => Role::Heading,
        AccessibilityRole::Link => Role::Link,
        AccessibilityRole::Image => Role::Image,
        AccessibilityRole::ListItem { .. } => Role::ListItem,
        AccessibilityRole::Task { .. } => Role::CheckBox,
        AccessibilityRole::Table { .. } => Role::Table,
        AccessibilityRole::TableCell { header: true, .. } => Role::ColumnHeader,
        AccessibilityRole::TableCell { .. } => Role::Cell,
        AccessibilityRole::CodeBlock => Role::Code,
        AccessibilityRole::CodeTitle => Role::Label,
        AccessibilityRole::CodeCopy => Role::Button,
        AccessibilityRole::Separator => Role::Splitter,
        _ => Role::GenericContainer,
    };
    let mut node = Node::new(role);
    if !item.label.is_empty() {
        if role == Role::Label {
            node.set_value(item.label);
        } else {
            node.set_label(item.label);
        }
    }
    node.add_action(Action::Focus);
    node.add_action(Action::ScrollIntoView);
    if let Some(bounds) = bounds {
        node.set_bounds(bounds);
    }
    let context = view.source.accessibility_context(item.id);
    match item.role {
        AccessibilityRole::Heading { level } => node.set_level(usize::from(level)),
        AccessibilityRole::Task { checked, .. } => {
            node.set_read_only();
            node.set_toggled(if checked { Toggled::True } else { Toggled::False });
        }
        AccessibilityRole::Table { rows, columns } => {
            node.set_row_count(rows);
            node.set_column_count(columns);
        }
        AccessibilityRole::TableCell { row, column, .. } => {
            node.set_row_index(row);
            node.set_column_index(column);
        }
        _ => {}
    }
    if matches!(item.role, AccessibilityRole::ListItem { .. } | AccessibilityRole::Task { .. }) {
        node.set_level(context.list_depth.max(1));
        if let Some(index) = context.position_in_set.and_then(|n| n.checked_sub(1)) {
            node.set_position_in_set(index);
        }
        if let Some(size) = context.set_size {
            node.set_size_of_set(size);
        }
    }
    node
}

fn physical_bounds([x0, y0, x1, y1]: [f32; 4], view: &Presented<'_>) -> Option<Rect> {
    if ![x0, y0, x1, y1, view.scroll].into_iter().all(f32::is_finite) {
        return None;
    }
    let left = x0.max(0.0);
    let top = (y0 - view.scroll).max(0.0);
    let right = x1.min(view.viewport[0]);
    let bottom = (y1 - view.scroll).min(view.viewport[1]);
    let factor = f64::from(view.factor);
    (left < right && top < bottom).then(|| Rect::new(
        f64::from(left) * factor, f64::from(top) * factor,
        f64::from(right) * factor, f64::from(bottom) * factor,
    ))
}

// AccessKit exposes a Text interface on the bounded Document container, not
// on every paragraph role. Keep block/cell separators in that logical stream
// apart from the source spans, source IDs, and clipboard actions.
fn add_read_break(node: &mut Node) {
    if let Some(value) = node.value().filter(|text| !text.ends_with('\n')) {
        let mut value = value.to_owned();
        value.push('\n');
        let mut lengths = node.character_lengths().to_vec();
        lengths.push(1);
        node.set_value(value);
        node.set_character_lengths(lengths);
    }
}

/// A logical Text endpoint without estimated positions or glyph boxes. A
/// bounded chunk of a very long cell must not land halfway through a cluster.
fn logical_run(source: &str) -> Option<Node> {
    if source.is_empty() {
        return None;
    }
    let mut end = source.len().min(LOGICAL_TEXT_LIMIT);
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    if end < source.len() {
        end = source[..end].grapheme_indices(true).next_back()?.0;
    }
    let text = source.get(..end).filter(|s| !s.is_empty())?;
    let mut word_bytes = text.unicode_word_indices().map(|(offset, _)| offset).peekable();
    let mut lengths = Vec::new();
    let mut words = Vec::new();
    for (offset, cluster) in text.grapheme_indices(true) {
        let next = offset + cluster.len();
        while word_bytes.peek().is_some_and(|word| *word < next) {
            word_bytes.next();
            if let Ok(index) = u8::try_from(lengths.len()) {
                if words.last() != Some(&index) {
                    words.push(index);
                }
            }
        }
        lengths.push(u8::try_from(cluster.len()).ok()?);
    }
    let mut node = Node::new(Role::TextRun);
    node.set_value(text);
    if lengths.len() <= usize::from(u8::MAX) + 1 {
        node.set_word_starts(words);
    }
    node.set_character_lengths(lengths);
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_source_ids_cannot_be_used_as_text_run_ids_or_the_document_root() {
        let id = AccessibilityId { block: 46, part: 2_000_001 };
        let native = native_id(id).unwrap();
        assert_eq!(source_id(native), Some(id));
        assert_eq!(source_id(DOCUMENT), None);
        assert_eq!(source_id(NodeId(native.0 | TEXT_RUN)), None);
    }

    #[test]
    fn only_text_scroll_actions_resolve_to_the_runs_semantic_owner() {
        let cell = AccessibilityId { block: 12, part: 2_000_001 };
        let native = native_id(cell).unwrap();
        let text = NodeId(native.0 | TEXT_RUN);
        assert_eq!(action_source_id(Action::ScrollIntoView, text), Some(cell));
        assert_eq!(action_source_id(Action::ScrollIntoView, native), Some(cell));
        assert_eq!(action_source_id(Action::ScrollIntoView, NodeId(TEXT_RUN)), None);
        assert_eq!(action_source_id(Action::Focus, text), None);
        assert_eq!(action_source_id(Action::Click, text), None);
    }

    #[test]
    fn sequential_navigation_reads_cells_without_stopping_on_silent_table_container() {
        let source = ReaderDocument::parse(
            "Before.\n\n| Heading |\n| --- |\n| Cell |\n\nAfter.",
        );
        let theme = Theme::light();
        let before = source.accessibility_edge(true).unwrap();
        let table = source.accessibility_neighbor_with_theme(before, true, &theme).unwrap();
        assert!(matches!(source.accessibility_read(table).unwrap().role, AccessibilityRole::Table { .. }));
        let forward = sequential_reader_stop(&source, &theme, Some(table), true).unwrap();
        assert!(matches!(source.accessibility_read(forward).unwrap().role, AccessibilityRole::TableCell { header: true, .. }));
        let backward = sequential_reader_stop(&source, &theme, Some(table), false).unwrap();
        assert_eq!(before, backward);
    }

    #[test]
    fn logical_text_reports_clusters_without_character_boxes() {
        let node = logical_run("e\u{301}中👩🏽‍💻").unwrap();
        assert_eq!(node.value(), Some("e\u{301}中👩🏽‍💻"));
        assert_eq!(node.character_lengths(), &[3, 3, 15]);
        assert!(node.character_positions().is_none());
        assert!(node.character_widths().is_none());
    }
}
