//! Byte-authoritative Source navigation and the reversible subset of inline objects.
use super::*;
use crate::core::{CODE_BODY_CELL, InlineSourceKind};
use std::time::Duration;

const MAX_INLINE_EDIT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisualSourceTargetKind {
    Text,
    CodeBody,
    CodeFence,
    InlineCode,
    Link,
    LinkDestination,
    TableCell,
    Image,
    Html,
    Footnote,
    Block,
}

/// A location in original UTF-8, excluding unrelated syntax. `caret` is safe to
/// place in Source; the range can optionally be selected. No navigation is run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisualSourceTarget {
    pub kind: VisualSourceTargetKind,
    pub range: Range<usize>,
    pub caret: usize,
}

pub(super) struct InlineSite {
    kind: InlineSourceKind,
    raw: Range<usize>,
    body: Range<usize>,
    display: Range<usize>,
    destination: Option<Range<usize>>,
}

impl InlineSite {
    pub(super) fn collect(
        source: &str,
        base: usize,
        scope: &Range<usize>,
        block: &SharedBlock,
    ) -> Vec<Self> {
        if scope.len() > MAX_INLINE_EDIT_BYTES {
            return Vec::new();
        }
        block
            .inline_sources
            .iter()
            .filter_map(|site| {
                let raw = base + site.raw.start..base + site.raw.end;
                if raw.start < scope.start || raw.end > scope.end {
                    return None;
                }
                let visible = block.display_text().get(site.displayed.clone())?;
                if visible.is_empty() || visible.contains(['\r', '\n']) {
                    return None;
                }
                let source_atom = source.get(raw.clone())?;
                let (offset, destination) = match site.kind {
                    InlineSourceKind::Code => {
                        let n = source_atom.bytes().take_while(|&b| b == b'`').count();
                        let end = source_atom.len().checked_sub(n)?;
                        if n == 0
                            || source_atom.get(n..end)? != visible
                            || !source_atom[end..].bytes().all(|b| b == b'`')
                        {
                            return None;
                        }
                        (n, None)
                    }
                    InlineSourceKind::InlineLink => {
                        if visible.contains(['[', ']', '\\', '`', '<', '>', '&']) {
                            return None;
                        }
                        let after_label = source_atom
                            .strip_prefix('[')?
                            .strip_prefix(visible)?
                            .strip_prefix("](")?;
                        let target = after_label.strip_suffix(')')?;
                        let (payload, inner_offset) =
                            match target.strip_prefix('<').and_then(|p| p.strip_suffix('>')) {
                                Some(payload) => (payload, 1),
                                None => (target, 0),
                            };
                        let parsed_url = block
                            .styled_spans(site.displayed.start)
                            .next()?
                            .1
                            .link
                            .as_deref();
                        let dest_at = raw.start + 3 + visible.len() + inner_offset;
                        let dest = (parsed_url == Some(payload)
                            && !payload.is_empty()
                            && !payload.contains(['\r', '\n', '\\']))
                        .then_some(dest_at..dest_at + payload.len());
                        (1, dest)
                    }
                    _ => return None,
                };
                let body_start = raw.start + offset;
                Some(Self {
                    kind: site.kind,
                    raw,
                    body: body_start..body_start + visible.len(),
                    display: site.displayed.clone(),
                    destination,
                })
            })
            .collect()
    }

    fn map_display(&self, byte: usize, toward_end: bool) -> Option<usize> {
        let inside = self.display.start < byte && byte < self.display.end;
        (inside
            || (!toward_end && byte == self.display.start)
            || (toward_end && byte == self.display.end))
            .then(|| self.body.start + byte - self.display.start)
    }
}

impl VisualDocument {
    pub(super) fn inline_source_point(
        &self,
        block: usize,
        shown: usize,
        toward_end: bool,
    ) -> Option<usize> {
        self.inline_sites
            .get(&block)?
            .iter()
            .find_map(|site| site.map_display(shown, toward_end))
    }

    fn inline_at_byte(&self, byte: usize) -> Option<(usize, &InlineSite, &Map)> {
        let block = self.block_at_source(byte)?;
        let map = self.blocks.get(block)?.map.as_ref()?;
        let site = self
            .inline_sites
            .get(&block)?
            .iter()
            .find(|site| (site.body.start..=site.body.end).contains(&byte))?;
        let display = site.display.start + byte - site.body.start;
        (snap_grapheme(&map.text, display, false)? == display).then_some((block, site, map))
    }

    pub(super) fn inline_visual_point(&self, byte: usize) -> Option<VisualPosition> {
        let (block, site, map) = self.inline_at_byte(byte)?;
        let display = site.display.start + byte - site.body.start;
        Some(VisualPosition {
            block,
            utf16: byte_to_utf16(&map.text, display)?,
        })
    }

    pub(super) fn inline_style_byte(&self, byte: usize) -> Option<usize> {
        let (_, site, _) = self.inline_at_byte(byte)?;
        Some((site.display.start + byte - site.body.start).min(site.display.end - 1))
    }

    pub(super) fn inline_step_caret(&self, byte: usize, forward: bool) -> Option<usize> {
        let (_, site, map) = self.inline_at_byte(byte)?;
        let shown = &map.text[site.display.clone()];
        adjacent_grapheme(shown, byte - site.body.start, forward)
            .map(|offset| site.body.start + offset)
            .or(Some(if forward {
                site.raw.end
            } else {
                site.raw.start
            }))
    }

    fn selected_inline(&self, range: &Range<usize>) -> Option<(usize, &InlineSite, &Map)> {
        let (block, site, map) = self.inline_at_byte(range.start)?;
        let (_, end, _) = self.inline_at_byte(range.end)?;
        std::ptr::eq(site, end).then_some((block, site, map))
    }

    pub(super) fn inline_accepts_range(&self, range: &Range<usize>) -> bool {
        self.selected_inline(range).is_some()
    }

    pub(super) fn insert_inline_text(
        &self,
        editor: &mut Editor,
        input: &str,
        typed_at: Option<Duration>,
    ) -> Option<Result<bool, EditError>> {
        let range = editor.selection().range();
        let (block, site, map) = self.selected_inline(&range)?;
        let proof = self.validate_inline_edit(editor, block, site, map, &range, input);
        Some(proof.and_then(|()| {
            let after = Selection::caret(range.start + input.len());
            if let Some(now) = typed_at.filter(|_| range.is_empty()) {
                editor.replace_typed(self.revision, range, input, after, now)
            } else {
                editor.replace(self.revision, range, input, after)
            }
        }))
    }

    pub(super) fn inline_cut_range(
        &self,
        editor: &Editor,
        range: &Range<usize>,
    ) -> Option<Result<Range<usize>, EditError>> {
        let (block, site, map) = self.selected_inline(range)?;
        Some(
            self.validate_inline_edit(editor, block, site, map, range, "")
                .map(|()| range.clone()),
        )
    }

    pub(super) fn delete_inline_grapheme(
        &self,
        editor: &mut Editor,
        forward: bool,
    ) -> Option<Result<bool, EditError>> {
        let focus = editor.selection().focus;
        let (block, site, map) = self.inline_at_byte(focus)?;
        let shown = &map.text[site.display.clone()];
        let Some(step) = adjacent_grapheme(shown, focus - site.body.start, forward) else {
            return Some(Ok(false));
        };
        let at = site.body.start + step;
        let range = focus.min(at)..focus.max(at);
        let proof = self.validate_inline_edit(editor, block, site, map, &range, "");
        Some(proof.and_then(|()| {
            let after = Selection::caret(range.start);
            editor.replace(self.revision, range, "", after)
        }))
    }

    fn validate_inline_edit(
        &self,
        editor: &Editor,
        block: usize,
        site: &InlineSite,
        map: &Map,
        range: &Range<usize>,
        input: &str,
    ) -> Result<(), EditError> {
        let origin = &self.blocks[block].origin;
        if input.contains(['\r', '\n', '\0', '`'])
            || (site.kind == InlineSourceKind::InlineLink
                && input.contains(['[', ']', '\\', '<', '>', '&']))
            || origin.len() - range.len() + input.len() > MAX_INLINE_EDIT_BYTES
            || site.body.len() - range.len() + input.len() == 0
        {
            return Err(EditError::Unsupported);
        }
        let base = origin.start;
        let mut raw = editor.source()[origin.clone()].to_owned();
        raw.replace_range(range.start - base..range.end - base, input);
        let mut expected = map.text.to_string();
        let display = site.display.start + range.start - site.body.start;
        expected.replace_range(display..display + range.len(), input);
        let (parsed, _) = ReaderDocument::parse_with_origins(&raw, self.doc.options);
        let [ReaderBlock::Basic(body)] = parsed.nodes.as_slice() else {
            return Err(EditError::Unsupported);
        };
        let display = site.display.start..site.display.end - range.len() + input.len();
        let span = site.raw.start - base..site.raw.end - base - range.len() + input.len();
        if body.display_text().as_ref() != expected
            || !body
                .inline_sources
                .iter()
                .any(|item| item.raw == span && item.displayed == display && item.kind == site.kind)
        {
            return Err(EditError::Unsupported);
        }
        Ok(())
    }

    /// Navigate to the original bytes under a rendered position. An object or
    /// physical line is returned when identifiable; no URL is ever opened.
    pub fn source_target_at(
        &self,
        editor: &Editor,
        pos: TextPosition,
    ) -> Option<VisualSourceTarget> {
        self.check(editor).ok()?;
        let block = self.blocks.get(pos.block())?;
        let raw = editor.source().get(block.origin.clone())?;
        let whole = |kind| VisualSourceTarget {
            kind,
            range: block.origin.clone(),
            caret: block.origin.start,
        };
        match self.doc.nodes.get(pos.block())? {
            ReaderBlock::Image(_) => Some(whole(VisualSourceTargetKind::Image)),
            ReaderBlock::Table(_) => self.table_source_target(editor, pos).or_else(|| {
                Some(whole(if raw.trim_start().starts_with('<') {
                    VisualSourceTargetKind::Html
                } else {
                    VisualSourceTargetKind::Block
                }))
            }),
            ReaderBlock::Basic(body) => {
                if matches!(body.kind, Kind::Image(_)) {
                    return Some(whole(VisualSourceTargetKind::Image));
                }
                if matches!(body.kind, Kind::Code) {
                    return if pos.region() == CODE_BODY_CELL {
                        self.code_source_caret(editor, pos, false)
                            .and_then(|at| {
                                source_line(
                                    editor.source(),
                                    self.fences.get(&pos.block())?.body.clone(),
                                    at,
                                    VisualSourceTargetKind::CodeBody,
                                )
                            })
                            .or_else(|| Some(whole(VisualSourceTargetKind::CodeBody)))
                    } else {
                        source_line(
                            editor.source(),
                            block.origin.clone(),
                            block.origin.start,
                            VisualSourceTargetKind::CodeFence,
                        )
                    };
                }
                let at = grapheme_at_utf16(body.display_text(), pos.utf16_offset(), false)?;
                let inline = body
                    .inline_sources
                    .iter()
                    .filter(|item| {
                        item.displayed.contains(&at)
                            || (at == item.displayed.end && at == body.display_text().len())
                    })
                    .min_by_key(|item| item.displayed.len());
                if let Some(inline) = inline {
                    let base = editor.editable_start();
                    let range = base + inline.raw.start..base + inline.raw.end;
                    let kind = match inline.kind {
                        InlineSourceKind::Code => VisualSourceTargetKind::InlineCode,
                        InlineSourceKind::InlineLink | InlineSourceKind::Link => {
                            VisualSourceTargetKind::Link
                        }
                        InlineSourceKind::Html => VisualSourceTargetKind::Html,
                        InlineSourceKind::Footnote => VisualSourceTargetKind::Footnote,
                    };
                    let caret = self
                        .inline_source_point(pos.block(), at, false)
                        .filter(|offset| range.contains(offset))
                        .unwrap_or(range.start);
                    return Some(VisualSourceTarget { kind, range, caret });
                }
                if let Some(at) = self.source_at(VisualPosition::from_reader(pos, 0)?, false) {
                    return source_line(
                        editor.source(),
                        block.origin.clone(),
                        at,
                        VisualSourceTargetKind::Text,
                    );
                }
                Some(whole(if raw.trim_start().starts_with('<') {
                    VisualSourceTargetKind::Html
                } else {
                    VisualSourceTargetKind::Block
                }))
            }
        }
    }

    /// Locate a plain explicit inline URL only when the authored range matches
    /// the parsed destination exactly. Titles, references and escapes aren't guessed.
    pub fn link_destination_at(&self, editor: &Editor, pos: TextPosition) -> Option<Range<usize>> {
        self.check(editor).ok()?;
        let map = self.blocks.get(pos.block())?.map.as_ref()?;
        let at = grapheme_at_utf16(&map.text, pos.utf16_offset(), false)?;
        self.inline_sites
            .get(&pos.block())?
            .iter()
            .find(|site| (site.display.start..=site.display.end).contains(&at))?
            .destination
            .clone()
    }
}

fn source_line(
    source: &str,
    scope: Range<usize>,
    at: usize,
    kind: VisualSourceTargetKind,
) -> Option<VisualSourceTarget> {
    let start = source
        .get(scope.start..at)?
        .rfind(['\r', '\n'])
        .map_or(scope.start, |i| scope.start + i + 1);
    let end = source
        .get(at..scope.end)?
        .find(['\r', '\n'])
        .map_or(scope.end, |i| at + i);
    Some(VisualSourceTarget {
        kind,
        range: start..end,
        caret: at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::ClipboardSurface;

    fn visual(editor: &Editor) -> VisualDocument {
        VisualDocument::new(editor, ParseOptions::default())
    }

    #[test]
    fn exact_inline_code_and_link_labels_preserve_delimiters_and_destinations() {
        let raw = "\u{feff}before `中😀code` [甲😀乙](https://example.invalid/a?q=1) end\r\n";
        let mut editor = Editor::new(raw.into());
        let view = visual(&editor);
        let code = raw.find('中').unwrap() + "中😀".len();
        let visible = view.position_at(code).unwrap();
        assert_eq!(view.editable_source_hit(visible, false), Some(code));
        editor.set_selection(Selection::caret(code)).unwrap();
        assert_eq!(view.insert(&mut editor, "*"), Ok(true));
        assert_eq!(editor.source(), raw.replace("中😀code", "中😀*code"));
        assert!(editor.undo());

        let view = visual(&editor);
        let label_start = raw.find('甲').unwrap();
        let label = label_start + '甲'.len_utf8()..label_start + "甲😀".len();
        let hit = view
            .position_at(label.start)
            .unwrap()
            .reader_position(0)
            .unwrap();
        let target = view.source_target_at(&editor, hit).unwrap();
        assert_eq!(target.kind, VisualSourceTargetKind::Link);
        assert_eq!(
            &raw[target.range],
            "[甲😀乙](https://example.invalid/a?q=1)"
        );
        assert_eq!(
            &raw[view.link_destination_at(&editor, hit).unwrap()],
            "https://example.invalid/a?q=1"
        );
        editor
            .set_selection(Selection {
                anchor: label.start,
                focus: label.end,
            })
            .unwrap();
        let surface = ClipboardSurface::Visual(&view);
        let cut = editor.prepare_cut(surface).unwrap().unwrap();
        assert_eq!(cut.text(), "😀");
        assert_eq!(cut.source_range(), label);
        assert_eq!(view.insert(&mut editor, "[]"), Err(EditError::Unsupported));
        assert_eq!(view.insert(&mut editor, "新"), Ok(true));
        assert_eq!(editor.source(), raw.replace("甲😀乙", "甲新乙"));
        assert!(editor.undo());
        assert_eq!(editor.source(), raw);
    }

    #[test]
    fn unsafe_inline_spans_and_reference_labels_have_exact_source_navigation() {
        let raw = "before ` padded code ` and [ref label][dest] tail.\n\n[dest]: https://example.invalid/ref\n";
        let editor = Editor::new(raw.into());
        let view = visual(&editor);
        let text = "before padded code and ref label tail.";
        for (needle, kind, source_text) in [
            (
                "padded",
                VisualSourceTargetKind::InlineCode,
                "` padded code `",
            ),
            (
                "ref label",
                VisualSourceTargetKind::Link,
                "[ref label][dest]",
            ),
        ] {
            let pos = TextPosition {
                block: 0,
                cell: 0,
                offset: text.find(needle).unwrap() + 1,
            };
            let target = view.source_target_at(&editor, pos).unwrap();
            assert_eq!(target.kind, kind);
            assert_eq!(&raw[target.range], source_text);
            assert_eq!(view.link_destination_at(&editor, pos), None);
        }
    }

    #[test]
    fn source_fallback_keeps_the_actual_html_object_and_image_source() {
        let raw = "normal <b>HTML text</b> tail\n\n![alt](image.png)\n";
        let editor = Editor::new(raw.into());
        let view = visual(&editor);
        let hit = TextPosition {
            block: 0,
            cell: 0,
            offset: "normal HTML".len(),
        };
        let target = view.source_target_at(&editor, hit).unwrap();
        assert_eq!(target.kind, VisualSourceTargetKind::Html);
        assert_eq!(&raw[target.range], "<b>HTML text</b>");
        let hit = TextPosition {
            block: 1,
            cell: 0,
            offset: 0,
        };
        let target = view.source_target_at(&editor, hit).unwrap();
        assert_eq!(target.kind, VisualSourceTargetKind::Image);
        assert_eq!(&raw[target.range], "![alt](image.png)");
    }

    #[test]
    fn footnotes_navigate_the_original_reference_marker() {
        let raw = "read [^note] here\n\n[^note]: body\n";
        let editor = Editor::new(raw.into());
        let view = visual(&editor);
        let hit = TextPosition {
            block: 0,
            cell: 0,
            offset: "read [n".len(),
        };
        let target = view.source_target_at(&editor, hit).unwrap();
        assert_eq!(target.kind, VisualSourceTargetKind::Footnote);
        assert_eq!(&raw[target.range], "[^note]");
    }
}
