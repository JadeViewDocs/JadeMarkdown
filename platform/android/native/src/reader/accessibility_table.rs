//! Keep native collection ancestry when shared reading fragments split the cell's text and links.
use jade_markdown::{
    accessibility::AccessibilityReadingNode, AccessibilityId, AccessibilityNode, AccessibilityRole,
    Layout, ReaderDocument,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

#[derive(Default)]
pub(super) struct SplitCells<'a> {
    cells: HashMap<AccessibilityId, (AccessibilityNode<'a>, bool)>,
}

impl<'a> SplitCells<'a> {
    pub(super) fn measure(
        pieces: &[AccessibilityReadingNode<'a>],
        document: &'a ReaderDocument,
        layout: &'a Layout,
        first: usize,
        visible: Range<f32>,
    ) -> Self {
        let cell_role = |role| matches!(role, AccessibilityRole::TableCell { .. });
        let mut present = HashSet::new();
        let mut split = HashSet::new();
        for piece in pieces {
            if cell_role(piece.node.role) {
                if piece.id.fragment == 0 {
                    present.insert(piece.node.id);
                } else {
                    split.insert(piece.node.id);
                }
            } else if piece.node.role == AccessibilityRole::Link {
                if let Some(parent) = piece.node.parent.filter(|id| {
                    document
                        .accessibility_read(*id)
                        .is_some_and(|node| cell_role(node.role))
                }) {
                    split.insert(parent);
                }
            }
        }
        split.retain(|owner| !present.contains(owner));
        if split.is_empty() {
            return Self::default();
        }
        let cells = layout
            .accessibility_window(document, first, visible)
            .into_iter()
            .filter(|node| split.contains(&node.id) && node.bounds.is_some())
            .map(|mut node| {
                // The container only owns metadata; the actual children speak and activate.
                node.label = "";
                (node.id, (node, false))
            })
            .collect();
        Self { cells }
    }

    pub(super) fn attach(
        &mut self,
        piece: &mut AccessibilityReadingNode<'a>,
    ) -> Option<AccessibilityReadingNode<'a>> {
        let link = piece.node.role == AccessibilityRole::Link;
        let owner = if link {
            piece.node.parent?
        } else {
            piece.node.id
        };
        let (node, added) = self.cells.get_mut(&owner)?;
        if !link {
            piece.node.parent = Some(owner);
            piece.node.role = AccessibilityRole::Paragraph;
        }
        if std::mem::replace(added, true) {
            return None;
        }
        Some(AccessibilityReadingNode {
            id: owner.into(),
            node: *node,
        })
    }
}
