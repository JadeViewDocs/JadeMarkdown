//! Browser input/geometry adapter for the same Editor and Skia layout as Split.
use super::{State, STATE};
use jade_markdown::{
    editor::{
        byte_to_utf16, normalized_source, source_to_view, utf16_to_byte, view_to_source,
        CaretAffinity, CommandContext, CommandPane, EditCause, Editor, EditorCommand,
        EditorCommandOutcome, MarkdownCommand, PreparedCut, Selection, VisualDocument, VisualHit,
        VisualInput, VisualPosition,
    },
    ParseOptions, ReaderSelection, TextPosition, TextSelection,
};
use serde_json::{json, Value};
use std::time::Duration;

#[path = "editor_properties.rs"]
mod properties;
use properties::PropertyTarget;

#[derive(Default)]
pub(super) struct InputState {
    options: ParseOptions,
    epoch: u32,
    read_only: bool,
    blocked: bool,
    virtual_tail: bool,
    preview: ReaderSelection,
    locked_visual: ReaderSelection,
    painted_reader: Option<Pane>,
    pending_cut: Option<PreparedCut>,
    property: Option<PropertyTarget>,
    exposed: Vec<u8>,
}

impl InputState {
    pub(super) fn open(&mut self, options: ParseOptions) {
        self.options = options;
        self.preview.clear();
        self.locked_visual.clear();
        self.blocked = false;
        self.advance();
    }

    pub(super) fn read_only(&self) -> bool {
        self.read_only
    }

    pub(super) fn painted_selection(&self) -> Option<TextSelection> {
        let pane = self.painted_reader?;
        self.is_reader(pane)
            .then(|| self.reader_selection(pane).range())
            .flatten()
            .filter(|selection| !selection.is_empty())
    }

    fn is_reader(&self, pane: Pane) -> bool {
        pane == Pane::Preview || (pane == Pane::Visual && self.read_only)
    }

    fn reader_selection(&self, pane: Pane) -> &ReaderSelection {
        if pane == Pane::Visual {
            &self.locked_visual
        } else {
            &self.preview
        }
    }

    fn reader_selection_mut(&mut self, pane: Pane) -> &mut ReaderSelection {
        if pane == Pane::Visual {
            &mut self.locked_visual
        } else {
            &mut self.preview
        }
    }

    fn advance(&mut self) {
        self.virtual_tail = false;
        self.pending_cut = None;
        self.property = None;
        self.epoch = self.epoch.wrapping_add(1);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Source,
    Visual,
    Preview,
}

fn command(name: &str) -> Option<MarkdownCommand> {
    Some(match name {
        "heading" => MarkdownCommand::Heading(2),
        "bold" => MarkdownCommand::Bold,
        "italic" => MarkdownCommand::Italic,
        "link" => MarkdownCommand::Link,
        "quote" => MarkdownCommand::Quote,
        "bullet" => MarkdownCommand::UnorderedList,
        "ordered" => MarkdownCommand::OrderedList,
        "code" => MarkdownCommand::InlineCode,
        _ => return None,
    })
}

const FORMATS: [&str; 8] = [
    "heading", "bold", "italic", "link", "quote", "bullet", "ordered", "code",
];

fn index(request: &Value, key: &str) -> Result<usize, &'static str> {
    request[key]
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or("Invalid input position")
}

fn point(request: &Value) -> Result<[f32; 2], &'static str> {
    let at = |key| {
        request[key]
            .as_f64()
            .map(|x| x as f32)
            .filter(|x| x.is_finite() && x.abs() < 1.0e8)
            .ok_or("Invalid layout position")
    };
    Ok([at("x")?, at("y")?])
}

fn key_time(request: &Value) -> Result<Duration, &'static str> {
    let at = request["at"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0. && *n <= 1e12)
        .ok_or("Invalid typing timestamp")?;
    Ok(Duration::from_secs_f64(at / 1000.))
}

fn to_raw(editor: &Editor, request: &Value) -> Result<Selection, &'static str> {
    let raw = editor.source();
    let visible = normalized_source(raw);
    let at = |key| {
        utf16_to_byte(&visible, index(request, key)?)
            .and_then(|byte| view_to_source(raw, byte))
            .ok_or("Invalid UTF-16 text field selection")
    };
    Ok(Selection {
        anchor: at("anchor")?,
        focus: at("focus")?,
    })
}

fn rendered(projection: &VisualDocument, editor: &Editor, at: usize) -> Option<TextPosition> {
    projection
        .table_position_at(editor, at)
        .or_else(|| projection.code_position_at(editor, at))
        .or_else(|| projection.position_at(at)?.reader_position(0))
}

fn visual_position(layout: &jade_markdown::Layout, xy: [f32; 2]) -> Option<TextPosition> {
    layout
        .editor_table_cell_hit(xy)
        .or_else(|| layout.editor_code_hit(xy))
        .or_else(|| {
            layout.hit(xy).filter(|pos| {
                layout
                    .block_bounds(pos.block())
                    .is_some_and(|bounds| bounds.contains(&xy[1]))
            })
        })
}

fn source_hit(
    projection: &VisualDocument,
    editor: &Editor,
    at: Option<TextPosition>,
    toward_end: bool,
) -> Option<usize> {
    let affinity = if toward_end {
        CaretAffinity::TowardEnd
    } else {
        CaretAffinity::TowardStart
    };
    match projection
        .resolve_visual_hit(editor, at, affinity)
        .ok()?
        .hit
    {
        VisualHit::Caret {
            source,
            editable: true,
            ..
        } => Some(source.get()),
        _ => None,
    }
}

fn command_context<'a>(
    pane: Pane,
    projection: &'a VisualDocument,
    input: &InputState,
) -> CommandContext<'a> {
    let read = input.is_reader(pane);
    CommandContext {
        pane: if read {
            CommandPane::Preview {
                document: Some(projection),
                selection: input.reader_selection(pane).range(),
            }
        } else if pane == Pane::Visual {
            CommandPane::Visual {
                document: Some(projection),
                displayed_selection: None,
            }
        } else {
            CommandPane::Source
        },
        protected_hit: pane == Pane::Visual && !read && input.blocked,
        composing: false, // The browser proxy prevents mutations until composition finishes.
        clipboard_has_text: false,
    }
}

fn dispatch(
    editor: &mut Editor,
    projection: &VisualDocument,
    input: &InputState,
    pane: Pane,
    action: EditorCommand<'_>,
) -> Result<EditorCommandOutcome, String> {
    editor
        .execute_command(
            &editor.interaction_token(),
            command_context(pane, projection, input),
            action,
        )
        .map_err(|e| e.to_string())
}

fn doc_changed(outcome: EditorCommandOutcome) -> bool {
    matches!(outcome, EditorCommandOutcome::DocumentChanged)
}

fn ordered(a: TextPosition, b: TextPosition) -> (TextPosition, TextPosition) {
    if (a.block(), a.region(), a.utf16_offset()) <= (b.block(), b.region(), b.utf16_offset()) {
        (a, b)
    } else {
        (b, a)
    }
}

fn move_visual(
    editor: &Editor,
    projection: &VisualDocument,
    layout: Option<&jade_markdown::Layout>,
    request: &Value,
) -> Option<usize> {
    let selection = editor.selection();
    let at = selection.focus;
    let forward = request["forward"] == true;
    let kind = request["kind"].as_str().unwrap_or("horizontal");
    if kind == "document" {
        let end = editor.source().len();
        return if forward && projection.trailing_blank_slot(editor, end).is_some() {
            Some(end)
        } else {
            projection.document_edge(forward)
        };
    }
    if kind == "horizontal" {
        if request["extend"] != true && !selection.range().is_empty() {
            return Some(if forward {
                selection.range().end
            } else {
                selection.range().start
            });
        }
        return if request["word"] == true {
            projection.word_position(editor, at, forward)
        } else {
            projection
                .step_table_cell(editor, at, forward)
                .or_else(|| projection.step_code_body(editor, at, forward))
                .or_else(|| projection.step(at, forward))
        };
    }
    let layout = layout?;
    let position = rendered(projection, editor, at)?;
    let caret = layout.selection_caret_line(position, false)?;
    let hit = match kind {
        "vertical" => layout.editor_adjacent_row(position, caret, forward)?,
        "line" => {
            let x = layout
                .editor_table_cell_bounds(position)
                .or_else(|| layout.editor_code_body_bounds(position))
                .map_or(if forward { layout.size()[0] } else { 0. }, |rect| {
                    let inset = (rect.width() * 0.25).min(0.5);
                    if forward {
                        rect.right - inset
                    } else {
                        rect.left + inset
                    }
                });
            visual_position(layout, [x, caret.center_y()])?
        }
        _ => return None,
    };
    source_hit(projection, editor, Some(hit), forward)
}

fn set_source_view(editor: &mut Editor, request: &Value) -> Result<bool, String> {
    let value = request["text"].as_str().ok_or("Invalid source text")?;
    let current = normalized_source(editor.source()).into_owned();
    let position = |key| -> Result<usize, &'static str> {
        utf16_to_byte(value, index(request, key)?).ok_or("Invalid UTF-16 source selection")
    };
    let selected = Selection {
        anchor: position("anchor")?,
        focus: position("focus")?,
    };
    editor
        .apply_source_view(editor.revision(), &current, value, selected)
        .map_err(|e| e.to_string())
}

fn blank_visual_caret(
    layout: &jade_markdown::Layout,
    theme: &jade_markdown::Theme,
    editor: &Editor,
    projection: &VisualDocument,
) -> Option<[f32; 4]> {
    let selection = editor.selection();
    if !selection.range().is_empty()
        || rendered(projection, editor, selection.focus).is_some()
        || !projection.accepts_text(editor)
    {
        return None;
    }
    let x = theme.margin;
    let line = theme.body.size * 1.45;
    let at = selection.focus;
    let next = projection
        .is_detached_blank_line(editor, at)
        .then(|| projection.block_at_source(at))
        .flatten()
        .filter(|&next| {
            projection
                .blank_caret_between_blocks(editor, next)
                .is_some()
        });
    if let Some(next) = next {
        // The empty source line has no glyphs; use the real measured block
        // gap, rather than treating the entire lower page as an input.
        let bottom = layout.block_top(next)?;
        let top = layout.block_bounds(next.checked_sub(1)?)?.end;
        Some([x, (bottom - line).max(top.min(bottom - 7.)), x, bottom])
    } else {
        let row = projection.trailing_blank_slot(editor, at)? as f32;
        let top = layout.content_bottom() + row * line;
        Some([x, top, x, top + line])
    }
}

#[derive(Clone, Copy)]
enum BlankHit {
    Source(usize),
    Tail(usize),
}

fn visual_blank_hit(
    layout: &jade_markdown::Layout,
    theme: &jade_markdown::Theme,
    editor: &Editor,
    projection: &VisualDocument,
    [x, y]: [f32; 2],
) -> Option<BlankHit> {
    let gutter = theme.margin * 0.5;
    if !(gutter..layout.size()[0] - gutter).contains(&x) || y < 0. {
        return None;
    }
    if let Some(first) = layout.block_bounds(0) {
        if y < first.start {
            return source_hit(
                projection,
                editor,
                (VisualPosition { block: 0, utf16: 0 }).reader_position(0),
                false,
            )
            .map(BlankHit::Source);
        }
    }
    let next = layout.block_at(y);
    if let Some(previous) = next
        .checked_sub(1)
        .and_then(|index| layout.block_bounds(index))
    {
        if layout
            .block_top(next)
            .is_some_and(|top| y >= previous.end && y < top)
        {
            return projection
                .blank_caret_between_blocks(editor, next)
                .map(BlankHit::Source);
        }
    }
    // The Web adapter publishes only a completed synchronous Layout.
    if y >= layout.content_bottom() || layout.block_bounds(0).is_none() {
        let end = editor.source().len();
        if projection.trailing_blank_slot(editor, end).is_some() {
            return Some(BlankHit::Source(end));
        }
        return projection
            .visual_trailing_paragraph(editor)
            .map(BlankHit::Tail);
    }
    None
}

fn virtual_tail_line(layout: &jade_markdown::Layout, theme: &jade_markdown::Theme) -> [f32; 4] {
    let x = theme.margin;
    let top = layout.content_bottom();
    [x, top, x, top + theme.body.size * 1.45]
}

fn hover_cursor(state: &State, pane: Pane, xy: [f32; 2]) -> &'static str {
    let (Some(layout), Some((editor, projection))) = (&state.layout, &state.document) else {
        return "default";
    };
    if pane == Pane::Source {
        return "default";
    }
    let reader = state.editor_input.is_reader(pane);
    if let Some((word, _)) = layout.word_at(xy) {
        // Rendered code language badges are not reader text. Link text is
        // ordinary selectable text here: this bridge does not open links.
        let code_title = word.region() == 0
            && layout
                .code_blocks(xy[1]..xy[1] + 1.)
                .any(|code| code.index == word.block());
        if !code_title {
            if reader {
                return "text";
            }
            // Translate only a caret in a region the renderer has already
            // proved is text. Never turn a margin's nearest hit into a cursor.
            let position = visual_position(layout, xy)
                .filter(|hit| hit.block() == word.block() && hit.region() == word.region());
            if source_hit(projection, editor, position, false).is_some() {
                return "text";
            }
        }
        return "default";
    }
    if !reader {
        // A parser-proved empty table cell has no ink but its real cell
        // rectangle is a supported input target.
        if let Some(cell) = layout.editor_table_cell_hit(xy) {
            if layout
                .expanded_selection_at(cell)
                .is_some_and(|(a, b)| a == b)
                && projection.table_source_hit(editor, cell, false).is_some()
            {
                return "text";
            }
        }
        if (xy[0] - state.theme.margin).abs() <= 6.
            && (visual_blank_hit(layout, &state.theme, editor, projection, xy).is_some()
                || blank_visual_caret(layout, &state.theme, editor, projection)
                    .is_some_and(|[_, top, _, bottom]| (top..bottom).contains(&xy[1])))
        {
            return "text";
        }
    }
    "default"
}

fn run(state: &mut State, request: &Value) -> Result<Value, String> {
    let op = request["op"].as_str().ok_or("Invalid editor operation")?;
    let pane = match request["pane"].as_str() {
        Some("source") => Pane::Source,
        Some("visual") => Pane::Visual,
        Some("preview") => Pane::Preview,
        _ => return Err("Invalid editor pane".into()),
    };
    if op == "cursor" {
        return Ok(json!({"cursor": hover_cursor(state, pane, point(request)?)}));
    }
    let input = &mut state.editor_input;
    let (editor, projection) = state.document.as_mut().ok_or("No document")?;
    if op != "state" && request["epoch"].as_u64() != Some(u64::from(input.epoch)) {
        return Err("编辑位置已经变化，请重试。".into());
    }
    let logical = editor.selection();
    let reader = input.is_reader(pane);
    let selected = (op == "geometry" && pane == Pane::Visual && !reader)
        .then(|| projection.rendered_selection(editor).ok().flatten())
        .flatten();
    let locked = input.read_only || pane == Pane::Preview;
    let allowed = !locked && (pane != Pane::Visual || !input.blocked);
    let mut changed = false;
    let mut repaint = false;
    let mut handled = false;
    let mut copy = None;
    let mut geometry = None;
    match op {
        "state" => {}
        "read-surface" => {
            let next = (request["active"] == true && reader).then_some(pane);
            repaint = input.painted_reader != next;
            input.painted_reader = next;
        }
        "select-all" if reader => {
            repaint = input
                .reader_selection_mut(pane)
                .select_all(projection.reader());
        }
        "select-all" if pane == Pane::Visual => {
            dispatch(editor, projection, input, pane, EditorCommand::SelectAll)?;
            input.blocked = false;
            input.advance();
        }
        "clear-selection" if reader => {
            repaint = input.reader_selection_mut(pane).clear();
        }
        "property" if pane == Pane::Visual && !locked => {
            editor.end_typing_group();
            let layout = state.layout.as_ref().ok_or("Skia layout is not ready")?;
            let object = if request["caret"] == true && !input.blocked {
                rendered(projection, editor, logical.focus)
                    .and_then(|pos| PropertyTarget::at(editor, projection, pos, true, true, true))
            } else {
                let xy = point(request)?;
                let is_picture = layout.picture_at(xy).is_some();
                let is_word = layout.word_at(xy).is_some();
                let is_fence = layout.editor_code_hit(xy).is_some();
                visual_position(layout, xy).and_then(|pos| {
                    PropertyTarget::at(
                        editor,
                        projection,
                        pos,
                        is_picture || layout.link_at(xy).is_some(),
                        is_picture || is_word,
                        is_fence,
                    )
                })
            };
            let (target, values) = object.map_or((None, None), |(target, values)| {
                (Some(target), Some(values))
            });
            input.property = target;
            return Ok(json!({"object": values, "epoch": input.epoch}));
        }
        "apply-object" if pane == Pane::Visual && !locked => {
            let target = input
                .property
                .as_ref()
                .ok_or("对象已改变，请重新打开属性。")?;
            changed = target.apply(editor, projection, &request["values"])?;
            input.property = None;
            handled = true;
        }
        "dismiss-object" if pane == Pane::Visual => {
            input.property = None;
        }
        "geometry" => {
            if let Some(layout) = state.layout.as_ref() {
                let visible = request["top"].as_f64().unwrap_or(0.) as f32
                    ..request["bottom"].as_f64().unwrap_or(0.) as f32;
                let selection = selected
                    .filter(|r| !r.is_empty())
                    .map(|selection| {
                        let (from, to) = ordered(selection.anchor, selection.focus);
                        layout
                            .visible_match_rects(&jade_markdown::Match { from, to }, visible)
                            .into_iter()
                            .map(|r| [r.left, r.top, r.right, r.bottom])
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let caret = if pane == Pane::Visual && allowed && input.virtual_tail {
                    Some(virtual_tail_line(layout, &state.theme))
                } else if pane == Pane::Visual && allowed && projection.accepts_text(editor) {
                    let at = logical.focus;
                    rendered(projection, editor, at)
                        .and_then(|pos| layout.selection_caret_line(pos, false))
                        .map(|r| [r.left, r.top, r.right, r.bottom])
                        .or_else(|| blank_visual_caret(layout, &state.theme, editor, projection))
                } else {
                    None
                };
                geometry = Some(json!({ "selection": selection, "caret": caret }));
            }
        }
        "hit" => {
            let layout = state.layout.as_ref().ok_or("Skia layout is not ready")?;
            let xy = point(request)?;
            let extend = request["extend"] == true;
            if reader {
                let selection = input.reader_selection_mut(pane);
                if let Some(focus) = layout.selection_hit(xy) {
                    let anchor = if extend {
                        selection.range().map_or(focus, |r| r.anchor)
                    } else {
                        focus
                    };
                    repaint = selection.set(Some(TextSelection::new(anchor, focus)));
                } else if !extend {
                    repaint = selection.clear();
                }
            } else if pane == Pane::Visual {
                let blank = (!extend)
                    .then(|| visual_blank_hit(layout, &state.theme, editor, projection, xy))
                    .flatten();
                let hit = visual_position(layout, xy);
                let byte = if let Some(BlankHit::Source(at) | BlankHit::Tail(at)) = blank {
                    Some(at)
                } else {
                    let position =
                        hit.or_else(|| extend.then(|| layout.selection_hit(xy)).flatten());
                    source_hit(projection, editor, position, extend)
                };
                editor.end_typing_group();
                if let Some(focus) = byte {
                    editor
                        .set_selection(Selection {
                            anchor: if extend { logical.anchor } else { focus },
                            focus,
                        })
                        .map_err(|e| e.to_string())?;
                }
                input.advance();
                input.virtual_tail = matches!(blank, Some(BlankHit::Tail(_)));
                if byte.is_some() || !extend {
                    input.blocked = byte.is_none();
                }
            }
        }
        "select-word" if pane == Pane::Visual && !reader => {
            let layout = state.layout.as_ref().ok_or("Skia layout is not ready")?;
            if let Some((start, end)) = layout.word_at(point(request)?) {
                let (start, end) = ordered(start, end);
                if let Some((anchor, focus)) = source_hit(projection, editor, Some(start), false)
                    .zip(source_hit(projection, editor, Some(end), true))
                {
                    if anchor < focus {
                        editor
                            .set_selection(Selection { anchor, focus })
                            .map_err(|e| e.to_string())?;
                        input.advance();
                        input.blocked = false;
                        handled = true;
                    }
                }
            }
        }
        "navigate"
            if pane == Pane::Visual
                && !reader
                && (!input.blocked || request["kind"] == "document") =>
        {
            editor.end_typing_group();
            if let Some(focus) = move_visual(editor, projection, state.layout.as_ref(), request) {
                editor
                    .set_selection(Selection {
                        anchor: if request["extend"] == true {
                            logical.anchor
                        } else {
                            focus
                        },
                        focus,
                    })
                    .map_err(|e| e.to_string())?;
                input.advance();
                input.blocked = false;
                handled = true;
            }
        }
        "tab-table" if pane == Pane::Visual && allowed => {
            let backward = request["backward"] == true;
            handled = projection
                .tab_table_cell(editor, backward)
                .map_err(|e| e.to_string())?;
            if !handled {
                if let Some(byte) = projection.table_exit_position(editor, logical.focus, backward)
                {
                    editor
                        .set_selection(Selection::caret(byte))
                        .map_err(|e| e.to_string())?;
                    handled = true;
                }
            }
            if handled {
                input.advance();
            }
        }
        "select-source" if pane == Pane::Source => {
            let selection = to_raw(editor, request)?;
            if selection != logical {
                editor.set_selection(selection).map_err(|e| e.to_string())?;
                input.advance();
            }
        }
        "finish-typing" if !reader => editor.end_typing_group(),
        "open-visual" if pane == Pane::Visual => {
            editor.end_typing_group();
            input.blocked = false;
            input.advance();
        }
        "lock" if pane != Pane::Preview => {
            input.read_only = request["value"] == true;
            editor.set_read_only(input.read_only);
            input.advance();
        }
        "copy" if reader => {
            let text = input
                .reader_selection(pane)
                .selected_text(projection.reader());
            if !text.is_empty() {
                copy = Some(text);
            }
        }
        "copy" => {
            if let EditorCommandOutcome::CopyText(text) =
                dispatch(editor, projection, input, pane, EditorCommand::Copy)?
            {
                copy = Some(text);
            }
        }
        "prepare-cut" if pane == Pane::Visual && allowed => {
            input.pending_cut = None;
            if let EditorCommandOutcome::CutPrepared(cut) =
                dispatch(editor, projection, input, pane, EditorCommand::PrepareCut)?
            {
                copy = Some(cut.text().to_owned());
                input.pending_cut = Some(cut);
            }
        }
        "commit-cut" if pane == Pane::Visual && allowed => {
            if let Some(cut) = input.pending_cut.take() {
                changed = editor.commit_cut(cut).map_err(|e| e.to_string())?;
            }
        }
        "undo" | "redo" if !locked => {
            changed = doc_changed(dispatch(
                editor,
                projection,
                input,
                pane,
                if op == "undo" {
                    EditorCommand::Undo
                } else {
                    EditorCommand::Redo
                },
            )?);
        }
        "source" if pane == Pane::Source && allowed => changed = set_source_view(editor, request)?,
        "source-type" if pane == Pane::Source && allowed => {
            let text = request["text"].as_str().ok_or("Invalid source input")?;
            let target = to_raw(editor, request)?;
            if target != logical {
                editor.set_selection(target).map_err(|e| e.to_string())?;
            }
            changed = doc_changed(dispatch(
                editor,
                projection,
                input,
                pane,
                EditorCommand::Type {
                    text,
                    at: key_time(request)?,
                },
            )?);
        }
        "insert" | "type" | "paste" | "ime" if pane == Pane::Visual && allowed => {
            let text = request["text"].as_str().ok_or("Invalid Visual input")?;
            if input.virtual_tail {
                changed = projection
                    .insert_visual_trailing_paragraph(editor, text)
                    .map_err(|e| e.to_string())?;
            } else if op == "ime" {
                changed = doc_changed(editor.with_edit_cause(EditCause::ImeCommit, |editor| {
                    dispatch(editor, projection, input, pane, EditorCommand::Insert(text))
                })?);
            } else {
                let command = match op {
                    "type" => EditorCommand::Type {
                        text,
                        at: key_time(request)?,
                    },
                    "paste" => EditorCommand::Paste(text),
                    _ => EditorCommand::Insert(text),
                };
                changed = doc_changed(dispatch(editor, projection, input, pane, command)?);
            }
        }
        "enter" if pane == Pane::Visual && allowed => {
            changed = if input.virtual_tail {
                projection
                    .insert_visual_trailing_paragraph(editor, "\n")
                    .map_err(|e| e.to_string())?
            } else {
                let input_kind = if request["soft"] == true {
                    VisualInput::SoftBreak
                } else {
                    VisualInput::Enter
                };
                doc_changed(dispatch(
                    editor,
                    projection,
                    input,
                    pane,
                    EditorCommand::VisualInput(input_kind),
                )?)
            };
        }
        "delete" if pane == Pane::Visual && allowed && !input.virtual_tail => {
            let forward = request["forward"] == true;
            changed = if request["word"] == true {
                projection
                    .delete_word(editor, forward)
                    .map_err(|e| e.to_string())?
            } else {
                let command = if forward {
                    EditorCommand::Delete { forward }
                } else {
                    EditorCommand::VisualInput(VisualInput::Backspace)
                };
                doc_changed(dispatch(editor, projection, input, pane, command)?)
            };
        }
        "format" if allowed && !(pane == Pane::Visual && input.virtual_tail) => {
            let command = request["command"]
                .as_str()
                .and_then(command)
                .ok_or("Unknown format")?;
            if pane == Pane::Source {
                editor
                    .set_selection(to_raw(editor, request)?)
                    .map_err(|e| e.to_string())?;
            }
            match dispatch(
                editor,
                projection,
                input,
                pane,
                EditorCommand::Format(command),
            )? {
                EditorCommandOutcome::DocumentChanged => changed = true,
                EditorCommandOutcome::PendingFormatChanged(_)
                | EditorCommandOutcome::SelectionChanged(_) => {
                    handled = true;
                    input.advance();
                }
                _ => {}
            }
        }
        _ => return Err("此区域不可编辑。可切到源码修改。".into()),
    }
    if changed {
        *projection = VisualDocument::new(editor, input.options);
        state.layout = None;
        input.preview.clear();
        input.locked_visual.clear();
        input.blocked = false;
        input.advance();
    }
    if let Some(geometry) = geometry {
        return Ok(json!({"geometry": geometry, "epoch": input.epoch}));
    }
    if op == "geometry" {
        return Ok(json!({"geometry": null, "epoch": input.epoch}));
    }
    // Pointer movement and toolbar status do not serialize the entire document.
    let raw = editor.source();
    let has_source = changed || op == "state" || op == "source";
    let selection = if has_source || op == "select-source" {
        let visible = normalized_source(raw);
        let at = |at| source_to_view(raw, at).and_then(|p| byte_to_utf16(&visible, p));
        Some([
            at(editor.selection().anchor).ok_or("Invalid source anchor")?,
            at(editor.selection().focus).ok_or("Invalid source focus")?,
        ])
    } else {
        None
    };
    let locked = input.read_only || pane == Pane::Preview;
    let accepts_visual = pane == Pane::Visual
        && !input.blocked
        && (input.virtual_tail || projection.accepts_text(editor));
    let format = if locked || pane == Pane::Visual && (!accepts_visual || input.virtual_tail) {
        Vec::new()
    } else {
        let context = command_context(pane, projection, input);
        FORMATS
            .into_iter()
            .filter(|name| command(name).is_some_and(|item| context.format_available(editor, item)))
            .collect()
    };
    Ok(
        json!({"epoch": input.epoch, "revision": editor.revision(), "changed": changed,
        "raw": has_source.then_some(raw), "selection": selection,
        "readOnly": input.read_only, "canUndo": !locked && editor.can_undo(),
        "canRedo": !locked && editor.can_redo(), "canType": !locked && accepts_visual,
        "blocked": input.blocked, "formats": format, "copy": copy, "handled": handled, "repaint": repaint,
        "table": accepts_visual && projection.table_position_at(editor, editor.selection().focus).is_some(),
        "code": accepts_visual && projection.code_position_at(editor, editor.selection().focus).is_some()}),
    )
}

#[no_mangle]
pub extern "C" fn jade_editor(len: usize) -> *const u8 {
    STATE.with_borrow_mut(|state| {
        let request = state
            .input
            .get(..len)
            .ok_or("Invalid request length")
            .and_then(|bytes| {
                serde_json::from_slice::<Value>(bytes).map_err(|_| "Invalid editor request")
            });
        let result = match request {
            Ok(request) => run(state, &request),
            Err(error) => Err(error.to_owned()),
        };
        state.editor_input.exposed = serde_json::to_vec(
            &result
                .unwrap_or_else(|error| json!({"error": error, "epoch": state.editor_input.epoch})),
        )
        .unwrap_or_default();
        state.editor_input.exposed.as_ptr()
    })
}

#[no_mangle]
pub extern "C" fn jade_editor_len() -> usize {
    STATE.with_borrow(|state| state.editor_input.exposed.len())
}
