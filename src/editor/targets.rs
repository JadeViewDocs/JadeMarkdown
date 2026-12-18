//! Shared parser/layout targets, checked against the editor's document.
use super::{
    DocumentToken, EditError, Editor, VisualDocument, VisualPosition, VisualSourceTarget,
    valid_offset,
};
use crate::{HeadingId, OutlineHeading, ReaderDocument, TextPosition, ViewportAnchor};
use std::ops::Range;

/// An editor UTF-8 byte boundary, not a layout UTF-16 index.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SourceOffset(usize);

impl SourceOffset {
    pub fn get(self) -> usize {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaretAffinity {
    TowardStart,
    TowardEnd,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VisualHit {
    Outside,
    Caret {
        source: SourceOffset,
        affinity: CaretAffinity,
        editable: bool,
    },
    Protected {
        target: Option<VisualSourceTarget>,
    },
}

/// A hit's original rendered coordinates stay distinct from the source target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisualHitOutcome {
    pub document: DocumentToken,
    pub displayed: Option<TextPosition>,
    pub hit: VisualHit,
}

/// A cached outline for one editor/document revision. Its local heading IDs
/// do not survive an edit or a document replacement.
pub struct EditorOutline<'a> {
    document: DocumentToken,
    reader: &'a ReaderDocument,
}

#[derive(Clone, Debug)]
pub struct EditorHeadingAnchor {
    pub document: DocumentToken,
    pub heading: HeadingId,
    pub rendered: ViewportAnchor,
    /// Absolute byte offsets in the original editor source, including any BOM.
    pub source_range: Option<Range<SourceOffset>>,
}

impl<'a> EditorOutline<'a> {
    pub fn document(&self) -> &DocumentToken {
        &self.document
    }

    /// Descriptors use the underlying Reader ranges (relative to parsed text).
    /// For absolute editor offsets, use [Self::anchor].
    pub fn headings(&self) -> impl Iterator<Item = OutlineHeading<'_>> + '_ {
        self.reader.outline()
    }

    /// Only return positions if the caller's editor still owns this outline.
    /// HTML headings with no authoritative raw range remain render-navigable.
    pub fn anchor(&self, editor: &Editor, id: HeadingId) -> Result<EditorHeadingAnchor, EditError> {
        if !self.document.is_current(editor) {
            return Err(EditError::Stale);
        }
        let heading = self.reader.heading(id).ok_or(EditError::Unsupported)?;
        let source_range = heading.source_range.and_then(|range| {
            let start = editor.editable_start().checked_add(range.start)?;
            let end = editor.editable_start().checked_add(range.end)?;
            (valid_offset(editor.source(), start) && valid_offset(editor.source(), end))
                .then_some(SourceOffset(start)..SourceOffset(end))
        });
        Ok(EditorHeadingAnchor {
            document: self.document.clone(),
            heading: id,
            rendered: self
                .reader
                .heading_anchor(id)
                .ok_or(EditError::Unsupported)?,
            source_range,
        })
    }
}

impl VisualDocument {
    pub fn editor_outline<'a>(&'a self, editor: &Editor) -> Result<EditorOutline<'a>, EditError> {
        self.check(editor)?;
        Ok(EditorOutline {
            document: editor.document_token(),
            reader: self.reader(),
        })
    }

    /// Resolve a text position from the current whole-document layout. The
    /// host owns viewport transforms and hit testing. Never infer a source
    /// offset for unmapped content; return its exact protected target if known.
    pub fn resolve_visual_hit(
        &self,
        editor: &Editor,
        displayed: Option<TextPosition>,
        affinity: CaretAffinity,
    ) -> Result<VisualHitOutcome, EditError> {
        self.check(editor)?;
        let hit = displayed
            .filter(|p| self.source_range(p.block()).is_some())
            .map_or(VisualHit::Outside, |p| {
                let toward_end = affinity == CaretAffinity::TowardEnd;
                self.table_source_hit(editor, p, toward_end)
                    .or_else(|| self.code_source_hit(editor, p, toward_end))
                    .or_else(|| {
                        self.editable_source_hit(VisualPosition::from_reader(p, 0)?, toward_end)
                    })
                    .filter(|at| valid_offset(editor.source(), *at))
                    .map_or_else(
                        || VisualHit::Protected {
                            target: self.source_target_at(editor, p),
                        },
                        |at| VisualHit::Caret {
                            source: SourceOffset(at),
                            affinity,
                            editable: !editor.is_read_only(),
                        },
                    )
            });
        Ok(VisualHitOutcome {
            document: editor.document_token(),
            displayed,
            hit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_keeps_bom_coordinates_and_rejects_another_document() {
        let source = "\u{feff}# First\r\n\r\n## Second\r\n";
        let mut editor = Editor::new(source.into());
        let view = VisualDocument::new(&editor, Default::default());
        let outline = view.editor_outline(&editor).unwrap();
        let heading = outline.headings().next().unwrap();
        let anchor = outline.anchor(&editor, heading.id).unwrap();
        assert_eq!(
            anchor.source_range.unwrap().start.get(),
            editor.editable_start()
        );
        assert_eq!(anchor.rendered.block(), heading.id.block());
        assert!(matches!(
            outline.anchor(&Editor::new(source.into()), heading.id),
            Err(EditError::Stale)
        ));
        let id = heading.id;
        editor.insert_source("revision").unwrap();
        assert!(matches!(outline.anchor(&editor, id), Err(EditError::Stale)));
    }

    #[test]
    fn hit_never_accepts_stale_or_outside_display_addresses() {
        let mut editor = Editor::new("abc".into());
        let view = VisualDocument::new(&editor, Default::default());
        let position = VisualPosition { block: 0, utf16: 1 }.reader_position(0);
        let result = view
            .resolve_visual_hit(&editor, position, CaretAffinity::TowardEnd)
            .unwrap();
        assert!(matches!(
            result.hit,
            VisualHit::Caret {
                source: SourceOffset(1),
                ..
            }
        ));
        assert_eq!(
            view.resolve_visual_hit(&editor, None, CaretAffinity::TowardStart)
                .unwrap()
                .hit,
            VisualHit::Outside
        );
        editor.insert_source("z").unwrap();
        assert!(matches!(
            view.resolve_visual_hit(&editor, position, CaretAffinity::TowardEnd),
            Err(EditError::Stale)
        ));
    }
}
