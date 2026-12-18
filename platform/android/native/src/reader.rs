//! A moving window of real JadeMarkdown blocks. No bitmap or JNI objects live here.
mod accessibility_table;
mod selection;

use crate::style::Style;
use jade_markdown::{
    skia::{Canvas, Contains, Font, FontMgr, FontStyle, Point, Rect},
    CopyButtonState, Event, ReaderDocument, ReaderSelection, Renderer, TextPosition, TextSelection,
    Theme, ViewportAnchor, WindowLayout,
};
use std::{path::PathBuf, sync::Arc};

const OVERSCAN: f32 = 96.0;
const KEEP_BEHIND: usize = 4;
const SHIFT_AFTER: usize = 32;

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Code(String),
    Word(String),
    SelectionCleared,
    Link(String),
    Image(String),
    Task(usize, bool),
}

pub(crate) struct Reader {
    engine: Renderer,
    document: Arc<ReaderDocument>,
    selection: ReaderSelection,
    selection_drag: Option<(i64, TextPosition)>,
    root: Option<PathBuf>,
    button_font: Font,
    view: Option<View>,
    resume: Option<ViewportAnchor>,
    semantic_target: Option<jade_markdown::accessibility::AccessibilityReadingId>,
}

struct View {
    style: Style,
    theme: Theme,
    width: f32,
    height: f32,
    density: f32,
    first: usize,
    window: WindowLayout,
    scroll: f32,
}

impl View {
    fn anchor(&self) -> Option<ViewportAnchor> {
        if self.first == 0 && self.scroll == 0.0 {
            return None;
        }
        self.window
            .measured()
            .viewport_anchor(self.scroll)?
            .with_block_base(self.first)
    }

    fn buttons(&self) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.window
            .measured()
            .code_blocks(self.scroll..self.scroll + self.height)
            .map(|block| (self.first + block.index, block.bounds))
    }

    fn extend(&mut self, engine: &Renderer, y: f32) {
        engine.measure_window(&mut self.window, None, y + self.height + OVERSCAN);
        let end = (self.window.measured().size()[1] - self.height).max(0.0);
        self.scroll = y.clamp(0.0, end);
    }
}

impl Reader {
    pub fn new(source: &str, root: Option<PathBuf>) -> Result<Self, &'static str> {
        let mgr = FontMgr::new();
        let face = mgr
            .match_family_style("sans-serif", FontStyle::normal())
            .or_else(|| mgr.legacy_make_typeface(None, FontStyle::normal()))
            .ok_or("No system font")?;
        Ok(Self {
            engine: Renderer::default(),
            document: Arc::new(ReaderDocument::parse(source)),
            selection: ReaderSelection::default(),
            selection_drag: None,
            root,
            button_font: Font::new(face, 12.0),
            view: None,
            resume: None,
            semantic_target: None,
        })
    }

    pub fn replace_fonts(
        &mut self,
        config: &jade_markdown::FontConfig,
    ) -> Result<(), jade_markdown::FontConfigError> {
        self.engine.set_font_config(config)?;
        // Existing renderer data and source selection stay; only font-dependent layout is invalidated.
        if let Some(view) = self.view.take() {
            self.resume = view.anchor();
        }
        Ok(())
    }

    fn window(&self, width: f32, height: f32, density: f32, style: Style, lead: usize) -> View {
        let theme = style.theme();
        let anchor = self.view.as_ref().and_then(View::anchor).or(self.resume);
        let first = anchor.map_or(0, |a| a.block().saturating_sub(lead));
        let mut window = self.engine.start_window_layout(
            self.document.clone(),
            self.root.clone(),
            width,
            theme.clone(),
            first,
        );
        let scroll = self
            .engine
            .measure_window(&mut window, anchor, height + OVERSCAN);
        View {
            style,
            theme,
            width,
            height,
            density,
            first,
            window,
            scroll,
        }
    }

    /// Coordinates passed by Android are physical pixels. Set the canvas transform once;
    /// layout, clipping, hit testing and anchor offsets are all in the same logical units.
    pub fn fit(
        &mut self,
        size: [u32; 2],
        density: f32,
        style: Style,
        delta_px: f32,
    ) -> Result<f32, &'static str> {
        if size.contains(&0)
            || !(0.5..=12.0).contains(&density)
            || !(0.25..=6.0).contains(&style.text_scale)
            || !delta_px.is_finite()
        {
            return Err("Invalid Android viewport");
        }
        let width = (size[0] as f32 / density).clamp(96.0, 8192.0);
        let height = size[1] as f32 / density;
        let delta = (delta_px / density).clamp(-height * 2.0, height * 2.0);
        let current = self.view.as_ref();
        let new_style = current.is_none_or(|v| v.width != width || v.style != style);
        let backwards = current.is_some_and(|v| v.first > 0 && v.scroll + delta < 0.0);
        let too_far =
            current.is_some_and(|v| v.window.measured().block_at(v.scroll) >= SHIFT_AFTER);
        if new_style || backwards || too_far {
            let lead = if backwards {
                // Include preceding blocks only when scrolling out of the retained window.
                ((height - delta) / 12.0).ceil().clamp(8.0, 160.0) as usize
            } else {
                KEEP_BEHIND
            };
            self.view = Some(self.window(width, height, density, style, lead));
            self.resume = None;
        }
        let view = self.view.as_mut().unwrap();
        view.height = height;
        view.density = density;
        // This origin is already anchored in the current slice. Comparing to the
        // previous slice's local scroll coordinate would jump on a window rebase.
        let origin = view.scroll;
        view.extend(&self.engine, view.scroll + delta);
        let mut applied = view.scroll - origin;
        // A wide or tall reflow near EOF can expose a gap above a short tail.
        if view.first > 0 && view.window.measured().size()[1] < height {
            let lead = (height / 8.0).ceil().clamp(8.0, 256.0) as usize;
            let mut tail = self.window(width, height, density, style, lead);
            let anchor = tail.scroll;
            tail.extend(&self.engine, tail.scroll);
            applied += tail.scroll - anchor;
            self.view = Some(tail);
        }
        Ok(applied * density)
    }

    pub fn suspend(&mut self) {
        if let Some(view) = self.view.take() {
            self.resume = view.anchor();
        }
    }

    /// Bit 0 means there is content above; bit 1 means below. Stop flings at edges.
    pub fn directions(&self) -> i32 {
        let Some(v) = &self.view else { return 0 };
        let up = v.first > 0 || v.scroll > 0.0;
        let down = v.scroll + v.height + 0.5 < v.window.measured().size()[1];
        i32::from(up) | (i32::from(down) << 1)
    }

    pub fn select_all(&mut self) -> bool {
        self.selection_drag = None;
        self.selection.select_all(&self.document)
    }

    pub fn clear_selection(&mut self) -> bool {
        self.selection_drag = None;
        self.selection.clear()
    }

    pub fn selected_text(&self) -> String {
        self.selection.selected_text(&self.document)
    }

    pub fn accessibility_snapshot(&self) -> String {
        use jade_markdown::{AccessibilityAction as A, AccessibilityRole as R};
        use std::fmt::Write;
        let Some(v) = &self.view else {
            return String::new();
        };
        let measured = v.window.measured();
        let visible = v.scroll..v.scroll + v.height;
        let pieces = measured.accessibility_reading_window(
            &self.document, v.first, visible.clone(), self.semantic_target,
        );
        let mut cells = accessibility_table::SplitCells::measure(
            &pieces, &self.document, measured, v.first, visible,
        );
        let mut result = String::new();
        for (piece, structural_cell) in pieces.into_iter().flat_map(|mut piece| {
            let parent = cells.attach(&mut piece);
            parent.into_iter().map(|p| (p, true)).chain(std::iter::once((piece, false)))
        }) {
            let n = piece.node;
            let bounds = if n.role == R::CodeCopy {
                v.window.measured().accessibility_code_copy_bounds(
                    n.id, v.first, v.scroll..v.scroll + v.height, &v.theme, &self.button_font,
                ).and_then(|[left, top, right, bottom]| {
                    let rect = [left.max(0.0), top.max(v.scroll),
                                right.min(v.width), bottom.min(v.scroll + v.height)];
                    (rect[0] < rect[2] && rect[1] < rect[3]).then_some(rect)
                })
            } else {
                n.bounds
            };
            let Some([x1, y1, x2, y2]) = bounds else { continue; };
            let role = match n.role {
                R::Heading { .. } => "HEADING",
                R::Link => "LINK",
                R::Image if n.label.is_empty() => continue,
                R::Image => "IMAGE",
                R::ListItem { .. } => "LIST_ITEM",
                R::Task { .. } => "TASK",
                R::Table { .. } => "TABLE",
                R::TableCell { .. } if structural_cell => "TABLE_CELL_GROUP",
                R::TableCell { .. } => "TABLE_CELL",
                R::BlockQuote { .. } => "QUOTE",
                R::CodeBlock => "CODE",
                R::CodeTitle => "CODE_TITLE",
                R::CodeCopy => "COPY",
                _ => "TEXT",
            };
            let mut action = match n.action {
                Some(A::Activate) => 1,
                Some(A::Copy) => 2,
                None => 0,
            };
            // Do not claim movement over a truncated cell/link or a UI-only Copy label.
            if self.fragment_offset(piece.id, n.label).is_some() {
                action |= 4;
            }
            let (pb, pp) = n.parent.map_or(("-".to_owned(), "-".to_owned()), |p| {
                (p.block.to_string(), p.part.to_string())
            });
            let scale = v.density;
            let left = (x1 * scale).floor() as i32;
            let top = ((y1 - v.scroll) * scale).floor() as i32;
            let right = (x2 * scale).ceil() as i32;
            let bottom = ((y2 - v.scroll) * scale).ceil() as i32;
            let checked = u8::from(matches!(n.role, R::Task { checked: true, .. }));
            let context = self.document.accessibility_context(n.id);
            // Keep display ordinal independent of one-based collection position.
            // No artificial list group is synthesized from the bounded viewport.
            let ordinal = context.list_ordinal.map_or_else(|| "-".to_owned(), |n| n.to_string());
            // Lists and tables are disjoint roles. Reuse their three integer
            // metadata fields without increasing the bounded message size.
            let (position, size, list_depth) = match n.role {
                R::Table { rows, columns } => (rows, columns, 0),
                R::TableCell { row, column, header } => (row, column, usize::from(header)),
                _ => (context.position_in_set.unwrap_or(0), context.set_size.unwrap_or(0), context.list_depth),
            };
            let quote_depth = context.quote_depth;
            // Tab fields followed by the label. Line separators are not structural text to speak.
            let label = n.label.replace(['\n', '\r'], " ");
            let _ = writeln!(result, "{}\t{}\t{pb}\t{pp}\t{role}\t{action}\t{checked}\t{left}\t{top}\t{right}\t{bottom}\t{ordinal}\t{position}\t{size}\t{list_depth}\t{quote_depth}\t{}\t{label}",
                n.id.block, n.id.part, piece.id.fragment);
        }
        result
    }

    fn fragment_offset(
        &self,
        id: jade_markdown::accessibility::AccessibilityReadingId,
        label: &str,
    ) -> Option<usize> {
        if label.is_empty() { return None; }
        let text = self.document.accessibility_text(id.owner)?;
        if id.fragment == 0 {
            return (text == label).then_some(0);
        }
        // Shared fragment IDs are one plus the byte offset in the owner.
        let byte = id.fragment - 1;
        let prefix = text.get(..byte)?;
        text.get(byte..)?.starts_with(label).then(|| prefix.encode_utf16().count())
    }

    pub fn accessibility_reveal(
        &mut self,
        mut at: jade_markdown::accessibility::AccessibilityReadingId,
        forward: bool,
    ) -> Option<jade_markdown::accessibility::AccessibilityReadingId> {
        let theme = &self.view.as_ref()?.theme;
        // Character/word traversal is content-only. Title and Copy are
        // separately traversable in the visible tree; never speak them as code.
        for _ in 0..16 {
            at = self.document.accessibility_reading_neighbor(at, forward, theme)?;
            if self
                .document
                .accessibility_text(at.owner)
                .is_some_and(|text| !text.is_empty())
            {
                self.resume = Some(self.document.accessibility_reading_anchor(at)?);
                self.semantic_target = Some(at);
                self.view = None;
                return Some(at);
            }
        }
        None
    }

    pub fn accessibility_set_selection(
        &mut self,
        id: jade_markdown::accessibility::AccessibilityReadingId,
        start: usize,
        end: usize,
    ) -> Option<bool> {
        let base = if id.fragment == 0 { 0 } else {
            let v = self.view.as_ref()?;
            let nodes = v.window.measured().accessibility_reading_window(
                &self.document, v.first, v.scroll..v.scroll + v.height, Some(id),
            );
            let label = nodes.iter().find(|piece| piece.id == id)?.node.label;
            if start.max(end) > label.encode_utf16().count() { return None; }
            self.fragment_offset(id, label)?
        };
        let a = self.document.accessibility_text_position(id.owner, base.checked_add(start)?)?;
        let b = self.document.accessibility_text_position(id.owner, base.checked_add(end)?)?;
        Some(
            self.selection
                .set((a != b).then(|| TextSelection::new(a, b))),
        )
    }

    pub fn accessibility_action(
        &self,
        id: jade_markdown::AccessibilityId,
        action: jade_markdown::AccessibilityAction,
    ) -> Option<(char, String)> {
        let v = self.view.as_ref()?;
        let permitted = v
            .window
            .measured()
            .accessibility_window_with_focus(
                &self.document,
                v.first,
                v.scroll..v.scroll + v.height,
                self.semantic_target.map(|key| key.owner),
            )
            .iter()
            .any(|n| {
                n.id == id && n.action == Some(action)
            });
        if !permitted {
            return None;
        }
        match self.document.accessibility_action_with_theme(id, action, &v.theme)? {
            Event::LinkClick { url, .. } => Some(('L', url)),
            Event::CodeCopy { text, .. } => Some(('C', text)),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn paint(&self, canvas: &Canvas) -> Result<(), &'static str> {
        self.paint_with_copy(canvas, None)
    }

    pub fn code_copy_targets(&self, output: &mut [f32]) -> usize {
        let Some(v) = &self.view else { return 0 };
        let height = v.height * v.density;
        let width = v.width * v.density;
        let mut count = 0;
        for (index, block) in v.buttons() {
            let Some(bounds) = v.theme.code_copy.bounds(block, &self.button_font) else {
                continue;
            };
            let paint_top = bounds.top - v.scroll;
            let paint_bottom = bounds.bottom - v.scroll;
            if paint_bottom <= 0.0 || paint_top >= v.height {
                continue;
            }
            let pad = (48.0 - bounds.height()).max(0.0) / 2.0;
            let rect = bounds.with_outset((4.0, pad));
            let left = (rect.left * v.density).clamp(0.0, width);
            let top = ((rect.top - v.scroll) * v.density).clamp(0.0, height);
            let right = (rect.right * v.density).clamp(0.0, width);
            let bottom = ((rect.bottom - v.scroll) * v.density).clamp(0.0, height);
            if left >= right || top >= bottom {
                continue;
            }
            let Some(row) = output.get_mut(count..count + 5) else {
                break;
            };
            // Android admits at most 16 MiB UTF-8, so every actual block index is exact in f32.
            row.copy_from_slice(&[index as f32, left, top, right, bottom]);
            count += 5;
        }
        count
    }

    pub fn copy_original_code(&self, index: usize) -> Option<String> {
        Some(self.document.code_source(index)?.into_owned())
    }

    pub fn paint_with_copy(
        &self,
        canvas: &Canvas,
        pressed: Option<usize>,
    ) -> Result<(), &'static str> {
        let v = self.view.as_ref().ok_or("No Android layout")?;
        canvas.clear(v.theme.background);
        canvas.save();
        canvas.scale((v.density, v.density));
        canvas.translate((0.0, -v.scroll));
        let layout = v.window.measured();
        let visible = v.scroll..v.scroll + v.height;
        layout.paint(canvas, visible.clone(), &v.theme);
        if let Some((a, b)) = self
            .selection
            .range()
            .and_then(|range| layout.local_selection(range.anchor, range.focus, v.first))
        {
            layout.paint_selection(canvas, a, b, visible, v.theme.selection);
        }
        for (index, block) in v.buttons() {
            if let Some(bounds) = v.theme.code_copy.bounds(block, &self.button_font) {
                v.theme.code_copy.paint(
                    canvas,
                    bounds,
                    &self.button_font,
                    if pressed == Some(index) {
                        CopyButtonState::Pressed
                    } else {
                        CopyButtonState::Normal
                    },
                );
            }
        }
        canvas.restore();
        Ok(())
    }

    pub fn hit(&mut self, x: f32, y: f32, long_press: bool) -> Option<Action> {
        let v = self.view.as_ref()?;
        let p = [x / v.density, y / v.density + v.scroll];
        if !(0.0..v.width).contains(&p[0]) || !(v.scroll..v.scroll + v.height).contains(&p[1]) {
            return None;
        }
        let layout = v.window.measured();
        if long_press {
            let (a, b) = layout.word_at(p)?;
            let range =
                TextSelection::new(a.with_block_base(v.first)?, b.with_block_base(v.first)?);
            let word = self.document.selected_text(range);
            if word.is_empty() {
                return None;
            }
            self.selection_drag = None;
            self.selection.set(Some(range));
            return Some(Action::Word(word));
        }
        for (index, block) in v.buttons() {
            if let Some(bounds) = v.theme.code_copy.bounds(block, &self.button_font) {
                // Increase the touch target to 48dp without enlarging the painted control.
                let pad = (48.0 - bounds.height()).max(0.0) / 2.0;
                if bounds
                    .with_outset((4.0, pad))
                    .contains(Point::from((p[0], p[1])))
                {
                    return Some(Action::Code(self.document.code_source(index)?.into_owned()));
                }
            }
        }
        match layout.click_with_block_base(p, v.first) {
            Some(Event::LinkClick { url, .. }) => Some(Action::Link(url)),
            Some(Event::ImageClick { dest, .. }) => Some(Action::Image(dest)),
            Some(Event::TaskClick { index, checked, .. }) => Some(Action::Task(index, checked)),
            _ => self.clear_selection().then_some(Action::SelectionCleared),
        }
    }

    #[cfg(test)]
    pub fn text_point(&self, needle: &str, end: bool) -> Option<[f32; 2]> {
        let view = self.view.as_ref()?;
        let layout = view.window.measured();
        let span = layout.find(needle).into_iter().next()?;
        let [x, y] = layout.selection_caret(if end { span.to } else { span.from }, end)?;
        Some([
            (x + if end { 0.5 } else { -0.5 }) * view.density,
            (y - view.scroll - 2.0) * view.density,
        ])
    }

    #[cfg(test)]
    pub fn position(&self) -> (usize, usize, f32) {
        let v = self.view.as_ref().unwrap();
        (
            v.first,
            v.first + v.window.measured().block_at(v.scroll),
            v.scroll,
        )
    }

    #[cfg(test)]
    pub fn button(&self) -> Option<(f32, f32)> {
        let v = self.view.as_ref()?;
        let (_, block) = v.buttons().find(|(_, block)| block.top >= v.scroll)?;
        let b = v.theme.code_copy.bounds(block, &self.button_font)?;
        Some((
            b.center_x() * v.density,
            (b.center_y() - v.scroll) * v.density,
        ))
    }
}
