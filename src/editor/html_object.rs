//! Bounded local editing of top-level raw HTML as inert source text.
use super::*;
use crate::{core::closed_authoring_root, editor::DocumentToken};

pub const MAX_VISUAL_HTML_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisualHtmlKind {
    Div,
    Table,
}

pub(super) struct HtmlIsland {
    source: Range<usize>,
    blocks: Range<usize>,
}

impl HtmlIsland {
    pub(super) fn collect(
        base: usize,
        origins: &[Range<usize>],
        ranges: Vec<Range<usize>>,
    ) -> Vec<Self> {
        let mut at = 0;
        ranges
            .into_iter()
            .filter_map(|r| {
                while origins.get(at).is_some_and(|origin| origin.start < r.start) {
                    at += 1;
                }
                let first = at;
                while origins.get(at) == Some(&r) {
                    at += 1;
                }
                (first != at).then_some(Self {
                    source: base + r.start..base + r.end,
                    blocks: first..at,
                })
            })
            .collect()
    }
}

/// A single revision-bound source island, possibly rendered as several blocks.
/// A HTML table's cells all resolve to the same object, never separate byte spans.
#[derive(Clone, Debug)]
pub struct VisualHtmlObject {
    token: DocumentToken,
    kind: VisualHtmlKind,
    range: Range<usize>,
    blocks: Range<usize>,
}

impl VisualHtmlObject {
    pub fn kind(&self) -> VisualHtmlKind {
        self.kind
    }

    pub fn source_range(&self) -> Range<usize> {
        self.range.clone()
    }

    pub fn rendered_blocks(&self) -> Range<usize> {
        self.blocks.clone()
    }

    pub fn raw<'a>(&self, editor: &'a Editor) -> Result<&'a str, EditError> {
        if !self.token.is_current(editor) {
            return Err(EditError::Stale);
        }
        editor
            .source()
            .get(self.range.clone())
            .ok_or(EditError::Stale)
    }
}

impl VisualDocument {
    /// Resolve a rendered block to a closed top-level div or simple HTML table.
    /// A hidden, ambiguous, or unsupported block is not an editable object.
    pub fn html_object_at(
        &self,
        editor: &Editor,
        block: usize,
    ) -> Result<Option<VisualHtmlObject>, EditError> {
        self.check(editor)?;
        let at = self
            .html_islands
            .partition_point(|island| island.blocks.end <= block);
        let Some(island) = self
            .html_islands
            .get(at)
            .filter(|item| item.blocks.contains(&block))
        else {
            return Ok(None);
        };
        if island.source.len() > MAX_VISUAL_HTML_BYTES {
            return Ok(None);
        }
        let source = &editor.source()[island.source.clone()];
        // Keep separator lines, indentation and trailing spaces out of edits.
        let leading = source.len()
            - source
                .trim_start_matches(|c: char| c.is_ascii_whitespace())
                .len();
        let markup = source[leading..].trim_end_matches(|c: char| c.is_ascii_whitespace());
        let Some(kind) = kind(markup) else {
            return Ok(None);
        };
        let start = island.source.start + leading;
        Ok(Some(VisualHtmlObject {
            token: editor.document_token(),
            kind,
            range: start..start + markup.len(),
            blocks: island.blocks.clone(),
        }))
    }
}

impl Editor {
    /// Replace the object with inert HTML of the same kind. Input may use LF;
    /// bytes outside the edit (including surrounding whitespace) stay exact.
    pub fn replace_html_object(
        &mut self,
        object: &VisualHtmlObject,
        input: &str,
    ) -> Result<bool, EditError> {
        let old = object.raw(self)?;
        if self.is_read_only() {
            return Err(EditError::ReadOnly);
        }
        if input.len() > MAX_VISUAL_HTML_BYTES {
            return Err(EditError::Unsupported);
        }
        let normalized = super::super::normalized_source(input);
        let old_normalized = super::super::normalized_source(old);
        if normalized == old_normalized {
            return Ok(false);
        }
        if kind(&normalized) != Some(object.kind) {
            return Err(EditError::Unsupported);
        }
        let mut markup_events = Parser::new_ext(
            &normalized,
            Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS,
        )
        .into_offset_iter();
        if !matches!(markup_events.next(), Some((Event::Start(Tag::HtmlBlock), span)) if span == (0..normalized.len()))
        {
            return Err(EditError::Unsupported);
        }
        let (changed, inserted) = super::super::normalized_diff(&old_normalized, &normalized);
        let start =
            super::super::view_to_source(old, changed.start).ok_or(EditError::InvalidBoundary)?;
        let end =
            super::super::view_to_source(old, changed.end).ok_or(EditError::InvalidBoundary)?;
        let absolute = object.range.start + start..object.range.start + end;
        let inserted = inserted.replace('\n', preferred_eol(self.source(), absolute.start));
        if old.len() - (end - start) + inserted.len() > MAX_VISUAL_HTML_BYTES {
            return Err(EditError::Unsupported);
        }
        let move_point = |p: usize| {
            if p <= absolute.start {
                p
            } else if p >= absolute.end {
                p - absolute.len() + inserted.len()
            } else {
                absolute.start + inserted.len()
            }
        };
        let selection = Selection {
            anchor: move_point(self.selection().anchor),
            focus: move_point(self.selection().focus),
        };
        let revision = self.revision();
        self.with_edit_cause(crate::editor::EditCause::Structure, |editor| {
            editor.replace(revision, absolute, &inserted, selection)
        })
    }
}

fn kind(raw: &str) -> Option<VisualHtmlKind> {
    if !raw.starts_with('<') || raw.contains('\0') {
        return None;
    }
    match closed_authoring_root(raw)? {
        "div" => Some(VisualHtmlKind::Div),
        "table" => Some(VisualHtmlKind::Table),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visual(editor: &Editor) -> VisualDocument {
        VisualDocument::new(editor, ParseOptions::default())
    }

    #[test]
    fn neighboring_bytes_and_line_endings_roundtrip_with_one_undo() {
        let raw = "\u{feff}# Header\r\n\r\n<div>\r\n<p>\u{4f60}\u{597d} \u{1f680}</p>\r\n<p>second</p>\r\n</div>  \r\n\r\nAfter\r\n";
        let mut editor = Editor::new(raw.to_owned());
        let projection = visual(&editor);
        let html = projection.html_object_at(&editor, 1).unwrap().unwrap();
        assert_eq!(html.kind(), VisualHtmlKind::Div);
        assert_eq!(html.rendered_blocks(), 1..3);
        let other = projection.html_object_at(&editor, 2).unwrap().unwrap();
        assert_eq!(html.source_range(), other.source_range());
        assert_eq!(
            html.raw(&editor).unwrap(),
            "<div>\r\n<p>\u{4f60}\u{597d} \u{1f680}</p>\r\n<p>second</p>\r\n</div>"
        );
        assert_eq!(
            editor.replace_html_object(
                &html,
                "<div>\n<p>\u{4f60}\u{597d} \u{1f680}</p>\n<p>second</p>\n</div>"
            ),
            Ok(false)
        );
        assert_eq!(
            editor.replace_html_object(
                &html,
                "<div>\n<p>\u{4f60}\u{597d} \u{1f680}</p>\n<p>new</p>\n</div>"
            ),
            Ok(true)
        );
        assert_eq!(editor.source(), raw.replace("second", "new"));
        assert_eq!(html.raw(&editor), Err(EditError::Stale));
        assert_eq!(
            editor.replace_html_object(&html, "<div>another</div>"),
            Err(EditError::Stale)
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
        assert!(!editor.undo());
    }

    #[test]
    fn html_table_is_one_authoring_object_not_editable_cells() {
        let raw = "\u{feff}before\n\n<table><tr><th>Head</th></tr><tr><td>Old</td></tr></table>\n\nAfter\n";
        let mut editor = Editor::new(raw.into());
        let projection = visual(&editor);
        let table = projection.html_object_at(&editor, 1).unwrap().unwrap();
        assert_eq!(table.kind(), VisualHtmlKind::Table);
        assert_eq!(table.rendered_blocks(), 1..2);
        assert_eq!(projection.table_row_source(1, 0), None);
        assert_eq!(
            editor.replace_html_object(
                &table,
                "<table><tr><th>Head</th></tr><tr><td>New</td></tr></table>"
            ),
            Ok(true)
        );
        assert_eq!(editor.source(), raw.replace("Old", "New"));
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
    }

    #[test]
    fn protected_html_fragments_cannot_accidentally_become_authoring_objects() {
        for raw in [
            "<div>one</div>\n<div>two</div>\n",
            "<div>one</div>\nadjacent markdown\n",
            "> <div>quoted</div>\n",
            "- <div>inside a list</div>\n",
            "<div>unclosed\n",
            "<div>one<script>alert(1)</script></div>\n",
            "<!-- hidden only -->\n",
            "before <div>inline</div> after\n",
        ] {
            let editor = Editor::new(raw.into());
            let projection = visual(&editor);
            for block in 0..projection.doc.nodes.len() {
                assert!(
                    projection.html_object_at(&editor, block).unwrap().is_none(),
                    "{raw}"
                );
            }
        }

        let editor = Editor::new("<div>off</div>\n".into());
        let off = VisualDocument::new(&editor, ParseOptions { html: false });
        assert!(off.html_object_at(&editor, 0).unwrap().is_none());
        let too_big = Editor::new(format!("<div>{}</div>", "a".repeat(MAX_VISUAL_HTML_BYTES)));
        assert!(
            visual(&too_big)
                .html_object_at(&too_big, 0)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rejected_replacement_cannot_change_source_or_history() {
        let raw = "<div><p>original</p></div>\r\n";
        let mut editor = Editor::new(raw.into());
        let html = visual(&editor).html_object_at(&editor, 0).unwrap().unwrap();
        for replacement in [
            "<div onclick=\"js()\">not inert</div>",
            "<div><iframe src=\"https://example.invalid\"></iframe></div>",
            "<div>too early\n\nnot one Markdown HTML block</div>",
            "<div>one</div><div>two</div>",
            "<div><p>missing end</div>",
            "<table><tr><td>different kind</td></tr></table>",
        ] {
            assert_eq!(
                editor.replace_html_object(&html, replacement),
                Err(EditError::Unsupported),
                "{replacement}"
            );
        }
        editor.set_read_only(true);
        assert_eq!(
            editor.replace_html_object(&html, "<div>safe</div>"),
            Err(EditError::ReadOnly)
        );
        assert_eq!(editor.source(), raw);
        assert!(!editor.undo());
    }
}
