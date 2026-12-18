// JadeMarkdown extension to the AccessKit Windows adapter.
// Licensed under Apache-2.0 or MIT at your option.

use accesskit::Role;
use accesskit_consumer::{FilterResult, FullNodeId, NodeRef, TextRange};

use crate::{filters::filter, text::enclosing_owner};

// UIA *compatible* embedded objects share the original document text. Task
// labels live in the existing TextRuns of a checkbox; there is no placeholder
// character, no artificial spoken text, and no work outside a UIA range query.
pub(crate) fn owner(run: &NodeRef, document: FullNodeId) -> Option<FullNodeId> {
    let mut node = run.parent();
    while let Some(current) = node {
        if current.id() == document || current.role() == Role::Document {
            break;
        }
        if current.role() == Role::CheckBox && filter(&current) == FilterResult::Include {
            return Some(current.id());
        }
        node = current.parent();
    }
    None
}

pub(crate) fn children(range: &TextRange, from_document_range: bool) -> Vec<FullNodeId> {
    let mut children = Vec::new();
    if range.node().role() == Role::Document
        && !range.is_degenerate()
        && enclosing_owner(range, from_document_range, owner).is_none()
    {
        let document = range.node().id();
        range.traverse_text(|run, text| {
            if !text.is_empty() {
                if let Some(id) = owner(run, document) {
                    if children.last() != Some(&id) {
                        children.push(id);
                    }
                }
            }
            None::<()>
        });
    }
    children
}

pub(crate) fn range_for_child<'a>(
    document: &'a NodeRef,
    mut matches_child: impl FnMut(FullNodeId) -> bool,
) -> Option<TextRange<'a>> {
    let mut range = document.document_range();
    let mut index = 0;
    let mut matched = None;
    let mut start = 0;
    let mut last_owner = None;
    range.traverse_text(|run, text| {
        let id = owner(run, document.id());
        if matched.is_some() && id != matched {
            return Some(());
        }
        if id != last_owner {
            last_owner = id;
            if let Some(id) = id {
                if matches_child(id) {
                    start = index;
                    matched = Some(id);
                }
            }
        }
        index += text.encode_utf16().count();
        None
    });
    if matched.is_none() || start == index {
        return None;
    }
    // Reuse the same source characters and positions as DocumentRange and
    // selection, including grapheme boundaries and exclusive end semantics.
    range.set_start(document.text_position_from_global_utf16_index(start)?);
    range.set_end(document.text_position_from_global_utf16_index(index)?);
    Some(range)
}

#[cfg(test)]
mod tests;
