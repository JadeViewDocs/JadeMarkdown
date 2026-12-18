//! Bind stable source objects to native UIA roles, text ranges, and focus.
use super::{measured_text::WindowsText, visible_text, Projection, Slot, State, TreeUpdate, ROOT};
use accesskit::{Action, ListStyle, Node, NodeId, Role, Toggled, TreeId, TreeInfo};
use crate::{AccessibilityNode, AccessibilityRole};
use std::collections::HashMap;

impl State {
    pub(super) fn project_snapshot(
        &mut self,
        revision: u64,
        title: &str,
        geometry: Projection,
        semantic: Vec<AccessibilityNode<'_>>,
        text: WindowsText<'_>,
        source: &crate::ReaderDocument,
    ) -> Option<TreeUpdate> {
        let picture = self.pending_picture.take().filter(|(click_revision, _)| *click_revision == revision);
        if self.revision != revision {
            self.reset(revision);
        }
        let previous = std::mem::take(&mut self.visible);
        for node in &semantic {
            let prior = previous.get(&node.id);
            let native = prior.map_or_else(|| self.next_native_id(), |slot| slot.native);
            // Keep the real quote group and its readable text leaf as separate
            // native objects. Its label/run IDs stay stable across snapshots.
            let quote_text = (matches!(node.role, AccessibilityRole::BlockQuote { .. })
                && !node.label.trim().is_empty())
                .then(|| prior.and_then(|slot| slot.quote_text).unwrap_or_else(|| self.next_native_id()));
            let bounds = node.bounds.and_then(|b| geometry.bounds(b));
            let readable_picture = node.role == AccessibilityRole::Image
                && !node.label.trim().is_empty() && bounds.is_some();
            let pointer_bounds = if matches!(node.role, AccessibilityRole::Task { .. }
                | AccessibilityRole::Link | AccessibilityRole::TableCell { .. }
                | AccessibilityRole::CodeTitle | AccessibilityRole::CodeCopy)
            {
                bounds
            } else {
                None
            };
            let scroll_bounds = node.bounds.map(|b| [b[1], b[3]]);
            let slot = Slot {
                native, action: node.action, picture: readable_picture,
                quote_text, scroll_bounds, pointer_bounds,
            };
            if readable_picture && picture.is_some_and(|(_, block)| block == node.id.block) {
                self.focus = Some(native);
                self.chrome_focused = false;
            }
            self.visible.insert(node.id, slot);
        }
        let document_id = self.document_id();
        let mut children = HashMap::<NodeId, Vec<NodeId>>::new();
        for item in &semantic {
            let parent = item
                .parent
                .and_then(|id| self.visible.get(&id).map(|slot| slot.native))
                .unwrap_or(document_id);
            let slot = self.visible[&item.id];
            children.entry(parent).or_default().push(slot.native);
        }
        let mut root = Node::new(Role::Window);
        root.set_label("JadeMarkdown");
        root.set_children(vec![document_id]);
        root.add_action(Action::Focus);
        let mut document = Node::new(Role::Document);
        document.set_label(title);
        document.set_bounds(geometry.viewport());
        document.set_clips_children();
        document.set_read_only();
        document.set_children(children.remove(&document_id).unwrap_or_default());
        document.add_action(Action::Focus);
        self.scroll = (geometry.factor, geometry.scroll_max);
        if geometry.scroll_max > 0.0 {
            document.add_action(Action::ScrollUp);
            document.add_action(Action::ScrollDown);
            let pixel = |v: f32| f64::from(v) * f64::from(geometry.factor);
            document.add_action(Action::SetScrollOffset);
            document.set_scroll_y_min(0.0);
            document.set_scroll_y_max(pixel(geometry.scroll_max));
            document.set_scroll_y(pixel(geometry.offset[1].clamp(0.0, geometry.scroll_max)));
        }

        let measured = self.reading.project(
            text, geometry, &mut self.counter, document_id, !self.chrome_focused,
        );
        if let Some(selection) = measured.selection {
            document.add_action(Action::SetTextSelection);
            document.set_text_selection(selection);
        }
        let mut measured = measured.children;
        // A range with even one geometry-free TextRun loses all bounding
        // rectangles in AccessKit. If geometry is available, unsupported
        // fragments remain named semantic nodes, not part of that range.
        let use_fallback_runs = measured.is_empty();
        let mut nodes = vec![(ROOT, root), (document_id, document)];
        let mut text_budget = visible_text::MAX_RUNS;
        for item in semantic {
            let slot = self.visible[&item.id];
            let mut node = native_node(item.role);
            if node.role() == Role::Label {
                // AccessKit exposes static text from Value, not Label.
                node.set_value(item.label);
            } else if slot.quote_text.is_none() {
                node.set_label(item.label);
            }
            if matches!(item.role, AccessibilityRole::ListItem { .. } | AccessibilityRole::Task { .. }) {
                set_list_context(&mut node, source.accessibility_context(item.id));
            }
            let bounds = item.bounds.and_then(|b| geometry.text_bounds(b));
            if let Some(bounds) = bounds {
                node.set_bounds(bounds);
            }
            if slot.focusable() {
                node.add_action(Action::Focus);
            }
            if slot.action.is_some() {
                node.add_action(Action::Click);
            }
            if geometry.scroll_max > 0.0 && slot.scroll_bounds.is_some() {
                node.add_action(Action::ScrollIntoView);
            }
            let run_ids = if let Some(runs) = measured.remove(&item.id) {
                let ids = runs.iter().map(|(id, _)| *id).collect();
                nodes.extend(runs);
                ids
            } else if use_fallback_runs && bounds.is_some() {
                visible_text::append(slot.native, &item, &mut text_budget, &mut nodes)
            } else {
                Vec::new()
            };
            let mut child_ids = if let Some(text_id) = slot.quote_text {
                let mut leaf = Node::new(Role::Label);
                leaf.set_value(item.label);
                if geometry.scroll_max > 0.0 && slot.scroll_bounds.is_some() {
                    leaf.add_action(Action::ScrollIntoView);
                }
                if let Some(bounds) = bounds {
                    leaf.set_bounds(bounds);
                }
                if !run_ids.is_empty() {
                    leaf.set_children(run_ids);
                }
                nodes.push((text_id, leaf));
                vec![text_id]
            } else {
                run_ids
            };
            child_ids.extend(children.remove(&slot.native).unwrap_or_default());
            if !child_ids.is_empty() {
                node.set_children(child_ids);
            }
            nodes.push((slot.native, node));
        }
        self.focus = self.focus.filter(|id| {
            self.visible.values().any(|slot| slot.native == *id && slot.focusable())
        });
        let default_focus = if !self.chrome_focused {
            document_id
        } else {
            ROOT
        };
        let update = TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(ROOT)),
            tree_id: TreeId::ROOT,
            // AccessKit only applies this logical focus when its HWND gains
            // keyboard focus, and raises the native UIA focus event itself.
            focus: self.focus.unwrap_or(default_focus),
        };
        if self.published.as_ref() == Some(&update) {
            return None;
        }
        self.published = Some(update.clone());
        Some(update)
    }
}

fn native_node(role: AccessibilityRole) -> Node {
    use AccessibilityRole as Markdown;
    let mut node = Node::new(match role {
        Markdown::Paragraph => Role::Label,
        Markdown::BlockQuote { .. } => Role::Blockquote,
        Markdown::Heading { .. } => Role::Heading,
        Markdown::Link => Role::Link,
        Markdown::Image => Role::Image,
        Markdown::ListItem { .. } => Role::ListItem,
        Markdown::Task { .. } => Role::CheckBox,
        Markdown::Table { .. } => Role::Table,
        Markdown::TableCell { header: true, .. } => Role::ColumnHeader,
        Markdown::TableCell { .. } => Role::Cell,
        Markdown::CodeTitle => Role::Label,
        Markdown::CodeBlock => Role::Code,
        Markdown::CodeCopy => Role::Button,
        Markdown::Separator => Role::Splitter,
    });
    match role {
        Markdown::Heading { level } => node.set_level(usize::from(level.saturating_sub(1))),
        Markdown::BlockQuote { depth } => node.set_level(depth.saturating_sub(1)),
        Markdown::ListItem { depth, .. } => node.set_level(depth.saturating_sub(1)),
        Markdown::Task { checked, .. } => {
            node.set_toggled(if checked { Toggled::True } else { Toggled::False });
            node.set_read_only();
        }
        Markdown::Table { rows, columns } => {
            node.set_row_count(rows);
            node.set_column_count(columns);
        }
        Markdown::TableCell { row, column, .. } => {
            node.set_row_index(row);
            node.set_column_index(column);
        }
        _ => {}
    }
    node
}

fn set_list_context(node: &mut Node, context: crate::AccessibilityContext) {
    if let Some(depth) = context.list_depth.checked_sub(1) {
        node.set_level(depth);
    }
    // The source uses one-based items; AccessKit converts this value for UIA.
    // SizeOfSet requires a real List container, not the document or this item.
    if let Some(position) = context.position_in_set.and_then(|item| item.checked_sub(1)) {
        node.set_position_in_set(position);
    }
    // An ordered list can start at 3 while its first item has PositionInSet 1.
    // Expose the source's printed number as FullDescription, not Name/text.
    if let Some(ordinal) = context.list_ordinal {
        node.set_description(format!("{ordinal}."));
        node.set_list_style(ListStyle::Numeric);
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod snapshot_tests;
