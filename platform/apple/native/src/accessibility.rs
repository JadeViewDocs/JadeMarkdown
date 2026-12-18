use super::{send_event, Reader, BLOCK_LOOKBEHIND};
use jade_markdown::{accessibility::AccessibilityReadingId, AccessibilityAction, AccessibilityId, AccessibilityRole};
use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct JadeKey { block: usize, part: usize, fragment: usize }
impl From<AccessibilityReadingId> for JadeKey {
    fn from(id: AccessibilityReadingId) -> Self {
        Self { block: id.owner.block, part: id.owner.part, fragment: id.fragment }
    }
}
impl From<JadeKey> for AccessibilityReadingId {
    fn from(id: JadeKey) -> Self {
        Self { owner: AccessibilityId { block: id.block, part: id.part }, fragment: id.fragment }
    }
}

#[repr(C)]
struct JadeNode {
    key: JadeKey,
    label: *const u8,
    label_len: usize,
    left: f32, top: f32, width: f32, height: f32,
    ordinal: u64, position: u32, set_size: u32, row: u32, column: u32,
    role: u8, level: u8, checked: i8, action: u8,
}
type NodeSink = unsafe extern "C" fn(*mut c_void, *const JadeNode) -> bool;
pub(super) type ActionSink = unsafe extern "C" fn(*mut c_void, u8, *const u8, usize) -> bool;

#[no_mangle]
pub unsafe extern "C" fn jade_apple_snapshot(r: *const Reader, context: *mut c_void, sink: Option<NodeSink>) {
    let (Some(r), Some(sink)) = (r.as_ref(), sink) else { return; };
    let Some(w) = r.window.as_ref() else { return; };
    let band = r.top..r.top + r.height;
    let mut buttons = r.toolbar_buttons(band.start, band.end).peekable();
    let narrow = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    for reading in w.measured().accessibility_reading_window(&r.doc, r.first, band, r.focus.map(Into::into)) {
        let node = reading.node;
        let mut label = node.label;
        let mut level = 0;
        let (mut row, mut column) = (0, 0);
        let role = match node.role {
            AccessibilityRole::Heading { level: n } => { level = n; 1 },
            AccessibilityRole::Link => 2,
            AccessibilityRole::Image if node.label.trim().is_empty() => continue,
            AccessibilityRole::Image => 3,
            AccessibilityRole::CodeCopy => 4,
            AccessibilityRole::Task { .. } => 5,
            AccessibilityRole::ListItem { .. } => 6,
            AccessibilityRole::TableCell { row: a, column: b, header } => {
                row = narrow(a); column = narrow(b); level = u8::from(header); 7
            },
            AccessibilityRole::CodeTitle => 8,
            AccessibilityRole::BlockQuote { .. } => 9,
            AccessibilityRole::Separator => 10,
            AccessibilityRole::Table { .. } => continue, // Read cells, not a duplicate summary.
            _ => 0,
        };
        let full = if role == 4 {
            while buttons.peek().is_some_and(|(block, _)| *block < node.id.block) { buttons.next(); }
            let Some((_, b)) = buttons.peek().filter(|(block, _)| *block == node.id.block) else { continue; };
            if !r.theme.code_copy.label.trim().is_empty() { label = &r.theme.code_copy.label; }
            [b.left, b.top, b.right, b.bottom]
        } else {
            let Some(bounds) = node.bounds else { continue; };
            bounds
        };
        let left = full[0].max(0.0);
        let top = (full[1] - r.top).max(0.0);
        let right = full[2].min(r.width);
        let bottom = (full[3] - r.top).min(r.height);
        if !(right > left && bottom > top) { continue; }
        // Only the structural fragment owns list position and ordinal metadata.
        let list = match node.role {
            AccessibilityRole::Task { .. } | AccessibilityRole::ListItem { .. } =>
                r.doc.accessibility_context(node.id),
            _ => Default::default(),
        };
        let checked = match node.role {
            AccessibilityRole::Task { checked, .. } => if checked { 1 } else { 0 },
            _ => -1,
        };
        let action = match node.action {
            Some(AccessibilityAction::Activate) => 1,
            Some(AccessibilityAction::Copy) => 2,
            None => 0,
        };
        let wire = JadeNode {
            key: reading.id.into(), label: label.as_ptr(), label_len: label.len(),
            left, top, width: right - left, height: bottom - top,
            ordinal: list.list_ordinal.unwrap_or(0), position: list.position_in_set.map_or(0, narrow),
            set_size: list.set_size.map_or(0, narrow), row, column, role, level, checked, action,
        };
        if !sink(context, &wire) { break; }
    }
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_neighbour(r: *const Reader, key: JadeKey, forward: bool, next: *mut JadeKey) -> bool {
    let (Some(r), Some(next)) = (r.as_ref(), next.as_mut()) else { return false; };
    let mut current = key.into();
    // Keep this bounded, including long runs of empty-alt images.
    for _ in 0..128 {
        let Some(id) = r.doc.accessibility_reading_neighbor(current, forward, &r.theme) else { return false; };
        current = id;
        if r.doc.accessibility_read(id.owner).is_some_and(|n| match n.role {
            AccessibilityRole::Table { .. } => false,
            AccessibilityRole::Image => !n.label.trim().is_empty(),
            AccessibilityRole::CodeCopy => r.toolbar.is_some(),
            _ => true,
        }) {
            *next = id.into();
            return true;
        }
    }
    false
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_reveal(r: *mut Reader, key: JadeKey) -> bool {
    let Some(r) = r.as_mut().filter(|r| r.height > 0.0) else { return false; };
    let Some(anchor) = r.doc.accessibility_reading_anchor(key.into()) else { return false; };
    r.focus = Some(key);
    r.rebase(Some(anchor), key.block.saturating_sub(BLOCK_LOOKBEHIND));
    // Include a little context above the target. The AX host only accepts focus
    // if the target has real, committed geometry in the next snapshot.
    r.top = (r.top - 12.0).max(0.0);
    true
}

#[no_mangle]
pub unsafe extern "C" fn jade_apple_activate(
    r: *const Reader, key: JadeKey, action: u8, context: *mut c_void, sink: Option<ActionSink>,
) -> bool {
    let (Some(r), Some(sink)) = (r.as_ref(), sink) else { return false; };
    if key.fragment != 0 { return false; }
    let action = match action {
        1 => AccessibilityAction::Activate,
        2 if r.toolbar.is_some() => AccessibilityAction::Copy,
        _ => return false,
    };
    r.doc.accessibility_action_with_theme(AccessibilityReadingId::from(key).owner, action, &r.theme)
        .is_some_and(|e| send_event(e, context, sink))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{jade_apple_create, jade_apple_draw};
    use std::{ffi::CString, ptr, slice};

    type Stop = (AccessibilityReadingId, u8, String);

    unsafe extern "C" fn collect(context: *mut c_void, node: *const JadeNode) -> bool {
        let out = &mut *context.cast::<Vec<Stop>>();
        let node = &*node;
        let text = String::from_utf8_lossy(slice::from_raw_parts(node.label, node.label_len));
        out.push((node.key.into(), node.role, text.into_owned()));
        true
    }

    #[test]
    fn snapshot_and_paging_share_the_same_spoken_stop_ids() {
        let mut markdown = String::from(
            "Before [one link](https://example.com) after.\n\n~~~rust\nfn main() {}\n~~~\n",
        );
        for i in 0..30 {
            markdown.push_str(&format!("\nParagraph {i} for cross viewport reading.\n"));
        }
        let markdown = CString::new(markdown).unwrap();
        let mut pixels = vec![0; 380 * 310 * 4];
        unsafe {
            let reader = jade_apple_create(markdown.as_ptr(), ptr::null());
            assert!(!reader.is_null());
            let mut reader = Box::from_raw(reader);
            let mut snapshot = |reader: &mut Reader| {
                assert!(jade_apple_draw(reader, 380.0, 310.0, 1.0, 380, 310,
                                        pixels.as_mut_ptr(), pixels.len()));
                let mut stops = Vec::<Stop>::new();
                jade_apple_snapshot(reader, (&mut stops as *mut Vec<Stop>).cast(), Some(collect));
                stops
            };
            let stops = snapshot(&mut reader);
            let labels: Vec<_> = stops.iter().map(|(_, _, label)| label.trim()).collect();
            assert_eq!(&labels[..3], &["Before", "one link", "after."]);
            assert_eq!(stops.iter().filter(|(_, _, label)| label.contains("one link")).count(), 1);
            assert!(stops.iter().any(|(_, role, label)| *role == 8 && label == "Rust"));
            assert!(stops.iter().any(|(_, role, _)| *role == 4));

            let next_stop = |reader: &Reader, from: AccessibilityReadingId| {
                let mut next = from.into();
                assert!(jade_apple_neighbour(reader, from.into(), true, &mut next));
                AccessibilityReadingId::from(next)
            };
            assert_eq!(next_stop(&reader, stops[0].0), stops[1].0);
            assert_eq!(next_stop(&reader, stops[1].0), stops[2].0);
            assert_ne!(stops[0].0.fragment, stops[2].0.fragment);

            let target = next_stop(&reader, stops.last().unwrap().0);
            assert!(!stops.iter().any(|(id, _, _)| *id == target));
            assert!(jade_apple_reveal(&mut *reader, target.into()));
            assert!(snapshot(&mut reader).iter().any(|(id, _, _)| *id == target));
        }
    }
}
