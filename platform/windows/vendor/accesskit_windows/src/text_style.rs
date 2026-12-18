// JadeMarkdown extension to the AccessKit Windows adapter.
// Licensed under Apache-2.0 or MIT at your option.

use accesskit::{ListStyle, Role};
use accesskit_consumer::{FilterResult, FullNodeId, NodeRef, TextRange, TextRangePropertyValue};
use windows::Win32::UI::Accessibility::*;

use crate::filters::{filter, is_quote_wrapper};

pub(crate) fn quote_text_owner(run: &NodeRef) -> Option<FullNodeId> {
    let leaf = run.parent()?;
    (leaf.role() == Role::Label
        && leaf.parent().is_some_and(|quote| is_quote_wrapper(&quote))
        && filter(&leaf) == FilterResult::Include)
        .then_some(leaf.id())
}

pub(crate) fn heading_index(node: &NodeRef) -> Option<i32> {
    if node.role() != Role::Heading {
        return None;
    }
    node.level()
        .filter(|level| *level < 9)
        .map(|level| level as i32)
}

fn run_style(run: &NodeRef) -> i32 {
    let mut ancestor = run.parent();
    while let Some(node) = ancestor {
        match node.role() {
            Role::Blockquote => return StyleId_Quote.0,
            Role::Heading => {
                let index = heading_index(&node).unwrap_or(0);
                return StyleId_Heading1.0 + index;
            }
            Role::ListItem => {
                return if node.data().list_style() == Some(ListStyle::Numeric) {
                    StyleId_NumberedList.0
                } else {
                    StyleId_BulletedList.0
                };
            }
            Role::Document => break,
            _ => ancestor = node.parent(),
        }
    }
    StyleId_Normal.0
}

pub(crate) fn style(range: &TextRange) -> TextRangePropertyValue<i32> {
    use TextRangePropertyValue::{Mixed, Single};
    if range.is_degenerate() {
        return Single(run_style(range.start().biased_to_start().inner_node()));
    }
    let mut first = None;
    let mixed = range.traverse_text(|run, text| {
        if text.is_empty() {
            return None;
        }
        let style = run_style(run);
        if *first.get_or_insert(style) == style {
            None
        } else {
            Some(Mixed)
        }
    });
    mixed.unwrap_or_else(|| Single(first.unwrap_or(StyleId_Normal.0)))
}
