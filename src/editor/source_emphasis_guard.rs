//! Guard source emphasis against wrapping through an existing same mark.
use super::{EditError, Event, Format, Parser, Range, Tag};
use pulldown_cmark::Options;

type Portion = (Range<usize>, Option<(Range<usize>, Range<usize>)>);
const CONTEXT_BYTES: usize = 16 * 1024;

pub(super) fn check(
    source: &str,
    editable_start: usize,
    portions: &[Portion],
    kind: Format,
) -> Result<(), EditError> {
    let Some(((first, first_owned), (last, last_owned))) = portions.first().zip(portions.last())
    else {
        return Ok(());
    };
    let first = first_owned
        .as_ref()
        .map_or(first.start, |(outer, _)| outer.start);
    let last = last_owned.as_ref().map_or(last.end, |(outer, _)| outer.end);
    let scope =
        bounded_context(source, editable_start, first..last).ok_or(EditError::Unsupported)?;
    let text = &source[scope.clone()];
    let contains_markup = text.bytes().any(|b| matches!(b, b'*' | b'_'));
    let mut marks = Vec::new();
    if contains_markup {
        for (event, span) in Parser::new_ext(
            text,
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES,
        )
        .into_offset_iter()
        {
            if matches!(
                (kind, event),
                (Format::Bold, Event::Start(Tag::Strong))
                    | (Format::Italic, Event::Start(Tag::Emphasis))
            ) {
                marks.push(scope.start + span.start..scope.start + span.end);
            }
        }
    }
    marks.sort_unstable_by_key(|m| (m.start, m.end));
    for (part, owned) in portions {
        let owned = owned.as_ref().map(|(outer, _)| outer);
        let span = owned.unwrap_or(part);
        // An inserted opener cannot share a run with adjacent markers, or
        // consume a preceding escape. An exact removal must not dismantle a
        // larger run of delimiters belonging to surrounding formatting.
        let before = span
            .start
            .checked_sub(1)
            .and_then(|p| source.as_bytes().get(p));
        let after = source.as_bytes().get(span.end);
        let escaped = source.as_bytes()[editable_start..span.start]
            .iter()
            .rev()
            .take_while(|&&b| b == b'\\')
            .count()
            % 2
            == 1;
        if escaped
            || before.is_some_and(|b| matches!(b, b'*' | b'_'))
            || after.is_some_and(|b| matches!(b, b'*' | b'_'))
        {
            return Err(EditError::Unsupported);
        }
        if let Some(outer) = owned {
            if !marks.contains(outer) && marks.iter().any(|m| intersects(m, outer)) {
                return Err(EditError::Unsupported);
            }
        }
        if marks.iter().any(|m| {
            Some(m) != owned
                && (intersects(m, span)
                    || (owned.is_none() && (m.end == span.start || m.start == span.end)))
        }) {
            return Err(EditError::Unsupported);
        }
    }
    Ok(())
}

fn intersects(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn bounded_context(source: &str, floor: usize, range: Range<usize>) -> Option<Range<usize>> {
    let bytes = source.as_bytes();
    let start = floor.max(range.start.saturating_sub(CONTEXT_BYTES));
    let end = source.len().min(range.end.saturating_add(CONTEXT_BYTES));
    // Recognize blank rows without mistaking the two halves of CRLF for
    // separate breaks. If no trusted paragraph boundary is nearby, refuse
    // rather than assuming a remote opener cannot cover the selection.
    let x = blank_boundaries(bytes, start, range.start).last();
    let y = blank_boundaries(bytes, range.end, end).next();
    let left = x
        .map(|b| b.end)
        .or_else(|| (start == floor).then_some(floor))?;
    let right = y
        .map(|b| b.start)
        .or_else(|| (end == source.len()).then_some(end))?;
    Some(left..right)
}

fn blank_boundaries(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut i = start;
    let mut previous = None;
    std::iter::from_fn(move || {
        while i < end {
            let key = bytes[i];
            if !matches!(key, b'\r' | b'\n') {
                i += 1;
                continue;
            }
            let eol_start = i;
            i += 1;
            if key == b'\r' && bytes.get(i) == Some(&b'\n') {
                i += 1;
            }
            if i > end {
                return None;
            }
            let old = previous.replace((eol_start, i));
            if let Some((start, end)) = old {
                if bytes[end..eol_start]
                    .iter()
                    .all(|b| matches!(b, b' ' | b'\t'))
                {
                    return Some(start..i);
                }
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use crate::editor::{EditError, Editor, FormatSurface, MarkdownCommand, Selection};

    #[test]
    fn same_marks_in_source_cannot_be_nested_or_split_by_a_format_command() {
        for (text, left, right, command) in [
            (
                "before **bold** after",
                "before",
                " after",
                MarkdownCommand::Bold,
            ),
            (
                "before __bold__ after",
                "bold",
                " after",
                MarkdownCommand::Bold,
            ),
            (
                "before *italic* after",
                "before",
                " after",
                MarkdownCommand::Italic,
            ),
            (
                "before _italic_ after",
                "italic",
                " after",
                MarkdownCommand::Italic,
            ),
            (
                "**line\r\nsecond** end",
                "second",
                " end",
                MarkdownCommand::Bold,
            ),
            ("**bold**adjacent", "adjacent", "", MarkdownCommand::Bold),
            ("*ital*adjacent", "adjacent", "", MarkdownCommand::Bold),
            (r"\plain", "plain", "", MarkdownCommand::Bold),
        ] {
            let mut e = Editor::new(text.into());
            let start = text.find(left).unwrap();
            let end = if right.is_empty() {
                text.len()
            } else {
                text.find(right).unwrap()
            };
            let selection = Selection {
                anchor: end,
                focus: start,
            };
            e.set_selection(selection).unwrap();
            assert!(!e.can_format(FormatSurface::Source, command), "{text}");
            assert_eq!(
                e.format(FormatSurface::Source, command),
                Err(EditError::Unsupported)
            );
            assert_eq!(e.source(), text);
            assert_eq!(e.selection(), selection);
            assert_eq!(e.revision(), 0);
            assert!(!e.can_undo());
        }
    }

    #[test]
    fn exact_owned_mark_toggle_preserves_neighboring_source_and_selection() {
        let text = "\u{feff}prefix **\u{732b}** and _other_\r\n";
        let value = "\u{732b}";
        let mut e = Editor::new(text.into());
        let at = text.find(value).unwrap();
        let selection = Selection {
            anchor: at + value.len(),
            focus: at,
        };
        e.set_selection(selection).unwrap();
        assert!(
            e.format(FormatSurface::Source, MarkdownCommand::Bold)
                .unwrap()
        );
        assert_eq!(e.source(), "\u{feff}prefix \u{732b} and _other_\r\n");
        assert!(e.selection().anchor > e.selection().focus);
        assert!(e.undo());
        assert_eq!(e.source(), text);
        assert_eq!(e.selection(), selection);
    }

    #[test]
    fn exact_looking_escaped_fragment_does_not_lose_source_markers() {
        let text = r"\**bold** and end";
        let mut e = Editor::new(text.into());
        let at = text.find("bold").unwrap();
        let selection = Selection {
            anchor: at,
            focus: at + 4,
        };
        e.set_selection(selection).unwrap();
        assert_eq!(
            e.format(FormatSurface::Source, MarkdownCommand::Bold),
            Err(EditError::Unsupported)
        );
        assert_eq!(e.source(), text);
        assert_eq!(e.selection(), selection);
    }
}
