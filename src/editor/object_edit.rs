//! On-demand property edits for parser-identified inline Markdown objects.
use super::*;
use crate::editor::DocumentToken;
use pulldown_cmark::LinkType;

const MAX_OBJECT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisualObjectKind {
    Link,
    Image,
}

/// Properties of one exact inline Markdown object in a fixed editor revision.
/// Reference links and HTML can still expose a Source target, not this edit API.
#[derive(Clone, Debug)]
pub struct VisualObject {
    token: DocumentToken,
    range: Range<usize>,
    kind: VisualObjectKind,
    fields: Fields,
    values: Values,
}

impl VisualObject {
    pub fn kind(&self) -> VisualObjectKind {
        self.kind
    }
    pub fn source_range(&self) -> Range<usize> {
        self.range.clone()
    }
    pub fn label(&self) -> &str {
        &self.values.label
    }
    pub fn can_edit_label(&self) -> bool {
        self.values.plain
    }
    pub fn destination(&self) -> &str {
        &self.values.destination
    }
    pub fn title(&self) -> Option<&str> {
        self.fields
            .title
            .as_ref()
            .and(Some(self.values.title.as_str()))
    }
}

/// Set label text (image alt), the explicit destination, or an optional title.
/// These are values, not Markdown. Editing a destination never navigates or loads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisualObjectEdit<'a> {
    Label(&'a str),
    Destination(&'a str),
    Title(Option<&'a str>),
    /// Apply a property's dialog result as one undoable edit. Missing fields
    /// are unchanged; `Some(None)` explicitly removes the title.
    Properties {
        label: Option<&'a str>,
        destination: Option<&'a str>,
        title: Option<Option<&'a str>>,
    },
}

#[derive(Clone, Debug)]
struct Fields {
    label: Range<usize>,
    destination: Range<usize>,
    angle: bool,
    title: Option<Range<usize>>, // includes the unchanged delimiter pair
}

#[derive(Clone, Debug)]
struct Values {
    label: String,
    plain: bool,
    destination: String,
    title: String,
}

impl VisualDocument {
    /// Resolve an object from a hit in the original whole-document layout.
    /// Rendering and hit-testing coordinates are still owned by the host.
    pub fn object_at(
        &self,
        editor: &Editor,
        hit: TextPosition,
    ) -> Result<Option<VisualObject>, EditError> {
        self.check(editor)?;
        let Some((range, kind)) = self.object_range_at(editor, hit) else {
            return Ok(None);
        };
        let Some((fields, values)) = editor
            .source()
            .get(range.clone())
            .and_then(|atom| describe(atom, kind))
        else {
            return Ok(None);
        };
        Ok(Some(VisualObject {
            token: editor.document_token(),
            range,
            kind,
            fields,
            values,
        }))
    }

    fn object_range_at(
        &self,
        editor: &Editor,
        hit: TextPosition,
    ) -> Option<(Range<usize>, VisualObjectKind)> {
        if hit.region() != 0 {
            return None;
        }
        let block = self.blocks.get(hit.block())?;
        match self.doc.nodes.get(hit.block())? {
            ReaderBlock::Image(_) => Some((block.origin.clone(), VisualObjectKind::Image)),
            ReaderBlock::Basic(body) => {
                let at = grapheme_at_utf16(body.display_text(), hit.utf16_offset(), false)?;
                let link = body.inline_sources.iter().find(|item| {
                    item.kind == crate::core::InlineSourceKind::InlineLink
                        && (item.displayed.contains(&at)
                            || (at == item.displayed.end && at == body.display_text().len()))
                })?;
                let start = editor.editable_start();
                let range = start + link.raw.start..start + link.raw.end;
                (range.start >= block.origin.start && range.end <= block.origin.end)
                    .then_some((range, VisualObjectKind::Link))
            }
            _ => None,
        }
    }
}

impl Editor {
    /// Change only the requested fields, producing at most one undo step. The object
    /// snapshot stops being usable after any source edit or document replacement.
    pub fn edit_visual_object(
        &mut self,
        object: &VisualObject,
        action: VisualObjectEdit<'_>,
    ) -> Result<bool, EditError> {
        if !object.token.is_current(self) {
            return Err(EditError::Stale);
        }
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        let atom = self
            .source()
            .get(object.range.clone())
            .ok_or(EditError::Stale)?;
        let f = &object.fields;
        let v = &object.values;
        let (label, destination, title) = match action {
            VisualObjectEdit::Label(value) => (Some(value), None, None),
            VisualObjectEdit::Destination(value) => (None, Some(value), None),
            VisualObjectEdit::Title(value) => (None, None, Some(value)),
            VisualObjectEdit::Properties {
                label,
                destination,
                title,
            } => (label, destination, title),
        };
        let label = label.unwrap_or(&v.label);
        let destination = destination.unwrap_or(&v.destination);
        let title = title.unwrap_or_else(|| object.title());
        let mut patches = Vec::with_capacity(3);
        if label != v.label {
            if !v.plain || label.is_empty() && object.kind == VisualObjectKind::Link {
                return Err(EditError::Unsupported);
            }
            patches.push((
                f.label.clone(),
                escape(label, |c| c.is_ascii_punctuation())?,
            ));
        }
        if destination != v.destination {
            if !f.angle && destination.chars().any(char::is_whitespace) {
                return Err(EditError::Unsupported);
            }
            patches.push((
                f.destination.clone(),
                escape(destination, |c| {
                    matches!(c, '\\' | '(' | ')' | '<' | '>' | '&')
                })?,
            ));
        }
        if title != object.title() {
            let patch = match (&f.title, title) {
                (Some(span), Some(title)) => {
                    let end = atom.as_bytes()[span.end - 1] as char;
                    (
                        span.start + 1..span.end - 1,
                        escape(title, |c| {
                            c == end || c == '\\' || c == '&' || end == ')' && c == '('
                        })?,
                    )
                }
                (Some(span), None) => (span.clone(), String::new()),
                (None, Some(title)) => {
                    let end = atom.len() - 1;
                    (
                        end..end,
                        format!(" \"{}\"", escape(title, |c| matches!(c, '"' | '\\' | '&'))?),
                    )
                }
                (None, None) => unreachable!(),
            };
            patches.push(patch);
        }
        let Some((first, _)) = patches.first() else {
            return Ok(false);
        };
        let last = &patches.last().unwrap().0;
        let new_len = patches.iter().fold(atom.len(), |len, (range, text)| {
            len - range.len() + text.len()
        });
        if new_len > MAX_OBJECT_BYTES {
            return Err(EditError::Unsupported);
        }
        let mut candidate = atom.to_owned();
        for (range, text) in patches.iter().rev() {
            candidate.replace_range(range.clone(), text);
        }
        let (fields, values) = describe(&candidate, object.kind).ok_or(EditError::Unsupported)?;
        let parsed_title = fields.title.as_ref().map(|_| values.title.as_str());
        if values.label != label || values.destination != destination || parsed_title != title {
            return Err(EditError::Unsupported);
        }
        let start = object.range.start;
        let field = start + first.start..start + last.end;
        let replacement = &candidate[first.start..new_len - (atom.len() - last.end)];
        // Preserve the host's selection when it is not inside a changed field.
        let move_point = |at: usize| {
            let mut moved = at;
            for (range, text) in &patches {
                if at <= start + range.start {
                    break;
                }
                if at < start + range.end {
                    return moved - (at - start - range.start) + text.len();
                }
                moved = moved - range.len() + text.len();
            }
            moved
        };
        let selection = Selection {
            anchor: move_point(self.selection().anchor),
            focus: move_point(self.selection().focus),
        };
        let revision = self.revision();
        self.with_edit_cause(crate::editor::EditCause::Structure, |editor| {
            editor.replace(revision, field, replacement, selection)
        })
    }
}

fn escape(value: &str, needs_escape: impl Fn(char) -> bool) -> Result<String, EditError> {
    if value.len() > MAX_OBJECT_BYTES || value.contains(['\0', '\r', '\n']) {
        return Err(EditError::Unsupported);
    }
    let mut encoded = String::with_capacity(value.len());
    for ch in value.chars() {
        if needs_escape(ch) {
            encoded.push('\\');
        }
        encoded.push(ch);
    }
    Ok(encoded)
}

fn describe(atom: &str, kind: VisualObjectKind) -> Option<(Fields, Values)> {
    if atom.len() > MAX_OBJECT_BYTES || atom.contains(['\r', '\n', '\0']) {
        return None;
    }
    let mut events = Parser::new_ext(atom, Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS)
        .into_offset_iter();
    if !matches!(events.next(), Some((Event::Start(Tag::Paragraph), _))) {
        return None;
    }
    let (start, source) = events.next()?;
    let (destination, title, end) = match (kind, start) {
        (
            VisualObjectKind::Link,
            Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                dest_url,
                title,
                ..
            }),
        ) => (dest_url, title, TagEnd::Link),
        (
            VisualObjectKind::Image,
            Event::Start(Tag::Image {
                link_type: LinkType::Inline,
                dest_url,
                title,
                ..
            }),
        ) => (dest_url, title, TagEnd::Image),
        _ => return None,
    };
    if source != (0..atom.len()) {
        return None;
    }
    let mut label = String::new();
    let mut plain = true;
    loop {
        match events.next()?.0 {
            Event::End(tag) if tag == end => break,
            Event::Text(text) => label.push_str(&text),
            Event::Code(text) => {
                plain = false;
                label.push_str(&text);
            }
            _ => plain = false,
        }
    }
    if !matches!(events.next(), Some((Event::End(TagEnd::Paragraph), _))) || events.next().is_some()
    {
        return None;
    }
    let fields = field_spans(atom.as_bytes(), kind)?;
    Some((
        fields,
        Values {
            label,
            plain,
            destination: destination.into_string(),
            title: title.into_string(),
        },
    ))
}

// Find only delimiters; the real Markdown parser above verifies object identity
// and all decoded values before and after a field edit.
fn field_spans(bytes: &[u8], kind: VisualObjectKind) -> Option<Fields> {
    let mut cursor = match kind {
        VisualObjectKind::Link if bytes.starts_with(b"[") => 1,
        VisualObjectKind::Image if bytes.starts_with(b"![") => 2,
        _ => return None,
    };
    let label_start = cursor;
    let mut depth = 0;
    loop {
        match *bytes.get(cursor)? {
            b'\\' if bytes.get(cursor + 1).is_some_and(u8::is_ascii_punctuation) => cursor += 2,
            b'[' => {
                depth += 1;
                cursor += 1;
            }
            b']' if depth == 0 => break,
            b']' => {
                depth -= 1;
                cursor += 1;
            }
            _ => cursor += 1,
        }
    }
    let label = label_start..cursor;
    if bytes.get(cursor..cursor + 2)? != b"](" {
        return None;
    }
    cursor += 2;
    skip_spaces(bytes, &mut cursor);
    let angle = bytes.get(cursor) == Some(&b'<');
    if angle {
        cursor += 1;
    }
    let dest_start = cursor;
    depth = 0;
    loop {
        match *bytes.get(cursor)? {
            b'\\' if bytes.get(cursor + 1).is_some_and(u8::is_ascii_punctuation) => cursor += 2,
            b'>' if angle => break,
            b'(' if !angle => {
                depth += 1;
                cursor += 1;
            }
            b')' if !angle && depth == 0 => break,
            b')' if !angle => {
                depth -= 1;
                cursor += 1;
            }
            b' ' | b'\t' if !angle => break,
            _ => cursor += 1,
        }
    }
    let destination = dest_start..cursor;
    if angle {
        cursor += 1;
    }
    let dest_end = cursor;
    skip_spaces(bytes, &mut cursor);
    let title = if bytes.get(cursor) == Some(&b')') {
        None
    } else {
        if cursor == dest_end {
            return None;
        }
        let title_start = cursor;
        let close = match *bytes.get(cursor)? {
            b'\'' => b'\'',
            b'"' => b'"',
            b'(' => b')',
            _ => return None,
        };
        cursor += 1;
        loop {
            match *bytes.get(cursor)? {
                b'\\' if bytes.get(cursor + 1).is_some_and(u8::is_ascii_punctuation) => cursor += 2,
                ch if ch == close => break,
                _ => cursor += 1,
            }
        }
        cursor += 1;
        let span = title_start..cursor;
        skip_spaces(bytes, &mut cursor);
        Some(span)
    };
    (cursor + 1 == bytes.len() && bytes.get(cursor) == Some(&b')')).then_some(Fields {
        label,
        destination,
        angle,
        title,
    })
}

fn skip_spaces(bytes: &[u8], cursor: &mut usize) {
    while matches!(bytes.get(*cursor), Some(b' ' | b'\t')) {
        *cursor += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(editor: &Editor, block: usize, offset: usize) -> Option<VisualObject> {
        VisualDocument::new(editor, ParseOptions::default())
            .object_at(
                editor,
                TextPosition {
                    block,
                    cell: 0,
                    offset,
                },
            )
            .unwrap()
    }

    #[test]
    fn link_destination_keeps_exact_label_title_and_neighbors() {
        let raw = "\u{feff}before [**label**](<old url>  'Title' ) after\r\n";
        let mut editor = Editor::new(raw.into());
        let link = object(&editor, 0, "before la".len()).unwrap();
        assert_eq!(link.kind(), VisualObjectKind::Link);
        assert_eq!(link.label(), "label");
        assert_eq!(link.destination(), "old url");
        assert_eq!(link.title(), Some("Title"));
        assert!(!link.can_edit_label());
        assert_eq!(
            editor.edit_visual_object(&link, VisualObjectEdit::Label("new")),
            Err(EditError::Unsupported)
        );
        assert_eq!(
            editor.edit_visual_object(
                &link,
                VisualObjectEdit::Destination("https://example.invalid/a(b c)")
            ),
            Ok(true)
        );
        assert_eq!(
            editor.source(),
            "\u{feff}before [**label**](<https://example.invalid/a\\(b c\\)>  'Title' ) after\r\n"
        );
        assert_eq!(
            editor.edit_visual_object(&link, VisualObjectEdit::Title(None)),
            Err(EditError::Stale)
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
        assert!(!editor.undo());
    }

    #[test]
    fn image_alt_destination_and_title_replace_only_the_proved_fields() {
        let raw = "\u{feff}# Title\r\n\r\n![alt](asset(a).png  'old title'  )\r\n\r\nNext\r\n";
        let mut editor = Editor::new(raw.into());
        let image = object(&editor, 1, 0).unwrap();
        assert_eq!(image.kind(), VisualObjectKind::Image);
        assert_eq!(image.label(), "alt");
        assert_eq!(image.destination(), "asset(a).png");
        assert_eq!(
            editor.edit_visual_object(&image, VisualObjectEdit::Label("\u{56fe} [x] &")),
            Ok(true)
        );
        assert_eq!(
            editor.source(),
            raw.replace("![alt]", "![\u{56fe} \\[x\\] \\&]")
        );
        let image = object(&editor, 1, 0).unwrap();
        assert_eq!(image.label(), "\u{56fe} [x] &");
        assert!(image.can_edit_label());
        assert_eq!(
            editor.edit_visual_object(&image, VisualObjectEdit::Title(Some("it's & new"))),
            Ok(true)
        );
        assert!(editor.source().contains("  'it\\'s \\& new'  )"));
        let image = object(&editor, 1, 0).unwrap();
        assert_eq!(image.title(), Some("it's & new"));
        assert_eq!(
            editor.edit_visual_object(&image, VisualObjectEdit::Title(None)),
            Ok(true)
        );
        assert!(editor.source().contains("asset(a).png    )"));
        let image = object(&editor, 1, 0).unwrap();
        assert_eq!(image.title(), None);
        assert_eq!(
            editor.edit_visual_object(&image, VisualObjectEdit::Title(Some("new"))),
            Ok(true)
        );
        assert_eq!(object(&editor, 1, 0).unwrap().title(), Some("new"));
        let image = object(&editor, 1, 0).unwrap();
        let updated = editor.source().replace("asset(a).png", "images/new.png");
        assert_eq!(
            editor.edit_visual_object(&image, VisualObjectEdit::Destination("images/new.png")),
            Ok(true)
        );
        assert_eq!(editor.source(), updated);
        for _ in 0..5 {
            assert!(editor.undo());
        }
        assert_eq!(editor.source(), raw);
    }

    #[test]
    fn object_api_is_revision_bound_and_does_not_touch_protected_markup() {
        let raw = "[plain](old) plus [ref][id]\r\n\r\n[id]: url\r\n\r\n<img src=\"test.png\" alt=\"html\">\r\n";
        let mut editor = Editor::new(raw.into());
        let found = object(&editor, 0, 1).unwrap();
        assert!(object(&editor, 0, "plain plus r".len()).is_none());
        assert!(object(&editor, 1, 0).is_none());
        assert_eq!(
            editor.edit_visual_object(&found, VisualObjectEdit::Destination("contains whitespace")),
            Err(EditError::Unsupported)
        );
        assert_eq!(
            editor.edit_visual_object(&found, VisualObjectEdit::Destination("x\nother")),
            Err(EditError::Unsupported)
        );
        assert_eq!(
            editor.edit_visual_object(&found, VisualObjectEdit::Destination("old")),
            Ok(false)
        );
        let mut other = Editor::new(raw.into());
        assert_eq!(
            other.edit_visual_object(&found, VisualObjectEdit::Destination("else")),
            Err(EditError::Stale)
        );
        editor.set_read_only(true);
        assert_eq!(
            editor.edit_visual_object(&found, VisualObjectEdit::Label("changed")),
            Err(EditError::ReadOnly)
        );
        editor.set_read_only(false);
        assert_eq!(editor.source(), raw);
        assert!(!editor.is_dirty());
        assert!(!editor.undo());
    }

    #[test]
    fn property_dialog_is_atomic_and_keeps_interleaving_bytes() {
        let raw = "one ![x](<>  'old'  ) two\r\n";
        let mut editor = Editor::new(raw.into());
        let found = object(&editor, 1, 0).unwrap();
        let at = raw.find(" two").unwrap() + 1;
        editor.set_selection(Selection::caret(at)).unwrap();
        assert_eq!(
            editor.edit_visual_object(
                &found,
                VisualObjectEdit::Properties {
                    label: Some("new alt"),
                    destination: Some("img/new.png"),
                    title: Some(Some("\ninvalid")),
                }
            ),
            Err(EditError::Unsupported)
        );
        assert_eq!(editor.source(), raw);
        assert_eq!(
            editor.edit_visual_object(
                &found,
                VisualObjectEdit::Properties {
                    label: Some("new alt"),
                    destination: Some("img/new.png"),
                    title: Some(Some("new title")),
                }
            ),
            Ok(true)
        );
        assert_eq!(
            editor.source(),
            "one ![new alt](<img/new.png>  'new title'  ) two\r\n"
        );
        assert_eq!(
            editor.selection(),
            Selection::caret(editor.source().find(" two").unwrap() + 1)
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
        assert!(!editor.undo());
    }
}
