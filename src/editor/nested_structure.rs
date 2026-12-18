//! Bounded, parser-backed container edits for Markdown lists and quotes.
use super::{
    structure::{FlatItem, VisualInput},
    *,
};
use crate::editor::{
    EditCause,
    commands::{Prefix, leading_prefix},
};

const MAX_BYTES: usize = 32 * 1024;
const MAX_ROWS: usize = 128;

struct Row {
    raw: Range<usize>,
    text: Range<usize>,
}

enum ContainerKind {
    List {
        item: FlatItem,
        continuation: usize,
        origin: Range<usize>,
    },
    Quote {
        depth: usize,
    },
}

pub(super) struct Container {
    kind: ContainerKind,
    rows: Vec<Row>,
}

impl Container {
    pub(super) fn extent(&self) -> Range<usize> {
        self.rows.first().unwrap().raw.start..self.rows.last().unwrap().raw.end
    }

    fn leaf(&self, source: &str) -> bool {
        match &self.kind {
            ContainerKind::List { origin, .. } => source
                .get(self.extent().end..origin.end)
                .is_some_and(|tail| tail.trim().is_empty()),
            ContainerKind::Quote { .. } => true,
        }
    }
}

fn row_start(source: &str, base: usize, at: usize) -> Option<usize> {
    Some(
        source
            .get(base..at)?
            .rfind(['\r', '\n'])
            .map_or(base, |i| base + i + 1),
    )
}

fn row_end(source: &str, at: usize) -> Option<usize> {
    Some(
        source
            .get(at..)?
            .find(['\r', '\n'])
            .map_or(source.len(), |i| at + i),
    )
}

fn quote_prefix(raw: &str, depth: usize) -> Option<usize> {
    let mut pos = 0;
    for _ in 0..depth {
        let rest = raw.get(pos..)?;
        let spaces = rest.bytes().take_while(|&b| b == b' ').count();
        if spaces > 3 || rest.as_bytes().get(spaces) != Some(&b'>') {
            return None;
        }
        pos += spaces + 1;
        pos += usize::from(raw.as_bytes().get(pos) == Some(&b' '));
    }
    (!raw.get(pos..)?.starts_with(['>', '\t'])).then_some(pos)
}

fn list_origin(base: usize, body: &SharedBlock) -> Option<Range<usize>> {
    let raw = body.marker.as_ref()?.source_item.as_ref()?;
    Some(base.checked_add(raw.start)?..base.checked_add(raw.end)?)
}

fn list_head(
    source: &str,
    base: usize,
    body: &SharedBlock,
) -> Option<(FlatItem, usize, Range<usize>)> {
    if !matches!(body.kind, Kind::Paragraph) || body.quotes != 0 || body.depth == 0 {
        return None;
    }
    let origin = list_origin(base, body)?;
    let start = row_start(source, base, origin.start)?;
    let end = row_end(source, start)?;
    let row = source.get(start..end)?;
    let indent = row.bytes().take_while(|&b| b == b' ').count();
    if indent > 32
        || !row.get(..indent)?.bytes().all(|b| b == b' ')
        || row.get(indent..)?.starts_with('\t')
        || origin.start > end
    {
        return None;
    }
    let (prefix, mut width) = leading_prefix(row.get(indent..)?);
    if !matches!(prefix, Prefix::Bullet | Prefix::Ordered) {
        return None;
    }
    width += indent;
    while row.as_bytes().get(width) == Some(&b' ') {
        width += 1;
    }
    if row.as_bytes().get(width) == Some(&b'\t') || width > indent + 14 {
        return None;
    }
    let item = FlatItem::new(source, start..end, body.marker.as_ref()?)?;
    Some((item, width.max(indent + 2), origin))
}

pub(super) fn project(
    source: &str,
    origin: &Range<usize>,
    body: &SharedBlock,
) -> Option<(Container, Map)> {
    if origin.len() > MAX_BYTES || !matches!(body.kind, Kind::Paragraph) {
        return None;
    }
    let base = super::super::bom(source);
    let start = row_start(source, base, origin.start)?;
    let end_contact = origin.start
        + source
            .get(origin.clone())?
            .trim_end_matches(['\r', '\n'])
            .len();
    let end = row_end(source, end_contact)?;
    let line_end = row_end(source, start)?;
    if end < start || end - start > MAX_BYTES {
        return None;
    }
    let kind = if body.marker.is_some() && body.quotes == 0 {
        let (item, continuation, list) = list_head(source, base, body)?;
        if start != row_start(source, base, list.start)? || end > list.end {
            return None;
        }
        if body.depth == 1 && end == line_end {
            // The legacy flat path remains authoritative, including normal
            // top-level checkbox continuation and handling a parent head.
            return None;
        }
        ContainerKind::List {
            item,
            continuation,
            origin: list,
        }
    } else if body.marker.is_none() && body.depth == 0 && (1..=4).contains(&body.quotes) {
        ContainerKind::Quote { depth: body.quotes }
    } else {
        return None;
    };
    let mut rows = Vec::new();
    let mut at = start;
    loop {
        if rows.len() == MAX_ROWS {
            return None;
        }
        let stop = row_end(source, at)?;
        let raw = source.get(at..stop)?;
        let text_at = match &kind {
            ContainerKind::List { item, .. } if rows.is_empty() => item.body.start,
            ContainerKind::List { continuation, .. } => {
                if !raw.get(..*continuation)?.bytes().all(|b| b == b' ')
                    || raw.get(*continuation..)?.starts_with([' ', '\t'])
                {
                    return None;
                }
                at + continuation
            }
            ContainerKind::Quote { depth } => at + quote_prefix(raw, *depth)?,
        };
        rows.push(Row {
            raw: at..stop,
            text: text_at..stop,
        });
        if stop == end {
            break;
        }
        if stop >= end {
            return None;
        }
        at = stop
            + if source.as_bytes().get(stop..stop + 2) == Some(b"\r\n") {
                2
            } else {
                1
            };
    }

    let mut stripped = String::with_capacity(end - start);
    let mut runs = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let end = rows.get(i + 1).map_or(row.text.end, |next| next.raw.start);
        let raw = row.text.start..end;
        let at = stripped.len();
        stripped.push_str(source.get(raw.clone())?);
        runs.push((at..stripped.len(), raw.start));
    }
    let display = Arc::clone(body.display_text());
    let mut map = if stripped.trim().is_empty()
        && display.is_empty()
        && matches!(kind, ContainerKind::List { .. })
    {
        Map {
            text: display,
            pieces: vec![Piece {
                displayed: 0..0,
                raw: stripped.len()..stripped.len(),
                exact: true,
                protected: false,
            }],
            marks: Vec::new(),
            terminal: stripped.len()..stripped.len(),
        }
    } else {
        Map::new(&stripped, 0..stripped.len(), display)?
    };
    let locate = |span: &Range<usize>| -> Option<Range<usize>> {
        // A visible piece must not span a removed raw container prefix.
        // Nonexact soft/hard break events belong wholly to their EOL run.
        let (at, raw) = runs.iter().find(|(run, _)| {
            run.start <= span.start
                && span.end <= run.end
                && (span.start < run.end || span.end == stripped.len())
        })?;
        Some(raw + span.start - at.start..raw + span.end - at.start)
    };
    for piece in &mut map.pieces {
        piece.raw = locate(&piece.raw)?;
    }
    for mark in &mut map.marks {
        mark.raw = locate(&mark.raw)?;
        mark.inner = locate(&mark.inner)?;
    }
    map.terminal = locate(&map.terminal)?;
    Some((Container { kind, rows }, map))
}

#[derive(Clone, Eq, PartialEq)]
struct Shape {
    text: String,
    depth: usize,
    quotes: usize,
    marker: Option<(bool, Option<bool>)>,
}

fn shape(body: &SharedBlock) -> Option<Shape> {
    matches!(body.kind, Kind::Paragraph).then(|| Shape {
        text: body.display_text().to_string(),
        depth: body.depth,
        quotes: body.quotes,
        marker: body
            .marker
            .as_ref()
            .map(|marker| (marker.ordinal.is_some(), marker.checked)),
    })
}

fn shapes(source: &str, options: ParseOptions) -> Option<Vec<Shape>> {
    ReaderDocument::parse_with_options(source, options)
        .nodes
        .iter()
        .map(|node| match node {
            ReaderBlock::Basic(body) => shape(body),
            _ => None,
        })
        .collect()
}

impl VisualDocument {
    pub(super) fn structured_text_left<'a>(
        &self,
        editor: &'a Editor,
        at: usize,
    ) -> Option<&'a str> {
        let container = self.nested.get(&self.position_at(at)?.block)?;
        let row = container
            .rows
            .iter()
            .find(|row| row.text.start <= at && at <= row.text.end)?;
        editor.source().get(row.text.start..at)
    }

    pub(super) fn check_nested_delete(
        &self,
        editor: &Editor,
        range: &Range<usize>,
    ) -> Result<(), EditError> {
        let Some(container) = self
            .position_at(range.start)
            .and_then(|p| self.nested.get(&p.block))
        else {
            return Ok(());
        };
        let row = container
            .rows
            .iter()
            .find(|row| row.text.start <= range.start && range.end <= row.text.end)
            .ok_or(EditError::Unsupported)?;
        let source = editor.source();
        let remaining = format!(
            "{}{}",
            &source[row.text.start..range.start],
            &source[range.end..row.text.end]
        );
        let start = remaining.trim_start_matches([' ', '\t']);
        // Removing text must not turn the editable body into raw HTML, a new
        // list/quote/heading, or a fenced code block.
        if leading_prefix(start).0 != Prefix::Plain || start.starts_with(['<', '~', '\x60']) {
            return Err(EditError::Unsupported);
        }
        Ok(())
    }

    pub(super) fn apply_nested_input(
        &self,
        editor: &mut Editor,
        action: VisualInput,
        block: usize,
        range: &Range<usize>,
    ) -> Option<Result<bool, EditError>> {
        if Self::entire_source_selected(editor, range) {
            return None;
        }
        if action == VisualInput::Indent && range.is_empty() {
            return self.indent_list(editor, block, true);
        }
        let container = self.nested.get(&block)?;
        let map = self.blocks.get(block)?.map.as_ref()?;
        if !range.is_empty() {
            return match action {
                VisualInput::Backspace => None,
                _ => Some(Err(EditError::Unsupported)),
            };
        }
        let at = range.start;
        match action {
            VisualInput::Enter => Some(self.continue_container(editor, block, container, map, at)),
            VisualInput::SoftBreak => Some(self.container_break(editor, container, map, at)),
            VisualInput::Backspace if map.display_boundary_at(at) == Some(0) => {
                self.outdent_container(editor, block, container, map)
            }
            VisualInput::Outdent => self.outdent_container(editor, block, container, map),
            VisualInput::Backspace | VisualInput::Indent => None,
        }
    }

    fn list_scope(&self, editor: &Editor, index: usize, entering: bool) -> Option<Range<usize>> {
        let source = editor.source();
        let base = editor.editable_start();
        let ReaderBlock::Basic(body) = self.doc.nodes.get(index)? else {
            return None;
        };
        let origin = list_origin(base, body)?;
        if body.depth == 1 {
            if entering {
                let ReaderBlock::Basic(prior) = self.doc.nodes.get(index.checked_sub(1)?)? else {
                    return None;
                };
                let p = list_origin(base, prior)?;
                return Some(row_start(source, base, p.start)?..origin.end);
            }
            return Some(row_start(source, base, origin.start)?..origin.end);
        }
        self.doc.nodes[..index].iter().rev().find_map(|node| {
            let ReaderBlock::Basic(parent) = node else {
                return None;
            };
            let p = list_origin(base, parent)?;
            (parent.depth == 1 && p.start <= origin.start && origin.end <= p.end)
                .then(|| row_start(source, base, p.start).map(|start| start..p.end))
                .flatten()
        })
    }

    fn list_trial(
        &self,
        editor: &Editor,
        scope: Range<usize>,
        target: usize,
        edit: &Range<usize>,
        insert: &str,
        transform: impl FnOnce(&mut Vec<Shape>, usize),
    ) -> bool {
        let source = editor.source();
        if !scope.contains(&target)
            || edit.start < scope.start
            || edit.end > scope.end
            || scope.len().saturating_add(insert.len()) > MAX_BYTES
        {
            return false;
        }
        let raw = &source[scope.clone()];
        let (before, _) = ReaderDocument::parse_with_origins(raw, self.doc.options);
        let Some(i) = before.nodes.iter().position(|node| {
            matches!(node,
            ReaderBlock::Basic(body) if body.marker.as_ref().and_then(|m| m.source_item.as_ref())
                .is_some_and(|origin| scope.start + origin.start == target))
        }) else {
            return false;
        };
        let Some(mut expected) = before
            .nodes
            .iter()
            .map(|node| match node {
                ReaderBlock::Basic(body) => shape(body),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        transform(&mut expected, i);
        let mut trial = raw.to_owned();
        trial.replace_range(edit.start - scope.start..edit.end - scope.start, insert);
        shapes(&trial, self.doc.options) == Some(expected)
    }

    fn continue_container(
        &self,
        editor: &mut Editor,
        index: usize,
        container: &Container,
        map: &Map,
        at: usize,
    ) -> Result<bool, EditError> {
        let ContainerKind::List { item, origin, .. } = &container.kind else {
            return self.container_break(editor, container, map, at);
        };
        if !container.leaf(editor.source()) || !map.contains_literal_span(&(at..at)) {
            return Err(EditError::Unsupported);
        }
        if map.text.is_empty() {
            return self
                .indent_list(editor, index, false)
                .unwrap_or(Err(EditError::Unsupported));
        }
        // Continuing only at the last visual boundary avoids reparenting an
        // existing section or cutting through inline syntax in a container.
        if map.display_boundary_at(at) != Some(map.text.len()) {
            return Err(EditError::Unsupported);
        }
        let at = container.extent().end;
        let range = at..at;
        let eol = preferred_eol(editor.source(), at);
        let replacement = format!("{eol}{}", item.next_marker());
        let scope = self
            .list_scope(editor, index, false)
            .ok_or(EditError::Unsupported)?;
        if !self.list_trial(
            editor,
            scope,
            origin.start,
            &range,
            &replacement,
            |roles, i| {
                let mut next = roles[i].clone();
                next.text.clear();
                if let Some((_, Some(checked))) = &mut next.marker {
                    *checked = false;
                }
                roles.insert(i + 1, next);
            },
        ) {
            return Err(EditError::Unsupported);
        }
        self.commit_structure(editor, range, &replacement, at + replacement.len())
    }

    fn container_break(
        &self,
        editor: &mut Editor,
        container: &Container,
        map: &Map,
        at: usize,
    ) -> Result<bool, EditError> {
        if !container.leaf(editor.source())
            || !map.contains_literal_span(&(at..at))
            || map.marks.iter().any(|m| m.raw.start < at && at < m.raw.end)
            || map.hard_break_at(at)
        {
            return Err(EditError::Unsupported);
        }
        let visual = map.display_boundary_at(at).ok_or(EditError::Unsupported)?;
        if visual >= map.text.len() {
            // A terminal empty quote/continuation is not exposed by the
            // reader; leave it untouched rather than accepting an invisible caret.
            return Err(EditError::Unsupported);
        }
        let row = container
            .rows
            .iter()
            .find(|r| r.text.start <= at && at <= r.text.end)
            .ok_or(EditError::Unsupported)?;
        let source = editor.source();
        let prefix = match &container.kind {
            ContainerKind::List { continuation, .. } => " ".repeat(*continuation),
            ContainerKind::Quote { .. } => source[row.raw.start..row.text.start].to_owned(),
        };
        let replacement = format!("  {}{prefix}", preferred_eol(source, at));
        let scope = container.extent();
        let mut probe = source[scope.clone()].to_owned();
        probe.insert_str(at - scope.start, &replacement);
        let mut expected = map.text.to_string();
        expected.insert(visual, '\n');
        // A deeply indented list only parses inside its real parent. Until we
        // can reparse that neighborhood use Enter at the end instead.
        let Some(after) = shapes(&probe, self.doc.options) else {
            return Err(EditError::Unsupported);
        };
        if !matches!(after.as_slice(), [one] if one.text == expected) {
            return Err(EditError::Unsupported);
        }
        self.commit_structure(editor, at..at, &replacement, at + replacement.len())
    }

    fn outdent_container(
        &self,
        editor: &mut Editor,
        block: usize,
        container: &Container,
        map: &Map,
    ) -> Option<Result<bool, EditError>> {
        match &container.kind {
            ContainerKind::List { .. } => self.indent_list(editor, block, false),
            ContainerKind::Quote { depth } => Some((|| {
                if map.pieces.iter().any(|p| p.protected) {
                    return Err(EditError::Unsupported);
                }
                let source = editor.source();
                let range = container.extent();
                let focused = editor.selection().focus;
                let mut next = focused;
                let mut trial = String::with_capacity(range.len());
                for (i, row) in container.rows.iter().enumerate() {
                    let cut = quote_prefix(&source[row.raw.clone()], 1)
                        .or_else(|| {
                            let line = &source[row.raw.clone()];
                            let at = line.find('>')?;
                            Some(at + 1 + usize::from(line.as_bytes().get(at + 1) == Some(&b' ')))
                        })
                        .ok_or(EditError::Unsupported)?;
                    if row.raw.start < focused {
                        next -= cut.min(focused - row.raw.start);
                    }
                    let end = container
                        .rows
                        .get(i + 1)
                        .map_or(row.raw.end, |next| next.raw.start);
                    trial.push_str(&source[row.raw.start + cut..end]);
                }
                // Do not merge a promoted quote with an adjacent Markdown
                // paragraph/quote. Only isolated quote paragraphs are promoted.
                let before = &source[editor.editable_start()..range.start];
                let after = &source[range.end..];
                if !before.trim().is_empty() && !structure::has_blank_boundary(before)
                    || !after.trim().is_empty() && !blank_after(after)
                {
                    return Err(EditError::Unsupported);
                }
                if !matches!(shapes(&trial, self.doc.options).as_deref(), Some([one])
                    if one.depth == 0 && one.quotes == depth - 1 && one.marker.is_none() && one.text == map.text.as_ref())
                {
                    return Err(EditError::Unsupported);
                }
                self.commit_structure(editor, range, &trial, next)
            })()),
        }
    }

    fn indent_list(
        &self,
        editor: &mut Editor,
        index: usize,
        push_in: bool,
    ) -> Option<Result<bool, EditError>> {
        let ReaderBlock::Basic(body) = self.doc.nodes.get(index)? else {
            return None;
        };
        if body.marker.is_none() || body.quotes != 0 || (!push_in && body.depth <= 1) {
            return None;
        }
        Some((|| {
            let source = editor.source();
            let base = editor.editable_start();
            let (_, _, origin) = list_head(source, base, body).ok_or(EditError::Unsupported)?;
            let node = &self.blocks[index];
            let map = node.map.as_ref().ok_or(EditError::Unsupported)?;
            let range = node.origin.clone();
            if origin.end < range.end
                || !source[range.end..origin.end].trim().is_empty()
                || map.pieces.iter().any(|piece| piece.protected)
                || range.len() > MAX_BYTES
            {
                return Err(EditError::Unsupported);
            }
            let depth = if push_in { body.depth } else { body.depth - 1 };
            let (relative, other) = self.doc.nodes[..index]
                .iter()
                .enumerate()
                .rev()
                .find_map(|(i, n)| match n {
                    ReaderBlock::Basic(other) if other.depth == depth && other.marker.is_some() => {
                        Some((i, other))
                    }
                    _ => None,
                })
                .ok_or(EditError::Unsupported)?;
            let (_, other_inner, other_origin) =
                list_head(source, base, other).ok_or(EditError::Unsupported)?;
            let current_indent = source[range.clone()]
                .bytes()
                .take_while(|&b| b == b' ')
                .count();
            let other_start =
                row_start(source, base, other_origin.start).ok_or(EditError::Unsupported)?;
            let other_indent = source[other_start..]
                .bytes()
                .take_while(|&b| b == b' ')
                .count();
            let delta = if push_in {
                if relative + 1 != index
                    || other_origin.end > range.start
                    || !source[other_origin.end..range.start].trim().is_empty()
                    || other_inner <= current_indent
                {
                    return Err(EditError::Unsupported);
                }
                other_inner - current_indent
            } else {
                if current_indent <= other_indent
                    || origin.end > other_origin.end
                    || !source[origin.end..other_origin.end].trim().is_empty()
                {
                    return Err(EditError::Unsupported);
                }
                current_indent - other_indent
            };
            if delta > 16 {
                return Err(EditError::Unsupported);
            }
            let mut result = String::with_capacity(range.len());
            let mut cursor = range.start;
            let focus = editor.selection().focus;
            let mut next = focus;
            while cursor < range.end {
                let end = row_end(source, cursor).ok_or(EditError::Unsupported)?;
                if end > range.end {
                    return Err(EditError::Unsupported);
                }
                if push_in {
                    if cursor <= focus {
                        next += delta;
                    }
                    result.extend(std::iter::repeat_n(' ', delta));
                    result.push_str(&source[cursor..end]);
                } else {
                    let cut = cursor + delta;
                    if cut > end || !source[cursor..cut].bytes().all(|b| b == b' ') {
                        return Err(EditError::Unsupported);
                    }
                    if cursor < focus {
                        next -= delta.min(focus - cursor);
                    }
                    result.push_str(&source[cut..end]);
                }
                let eol = if source.as_bytes().get(end..end + 2) == Some(b"\r\n") {
                    2
                } else {
                    1
                };
                cursor = (end + eol).min(range.end);
                result.push_str(&source[end..cursor]);
            }
            let scope = self
                .list_scope(editor, index, push_in)
                .ok_or(EditError::Unsupported)?;
            if !self.list_trial(editor, scope, origin.start, &range, &result, |roles, i| {
                roles[i].depth = if push_in {
                    body.depth + 1
                } else {
                    body.depth - 1
                };
            }) {
                return Err(EditError::Unsupported);
            }
            self.commit_structure(editor, range, &result, next)
        })())
    }

    fn commit_structure(
        &self,
        editor: &mut Editor,
        range: Range<usize>,
        replacement: &str,
        caret: usize,
    ) -> Result<bool, EditError> {
        editor.with_edit_cause(EditCause::Structure, |editor| {
            editor.replace(self.revision, range, replacement, Selection::caret(caret))
        })
    }
}

fn blank_after(after: &str) -> bool {
    let rest = after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix(['\r', '\n']));
    rest.is_some_and(|rest| {
        rest.trim_start_matches([' ', '\t'])
            .starts_with(['\r', '\n'])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(editor: &mut Editor, at: usize, action: VisualInput) -> Result<bool, EditError> {
        editor.set_selection(Selection::caret(at)).unwrap();
        VisualDocument::new(editor, ParseOptions::default()).apply_visual_input(editor, action)
    }

    #[test]
    fn nested_task_continues_at_its_original_depth_without_reparenting_neighbors() {
        let original = "\u{feff}- parent\r\n  - [x] child\r\n- neighbor\r\n";
        let mut e = Editor::new(original.into());
        let at = original.find("child").unwrap() + 5;
        assert_eq!(input(&mut e, at, VisualInput::Enter), Ok(true));
        assert_eq!(e.source(), original.replace("child", "child\r\n  - [ ] "));
        let document = VisualDocument::new(&e, ParseOptions::default());
        assert!(document.accepts_text(&e));
        assert!(document.insert(&mut e, "next").unwrap());
        assert!(e.source().contains("  - [ ] next"));
        assert!(e.undo() && e.undo());
        assert_eq!(e.source(), original);
    }

    #[test]
    fn nested_task_continues_before_a_blank_and_quote() {
        let original = concat!(
            "# Windows acceptance\r\n\r\nMint ordinary text.\r\n\r\n",
            "| Name | Value |\r\n| :--- | ---: |\r\n| Alpha | Beta |\r\n\r\n",
            "- [ ] Launch ready\r\n  - [ ] Nested task\r\n\r\n",
            "> A quoted line.\r\n> A second line.\r\n",
        );
        let mut e = Editor::new(original.into());
        let at = original.find("Nested task").unwrap() + "Nested task".len();
        assert_eq!(input(&mut e, at, VisualInput::Enter), Ok(true));
        assert_eq!(e.source(), original.replace("Nested task", "Nested task\r\n  - [ ] "));
        assert!(VisualDocument::new(&e, ParseOptions::default()).accepts_text(&e));
        assert!(e.undo());
        assert_eq!(e.source(), original);
    }

    #[test]
    fn indent_then_outdent_moves_the_same_leaf_and_preserves_bom_crlf() {
        let original = "\u{feff}- parent\r\n- child\r\n- neighbor\r\n";
        let nested = "\u{feff}- parent\r\n  - child\r\n- neighbor\r\n";
        let mut e = Editor::new(original.into());
        let at = original.find("child").unwrap();
        assert_eq!(input(&mut e, at, VisualInput::Indent), Ok(true));
        assert_eq!(e.source(), nested);
        let at = nested.find("child").unwrap();
        assert_eq!(input(&mut e, at, VisualInput::Outdent), Ok(true));
        assert_eq!(e.source(), original);
        assert!(e.undo());
        assert_eq!(e.source(), nested);
        assert!(e.undo());
        assert_eq!(e.source(), original);
    }

    #[test]
    fn explicit_list_continuation_and_quote_prefixes_map_to_the_real_bytes() {
        for text in [
            "- alpha\r\n  beta\r\n- sibling\r\n",
            "> alpha\r\n> beta\r\n",
        ] {
            let mut editor = Editor::new(text.into());
            let at = text.find("beta").unwrap() + 2;
            editor.set_selection(Selection::caret(at)).unwrap();
            let visual = VisualDocument::new(&editor, ParseOptions::default());
            assert!(visual.accepts_text(&editor), "{text:?}");
            assert!(visual.insert(&mut editor, "X").unwrap());
            assert_eq!(editor.source(), text.replace("beta", "beXta"));
            assert!(editor.undo());
            assert_eq!(editor.source(), text);
        }
    }

    #[test]
    fn non_last_nested_sibling_cannot_reparent_neighbor_and_quote_can_promote() {
        let original = "- parent\n  - first\n  - second\n- neighbor\n";
        let mut e = Editor::new(original.into());
        assert_eq!(
            input(
                &mut e,
                original.find("first").unwrap(),
                VisualInput::Outdent
            ),
            Err(EditError::Unsupported)
        );
        assert_eq!(e.source(), original);
        let quoted = ">> alpha\r\n>> beta";
        let mut quote = Editor::new(quoted.into());
        let at = quoted.find("alpha").unwrap();
        assert_eq!(input(&mut quote, at, VisualInput::Outdent), Ok(true));
        assert_eq!(quote.source(), "> alpha\r\n> beta");
    }
}
