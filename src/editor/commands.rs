//! Shared Markdown commands. A successful command is one byte-preserving undo transaction.
use super::{EditCause, EditError, Editor, Format, Selection, VisualDocument, snap_grapheme};
use pulldown_cmark::{Event, Parser, Tag};
use std::ops::Range;

#[path = "source_emphasis_guard.rs"]
mod source_emphasis_guard;

const MAX_SELECTION_BYTES: usize = 256 * 1024;
const MAX_SELECTION_BREAKS: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MarkdownCommand {
    Bold,
    Italic,
    Heading(u8),
    UnorderedList,
    OrderedList,
    Quote,
    Link,
    InlineCode,
}

/// Formatting selected for subsequent visual typing. Arming a format does
/// not mutate Markdown, increment the revision, or create an undo entry.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VisualTyping {
    pub(super) block: Option<MarkdownCommand>,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) suppress_bold: bool,
}

impl VisualTyping {
    pub fn contains(self, command: MarkdownCommand) -> bool {
        match command {
            MarkdownCommand::Bold => self.bold,
            MarkdownCommand::Italic => self.italic,
            _ => self.block == Some(command),
        }
    }

    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    fn toggle(mut self, command: MarkdownCommand) -> Self {
        match command {
            MarkdownCommand::Bold => self.bold = !self.bold,
            MarkdownCommand::Italic => self.italic = !self.italic,
            _ => self.block = (self.block != Some(command)).then_some(command),
        }
        self
    }

    pub(super) fn block_prefix(self) -> String {
        match self.block {
            Some(MarkdownCommand::Heading(level)) => "#".repeat(level as usize) + " ",
            Some(MarkdownCommand::UnorderedList) => "- ".into(),
            Some(MarkdownCommand::OrderedList) => "1. ".into(),
            Some(MarkdownCommand::Quote) => "> ".into(),
            _ => String::new(),
        }
    }

    pub(super) fn emphasis(self) -> &'static str {
        match (self.bold, self.italic) {
            (true, true) => "***",
            (true, false) => "**",
            (false, true) => "*",
            (false, false) => "",
        }
    }
}

enum Prepared {
    Patch(CommandPatch),
    Typing(VisualTyping),
}

/// Select the document interpretation, not a native control.
#[derive(Clone, Copy)]
pub enum FormatSurface<'a> {
    Source,
    Visual(&'a VisualDocument),
}

pub(super) struct CommandPatch {
    pub range: Range<usize>,
    pub replacement: String,
    pub selection: Selection,
}

impl CommandPatch {
    pub(super) fn apply(self, editor: &mut Editor) -> Result<bool, EditError> {
        editor.replace(
            editor.revision(),
            self.range,
            &self.replacement,
            self.selection,
        )
    }
}

impl Editor {
    /// Availability is checked by the same planner used to execute a command.
    pub fn can_format(&self, surface: FormatSurface<'_>, command: MarkdownCommand) -> bool {
        !self.is_read_only() && prepare(self, surface, command).is_ok()
    }

    /// A successful pending caret format returns `Ok(false)`: use
    /// [Self::visual_typing] to refresh command state. The next character
    /// commits the decoration and text together.
    pub fn format(
        &mut self,
        surface: FormatSurface<'_>,
        command: MarkdownCommand,
    ) -> Result<bool, EditError> {
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        match prepare(self, surface, command)? {
            Prepared::Patch(patch) => self.with_edit_cause(EditCause::Format, |editor| patch.apply(editor)),
            Prepared::Typing(typing) => {
                self.end_typing_group();
                self.visual_typing = typing;
                Ok(false)
            }
        }
    }
}

fn prepare(
    editor: &Editor,
    surface: FormatSurface<'_>,
    command: MarkdownCommand,
) -> Result<Prepared, EditError> {
    let selection = editor.selection();
    let range = selection.range();
    if range.len() > MAX_SELECTION_BYTES
        || editor.source()[range.clone()]
            .bytes()
            .filter(|b| matches!(*b, b'\r' | b'\n'))
            .nth(MAX_SELECTION_BREAKS)
            .is_some()
    {
        return Err(EditError::Unsupported);
    }
    if [range.start, range.end].into_iter().any(|at| {
        let start = editor.editable_start();
        snap_grapheme(&editor.source()[start..], at - start, false) != Some(at - start)
    }) {
        return Err(EditError::InvalidBoundary);
    }
    let inline = match command {
        MarkdownCommand::Bold => Some(Format::Bold),
        MarkdownCommand::Italic => Some(Format::Italic),
        _ => None,
    };
    if let FormatSurface::Visual(projection) = surface {
        if range.is_empty() {
            if command == MarkdownCommand::Bold && projection.can_suppress_bold(editor) {
                let mut typing = editor.visual_typing();
                typing.suppress_bold = !typing.suppress_bold;
                return Ok(Prepared::Typing(typing));
            }
            let arm = match command {
                MarkdownCommand::Bold | MarkdownCommand::Italic => {
                    projection.can_arm_emphasis(editor)
                }
                MarkdownCommand::Heading(1..=6)
                | MarkdownCommand::UnorderedList
                | MarkdownCommand::OrderedList
                | MarkdownCommand::Quote => projection.can_arm_block(editor),
                _ => false,
            };
            if arm {
                return Ok(Prepared::Typing(editor.visual_typing().toggle(command)));
            }
        }
    }
    match (surface, inline) {
        (FormatSurface::Source, Some(kind)) => source_emphasis(editor, kind),
        (FormatSurface::Visual(projection), Some(kind)) => projection.plan_toggle(editor, kind),
        (FormatSurface::Source, None) => match command {
            MarkdownCommand::Link | MarkdownCommand::InlineCode => source_inline(editor, command),
            MarkdownCommand::Heading(_)
            | MarkdownCommand::UnorderedList
            | MarkdownCommand::OrderedList
            | MarkdownCommand::Quote => source_block(editor, command),
            _ => unreachable!(),
        },
        (FormatSurface::Visual(p), None) => match command {
            MarkdownCommand::Heading(_)
            | MarkdownCommand::UnorderedList
            | MarkdownCommand::OrderedList
            | MarkdownCommand::Quote => p.plan_block(editor, command),
            _ => Err(EditError::Unsupported),
        },
    }
    .map(Prepared::Patch)
}

fn directed(original: Selection, range: Range<usize>) -> Selection {
    if original.anchor > original.focus {
        Selection {
            anchor: range.end,
            focus: range.start,
        }
    } else {
        Selection {
            anchor: range.start,
            focus: range.end,
        }
    }
}

fn emphasis_inner(fragment: &str, kind: Format) -> Option<Range<usize>> {
    let marker = kind.delimiter();
    let core = fragment.strip_prefix(marker)?.strip_suffix(marker)?;
    if core.is_empty() || core.trim() != core {
        return None;
    }
    let matches = Parser::new(fragment)
        .into_offset_iter()
        .any(|(event, span)| {
            span == (0..fragment.len())
                && matches!(
                    (kind, event),
                    (Format::Bold, Event::Start(Tag::Strong))
                        | (Format::Italic, Event::Start(Tag::Emphasis))
                )
        });
    matches.then_some(marker.len()..fragment.len() - marker.len())
}

fn owned_emphasis(
    source: &str,
    part: &Range<usize>,
    kind: Format,
) -> Option<(Range<usize>, Range<usize>)> {
    let d = kind.delimiter().len();
    for left in [part.start.checked_sub(d), Some(part.start)]
        .into_iter()
        .flatten()
    {
        for right in [part.end.checked_add(d), Some(part.end)]
            .into_iter()
            .flatten()
        {
            let Some(fragment) = source.get(left..right) else {
                continue;
            };
            if fragment.contains(['\r', '\n']) {
                continue;
            }
            if let Some(inside) = emphasis_inner(fragment, kind) {
                let inside = left + inside.start..left + inside.end;
                if part.start <= inside.start && part.end >= inside.end {
                    return Some((left..right, inside));
                }
            }
        }
    }
    None
}

fn source_emphasis(editor: &Editor, kind: Format) -> Result<CommandPatch, EditError> {
    let text = editor.source();
    let selection = editor.selection();
    let range = selection.range();
    let raw = &text[range.clone()];
    // Format selected text line by line, not blank lines, indentation, or CR/LF bytes.
    let mut portions = Vec::new();
    let mut start = range.start;
    for end in raw
        .match_indices(['\r', '\n'])
        .map(|(i, _)| range.start + i)
        .chain(Some(range.end))
    {
        let line = &text[start..end];
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            let inner = start + (line.len() - line.trim_start().len());
            let part = inner..inner + trimmed.len();
            let owned = owned_emphasis(text, &part, kind);
            portions.push((part, owned));
        }
        start = end + 1;
    }
    if portions.is_empty() {
        return Err(EditError::Unsupported);
    }
    source_emphasis_guard::check(text, editor.editable_start(), &portions, kind)?;
    let remove = portions.iter().all(|(_, owned)| owned.is_some());
    let mut replacement = String::new();
    let mut affected_start = None;
    let mut cursor = 0;
    let mut selected_start = None;
    let mut selected_end = 0;
    for (part, owned) in portions {
        let (affected, insert, inside) = match (owned, remove) {
            (Some((outer, inner)), true) => {
                let value = &text[inner];
                (outer, value.to_owned(), 0..value.len())
            }
            (Some((outer, inner)), false) => {
                let offset = inner.start - outer.start..inner.end - outer.start;
                let value = text[outer.clone()].to_owned();
                (outer, value, offset)
            }
            (None, _) => {
                let d = kind.delimiter();
                let value = format!("{d}{}{d}", &text[part.clone()]);
                let inside = emphasis_inner(&value, kind).ok_or(EditError::Unsupported)?;
                (part, value, inside)
            }
        };
        if affected_start.is_none() {
            affected_start = Some(affected.start);
            cursor = affected.start;
        }
        let gap = text
            .get(cursor..affected.start)
            .ok_or(EditError::Unsupported)?;
        replacement.push_str(gap);
        let base = affected_start.unwrap() + replacement.len();
        selected_start.get_or_insert(base + inside.start);
        selected_end = base + inside.end;
        replacement.push_str(&insert);
        cursor = affected.end;
    }
    Ok(CommandPatch {
        range: affected_start.unwrap()..cursor,
        replacement,
        selection: directed(selection, selected_start.unwrap()..selected_end),
    })
}

fn source_inline(editor: &Editor, command: MarkdownCommand) -> Result<CommandPatch, EditError> {
    let selection = editor.selection();
    let range = selection.range();
    let value = &editor.source()[range.clone()];
    if value.trim().is_empty() || value.contains(['\r', '\n', '\0']) {
        return Err(EditError::Unsupported);
    }
    let (replacement, next) = match command {
        MarkdownCommand::Link => {
            if value.contains(['[', ']', '\\']) {
                return Err(EditError::Unsupported);
            }
            let target = "https://";
            let start = range.start + value.len() + 3;
            let replacement = format!("[{value}]({target})");
            (
                replacement,
                Selection {
                    anchor: start,
                    focus: start + target.len(),
                },
            )
        }
        MarkdownCommand::InlineCode => {
            let mut longest = 0;
            let mut run = 0;
            for byte in value.bytes() {
                run = if byte == b'\x60' { run + 1 } else { 0 };
                longest = longest.max(run);
            }
            let marker = "\x60".repeat(longest + 1);
            let padded = value.starts_with('\x60')
                || value.ends_with('\x60')
                || (value.starts_with(' ') && value.ends_with(' '));
            let pad = if padded { " " } else { "" };
            let inner = range.start + marker.len() + pad.len();
            (
                format!("{marker}{pad}{value}{pad}{marker}"),
                directed(selection, inner..inner + value.len()),
            )
        }
        _ => unreachable!(),
    };
    Ok(CommandPatch {
        range,
        replacement,
        selection: next,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Prefix {
    Plain,
    Heading(u8),
    Bullet,
    Ordered,
    Quote,
}

impl Prefix {
    fn same_family(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Heading(_), Self::Heading(_))
                | (Self::Bullet | Self::Ordered, Self::Bullet | Self::Ordered)
        ) || self == other
    }
}

pub(super) fn leading_prefix(line: &str) -> (Prefix, usize) {
    let bytes = line.as_bytes();
    if let Some(b'>') = bytes.first().copied() {
        return (
            Prefix::Quote,
            1 + usize::from(bytes.get(1).is_some_and(|b| matches!(*b, b' ' | b'\t'))),
        );
    }
    let space = |len: usize| bytes.get(len).is_none_or(|b| matches!(*b, b' ' | b'\t'));
    let heading = bytes.iter().take_while(|&&b| b == b'#').count();
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let (kind, len) = if (1..=6).contains(&heading) && space(heading) {
        (Prefix::Heading(heading as u8), heading)
    } else if bytes
        .first()
        .is_some_and(|b| matches!(*b, b'-' | b'*' | b'+'))
        && space(1)
    {
        (Prefix::Bullet, 1)
    } else if (1..=9).contains(&digits)
        && bytes.get(digits).is_some_and(|b| matches!(*b, b'.' | b')'))
        && space(digits + 1)
    {
        (Prefix::Ordered, digits + 1)
    } else {
        return (Prefix::Plain, 0);
    };
    let spaces = usize::from(bytes.get(len).is_some_and(|b| matches!(*b, b' ' | b'\t')));
    (kind, len + spaces)
}

pub(super) fn source_block(
    editor: &Editor,
    command: MarkdownCommand,
) -> Result<CommandPatch, EditError> {
    let desired = match command {
        MarkdownCommand::Heading(level) if (1..=6).contains(&level) => Prefix::Heading(level),
        MarkdownCommand::UnorderedList => Prefix::Bullet,
        MarkdownCommand::OrderedList => Prefix::Ordered,
        MarkdownCommand::Quote => Prefix::Quote,
        _ => return Err(EditError::Unsupported),
    };
    let source = editor.source();
    let selection = editor.selection();
    let range = selection.range();
    let base = editor.editable_start();
    let begin = source[base..range.start]
        .rfind(['\r', '\n'])
        .map_or(base, |i| base + i + 1);
    let tail = range.end - usize::from(!range.is_empty());
    let end = source.as_bytes()[tail..]
        .iter()
        .position(|b| matches!(*b, b'\r' | b'\n'))
        .map_or(source.len(), |i| tail + i);
    let chosen = source.get(begin..end).ok_or(EditError::InvalidBoundary)?;
    if chosen.len() > MAX_SELECTION_BYTES {
        return Err(EditError::Unsupported);
    }
    let mut markers = Vec::new();
    let mut row = begin;
    for row_end in chosen
        .match_indices(['\r', '\n'])
        .map(|(i, _)| begin + i)
        .chain(Some(end))
    {
        // The first byte after a CR can be the LF of the same line ending.
        if row_end < row {
            continue;
        }
        let line = &source[row..row_end];
        let indent = line.as_bytes().iter().take_while(|&&b| b == b' ').count();
        let content = &line[indent..];
        if !line.trim().is_empty() || range.is_empty() {
            // Do not repurpose raw fenced lines, indented code, or ambiguous setext/thematic lines.
            if indent >= 4
                || content.starts_with('\t')
                || content.starts_with("\x60\x60\x60")
                || content.starts_with("~~~")
                || content.contains('\0')
                || Parser::new(content)
                    .into_offset_iter()
                    .any(|(event, _)| matches!(event, Event::Rule))
                || (!content.trim().is_empty() && content.trim().bytes().all(|b| b == b'='))
            {
                return Err(EditError::Unsupported);
            }
            let (old, length) = leading_prefix(content);
            if !(old == Prefix::Plain || desired.same_family(old) || desired == Prefix::Quote) {
                return Err(EditError::Unsupported);
            }
            let left = row + indent;
            // Adding a quote preserves other existing markup inside the new quotation.
            let replaced = if desired == Prefix::Quote && old != Prefix::Quote {
                0
            } else {
                length
            };
            markers.push((left..left + replaced, old));
            if markers.len() > MAX_SELECTION_BREAKS {
                return Err(EditError::Unsupported);
            }
        }
        row = row_end
            + if source.as_bytes().get(row_end..row_end + 2) == Some(b"\r\n") {
                2
            } else {
                1
            };
    }
    let remove = !markers.is_empty() && markers.iter().all(|(_, current)| *current == desired);
    let first = markers.first().ok_or(EditError::Unsupported)?.0.start;
    let last = markers.last().unwrap().0.end;
    let mut replacement = String::new();
    let mut mapping = Vec::with_capacity(markers.len());
    let mut cursor = first;
    for (i, (prefix, _)) in markers.into_iter().enumerate() {
        replacement.push_str(&source[cursor..prefix.start]);
        if !remove {
            match desired {
                Prefix::Heading(level) => {
                    replacement.extend(std::iter::repeat_n('#', level as usize));
                    replacement.push(' ');
                }
                Prefix::Bullet => replacement.push_str("- "),
                Prefix::Ordered => replacement.push_str(&format!("{}. ", i + 1)),
                Prefix::Quote => replacement.push_str("> "),
                Prefix::Plain => unreachable!(),
            }
        }
        mapping.push((prefix.clone(), first + replacement.len()));
        cursor = prefix.end;
    }
    let map = |at| {
        let prior = mapping.partition_point(|(p, _)| p.start <= at);
        if prior == 0 {
            return at;
        }
        let (p, new_end) = &mapping[prior - 1];
        new_end + at.saturating_sub(p.end)
    };
    Ok(CommandPatch {
        range: first..last,
        replacement,
        selection: Selection {
            anchor: map(selection.anchor),
            focus: map(selection.focus),
        },
    })
}
