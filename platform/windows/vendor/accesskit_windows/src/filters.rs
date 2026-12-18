// Copyright 2023 The AccessKit Authors. All rights reserved.
// Licensed under the Apache License, Version 2.0 (found in
// the LICENSE-APACHE file) or the MIT license (found in
// the LICENSE-MIT file), at your option.

use accesskit::{Action, Role};
use accesskit_consumer::{FilterResult, NodeRef, common_filter};

pub(crate) fn is_quote_wrapper(node: &NodeRef) -> bool {
    let data = node.data();
    node.role() == Role::Blockquote
        && !node.is_root()
        && !node.is_focused()
        && data.label().is_none()
        && data.labelled_by().is_empty()
        && data.description().is_none()
        && data.role_description().is_none()
        && !data.supports_action(Action::Focus)
        && !data.supports_action(Action::Click)
        && node
            .children()
            .any(|child| child.role() == Role::Label && child.data().value().is_some())
}

pub(crate) fn filter(node: &NodeRef) -> FilterResult {
    let normal = common_filter(node);
    if normal == FilterResult::Include && is_quote_wrapper(node) {
        // Keep the raw quote ancestor for text styling, not as a redundant
        // unnamed scan stop in front of its real Text control.
        FilterResult::ExcludeNode
    } else {
        normal
    }
}

pub(crate) fn filter_with_root_exception(node: &NodeRef) -> FilterResult {
    if node.is_root() {
        FilterResult::Include
    } else {
        filter(node)
    }
}
