//! Exact source editing for GFM cells and explicitly authored table structure.
use super::*;
use crate::core::table::{Table, TableSourceRow};
use std::time::Duration;

const MAX_ROW_BYTES: usize = 16 * 1024;

struct Cell<'a> {
    block: usize,
    row: usize,
    column: usize,
    columns: usize,
    raw: Range<usize>,
    content: Range<usize>,
    text: &'a str,
}

impl Cell<'_> {
    fn contains(&self, at: usize) -> bool {
        (self.content.start..=self.raw.end).contains(&at)
    }

    fn position(&self, at: usize) -> Option<TextPosition> {
        self.contains(at).then_some(())?;
        let byte = at.min(self.content.end) - self.content.start;
        (snap_grapheme(self.text, byte, false)? == byte).then_some(TextPosition {
            block: self.block,
            cell: self
                .row
                .checked_mul(self.columns)?
                .checked_add(self.column)?,
            offset: byte_to_utf16(self.text, byte)?,
        })
    }
}

impl VisualDocument {
    pub(super) fn table_source_target(&self, editor: &Editor, pos: TextPosition) -> Option<VisualSourceTarget> {
        let (table, rows) = self.markdown_table(pos.block())?;
        let columns = table.align.len().max(1);
        let row = rows.get(pos.region() / columns)?;
        let base = editor.editable_start();
        let (local, kind) = match row.cells.get(pos.region() % columns)?.as_ref() {
            Some(cell) => (&cell.raw, VisualSourceTargetKind::TableCell),
            None => (&row.raw, VisualSourceTargetKind::Block),
        };
        let range = base + local.start..base + local.end;
        let caret = self.table_source_hit(editor, pos, false).unwrap_or(range.start);
        Some(VisualSourceTarget { range, kind, caret })
    }

    fn markdown_table(&self, block: usize) -> Option<(&Table, &[TableSourceRow])> {
        let ReaderBlock::Table(table) = self.doc.nodes.get(block)? else {
            return None;
        };
        Some((table, table.source_rows.as_deref()?))
    }

    fn mapped_cell<'a>(
        &self,
        editor: &'a Editor,
        block: usize,
        row: usize,
        column: usize,
    ) -> Option<Cell<'a>> {
        let (table, rows) = self.markdown_table(block)?;
        let row_source = rows.get(row)?;
        let cell_source = row_source.cells.get(column)?.as_ref()?;
        if !cell_source.plain || row_source.raw.len() > MAX_ROW_BYTES {
            return None;
        }
        let base = editor.editable_start();
        let raw = base + cell_source.raw.start..base + cell_source.raw.end;
        let value = editor.source().get(raw.clone())?;
        let text = value.trim();
        let start = raw.start + value.len() - value.trim_start().len();
        if value.contains(['\r', '\n', '\0', '\\', '|'])
            || (!text.is_empty()
                && table
                    .rows
                    .get(row)?
                    .get(column)?
                    .block(self.doc.options)
                    .display_text()
                    .as_ref()
                    != text)
        {
            return None;
        }
        Some(Cell {
            block,
            row,
            column,
            columns: table.align.len(),
            raw,
            content: start..start + text.len(),
            text,
        })
    }

    fn cell_at_byte<'a>(&self, editor: &'a Editor, byte: usize) -> Option<Cell<'a>> {
        let block = self.block_at_source(byte)?;
        let (_, rows) = self.markdown_table(block)?;
        let local = byte.checked_sub(editor.editable_start())?;
        let row = rows
            .partition_point(|r| r.raw.start <= local)
            .checked_sub(1)?;
        let column = rows.get(row)?.cells.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|c| (c.raw.start..=c.raw.end).contains(&local))
        })?;
        self.mapped_cell(editor, block, row, column)
            .filter(|c| c.contains(byte))
    }

    fn selected_cell<'a>(&self, editor: &'a Editor, range: &Range<usize>) -> Option<Cell<'a>> {
        let cell = self.cell_at_byte(editor, range.start)?;
        cell.position(range.start)?;
        cell.position(range.end)?;
        (range.is_empty() || range.end <= cell.content.end).then_some(cell)
    }

    /// Map a document-relative renderer cell hit to its editable raw caret.
    /// HTML, implicit or formatted cells return `None` rather than guessing.
    pub fn table_source_hit(
        &self,
        editor: &Editor,
        position: TextPosition,
        toward_end: bool,
    ) -> Option<usize> {
        self.check(editor).ok()?;
        let (table, _) = self.markdown_table(position.block())?;
        let columns = table.align.len().max(1);
        let cell = self.mapped_cell(
            editor,
            position.block(),
            position.region() / columns,
            position.region() % columns,
        )?;
        let offset = grapheme_at_utf16(cell.text, position.utf16_offset(), toward_end)?;
        Some(cell.content.start + offset)
    }

    /// Map an editable raw caret into the renderer's row-major cell/UTF-16 coordinates.
    pub fn table_position_at(&self, editor: &Editor, byte: usize) -> Option<TextPosition> {
        self.check(editor).ok()?;
        editor.source().is_char_boundary(byte).then_some(())?;
        self.cell_at_byte(editor, byte)?.position(byte)
    }

    /// Move one grapheme within a plain cell. Tab, not an arrow, crosses cells.
    pub fn step_table_cell(&self, editor: &Editor, byte: usize, forward: bool) -> Option<usize> {
        self.table_position_at(editor, byte)?;
        let cell = self.cell_at_byte(editor, byte)?;
        let full = editor.source().get(cell.content.start..cell.raw.end)?;
        if forward && byte >= cell.content.end {
            return None;
        }
        adjacent_grapheme(full, byte - cell.content.start, forward)
            .map(|offset| cell.content.start + offset)
    }

    /// Tab selects the next safe cell's content, skipping unsafe cells. Returns
    /// false at an edge so the host can leave the table; no rows are created.
    pub fn tab_table_cell(&self, editor: &mut Editor, backward: bool) -> Result<bool, EditError> {
        self.check(editor)?;
        let Some(current) = self.cell_at_byte(editor, editor.selection().focus) else {
            return Ok(false);
        };
        let (table, rows) = self
            .markdown_table(current.block)
            .ok_or(EditError::Unsupported)?;
        let here = current.row * current.columns + current.column;
        let end = rows
            .len()
            .checked_mul(table.align.len())
            .ok_or(EditError::Unsupported)?;
        let next = |index| {
            let cell = self.mapped_cell(
                editor,
                current.block,
                index / current.columns,
                index % current.columns,
            )?;
            Some(Selection {
                anchor: cell.content.start,
                focus: cell.content.end,
            })
        };
        let target = if backward {
            (0..here).rev().find_map(next)
        } else {
            (here + 1..end).find_map(next)
        };
        let Some(selection) = target else {
            return Ok(false);
        };
        editor.set_selection(selection)?;
        Ok(true)
    }

    /// An immediate neighbouring ordinary editable block at a Tab boundary.
    pub fn table_exit_position(
        &self,
        editor: &Editor,
        byte: usize,
        backward: bool,
    ) -> Option<usize> {
        self.check(editor).ok()?;
        let cell = self.cell_at_byte(editor, byte)?;
        let block = if backward {
            cell.block.checked_sub(1)?
        } else {
            cell.block.checked_add(1)?
        };
        let map = self.blocks.get(block)?.map.as_ref()?;
        if backward {
            Some(map.terminal.end)
        } else {
            Some(map.pieces.first()?.raw.start)
        }
    }

    pub(super) fn table_accepts_range(&self, editor: &Editor, range: &Range<usize>) -> bool {
        self.selected_cell(editor, range).is_some()
    }

    pub(super) fn table_word_range(&self, editor: &Editor, at: usize) -> Option<Range<usize>> {
        let cell = self.cell_at_byte(editor, at)?;
        cell.position(at)?;
        (at <= cell.content.end).then_some(cell.content)
    }

    pub(super) fn insert_table_text(
        &self,
        editor: &mut Editor,
        text: &str,
        typed_at: Option<Duration>,
    ) -> Option<Result<bool, EditError>> {
        let range = editor.selection().range();
        let cell = self.selected_cell(editor, &range)?;
        let checked = self.validate_cell_edit(editor, &cell, &range, text);
        Some(checked.and_then(|()| {
            let after = Selection::caret(range.start + text.len());
            if let Some(now) = typed_at.filter(|_| range.is_empty()) {
                editor.replace_typed(self.revision, range, text, after, now)
            } else {
                editor.replace(self.revision, range, text, after)
            }
        }))
    }

    pub(super) fn table_cut_range(
        &self,
        editor: &Editor,
        range: &Range<usize>,
    ) -> Option<Result<Range<usize>, EditError>> {
        let cell = self.selected_cell(editor, range)?;
        Some(
            self.validate_cell_edit(editor, &cell, range, "")
                .map(|()| range.clone()),
        )
    }

    pub(super) fn delete_table_grapheme(
        &self,
        editor: &mut Editor,
        forward: bool,
    ) -> Option<Result<bool, EditError>> {
        let at = editor.selection().focus;
        let cell = self.cell_at_byte(editor, at)?;
        let Some(next) = self.step_table_cell(editor, at, forward) else {
            return Some(Ok(false));
        };
        let range = at.min(next)..at.max(next);
        let checked = self.validate_cell_edit(editor, &cell, &range, "");
        Some(checked.and_then(|()| {
            let after = Selection::caret(range.start);
            editor.replace(self.revision, range, "", after)
        }))
    }

    fn validate_cell_edit(
        &self,
        editor: &Editor,
        cell: &Cell<'_>,
        range: &Range<usize>,
        text: &str,
    ) -> Result<(), EditError> {
        // Neither a pipe, EOL nor a raw escape can safely change table structure.
        if text.contains(['|', '\\', '\r', '\n', '\0', '\t']) {
            return Err(EditError::Unsupported);
        }
        let (_, rows) = self
            .markdown_table(cell.block)
            .ok_or(EditError::Unsupported)?;
        let row = &rows[cell.row];
        let start = editor.editable_start() + row.raw.start;
        let end = editor.editable_start() + row.raw.end;
        let new_size = end - start - range.len() + text.len();
        if new_size > MAX_ROW_BYTES {
            return Err(EditError::Unsupported);
        }
        let mut edited = editor.source()[start..end].to_owned();
        edited.replace_range(range.start - start..range.end - start, text);

        // Authoritative row reparse also catches an edge column disappearing
        // when its content is removed from a row with no outer pipe.
        let separator = format!("{} |\n", "| ---".repeat(cell.columns));
        let (probe, prefix, probe_row) = if cell.row == 0 {
            let probe = format!("{}\n{separator}", edited.trim_end_matches(['\r', '\n']));
            (probe, 0, 0)
        } else {
            let head = format!("{} |\n{separator}", "| a".repeat(cell.columns));
            let prefix = head.len();
            (head + &edited, prefix, 1)
        };
        let (parsed, _) = ReaderDocument::parse_with_origins(&probe, self.doc.options);
        let [ReaderBlock::Table(table)] = parsed.nodes.as_slice() else {
            return Err(EditError::Unsupported);
        };
        if table.align.len() != cell.columns || table.rows.len() != probe_row + 1 {
            return Err(EditError::Unsupported);
        }
        let candidate = table
            .source_rows
            .as_ref()
            .and_then(|rows| rows.get(probe_row))
            .ok_or(EditError::Unsupported)?;
        if candidate.cells.len() != row.cells.len() {
            return Err(EditError::Unsupported);
        }
        for (column, (before, after)) in row.cells.iter().zip(&candidate.cells).enumerate() {
            match (before, after) {
                (None, None) => {}
                (Some(before), Some(after)) => {
                    let is_target = column == cell.column;
                    let expected_start = prefix + before.raw.start - row.raw.start;
                    let expected_end = prefix + before.raw.end - row.raw.start;
                    let shift = |at| at - range.len() + text.len();
                    let expected = if is_target {
                        expected_start..shift(expected_end)
                    } else if column < cell.column {
                        expected_start..expected_end
                    } else {
                        shift(expected_start)..shift(expected_end)
                    };
                    if expected != after.raw || (is_target && !after.plain) {
                        return Err(EditError::Unsupported);
                    }
                    if is_target
                        && table.rows[probe_row][column]
                            .block(self.doc.options)
                            .display_text()
                            .as_ref()
                            != probe[after.raw.clone()].trim()
                    {
                        return Err(EditError::Unsupported);
                    }
                }
                _ => return Err(EditError::Unsupported),
            }
        }
        Ok(())
    }
}

/// A structural operation on an explicitly authored, rectangular GFM table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisualTableEdit {
    InsertRowAbove,
    InsertRowBelow,
    DeleteRow,
    InsertColumnLeft,
    InsertColumnRight,
    DeleteColumn,
}

const MAX_TABLE_EDIT_BYTES: usize = 64 * 1024;

struct TableEditPlan {
    range: Range<usize>,
    replacement: String,
    caret: usize,
}

/// Identify the authored cell slots between outer pipes, without changing
/// existing cell spelling, spacing or escapes. GFM's parser independently
/// confirms these slots (including escaped pipes) before and after the edit.
fn table_slots(line: &str) -> Option<Vec<Range<usize>>> {
    let trimmed = line.trim_end_matches([' ', '\t']);
    let indent = trimmed.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 || trimmed.as_bytes().get(indent) != Some(&b'|') {
        return None;
    }
    let mut start = indent + 1;
    let mut slots = Vec::new();
    for (i, b) in trimmed.bytes().enumerate().skip(start) {
        if b == b'|' && trimmed.as_bytes().get(i - 1) != Some(&b'\\') {
            slots.push(start..i);
            start = i + 1;
        }
    }
    (!slots.is_empty() && start == trimmed.len()).then_some(slots)
}

fn table_rows_agree(raw: &str, table: &Table, rows: &[TableSourceRow]) -> Option<()> {
    if rows.len() != table.rows.len() {
        return None;
    }
    for row in rows {
        let line = raw.get(row.raw.clone())?.trim_end_matches(['\r', '\n']);
        let slots = table_slots(line)?;
        if slots.len() != table.align.len() || row.cells.len() != slots.len() {
            return None;
        }
        for (slot, parsed) in slots.iter().zip(&row.cells) {
            let authored = &line[slot.clone()];
            let parsed = parsed.as_ref()?;
            let trimmed_start = slot.start + authored.len() - authored.trim_start().len();
            let trimmed_end = trimmed_start + authored.trim().len();
            let span = parsed.raw.start.checked_sub(row.raw.start)?
                ..parsed.raw.end.checked_sub(row.raw.start)?;
            // Parsed spans may own surrounding spaces, particularly an empty
            // explicit cell. They must never own any part of another slot.
            if span.start < slot.start || span.end > slot.end
                || (!authored.trim().is_empty()
                    && (span.start > trimmed_start || span.end < trimmed_end))
            {
                return None;
            }
        }
    }
    Some(())
}

impl VisualDocument {
    /// Whether a host can present the given structural action as enabled.
    /// The hit is in current document-relative renderer cell coordinates.
    pub fn can_apply_table_edit(
        &self,
        editor: &Editor,
        at: TextPosition,
        action: VisualTableEdit,
    ) -> bool {
        self.plan_table_edit(editor, at, action).is_ok()
    }

    /// Apply one structural table edit as one undo step and move the caret to
    /// the new cell or the nearest remaining editable cell. Invalid/unsupported
    /// operations leave every source byte, revision and selection unchanged.
    /// Hosts must gate read-only panes and rebuild the projection after editing.
    pub fn apply_table_edit(
        &self,
        editor: &mut Editor,
        at: TextPosition,
        action: VisualTableEdit,
    ) -> Result<bool, EditError> {
        let plan = self.plan_table_edit(editor, at, action)?;
        editor.with_edit_cause(crate::editor::EditCause::Structure, |editor| {
            editor.replace(
                self.revision,
                plan.range,
                &plan.replacement,
                Selection::caret(plan.caret),
            )
        })
    }

    fn plan_table_edit(
        &self,
        editor: &Editor,
        at: TextPosition,
        action: VisualTableEdit,
    ) -> Result<TableEditPlan, EditError> {
        self.check(editor)?;
        self.build_table_edit(editor, at, action).ok_or(EditError::Unsupported)
    }

    fn build_table_edit(
        &self,
        editor: &Editor,
        at: TextPosition,
        action: VisualTableEdit,
    ) -> Option<TableEditPlan> {
        use VisualTableEdit::*;
        use pulldown_cmark::Alignment;
        let (table, rows) = self.markdown_table(at.block())?;
        let mut columns = table.align.len();
        if columns == 0 {
            return None;
        }
        let mut row = at.region() / columns;
        let mut column = at.region() % columns;
        rows.get(row)?;
        let base = editor.editable_start();
        let range = self.blocks.get(at.block())?.origin.clone();
        let source = editor.source();
        let original = source.get(range.clone())?;
        if range.len() > MAX_TABLE_EDIT_BYTES || range.start < base {
            return None;
        }

        // Reparse only this bounded table. This excludes HTML, ragged/implicit
        // rows, extra authored columns, and tables split by surrounding syntax.
        let (baseline, spans) = ReaderDocument::parse_with_origins(original, self.doc.options);
        let [ReaderBlock::Table(parsed)] = baseline.nodes.as_slice() else { return None; };
        if spans.as_slice() != [0..original.len()]
            || parsed.align != table.align
            || parsed.rows.len() != rows.len()
        {
            return None;
        }
        table_rows_agree(original, parsed, parsed.source_rows.as_deref()?)?;

        let mut lines: Vec<String> = original.split_inclusive('\n').map(str::to_owned).collect();
        if lines.len() != rows.len() + 1 || lines.iter().any(|line|
            line.len() > MAX_ROW_BYTES || line.trim_end_matches(['\r', '\n']).contains('\r')
        ) {
            return None;
        }
        let sep = table_slots(lines[1].trim_end_matches(['\r', '\n']))?;
        if sep.len() != columns {
            return None;
        }
        let mut alignment = table.align.clone();
        let table_line = |row| if row == 0 { 0 } else { row + 1 };
        match action {
            InsertRowAbove | InsertRowBelow => {
                if row == 0 && action == InsertRowAbove {
                    return None;
                }
                if action == InsertRowBelow {
                    row += 1;
                }
                let at_line = table_line(row);
                let mut added = format!("{}|", "|  ".repeat(columns));
                let eol = preferred_eol(source, range.start + lines[..at_line].iter().map(String::len).sum::<usize>());
                if at_line == lines.len() && !lines[at_line - 1].ends_with('\n') {
                    lines[at_line - 1].push_str(eol);
                } else {
                    added.push_str(eol);
                }
                lines.insert(at_line, added);
            }
            DeleteRow => {
                if row == 0 {
                    return None;
                }
                lines.remove(table_line(row));
                row = row.min(lines.len() - 2);
            }
            InsertColumnLeft | InsertColumnRight | DeleteColumn => {
                if (action == DeleteColumn && columns <= 1)
                    || (action != DeleteColumn && columns >= 256)
                {
                    return None;
                }
                if action == InsertColumnRight {
                    column += 1;
                }
                for (line_no, line) in lines.iter_mut().enumerate() {
                    let slots = table_slots(line.trim_end_matches(['\r', '\n']))?;
                    if slots.len() != columns {
                        return None;
                    }
                    if action == DeleteColumn {
                        let cut = &slots[column];
                        line.replace_range(cut.start..cut.end + 1, "");
                    } else {
                        let at = slots.get(column).map_or_else(|| slots.last().unwrap().end + 1, |slot| slot.start);
                        line.insert_str(at, if line_no == 1 { " --- |" } else { "  |" });
                    }
                }
                if action == DeleteColumn {
                    alignment.remove(column);
                    columns -= 1;
                    column = column.min(columns - 1);
                } else {
                    alignment.insert(column, Alignment::None);
                    columns += 1;
                }
            }
        }
        if lines.iter().any(|line| line.len() > MAX_ROW_BYTES) {
            return None;
        }
        let replacement = lines.concat();
        if replacement.len() > MAX_TABLE_EDIT_BYTES {
            return None;
        }
        let (new, spans) = ReaderDocument::parse_with_origins(&replacement, self.doc.options);
        let [ReaderBlock::Table(candidate)] = new.nodes.as_slice() else { return None; };
        let found = candidate.source_rows.as_deref()?;
        if spans.as_slice() != [0..replacement.len()]
            || candidate.align != alignment
            || candidate.rows.len() + 1 != lines.len()
        {
            return None;
        }
        table_rows_agree(&replacement, candidate, found)?;

        let linear = row.checked_mul(columns)?.checked_add(column)?;
        let caret = (linear..found.len() * columns)
            .chain((0..linear).rev())
            .find_map(|i| {
                let cell = found.get(i / columns)?.cells.get(i % columns)?.as_ref()?;
                let value = replacement.get(cell.raw.clone())?;
                (cell.plain && !value.contains(['\\', '|', '\0'])).then_some(
                    cell.raw.start + (value.len() - value.trim_start().len()),
                )
            })?;
        Some(TableEditPlan { caret: range.start + caret, range, replacement })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::ClipboardSurface;

    const DOCUMENT: &str = "\u{feff}| Name | Value |\r\n| :--- | ---: |\r\n| 甲😀乙 | **bold** |\r\n|  | Tail |\r\n\r\nNext\r\n";

    fn visual(editor: &Editor) -> VisualDocument {
        VisualDocument::new(editor, ParseOptions::default())
    }

    fn position(cell: usize, offset: usize) -> TextPosition {
        TextPosition {
            block: 0,
            cell,
            offset,
        }
    }

    #[test]
    fn structural_table_edits_preserve_alignment_rich_cells_crlf_bom_and_undo() {
        let original = "\u{feff}| Name | Value |\r\n| :--- | ---: |\r\n| Foo | **bold** |\r\n\r\nAfter\r\n";
        let mut editor = Editor::new(original.into());
        let projection = visual(&editor);
        assert!(projection.can_apply_table_edit(&editor, position(2, 0), VisualTableEdit::InsertColumnRight));
        assert_eq!(projection.apply_table_edit(&mut editor, position(2, 0), VisualTableEdit::InsertColumnRight), Ok(true));
        assert_eq!(editor.source(), "\u{feff}| Name |  | Value |\r\n| :--- | --- | ---: |\r\n| Foo |  | **bold** |\r\n\r\nAfter\r\n");
        assert!(visual(&editor).table_position_at(&editor, editor.selection().focus).is_some());
        assert!(projection.apply_table_edit(&mut editor, position(2, 0), VisualTableEdit::DeleteColumn).is_err());
        let projection = visual(&editor);
        assert_eq!(projection.apply_table_edit(&mut editor, position(4, 0), VisualTableEdit::DeleteColumn), Ok(true));
        assert_eq!(editor.source(), original);
        assert!(editor.undo() && editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn structural_table_rows_preserve_separator_and_eof_and_refuse_header_deletion() {
        let original = "| A | B |\n| --- | :---: |\n| foo | bar |";
        let mut editor = Editor::new(original.into());
        let p = visual(&editor);
        assert!(!p.can_apply_table_edit(&editor, position(0, 0), VisualTableEdit::DeleteRow));
        assert_eq!(p.apply_table_edit(&mut editor, position(0, 0), VisualTableEdit::InsertRowAbove), Err(EditError::Unsupported));
        assert_eq!(p.apply_table_edit(&mut editor, position(2, 0), VisualTableEdit::InsertRowBelow), Ok(true));
        assert_eq!(editor.source(), "| A | B |\n| --- | :---: |\n| foo | bar |\n|  |  |");
        let p = visual(&editor);
        assert_eq!(p.apply_table_edit(&mut editor, position(2, 0), VisualTableEdit::DeleteRow), Ok(true));
        assert_eq!(editor.source(), "| A | B |\n| --- | :---: |\n|  |  |");
        assert!(editor.undo() && editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn structural_table_edit_after_other_blocks_preserves_escaped_pipes_and_spacing() {
        let original = "# Before\r\n\r\n | H | I | \r\n | --- | --- | \r\n |   a\\|b   | c | \r\n\r\nAfter";
        let mut editor = Editor::new(original.into());
        let p = visual(&editor);
        let at = TextPosition { block: 1, cell: 3, offset: 0 };
        assert_eq!(p.apply_table_edit(&mut editor, at, VisualTableEdit::InsertRowAbove), Ok(true));
        assert_eq!(editor.source(), original.replace(" |   a", "|  |  |\r\n |   a"));
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn structural_table_edits_refuse_ragged_implicit_and_last_column_without_changes() {
        for source in ["| A | B |\n| --- | --- |\n| Missing |\n", "| A |\n| --- |\n| B |\n"] {
            let mut editor = Editor::new(source.into());
            let selection = editor.selection();
            let p = visual(&editor);
            assert_eq!(p.apply_table_edit(&mut editor, position(0, 0), VisualTableEdit::DeleteColumn), Err(EditError::Unsupported));
            assert_eq!(editor.source(), source);
            assert_eq!(editor.selection(), selection);
            assert!(!editor.undo());
        }
    }

    #[test]
    fn table_caret_uses_exact_source_cells_and_graphemes() {
        let mut editor = Editor::new(DOCUMENT.into());
        let doc = visual(&editor);
        let emoji_left = DOCUMENT.find('😀').unwrap();
        let emoji_right = emoji_left + '😀'.len_utf8();
        assert_eq!(
            doc.table_source_hit(&editor, position(2, 2), false),
            Some(emoji_left)
        );
        assert_eq!(
            doc.table_source_hit(&editor, position(2, 2), true),
            Some(emoji_right)
        );
        assert_eq!(
            doc.table_position_at(&editor, emoji_right),
            Some(position(2, 3))
        );
        assert_eq!(doc.table_source_hit(&editor, position(3, 0), false), None);
        assert_eq!(
            doc.table_source_hit(&editor, position(usize::MAX, 0), false),
            None
        );
        editor.set_selection(Selection::caret(emoji_right)).unwrap();
        assert_eq!(
            doc.apply_visual_input(&mut editor, VisualInput::Backspace),
            Ok(true)
        );
        assert_eq!(editor.source(), DOCUMENT.replace('😀', ""));
        assert_eq!(
            doc.table_position_at(&editor, emoji_left),
            None,
            "stale projection"
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), DOCUMENT);
    }

    #[test]
    fn tab_skips_protected_cells_and_edits_an_explicit_empty_cell() {
        let mut editor = Editor::new(DOCUMENT.into());
        let doc = visual(&editor);
        let first = doc.table_source_hit(&editor, position(2, 0), true).unwrap();
        editor.set_selection(Selection::caret(first)).unwrap();
        assert_eq!(doc.tab_table_cell(&mut editor, false), Ok(true));
        let empty = editor.selection();
        assert!(empty.range().is_empty());
        assert_eq!(
            doc.table_position_at(&editor, empty.focus),
            Some(position(4, 0))
        );
        assert_eq!(doc.insert(&mut editor, "中文"), Ok(true));
        assert_eq!(
            editor.source(),
            DOCUMENT.replace("|  | Tail", "|  中文| Tail")
        );
        assert!(editor.undo());
        assert_eq!(editor.selection(), empty);
        let doc = visual(&editor);
        assert_eq!(doc.tab_table_cell(&mut editor, true), Ok(true));
        assert_eq!(&editor.source()[editor.selection().range()], "甲😀乙");
        assert_eq!(doc.tab_table_cell(&mut editor, false), Ok(true));
        assert_eq!(doc.tab_table_cell(&mut editor, false), Ok(true));
        assert_eq!(&editor.source()[editor.selection().range()], "Tail");
        assert_eq!(doc.tab_table_cell(&mut editor, false), Ok(false));
        assert_eq!(
            doc.table_exit_position(&editor, editor.selection().focus, false),
            DOCUMENT.find("Next")
        );
    }

    #[test]
    fn table_edits_cannot_change_columns_add_rows_or_reformat_the_cell() {
        let mut editor = Editor::new("| A | B |\n| :--- | ---: |\na | b\n| c | d |\n".into());
        let original = editor.source().to_owned();
        let doc = visual(&editor);
        let at = doc
            .table_source_hit(&editor, position(2, 0), false)
            .unwrap();
        editor
            .set_selection(Selection {
                anchor: at,
                focus: at + 1,
            })
            .unwrap();
        let saved = editor.state();
        for text in ["|", "x\ny", "\\", "**bold**"] {
            assert_eq!(doc.insert(&mut editor, text), Err(EditError::Unsupported));
        }
        assert_eq!(
            doc.delete(&mut editor, false),
            Err(EditError::Unsupported),
            "missing left corner would shift columns"
        );
        assert_eq!(editor.state(), saved);
        assert_eq!(editor.source(), original);

        let at = doc
            .table_source_hit(&editor, position(4, 0), false)
            .unwrap();
        editor
            .set_selection(Selection {
                anchor: at,
                focus: at + 1,
            })
            .unwrap();
        let surface = ClipboardSurface::Visual(&doc);
        let cut = editor.prepare_cut(surface).unwrap().unwrap();
        assert_eq!(cut.text(), "c");
        assert_eq!(editor.source(), original, "clipboard writes precede delete");
        assert_eq!(editor.commit_cut(cut), Ok(true));
        assert_eq!(editor.source(), original.replace("| c | d |", "|  | d |"));
        assert!(editor.undo());
        editor.set_read_only(true);
        let doc = visual(&editor);
        assert_eq!(doc.insert(&mut editor, "X"), Err(EditError::ReadOnly));
    }

    #[test]
    fn typing_spaces_and_words_in_one_cell_does_not_replace_padding() {
        let mut editor = Editor::new(DOCUMENT.into());
        let doc = visual(&editor);
        let at = doc.table_source_hit(&editor, position(0, 4), true).unwrap();
        editor.set_selection(Selection::caret(at)).unwrap();
        assert_eq!(
            doc.type_text(&mut editor, " ", Duration::from_millis(10)),
            Ok(true)
        );
        let doc = visual(&editor);
        assert_eq!(
            doc.table_position_at(&editor, editor.selection().focus),
            Some(position(0, 4))
        );
        assert_eq!(
            doc.type_text(&mut editor, "tag", Duration::from_millis(20)),
            Ok(true)
        );
        assert_eq!(editor.source(), DOCUMENT.replace("Name |", "Name tag |"));
        assert!(editor.undo());
        assert_eq!(editor.source(), DOCUMENT);
    }
}
