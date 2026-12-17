//! Adapt the existing, bounded reading order to AccessKit's read-only text runs.
use accesskit::{Node, NodeId, Role};
use crate::{AccessibilityNode, AccessibilityRole};

// The shared snapshot has a separate 128-node/1 KiB-label limit. Hard line
// breaks in code can expand one label; don't let it fill an unbounded UIA tree.
pub(super) const MAX_RUNS: usize = 256;
const RUN_NAMESPACE: u64 = 1 << 63;
const LINE_BITS: u32 = 11;

pub(super) fn append(
    owner: NodeId,
    item: &AccessibilityNode<'_>,
    remaining: &mut usize,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Vec<NodeId> {
    if *remaining == 0
        || owner.0 >= (RUN_NAMESPACE >> LINE_BITS)
        || !matches!(
            item.role,
            AccessibilityRole::Paragraph
                | AccessibilityRole::BlockQuote { .. }
                | AccessibilityRole::Heading { .. }
                | AccessibilityRole::ListItem { .. }
                | AccessibilityRole::Task { .. }
                | AccessibilityRole::CodeBlock
                | AccessibilityRole::TableCell { .. }
        )
        || item.label.trim().is_empty()
    {
        return Vec::new();
    }

    // Link labels are already in their paragraph, code block or table cell.
    // Keep real link/copy controls in the semantic tree without reading twice.
    let base = RUN_NAMESPACE | (owner.0 << LINE_BITS);
    let mut children = Vec::new();
    for (index, line) in item
        .label
        .split_inclusive('\n')
        .take((*remaining).min(1 << LINE_BITS))
        .enumerate()
    {
        let mut text = line.to_owned();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let mut node = Node::new(Role::TextRun);
        let mut lengths = Vec::with_capacity(text.len());
        let mut words = Vec::new();
        // These are compact UTF-8 scalar boundaries for read-only text. We
        // don't advertise glyph positions or a settable selection.
        let mut word_start = true;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if word_start && !c.is_whitespace() {
                if let Ok(index) = u8::try_from(lengths.len()) {
                    words.push(index);
                }
            }
            word_start = c.is_whitespace();
            if c == '\r' && chars.peek() == Some(&'\n') {
                let _ = chars.next();
                lengths.push(2); // CRLF is a single character.
            } else {
                lengths.push(c.len_utf8() as u8);
            }
        }
        node.set_value(text);
        node.set_character_lengths(lengths);
        node.set_word_starts(words);
        let id = NodeId(base | index as u64);
        children.push(id);
        nodes.push((id, node));
    }
    *remaining -= children.len();
    children
}
