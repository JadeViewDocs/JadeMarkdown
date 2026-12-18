// Copyright 2022 The AccessKit Authors. All rights reserved.
// Licensed under the Apache License, Version 2.0 (found in
// the LICENSE-APACHE file) or the MIT license (found in
// the LICENSE-MIT file), at your option.

#![allow(non_upper_case_globals)]

use accesskit::{Action, ActionData, ActionRequest, Rect, Role, ScrollHint, VerticalOffset};
use accesskit_consumer::{
    FullNodeId, NodeRef, TextPosition as Position, TextRange as Range, Tree, TreeState,
    WeakTextRange as WeakRange,
};
use std::sync::{Arc, RwLock, Weak};
use windows::{
    Win32::{
        System::{Com::*, Variant::*},
        UI::Accessibility::*,
    },
    core::*,
};

use crate::{
    context::Context,
    embedded_checkbox,
    logical::{LogicalAction, LogicalProjection, SourceRange},
    text_style,
    util::*,
};
use std::ops::Range as Span;

pub(crate) fn enclosing_owner(
    range: &Range,
    from_document_range: bool,
    owner: impl Fn(&NodeRef, FullNodeId) -> Option<FullNodeId>,
) -> Option<FullNodeId> {
    let document = range.node();
    if document.role() != Role::Document {
        return None;
    }
    let (start, end) = (range.start(), range.end());
    // A provider's full DocumentRange stays scoped to its Document even when
    // that entirely overlaps one nested control.
    if from_document_range && start.is_document_start() && end.is_document_end() {
        return None;
    }
    let first = owner(start.biased_to_start().inner_node(), document.id())?;
    (range.is_degenerate() || owner(end.biased_to_end().inner_node(), document.id()) == Some(first))
        .then_some(first)
}

pub(crate) fn clip_to_view(node: &NodeRef, mut rect: Rect) -> Option<Rect> {
    let mut current = Some(*node);
    while let Some(container) = current {
        if container.clips_children() || container.role() == Role::Document {
            if let Some(view) = container.bounding_box() {
                if rect.x0 >= view.x1
                    || rect.x1 <= view.x0
                    || rect.y0 >= view.y1
                    || rect.y1 <= view.y0
                {
                    return None;
                }
                rect = Rect::new(
                    rect.x0.max(view.x0),
                    rect.y0.max(view.y0),
                    rect.x1.min(view.x1),
                    rect.y1.min(view.y1),
                );
            }
        }
        current = container.parent();
    }
    Some(rect)
}

pub(crate) fn visible_ranges<'a>(document: &'a NodeRef) -> Vec<Range<'a>> {
    let whole = document.document_range();
    let mut spans = Vec::new();
    let mut offset = 0;
    whole.traverse_text(|run, text| {
        let end = offset + text.encode_utf16().count();
        if run
            .bounding_box()
            .and_then(|bounds| clip_to_view(run, bounds))
            .is_some()
            && offset < end
        {
            if let Some((_, last_end)) =
                spans.last_mut().filter(|(_, last_end)| *last_end == offset)
            {
                *last_end = end;
            } else {
                spans.push((offset, end));
            }
        }
        offset = end;
        None::<()>
    });
    if spans.is_empty() {
        return vec![whole.start().to_degenerate_range()];
    }
    spans
        .into_iter()
        .filter_map(|(start, end)| {
            let mut range = document.document_range();
            range.set_start(document.text_position_from_global_utf16_index(start)?);
            range.set_end(document.text_position_from_global_utf16_index(end)?);
            Some(range)
        })
        .collect()
}

fn upgrade_range<'a>(weak: &WeakRange, tree_state: &'a TreeState) -> Result<Range<'a>> {
    if let Some(range) = weak.upgrade(tree_state) {
        Ok(range)
    } else {
        Err(element_not_available())
    }
}

fn upgrade_range_node<'a>(weak: &WeakRange, tree_state: &'a TreeState) -> Result<NodeRef<'a>> {
    if let Some(node) = weak.upgrade_node(tree_state) {
        Ok(node)
    } else {
        Err(element_not_available())
    }
}

fn source_endpoint(span: &Span<i32>, endpoint: TextPatternRangeEndpoint) -> Result<i32> {
    match endpoint {
        TextPatternRangeEndpoint_Start => Ok(span.start),
        TextPatternRangeEndpoint_End => Ok(span.end),
        _ => Err(invalid_arg()),
    }
}

fn set_source_endpoint(
    span: &mut Span<i32>,
    endpoint: TextPatternRangeEndpoint,
    offset: i32,
) -> Result<()> {
    match endpoint {
        TextPatternRangeEndpoint_Start => {
            span.start = offset;
            span.end = span.end.max(offset);
        }
        TextPatternRangeEndpoint_End => {
            span.end = offset;
            span.start = span.start.min(offset);
        }
        _ => return Err(invalid_arg()),
    }
    Ok(())
}

fn weak_comparable_position_from_endpoint(
    range: &WeakRange,
    endpoint: TextPatternRangeEndpoint,
) -> Result<&(Vec<usize>, usize)> {
    match endpoint {
        TextPatternRangeEndpoint_Start => Ok(range.start_comparable()),
        TextPatternRangeEndpoint_End => Ok(range.end_comparable()),
        _ => Err(invalid_arg()),
    }
}

fn position_from_endpoint<'a>(
    range: &Range<'a>,
    endpoint: TextPatternRangeEndpoint,
) -> Result<Position<'a>> {
    match endpoint {
        TextPatternRangeEndpoint_Start => Ok(range.start()),
        TextPatternRangeEndpoint_End => Ok(range.end()),
        _ => Err(invalid_arg()),
    }
}

fn set_endpoint_position<'a>(
    range: &mut Range<'a>,
    endpoint: TextPatternRangeEndpoint,
    pos: Position<'a>,
) -> Result<()> {
    match endpoint {
        TextPatternRangeEndpoint_Start => {
            range.set_start(pos);
        }
        TextPatternRangeEndpoint_End => {
            range.set_end(pos);
        }
        _ => {
            return Err(invalid_arg());
        }
    }
    Ok(())
}

fn back_to_unit_start(start: Position, unit: TextUnit) -> Result<Position> {
    match unit {
        TextUnit_Character => {
            // If we get here, this position is at the start of a non-degenerate
            // range, so it's always at the start of a character.
            debug_assert!(!start.is_document_end());
            Ok(start)
        }
        TextUnit_Format => {
            if start.is_format_start() {
                Ok(start)
            } else {
                Ok(start.backward_to_format_start())
            }
        }
        TextUnit_Word => {
            if start.is_word_start() {
                Ok(start)
            } else {
                Ok(start.backward_to_word_start())
            }
        }
        TextUnit_Line => {
            if start.is_line_start() {
                Ok(start)
            } else {
                Ok(start.backward_to_line_start())
            }
        }
        TextUnit_Paragraph => {
            if start.is_paragraph_start() {
                Ok(start)
            } else {
                Ok(start.backward_to_paragraph_start())
            }
        }
        TextUnit_Page => {
            if start.is_page_start() {
                Ok(start)
            } else {
                Ok(start.backward_to_page_start())
            }
        }
        TextUnit_Document => {
            if start.is_document_start() {
                Ok(start)
            } else {
                Ok(start.document_start())
            }
        }
        _ => Err(invalid_arg()),
    }
}

fn move_forward_to_start(pos: Position, unit: TextUnit) -> Result<Position> {
    match unit {
        TextUnit_Character => Ok(pos.forward_to_character_start()),
        TextUnit_Format => Ok(pos.forward_to_format_start()),
        TextUnit_Word => Ok(pos.forward_to_word_start()),
        TextUnit_Line => Ok(pos.forward_to_line_start()),
        TextUnit_Paragraph => Ok(pos.forward_to_paragraph_start()),
        TextUnit_Page => Ok(pos.forward_to_page_start()),
        TextUnit_Document => Ok(pos.document_end()),
        _ => Err(invalid_arg()),
    }
}

fn move_forward_to_end(pos: Position, unit: TextUnit) -> Result<Position> {
    match unit {
        TextUnit_Character => Ok(pos.forward_to_character_end()),
        TextUnit_Format => Ok(pos.forward_to_format_end()),
        TextUnit_Word => Ok(pos.forward_to_word_end()),
        TextUnit_Line => Ok(pos.forward_to_line_end()),
        TextUnit_Paragraph => Ok(pos.forward_to_paragraph_end()),
        TextUnit_Page => Ok(pos.forward_to_page_end()),
        TextUnit_Document => Ok(pos.document_end()),
        _ => Err(invalid_arg()),
    }
}

fn move_backward(pos: Position, unit: TextUnit) -> Result<Position> {
    match unit {
        TextUnit_Character => Ok(pos.backward_to_character_start()),
        TextUnit_Format => Ok(pos.backward_to_format_start()),
        TextUnit_Word => Ok(pos.backward_to_word_start()),
        TextUnit_Line => Ok(pos.backward_to_line_start()),
        TextUnit_Paragraph => Ok(pos.backward_to_paragraph_start()),
        TextUnit_Page => Ok(pos.backward_to_page_start()),
        TextUnit_Document => Ok(pos.document_start()),
        _ => Err(invalid_arg()),
    }
}

fn move_position(
    mut pos: Position,
    unit: TextUnit,
    to_end: bool,
    count: i32,
) -> Result<(Position, i32)> {
    let forward = count > 0;
    let count = count.abs();
    let mut moved = 0i32;
    for _ in 0..count {
        let at_end = if forward {
            pos.is_document_end()
        } else {
            pos.is_document_start()
        };
        if at_end {
            break;
        }
        pos = if forward {
            if to_end {
                move_forward_to_end(pos, unit)
            } else {
                move_forward_to_start(pos, unit)
            }
        } else {
            move_backward(pos, unit)
        }?;
        moved += 1;
    }
    if !forward {
        moved = -moved;
    }
    Ok((pos, moved))
}

#[implement(ITextRangeProvider)]
pub(crate) struct PlatformRange {
    context: Weak<Context>,
    state: RwLock<WeakRange>,
    from_document_range: bool,
    source: Option<SourceRange>,
}

impl PlatformRange {
    pub(crate) fn new(context: &Weak<Context>, range: Range) -> Self {
        Self {
            context: context.clone(),
            state: RwLock::new(range.downgrade()),
            from_document_range: false,
            source: None,
        }
    }

    pub(crate) fn new_document_range(context: &Weak<Context>, range: Range) -> Self {
        Self {
            from_document_range: true,
            ..Self::new(context, range)
        }
    }

    pub(crate) fn with_document_source(
        mut self,
        source: Option<Arc<dyn crate::LogicalDocument>>,
    ) -> Self {
        // Index the immutable source independently of the live UIA tree lock.
        self.source = source.map(SourceRange::new);
        self
    }

    pub(crate) fn with_logical_selection(mut self, projection: &LogicalProjection, span: Span<i32>) -> Self {
        self.source = Some(SourceRange {
            document: projection.document.clone(),
            span: RwLock::new(span),
        });
        self
    }

    fn current_source(&self, context: &Context) -> Result<Arc<LogicalProjection>> {
        let source = self.source.as_ref().ok_or_else(invalid_arg)?;
        context
            .logical
            .read()
            .unwrap()
            .iter()
            .find(|projection| Arc::ptr_eq(&source.document, &projection.document))
            .cloned()
            .ok_or_else(element_not_available)
    }

    fn source_coordinates(
        &self,
        tree: &TreeState,
        context: &Context,
        projection: &LogicalProjection,
    ) -> Result<(FullNodeId, Span<i32>)> {
        let state = self.state.read().unwrap();
        let node = upgrade_range_node(&state, tree)?;
        if !projection.belongs_to(&node) {
            return Err(invalid_arg());
        }
        if let Some(source) = &self.source {
            self.current_source(context)?;
            return Ok((node.id(), source.span.read().unwrap().clone()));
        }
        let raw = upgrade_range(&state, tree)?;
        let span = projection
            .range_offsets(&raw)
            .ok_or_else(element_not_available)?;
        Ok((node.id(), span))
    }

    fn source_endpoints(&self, other: &PlatformRange) -> Result<(Span<i32>, Span<i32>)> {
        self.require_same_context(other)?;
        self.with_tree_state_and_context(|tree, context| {
            let projection = if self.source.is_some() {
                self.current_source(context)?
            } else {
                other.current_source(context)?
            };
            let (left_doc, left) = self.source_coordinates(tree, context, &projection)?;
            let (right_doc, right) = other.source_coordinates(tree, context, &projection)?;
            if left_doc != right_doc {
                return Err(invalid_arg());
            }
            Ok((left, right))
        })
    }

    fn upgrade_context(&self) -> Result<Arc<Context>> {
        upgrade(&self.context)
    }

    fn with_tree_state_and_context<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&TreeState, &Arc<Context>) -> Result<T>,
    {
        let context = self.upgrade_context()?;
        let tree = context.read_tree();
        f(tree.state(), &context)
    }

    fn with_tree_state<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&TreeState) -> Result<T>,
    {
        self.with_tree_state_and_context(|state, _| f(state))
    }

    fn upgrade_for_read<'a>(&self, tree_state: &'a TreeState) -> Result<Range<'a>> {
        let state = self.state.read().unwrap();
        upgrade_range(&state, tree_state)
    }

    fn read_with_context<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(Range, &Arc<Context>) -> Result<T>,
    {
        self.with_tree_state_and_context(|tree_state, context| {
            if let Some(source) = &self.source {
                let projection = self.current_source(context)?;
                let state = self.state.read().unwrap();
                let node = upgrade_range_node(&state, tree_state)?;
                let span = source.span.read().unwrap().clone();
                let range = projection
                    .measured(&node, span, false)
                    .ok_or_else(element_not_available)?;
                f(range, context)
            } else {
                let range = self.upgrade_for_read(tree_state)?;
                f(range, context)
            }
        })
    }

    fn read<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(Range) -> Result<T>,
    {
        self.read_with_context(|range, _| f(range))
    }

    fn write<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Range) -> Result<T>,
    {
        self.with_tree_state(|tree_state| {
            let mut state = self.state.write().unwrap();
            let mut range = upgrade_range(&state, tree_state)?;
            let result = f(&mut range);
            *state = range.downgrade();
            result
        })
    }

    fn do_action<F>(&self, f: F) -> Result<()>
    where
        for<'a> F: FnOnce(Range<'a>, &Tree) -> ActionRequest,
    {
        let context = self.upgrade_context()?;
        let tree = context.read_tree();
        let range = self.upgrade_for_read(tree.state())?;
        let request = f(range, &tree);
        drop(tree);
        context.do_action(request);
        Ok(())
    }

    fn require_same_context(&self, other: &PlatformRange) -> Result<()> {
        if self.context.ptr_eq(&other.context) {
            Ok(())
        } else {
            Err(invalid_arg())
        }
    }
}

impl Clone for PlatformRange {
    fn clone(&self) -> Self {
        PlatformRange {
            context: self.context.clone(),
            state: RwLock::new(self.state.read().unwrap().clone()),
            from_document_range: self.from_document_range,
            source: self.source.clone(),
        }
    }
}

// Some text range methods take another text range interface pointer as a
// parameter. We need to cast these interface pointers to their underlying
// implementations. We assume that AccessKit is the only UIA provider
// within this process. This seems a safe assumption for most AccessKit users.

#[allow(non_snake_case)]
impl ITextRangeProvider_Impl for PlatformRange_Impl {
    fn Clone(&self) -> Result<ITextRangeProvider> {
        Ok(self.this.clone().into())
    }

    fn Compare(&self, other: Ref<ITextRangeProvider>) -> Result<BOOL> {
        let other = unsafe { required_param(&other)?.as_impl() };
        if self.source.is_some() || other.source.is_some() {
            let (left, right) = self.source_endpoints(other)?;
            return Ok((left == right).into());
        }
        Ok((self.context.ptr_eq(&other.context)
            && *self.state.read().unwrap() == *other.state.read().unwrap())
        .into())
    }

    fn CompareEndpoints(
        &self,
        endpoint: TextPatternRangeEndpoint,
        other: Ref<ITextRangeProvider>,
        other_endpoint: TextPatternRangeEndpoint,
    ) -> Result<i32> {
        let other = unsafe { required_param(&other)?.as_impl() };
        if self.source.is_some() || other.source.is_some() {
            let (left, right) = self.source_endpoints(other)?;
            return Ok(source_endpoint(&left, endpoint)?
                .cmp(&source_endpoint(&right, other_endpoint)?) as i32);
        }
        if std::ptr::eq(other as *const _, &self.this as *const _) {
            // Comparing endpoints within the same range can be done
            // safely without upgrading the range. This allows ATs
            // to determine whether an old range is degenerate even if
            // that range is no longer valid.
            let state = self.state.read().unwrap();
            let other_state = other.state.read().unwrap();
            let pos = weak_comparable_position_from_endpoint(&state, endpoint)?;
            let other_pos = weak_comparable_position_from_endpoint(&other_state, other_endpoint)?;
            let result = pos.cmp(other_pos);
            return Ok(result as i32);
        }
        self.require_same_context(other)?;
        self.with_tree_state(|tree_state| {
            let range = self.upgrade_for_read(tree_state)?;
            let other_range = other.upgrade_for_read(tree_state)?;
            if range.node().id() != other_range.node().id() {
                return Err(invalid_arg());
            }
            let pos = position_from_endpoint(&range, endpoint)?;
            let other_pos = position_from_endpoint(&other_range, other_endpoint)?;
            let result = pos.partial_cmp(&other_pos).unwrap();
            Ok(result as i32)
        })
    }

    fn ExpandToEnclosingUnit(&self, unit: TextUnit) -> Result<()> {
        if let Some(source) = &self.source {
            self.current_source(self.upgrade_context()?.as_ref())?;
            let mut span = source.span.write().unwrap();
            *span = source.unit(span.start, unit).ok_or_else(invalid_arg)?;
            return Ok(());
        }
        if unit == TextUnit_Document {
            // Handle document as a special case so we can get to a document
            // range even if the current endpoints are now invalid.
            // Based on observed behavior, Narrator needs this ability.
            return self.with_tree_state(|tree_state| {
                let mut state = self.state.write().unwrap();
                let node = upgrade_range_node(&state, tree_state)?;
                *state = node.document_range().downgrade();
                Ok(())
            });
        }
        self.write(|range| {
            let start = range.start();
            if unit == TextUnit_Character && start.is_document_end() {
                // We know from experimentation that some Windows ATs
                // expect ExpandToEnclosingUnit(TextUnit_Character)
                // to do nothing if the range is degenerate at the end
                // of the document.
                return Ok(());
            }
            let start = back_to_unit_start(start, unit)?;
            range.set_start(start);
            if !start.is_document_end() {
                let end = move_forward_to_end(start, unit)?;
                range.set_end(end);
            }
            Ok(())
        })
    }

    fn FindAttribute(
        &self,
        _id: UIA_TEXTATTRIBUTE_ID,
        _value: &VARIANT,
        _backward: BOOL,
    ) -> Result<ITextRangeProvider> {
        // TODO: implement when we support variable formatting (part of rich text)
        // Justification: JUCE doesn't implement this.
        Err(Error::empty())
    }

    fn FindText(
        &self,
        _text: &BSTR,
        _backward: BOOL,
        _ignore_case: BOOL,
    ) -> Result<ITextRangeProvider> {
        // TODO: implement when there's a real-world use case that requires it
        // Justification: Quorum doesn't implement this and is being used
        // by blind students.
        Err(Error::empty())
    }

    fn GetAttributeValue(&self, id: UIA_TEXTATTRIBUTE_ID) -> Result<VARIANT> {
        self.read(|range| match id {
            UIA_IsReadOnlyAttributeId => {
                // TBD: do we ever want to support mixed read-only/editable text?
                let value = range.node().is_read_only();
                Ok(value.into())
            }
            UIA_CaretPositionAttributeId => {
                let mut value = CaretPosition_Unknown;
                if range.is_degenerate() {
                    let pos = range.start();
                    if pos.is_line_start() {
                        value = CaretPosition_BeginningOfLine;
                    } else if pos.is_line_end() {
                        value = CaretPosition_EndOfLine;
                    }
                }
                Ok(value.0.into())
            }
            UIA_StyleIdAttributeId => Ok(Variant::from(text_style::style(&range)).into()),
            UIA_CultureAttributeId => Ok(Variant::from(range.language().map(LocaleName)).into()),
            UIA_FontNameAttributeId => {
                let mut buffer = StringBuffer::acquire();
                Ok(
                    Variant::from(range.font_family().map(|s| StrWrapper::new(s, &mut buffer)))
                        .into(),
                )
            }
            UIA_FontSizeAttributeId => {
                Ok(Variant::from(range.font_size().map(|value| value as f64)).into())
            }
            UIA_FontWeightAttributeId => {
                Ok(Variant::from(range.font_weight().map(|value| value as i32)).into())
            }
            UIA_IsItalicAttributeId => Ok(Variant::from(range.is_italic()).into()),
            UIA_BackgroundColorAttributeId => Ok(Variant::from(range.background_color()).into()),
            UIA_ForegroundColorAttributeId => Ok(Variant::from(range.foreground_color()).into()),
            UIA_OverlineStyleAttributeId => {
                Ok(Variant::from(range.overline().map(|d| d.style)).into())
            }
            UIA_OverlineColorAttributeId => {
                Ok(Variant::from(range.overline().map(|d| d.color)).into())
            }
            UIA_StrikethroughStyleAttributeId => {
                Ok(Variant::from(range.strikethrough().map(|d| d.style)).into())
            }
            UIA_StrikethroughColorAttributeId => {
                Ok(Variant::from(range.strikethrough().map(|d| d.color)).into())
            }
            UIA_UnderlineStyleAttributeId => {
                Ok(Variant::from(range.underline().map(|d| d.style)).into())
            }
            UIA_UnderlineColorAttributeId => {
                Ok(Variant::from(range.underline().map(|d| d.color)).into())
            }
            UIA_HorizontalTextAlignmentAttributeId => Ok(Variant::from(range.text_align()).into()),
            UIA_IsSubscriptAttributeId => Ok(Variant::from(
                range
                    .vertical_offset()
                    .map(|o| o == VerticalOffset::Subscript),
            )
            .into()),
            UIA_IsSuperscriptAttributeId => Ok(Variant::from(
                range
                    .vertical_offset()
                    .map(|o| o == VerticalOffset::Superscript),
            )
            .into()),
            // TODO: implement more attributes
            _ => {
                let value = unsafe { UiaGetReservedNotSupportedValue() }.unwrap();
                Ok(value.into())
            }
        })
    }

    fn GetBoundingRectangles(&self) -> Result<*mut SAFEARRAY> {
        let result = self.read_with_context(|range, context| {
            let mut rects = range
                .bounding_boxes()
                .into_iter()
                .filter_map(|rect| clip_to_view(range.node(), rect))
                .peekable();
            if rects.peek().is_none() {
                return Ok(std::ptr::null_mut());
            }
            let client_top_left = context.client_top_left();
            let mut result = Vec::<f64>::new();
            for rect in rects {
                result.push(rect.x0 + client_top_left.x);
                result.push(rect.y0 + client_top_left.y);
                result.push(rect.width());
                result.push(rect.height());
            }
            Ok(safe_array_from_f64_slice(&result))
        });
        if self.source.is_some()
            && result
                .as_ref()
                .err()
                .is_some_and(|err| err.code().0 as u32 == UIA_E_ELEMENTNOTAVAILABLE)
        {
            self.current_source(self.upgrade_context()?.as_ref())?;
            return Ok(std::ptr::null_mut());
        }
        result
    }

    fn GetEnclosingElement(&self) -> Result<IRawElementProviderSimple> {
        self.with_tree_state_and_context(|tree, context| {
            let state = self.state.read().unwrap();
            let id = upgrade_range_node(&state, tree)?.id();
            // Keep the original document fallback if viewport updates retired
            // the text run anchoring this range but kept the document alive.
            let range = if let Some(source) = &self.source {
                let projection = self.current_source(context)?;
                let node = upgrade_range_node(&state, tree)?;
                let span = source.span.read().unwrap().clone();
                projection
                    .measured(&node, span, true)
                    .map(|range| {
                        enclosing_owner(&range, self.from_document_range, |run, document| {
                            embedded_checkbox::owner(run, document)
                                .or_else(|| text_style::quote_text_owner(run))
                        })
                    })
                    .flatten()
            } else {
                state.upgrade(tree).and_then(|range| {
                    enclosing_owner(&range, self.from_document_range, |run, document| {
                        embedded_checkbox::owner(run, document)
                            .or_else(|| text_style::quote_text_owner(run))
                    })
                })
            };
            let id = range.unwrap_or(id);
            Ok(context.get_or_create_platform_node(id).into_interface())
        })
    }

    fn GetText(&self, max_length: i32) -> Result<BSTR> {
        if let Some(source) = &self.source {
            self.current_source(self.upgrade_context()?.as_ref())?;
            if max_length < -1 {
                return Err(invalid_arg());
            }
            let mut span = source.span.read().unwrap().clone();
            if max_length >= 0 {
                span.end = span.end.min(span.start.saturating_add(max_length));
            }
            let mut text = source
                .document
                .text(span)
                .ok_or_else(element_not_available)?;
            if max_length >= 0 {
                let mut utf16 = 0;
                if let Some((boundary, _)) = text.char_indices().find(|(_, ch)| {
                    utf16 += ch.len_utf16();
                    utf16 > max_length as usize
                }) {
                    text.truncate(boundary);
                }
            }
            return Ok(BSTR::from(text));
        }
        // The Microsoft docs imply that the provider isn't _required_
        // to truncate text at the max length, so we just ignore it.
        self.read(|range| {
            let mut buffer = StringBuffer::acquire();
            let mut result = WideString::new(&mut buffer);
            range.write_text(&mut result).unwrap();
            Ok(result.into())
        })
    }

    fn Move(&self, unit: TextUnit, count: i32) -> Result<i32> {
        if let Some(source) = &self.source {
            self.current_source(self.upgrade_context()?.as_ref())?;
            let mut span = source.span.write().unwrap();
            let caret = span.is_empty();
            let start = if caret {
                span.start
            } else {
                source.unit(span.start, unit).ok_or_else(invalid_arg)?.start
            };
            let (at, moved) = source.moved(start, unit, count).ok_or_else(invalid_arg)?;
            if moved != 0 {
                *span = if caret {
                    at..at
                } else {
                    source.unit(at, unit).ok_or_else(invalid_arg)?
                };
            }
            return Ok(moved);
        }
        self.write(|range| {
            let degenerate = range.is_degenerate();
            let start = range.start();
            let start = if degenerate {
                start
            } else {
                back_to_unit_start(start, unit)?
            };
            let (start, moved) = move_position(start, unit, false, count)?;
            if moved != 0 {
                range.set_start(start);
                let end = if degenerate || start.is_document_end() {
                    start
                } else {
                    move_forward_to_end(start, unit)?
                };
                range.set_end(end);
            }
            Ok(moved)
        })
    }

    fn MoveEndpointByUnit(
        &self,
        endpoint: TextPatternRangeEndpoint,
        unit: TextUnit,
        count: i32,
    ) -> Result<i32> {
        if let Some(source) = &self.source {
            self.current_source(self.upgrade_context()?.as_ref())?;
            let mut span = source.span.write().unwrap();
            let start = source_endpoint(&span, endpoint)?;
            let (at, moved) = source.moved(start, unit, count).ok_or_else(invalid_arg)?;
            set_source_endpoint(&mut span, endpoint, at)?;
            return Ok(moved);
        }
        self.write(|range| {
            let pos = position_from_endpoint(range, endpoint)?;
            let (pos, moved) =
                move_position(pos, unit, endpoint == TextPatternRangeEndpoint_End, count)?;
            set_endpoint_position(range, endpoint, pos)?;
            Ok(moved)
        })
    }

    fn MoveEndpointByRange(
        &self,
        endpoint: TextPatternRangeEndpoint,
        other: Ref<ITextRangeProvider>,
        other_endpoint: TextPatternRangeEndpoint,
    ) -> Result<()> {
        let other = unsafe { required_param(&other)?.as_impl() };
        self.require_same_context(other)?;
        if self.source.is_some() || other.source.is_some() {
            let (left, right) = self.source_endpoints(other)?;
            let at = source_endpoint(&right, other_endpoint)?;
            if let Some(source) = &self.source {
                let mut span = source.span.write().unwrap();
                return set_source_endpoint(&mut span, endpoint, at);
            }
            let mut wanted = left;
            set_source_endpoint(&mut wanted, endpoint, at)?;
            return self.with_tree_state_and_context(|tree, context| {
                let projection = other.current_source(context)?;
                let mut state = self.state.write().unwrap();
                let node = upgrade_range_node(&state, tree)?;
                *state = projection
                    .measured(&node, wanted, true)
                    .ok_or_else(element_not_available)?
                    .downgrade();
                Ok(())
            });
        }
        // We have to obtain the tree state and ranges manually to avoid
        // lifetime issues, and work with the two locks in a specific order
        // to avoid deadlock.
        self.with_tree_state(|tree_state| {
            let other_range = other.upgrade_for_read(tree_state)?;
            let mut state = self.state.write().unwrap();
            let mut range = upgrade_range(&state, tree_state)?;
            if range.node().id() != other_range.node().id() {
                return Err(invalid_arg());
            }
            let pos = position_from_endpoint(&other_range, other_endpoint)?;
            set_endpoint_position(&mut range, endpoint, pos)?;
            *state = range.downgrade();
            Ok(())
        })
    }

    fn Select(&self) -> Result<()> {
        if let Some(source) = &self.source {
            let projection = self.current_source(self.upgrade_context()?.as_ref())?;
            let span = source.span.read().unwrap().clone();
            (projection.notify)(LogicalAction::Select(span));
            return Ok(());
        }
        self.do_action(|range, tree| {
            let (target_node, target_tree) = tree.state().locate_node(range.node().id()).unwrap();
            ActionRequest {
                action: Action::SetTextSelection,
                target_tree,
                target_node,
                data: Some(ActionData::SetTextSelection(range.to_text_selection())),
            }
        })
    }

    fn AddToSelection(&self) -> Result<()> {
        // AccessKit doesn't support multiple text selections.
        Err(invalid_operation())
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        // AccessKit doesn't support multiple text selections.
        Err(invalid_operation())
    }

    fn ScrollIntoView(&self, align_to_top: BOOL) -> Result<()> {
        if let Some(source) = &self.source {
            let projection = self.current_source(self.upgrade_context()?.as_ref())?;
            let span = source.span.read().unwrap().clone();
            let top = align_to_top.as_bool();
            let offset = if top {
                span.start
            } else {
                (span.end - 1).max(span.start)
            };
            (projection.notify)(LogicalAction::Reveal { offset, top });
            return Ok(());
        }
        self.do_action(|range, tree| {
            let position = if range.is_degenerate() {
                range.start()
            } else if align_to_top.into() {
                range.start().biased_to_start()
            } else {
                range.end().biased_to_end()
            };
            let (target_node, target_tree) = tree
                .state()
                .locate_node(position.inner_node().id())
                .unwrap();
            ActionRequest {
                action: Action::ScrollIntoView,
                target_tree,
                target_node,
                data: Some(ActionData::ScrollHint(if align_to_top.into() {
                    ScrollHint::TopEdge
                } else {
                    ScrollHint::BottomEdge
                })),
            }
        })
    }

    fn GetChildren(&self) -> Result<*mut SAFEARRAY> {
        let result = self.read_with_context(|range, context| {
            let children = embedded_checkbox::children(&range, self.from_document_range)
                .into_iter()
                .map(|id| {
                    context
                        .get_or_create_platform_node(id)
                        .into_interface::<IRawElementProviderSimple>()
                        .cast::<IUnknown>()
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(safe_array_from_com_slice(&children))
        });
        if self.source.is_some()
            && result
                .as_ref()
                .err()
                .is_some_and(|err| err.code().0 as u32 == UIA_E_ELEMENTNOTAVAILABLE)
        {
            self.current_source(self.upgrade_context()?.as_ref())?;
            return Ok(safe_array_from_com_slice(&[]));
        }
        result
    }
}

// Ensures that `PlatformRange` is actually safe to use in the free-threaded
// manner that we advertise via `ProviderOptions`.
#[test]
fn platform_range_impl_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<PlatformRange>();
}
