//! Harmony projection of the reusable renderer's accessibility window.
//! This only projects already measured rectangles; it owns no accessibility policy or layout.
use jade_markdown::{
    accessibility::AccessibilityReadingId, skia::Font, AccessibilityAction, AccessibilityId,
    AccessibilityRole, Event, ReaderDocument, Theme,
};

use crate::page::View;
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct RawKey {
    block: u64,
    part: u64,
    fragment: u64,
}

impl From<AccessibilityId> for RawKey {
    fn from(value: AccessibilityId) -> Self {
        Self {
            block: value.block as u64,
            part: value.part as u64,
            fragment: 0,
        }
    }
}

impl From<AccessibilityReadingId> for RawKey {
    fn from(value: AccessibilityReadingId) -> Self {
        let mut key = Self::from(value.owner);
        key.fragment = value.fragment as u64;
        key
    }
}

const HAS_PARENT: u32 = 1 << 0;
const HAS_RECT: u32 = 1 << 1;
const HAS_ORDINAL: u32 = 1 << 2;
const TABLE_HEADER: u32 = 1 << 3;

#[repr(C)]
#[derive(Default)]
struct RawContext {
    ordinal: u64,
    list_depth: u32,
    row: u32,
    column: u32,
    rows: u32,
    columns: u32,
    quote_depth: u32,
    position_in_set: u32,
    set_size: u32,
}

#[repr(C)]
struct RawNode {
    key: RawKey,
    parent: RawKey,
    label: *const u8,
    label_length: usize,
    rect: [i32; 4],
    flags: u32,
    role: u8,
    heading_level: u8,
    checked: i8,
    action: u8,
    context: RawContext,
}

#[repr(C)]
pub(super) struct RawWindow {
    document: u64,
    subscription: u64,
    focus_sequence: u64,
    requested_focus: RawKey,
    nodes: *const RawNode,
    count: usize,
    width: i32,
    height: i32,
    flags: u32,
}

// Keep the layout checked against reader_accessibility_wire.h on both supported ABIs.
#[cfg(target_pointer_width = "64")]
const _: [(); 80] = [(); std::mem::size_of::<RawWindow>()];
#[cfg(target_pointer_width = "64")]
const _: [(); 128] = [(); std::mem::size_of::<RawNode>()];

pub(super) type Emit = unsafe extern "C" fn(*mut c_void, *const RawWindow) -> bool;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Request {
    pub document: u64,
    pub key: AccessibilityReadingId,
    pub command: u8,
    pub subscription: u64,
    pub sequence: u64,
}
pub(super) const SNAPSHOT: u8 = 0;
pub(super) const ACTIVATE: u8 = 1;
pub(super) const COPY: u8 = 2;
pub(super) const REVEAL_BEFORE: u8 = 3;
pub(super) const REVEAL_AFTER: u8 = 4;
pub(super) const PAGE_UP: u8 = 5;
pub(super) const PAGE_DOWN: u8 = 6;
pub(super) const CANCEL_REVEAL: u8 = 7;
pub(super) const STOP: u8 = 9;

#[derive(Clone, Copy)]
pub(super) struct FocusReceipt {
    pub sequence: u64,
    pub target: Option<AccessibilityReadingId>,
}

pub(super) struct Projection {
    pub width: i32,
    pub height: i32,
    pub left_px: f32,
    pub content_width_px: f32,
    pub zoom: f32,
    pub scroll_x: f32,
    pub scroll_y: f32,
}

impl Projection {
    fn rect(&self, [left, top, right, bottom]: [f32; 4]) -> Option<[i32; 4]> {
        let left_edge = self.left_px;
        let right_edge = (self.left_px + self.content_width_px).min(self.width as f32);
        if !(self.zoom > 0.0 && left_edge <= right_edge && self.height > 0) {
            return None;
        }
        let x = |pos: f32| {
            ((pos - self.scroll_x) * self.zoom + self.left_px).clamp(left_edge, right_edge)
        };
        let y = |pos: f32| ((pos - self.scroll_y) * self.zoom).clamp(0.0, self.height as f32);
        let projected = [x(left), y(top), x(right), y(bottom)];
        if !projected.iter().all(|value| value.is_finite())
            || projected[0] >= projected[2]
            || projected[1] >= projected[3]
        {
            return None;
        }
        Some([
            projected[0].floor() as i32,
            projected[1].floor() as i32,
            projected[2].ceil() as i32,
            projected[3].ceil() as i32,
        ])
    }
}

fn bounded_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn spoken(role: AccessibilityRole, label: &str) -> bool {
    match role {
        AccessibilityRole::Table { .. } | AccessibilityRole::Separator => false,
        AccessibilityRole::Task { .. } | AccessibilityRole::TableCell { .. } => true,
        _ => !label.trim().is_empty(),
    }
}

/// Skip structural nodes whose virtual element is intentionally not focusable.
/// This asks the source only; it does not traverse or measure an offscreen tree.
pub(super) fn neighbor(
    document: &ReaderDocument,
    mut from: AccessibilityReadingId,
    forward: bool,
    theme: &Theme,
    copy_visible: bool,
) -> Option<AccessibilityReadingId> {
    for _ in 0..128 {
        let next = document.accessibility_reading_neighbor(from, forward, theme)?;
        let node = document.accessibility_read(next.owner)?;
        if spoken(node.role, node.label) && (node.role != AccessibilityRole::CodeCopy || copy_visible) {
            return Some(next);
        }
        from = next;
    }
    None
}

/// Receives the exact view used to paint the successfully submitted native buffer.
pub(super) fn publish(
    document: &ReaderDocument,
    generation: u64,
    subscription: u64,
    view: &View<'_>,
    geometry: &Projection,
    theme: &Theme,
    toolbar_font: Option<&Font>,
    focus: Option<FocusReceipt>,
    scrolled: bool,
    emit: Emit,
    context: *mut c_void,
) -> bool {
    if geometry.zoom <= 0.0 {
        return false;
    }
    let requested_focus = focus.and_then(|reply| reply.target);
    let visible = view.scroll..view.scroll + geometry.height as f32 / geometry.zoom;
    let nodes = view.layout.accessibility_reading_window(
        document,
        view.first,
        visible.clone(),
        requested_focus,
    );
    let mut wire = Vec::with_capacity(nodes.len().min(128));
    let mut begin = None;
    let mut end = None;
    for reading in nodes.iter().take(128) {
        let node = &reading.node;
        let mut label = node.label;
        let bounds = if node.role == AccessibilityRole::CodeCopy {
            let Some(button) = toolbar_font.and_then(|font| view.layout
                .accessibility_code_copy_bounds(node.id, view.first, visible.clone(), theme, font))
            else {
                continue;
            };
            if !theme.code_copy.label.trim().is_empty() {
                label = &theme.code_copy.label;
            }
            Some(button)
        } else {
            node.bounds
        };
        if node.role == AccessibilityRole::Image && label.trim().is_empty() {
            continue;
        }
        let rect = bounds.and_then(|r| geometry.rect(r));
        if rect.is_some() && spoken(node.role, label) {
            begin.get_or_insert(reading.id);
            end = Some(reading.id);
        }
        let mut flags = 0;
        if node.parent.is_some() {
            flags |= HAS_PARENT;
        }
        if rect.is_some() {
            flags |= HAS_RECT;
        }
        let source_context = document.accessibility_context(node.id);
        let mut node_context = RawContext {
            list_depth: bounded_u32(source_context.list_depth),
            quote_depth: bounded_u32(source_context.quote_depth),
            position_in_set: source_context.position_in_set.map_or(0, bounded_u32),
            set_size: source_context.set_size.map_or(0, bounded_u32),
            ..RawContext::default()
        };
        if let Some(ordinal) = source_context.list_ordinal {
            node_context.ordinal = ordinal;
            flags |= HAS_ORDINAL;
        }
        let (role, heading_level, checked) = match node.role {
            AccessibilityRole::Paragraph => (0, 0, -1),
            AccessibilityRole::Heading { level } => (1, level, -1),
            AccessibilityRole::Link => (2, 0, -1),
            AccessibilityRole::CodeCopy => (3, 0, -1),
            AccessibilityRole::Image => (4, 0, -1),
            AccessibilityRole::ListItem { .. } => (5, 0, -1),
            AccessibilityRole::Table { rows, columns } => {
                node_context.rows = bounded_u32(rows);
                node_context.columns = bounded_u32(columns);
                (6, 0, -1)
            }
            AccessibilityRole::TableCell { row, column, header } => {
                node_context.row = bounded_u32(row);
                node_context.column = bounded_u32(column);
                if header {
                    flags |= TABLE_HEADER;
                }
                (7, 0, -1)
            }
            AccessibilityRole::Task { checked, .. } => (8, 0, i8::from(checked)),
            AccessibilityRole::CodeBlock => (9, 0, -1),
            AccessibilityRole::Separator => (10, 0, -1),
            AccessibilityRole::CodeTitle => (11, 0, -1),
            AccessibilityRole::BlockQuote { .. } => (12, 0, -1),
            _ => (0, 0, -1),
        };
        let action = match node.action {
            Some(AccessibilityAction::Activate) => 1,
            Some(AccessibilityAction::Copy) => 2,
            None => 0,
        };
        wire.push(RawNode {
            key: reading.id.into(),
            parent: node.parent.map(Into::into).unwrap_or_default(),
            label: label.as_ptr(),
            label_length: label.len(),
            rect: rect.unwrap_or_default(),
            flags,
            role,
            heading_level,
            checked,
            action,
            context: node_context,
        });
    }
    let has_before = begin
        .and_then(|id| neighbor(document, id, false, theme, toolbar_font.is_some()))
        .is_some();
    let has_after = end
        .and_then(|id| neighbor(document, id, true, theme, toolbar_font.is_some()))
        .is_some();
    let frame = RawWindow {
        document: generation,
        subscription,
        focus_sequence: focus.map_or(0, |reply| reply.sequence),
        requested_focus: requested_focus.map(Into::into).unwrap_or_default(),
        nodes: wire.as_ptr(),
        count: wire.len(),
        width: geometry.width,
        height: geometry.height,
        flags: u32::from(has_before)
            | (u32::from(has_after) << 1)
            | (u32::from(requested_focus.is_some()) << 2)
            | (u32::from(scrolled) << 3),
    };
    // No borrowed slice escapes; the callback interns unchanged owned labels.
    unsafe { emit(context, &frame) }
}

pub(super) fn action_event(
    document: &ReaderDocument,
    id: AccessibilityId,
    copy: bool,
    theme: &Theme,
) -> Option<Event> {
    document.accessibility_action_with_theme(
        id,
        if copy {
            AccessibilityAction::Copy
        } else {
            AccessibilityAction::Activate
        },
        theme,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessibility_rect_is_clipped_after_scroll_and_density() {
        let p = Projection {
            width: 120,
            height: 40,
            left_px: 10.0,
            content_width_px: 100.0,
            zoom: 2.0,
            scroll_x: 8.0,
            scroll_y: 20.0,
        };
        assert_eq!(p.rect([0.0, 18.0, 100.0, 39.0]), Some([10, 0, 110, 38]));
        assert_eq!(p.rect([12.0, 0.0, 30.0, 20.0]), None);
        assert_eq!(p.rect([f32::NAN, 25.0, 30.0, 28.0]), None);
    }
}
