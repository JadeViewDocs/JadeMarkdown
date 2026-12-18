//! UIA text ranges are backed by bounds and source positions of a committed frame.
use super::Projection;
use accesskit::{Node, NodeId, Role, TextDirection, TextPosition as NativePoint, TextSelection};
use crate::{accessibility::AccessibilityTextRun, AccessibilityId, TextPosition};
use std::{collections::HashMap, sync::Arc};

pub(super) struct WindowsText<'doc> {
    pub runs: Vec<AccessibilityTextRun<'doc>>,
    pub selection: Option<(TextPosition, TextPosition)>,
    pub selectable: bool,
}

#[derive(Clone, Copy)]
pub struct SourcePoint {
    pub owner: AccessibilityId,
    pub utf16: usize,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct RunKey {
    owner: AccessibilityId,
    start: usize,
    end: usize,
}

struct RunAnchor {
    key: RunKey,
    start: TextPosition,
    owner_offset: usize,
    scroll_bounds: [f32; 2],
    offsets: Arc<[usize]>,
}

pub(super) struct Measured {
    pub children: HashMap<AccessibilityId, Vec<(NodeId, Node)>>,
    pub selection: Option<TextSelection>,
}

pub(super) struct Reading {
    links: HashMap<NodeId, RunAnchor>,
    ids: HashMap<RunKey, NodeId>,
    cursor: Option<TextPosition>,
    enter_on_next_frame: bool,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            links: HashMap::new(),
            ids: HashMap::new(),
            cursor: None,
            enter_on_next_frame: true,
        }
    }
}

impl Reading {
    pub(super) fn enter(&mut self, position: Option<TextPosition>) {
        self.cursor = position.or(self.cursor);
        self.enter_on_next_frame = true;
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn project(
        &mut self,
        text: WindowsText<'_>,
        geometry: Projection,
        counter: &mut u64,
        document_id: NodeId,
        document_focused: bool,
    ) -> Measured {
        let old_ids = std::mem::take(&mut self.ids);
        self.links.clear();
        let mut result = Measured {
            children: HashMap::new(),
            selection: None,
        };
        let mut first = None;
        let mut previous = None;
        let mut runs = text.runs.into_iter().peekable();
        while let Some(run) = runs.next() {
            let Some(bounds) = geometry.text_bounds(run.bounds) else {
                previous = None;
                continue;
            };
            let key = RunKey {
                owner: run.owner,
                start: run.start.utf16_offset(),
                end: run.end.utf16_offset(),
            };
            let id = old_ids.get(&key).copied().unwrap_or_else(|| {
                *counter += 1;
                NodeId(*counter + document_id.0)
            });
            let visual_line = (run.start.block(), run.start.region(), run.line);
            let same_line = |next: &AccessibilityTextRun<'_>| {
                visual_line == (next.start.block(), next.start.region(), next.line)
            };
            let mut node = Node::new(Role::TextRun);
            node.set_bounds(bounds);
            node.set_text_direction(if run.right_to_left {
                TextDirection::RightToLeft
            } else {
                TextDirection::LeftToRight
            });
            let mut lengths = Vec::with_capacity(run.clusters.len() + 1);
            let mut positions = Vec::with_capacity(run.clusters.len() + 1);
            let mut advances = Vec::with_capacity(run.clusters.len() + 1);
            let mut offsets = Vec::with_capacity(run.clusters.len() + 2);
            let mut word_starts = Vec::new();
            let mut walk = run.text;
            let mut offset = 0;
            let mut word_start = true;
            for cluster in run.clusters {
                let n = usize::from(cluster.utf8_len);
                let Some(s) = walk.get(..n) else { break };
                if word_start && !s.chars().all(char::is_whitespace) {
                    if let Ok(index) = u8::try_from(lengths.len()) {
                        word_starts.push(index);
                    }
                }
                word_start = s.chars().all(char::is_whitespace);
                offsets.push(offset);
                offset += s.encode_utf16().count();
                walk = &walk[n..];
                lengths.push(cluster.utf8_len);
                positions.push(cluster.position * geometry.factor);
                advances.push(cluster.advance * geometry.factor);
            }
            if !walk.is_empty() {
                previous = None;
                continue;
            }
            offsets.push(offset);
            let same_region = |next: &AccessibilityTextRun<'_>| {
                (run.start.block(), run.start.region()) == (next.start.block(), next.start.region())
            };
            let separator =
                run.hard_break_after || runs.peek().is_none_or(|next| !same_region(next));
            let mut value = run.text.to_owned();
            if separator {
                // A structural paragraph break isn't a character in the
                // source span. Both sides resolve to the terminal source point.
                value.push('\n');
                lengths.push(1);
                let end = positions.last().copied().unwrap_or_default()
                    + advances.last().copied().unwrap_or_default();
                positions.push(end);
                advances.push(0.0);
                offsets.push(offset);
            }
            node.set_value(value);
            node.set_character_lengths(lengths);
            node.set_word_starts(word_starts);
            node.set_character_positions(positions);
            node.set_character_widths(advances);
            if let Some((line, owner, prev_id)) = previous {
                if line == visual_line {
                    node.set_previous_on_line(prev_id);
                    let entry = result
                        .children
                        .get_mut(&owner)
                        .and_then(|items| items.last_mut());
                    if let Some((_, previous_node)) = entry {
                        previous_node.set_next_on_line(id);
                    }
                }
            }
            // Touching source segments of the same line are bridged even if
            // they were admitted as distinct semantic chunks. Don't bridge x clips.
            previous = runs
                .peek()
                .filter(|next| same_line(next) && run.end == next.start)
                .map(|_| (visual_line, run.owner, id));
            if geometry.bounds(run.bounds).is_some() {
                first.get_or_insert(run.start);
            }
            result
                .children
                .entry(run.owner)
                .or_default()
                .push((id, node));
            self.ids.insert(key, id);
            self.links.insert(
                id,
                RunAnchor {
                    key,
                    start: run.start,
                    owner_offset: run.owner_offset,
                    scroll_bounds: [run.bounds[1], run.bounds[3]],
                    offsets: offsets.into(),
                },
            );
        }
        if document_focused && text.selectable {
            if self.enter_on_next_frame && first.is_some() {
                if self
                    .cursor
                    .and_then(|cursor| self.native_position(cursor))
                    .is_none()
                {
                    self.cursor = first;
                }
                self.enter_on_next_frame = false;
            }
            let selection = text.selection.or_else(|| self.cursor.map(|p| (p, p)));
            if let Some((a, b)) = selection {
                result.selection = self
                    .native_position(a)
                    .zip(self.native_position(b))
                    .map(|(anchor, focus)| TextSelection { anchor, focus });
            }
        }
        result
    }

    pub(super) fn logical_runs(&self) -> Vec<accesskit_windows::LogicalRun> {
        self.links.iter().map(|(&node, run)| accesskit_windows::LogicalRun {
            node,
            owner: [run.key.owner.block, run.key.owner.part],
            utf16_base: run.owner_offset,
            offsets: Arc::clone(&run.offsets),
        }).collect()
    }

    pub(super) fn scroll_bounds(&self, node: NodeId) -> Option<[f32; 2]> {
        self.links.get(&node).map(|run| run.scroll_bounds)
    }

    fn native_position(&self, position: TextPosition) -> Option<NativePoint> {
        // At a shared boundary the following run is the natural caret.
        let (&node, run) = self
            .links
            .iter()
            .filter(|(_, run)| {
                (run.start.block(), run.start.region()) == (position.block(), position.region())
                    && (run.key.start..=run.key.end).contains(&position.utf16_offset())
            })
            .max_by_key(|(id, run)| (run.key.start, id.0))?;
        let offset = position.utf16_offset() - run.key.start;
        let i = run.offsets.partition_point(|&o| o < offset);
        Some(NativePoint {
            node,
            character_index: i,
        })
    }

    pub(super) fn map_selection(
        &self,
        selection: TextSelection,
    ) -> Option<(SourcePoint, SourcePoint)> {
        let source = |pos: NativePoint| {
            let run = self.links.get(&pos.node)?;
            let offset = *run.offsets.get(pos.character_index)?;
            Some(SourcePoint {
                owner: run.key.owner,
                utf16: run.owner_offset + offset,
            })
        };
        Some((source(selection.anchor)?, source(selection.focus)?))
    }
}
