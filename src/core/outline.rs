//! Width-independent outline derived from already parsed document blocks.
use super::{blocks::ReaderBlock, Document, Kind, ReaderDocument};
use crate::ViewportAnchor;
use std::{borrow::Cow, ops::Range};

/// A heading address within one parsed document. It survives reflow and
/// viewport changes, but must not be reused once that document is replaced.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HeadingId(usize);

impl HeadingId {
    /// Reconstitute an outline ID reported by the same document, for example
    /// in a host binding. The document's heading lookup validates the block.
    pub fn from_block(block: usize) -> Self {
        Self(block)
    }

    /// Zero-based index in the same document used to compute its layout.
    pub fn block(self) -> usize {
        self.0
    }
}

/// A heading in document order, without requiring layout or a screen reader.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutlineHeading<'a> {
    pub id: HeadingId,
    /// Authored level (1–6), not a recomputed nesting depth.
    pub level: u8,
    /// Displayed text without inline Markdown formatting markers.
    pub text: Cow<'a, str>,
    /// Half-open UTF-8 byte range in the argument passed to the parser, if a
    /// complete Markdown heading supplied authoritative offsets. An HTML or
    /// partial heading may lack a range but remains navigable by its ID.
    pub source_range: Option<Range<usize>>,
}

impl ReaderDocument {
    /// Enumerate parsed headings after parsing returns, in document order.
    /// Duplicate headings retain their own IDs; no slugs or layout are built.
    pub fn outline(&self) -> impl Iterator<Item = OutlineHeading<'_>> + '_ {
        (0..self.nodes.len()).filter_map(|block| self.heading(HeadingId(block)))
    }

    pub fn heading(&self, id: HeadingId) -> Option<OutlineHeading<'_>> {
        let ReaderBlock::Basic(block) = self.nodes.get(id.0)? else {
            return None;
        };
        let Kind::Heading(heading) = &block.kind else {
            return None;
        };
        Some(OutlineHeading {
            id,
            level: heading.level,
            text: Cow::Borrowed(block.display_text().as_ref()),
            source_range: heading.source_range.clone(),
        })
    }

    /// Return a target; the host decides when to measure and scroll. This
    /// never lays out text, changes the viewport, or dispatches any event.
    pub fn heading_anchor(&self, id: HeadingId) -> Option<ViewportAnchor> {
        self.heading(id)?;
        Some(ViewportAnchor::for_block(id.0))
    }
}

impl Document {
    /// Enumerate the headings in a basic document. Use the matching
    /// `Renderer::layout` output when resolving any returned anchor.
    pub fn outline(&self) -> impl Iterator<Item = OutlineHeading<'_>> + '_ {
        (0..self.blocks.len()).filter_map(|block| self.heading(HeadingId(block)))
    }

    pub fn heading(&self, id: HeadingId) -> Option<OutlineHeading<'_>> {
        let block = self.blocks.get(id.0)?;
        let Kind::Heading(heading) = &block.kind else {
            return None;
        };
        let text = match block.runs.as_slice() {
            [] => Cow::Borrowed(""),
            [run] => Cow::Borrowed(run.text.as_str()),
            runs => Cow::Owned(runs.iter().map(|r| r.text.as_str()).collect()),
        };
        Some(OutlineHeading {
            id,
            level: heading.level,
            text,
            source_range: heading.source_range.clone(),
        })
    }

    /// Return a target without measuring or driving the host viewport.
    pub fn heading_anchor(&self, id: HeadingId) -> Option<ViewportAnchor> {
        let block = self.blocks.get(id.0)?;
        matches!(block.kind, Kind::Heading(_)).then(|| ViewportAnchor::for_block(id.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParseOptions, Renderer, Theme};

    #[test]
    fn markdown_outline_preserves_skipped_levels_duplicate_unicode_and_display_labels() {
        let source = "# **重名** 💎\r\n\r\n![图](local.png)\r\n\r\n#### [重名](https://example.org) 💎\r\n\r\nSetext\r\n-----\r\n\r\n```md\r\n# Not a heading\r\n```\r\n";
        let doc = ReaderDocument::parse(source);
        let outline: Vec<_> = doc.outline().collect();
        assert_eq!(
            outline
                .iter()
                .map(|h| (h.level, h.text.as_ref()))
                .collect::<Vec<_>>(),
            [(1, "重名 💎"), (4, "重名 💎"), (2, "Setext")]
        );
        assert_ne!(outline[0].id, outline[1].id);
        for (heading, expected) in outline.iter().zip([
            "# **重名** 💎",
            "#### [重名](https://example.org) 💎",
            "Setext\r\n-----",
        ]) {
            let range = heading.source_range.clone().unwrap();
            assert_eq!(source[range].trim_end(), expected);
            assert_eq!(doc.heading(heading.id).as_ref(), Some(heading));
        }
    }

    #[test]
    fn html_headings_follow_parse_option_and_have_anchor_without_invented_offsets() {
        let source = "<div>\n<h2>HTML <em>标题</em></h2>\n<h6>重复 💎</h6>\n</div>\n\n# Markdown\n";
        let options = ParseOptions { html: true };
        let rich = ReaderDocument::parse_with_options(source, options);
        let outline: Vec<_> = rich.outline().collect();
        assert_eq!(
            outline
                .iter()
                .map(|h| (h.level, h.text.as_ref()))
                .collect::<Vec<_>>(),
            [(2, "HTML 标题"), (6, "重复 💎"), (1, "Markdown")]
        );
        assert!(outline[0].source_range.is_none() && outline[1].source_range.is_none());
        assert!(outline[2].source_range.is_some());

        let renderer = Renderer::default();
        let layout = renderer.layout_reader(&rich, None, 400., &Theme::light());
        for heading in &outline {
            let block = heading.id.block();
            let target = rich.heading_anchor(heading.id).unwrap();
            assert_eq!(target.block(), block);
            assert_eq!(layout.viewport_offset(target, 0), layout.block_top(block));
        }

        let disabled = ReaderDocument::parse_with_options(source, ParseOptions { html: false });
        assert_eq!(
            disabled
                .outline()
                .map(|h| (h.level, h.text.into_owned()))
                .collect::<Vec<_>>(),
            [(1, "Markdown".to_owned())]
        );
    }

    #[test]
    fn basic_get_and_jump_use_the_matching_layout_at_each_width() {
        let source = "# *Headline* and `inline`\n\nbody\n\n### Other\n";
        let doc = Document::parse(source);
        let headings: Vec<_> = doc.outline().collect();
        assert_eq!(headings[0].text, "Headline and inline");
        assert_eq!(doc.heading(headings[1].id).unwrap(), headings[1]);
        assert!(doc.heading(HeadingId::from_block(1)).is_none());
        let renderer = Renderer::default();
        for width in [170., 500.] {
            let layout = renderer.layout(&doc, width, &Theme::light());
            let target = doc.heading_anchor(headings[1].id).unwrap();
            assert_eq!(
                layout.viewport_offset(target, 0),
                layout.block_top(headings[1].id.block())
            );
        }
    }

    #[test]
    fn empty_outline_and_invalid_ids_do_not_create_targets() {
        let doc = ReaderDocument::parse("Plain text.\n\n```\n# not a heading\n```");
        assert_eq!(doc.outline().count(), 0);
        assert!(doc.heading_anchor(HeadingId::from_block(0)).is_none());
        assert!(doc.heading(HeadingId::from_block(usize::MAX)).is_none());
        assert_eq!(Document::parse("").outline().count(), 0);
    }

    #[test]
    fn image_split_heading_has_no_invented_range_and_next_heading_retains_its_range() {
        let source = "## intro ![alt](photo.png) end\n\n# real next\n";
        let doc = ReaderDocument::parse(source);
        let outline: Vec<_> = doc.outline().collect();
        assert_eq!(outline[0].text, "intro");
        assert!(outline[0].source_range.is_none());
        let range = outline.last().unwrap().source_range.clone().unwrap();
        assert_eq!(source[range].trim_end(), "# real next");
    }
}
