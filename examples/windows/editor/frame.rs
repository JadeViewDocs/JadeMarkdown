use super::{
    App, Mode, Presented, Target,
    view::{self, Page, PaintFrame, Pane, Viewport},
};
use jade_markdown::{
    Renderer, TextPosition,
    editor::{EditorViewFocus, EditorViewSnapshot, EditorViewState, Selection, SourceDocument, VisualPosition},
    skia::Rect,
};
use winit::dpi::{LogicalPosition, LogicalSize};
pub(super) fn positions(
    selection: Selection,
    map: impl Fn(usize) -> Option<VisualPosition>,
) -> Option<(TextPosition, TextPosition)> {
    Some((
        map(selection.anchor)?.reader_position(0)?,
        map(selection.focus)?.reader_position(0)?,
    ))
}

fn advance<P>(page: &mut Page<P>, renderer: &Renderer, area: Rect, scroll: f32, short: bool) {
    let desired = scroll + area.height() + 28.;
    let early = short && page.layout().is_none_or(|l| l.content_bottom() < desired);
    page.advance(renderer, desired, early);
}

fn reveal_y(scroll: &mut f32, height: f32, y: f32) {
    if y < *scroll + 22. {
        *scroll = (y - 29.).max(0.);
    }
    if y > *scroll + height - 22. {
        *scroll = (y - height + 30.).max(0.);
    }
}

impl App {
    fn prepare(&mut self, viewport: Viewport) {
        let revision = self.editor.revision();
        if !self.mode.has_rich() {
            self.page = None;
        } else if self
            .page
            .as_ref()
            .is_none_or(|p| p.projection.revision() != revision || p.width != viewport.area.width())
        {
            self.generation = self.generation.wrapping_add(1);
            let root = self
                .file
                .as_deref()
                .and_then(std::path::Path::parent)
                .map(|p| p.to_owned());
            let projection = self
                .page
                .take()
                .filter(|p| p.projection.revision() == revision)
                .map(|p| p.projection)
                .unwrap_or_else(|| self.ensure_visual_projection());
            let document = projection.reader().clone();
            self.page = Some(Page::new(
                projection,
                document,
                &self.renderer,
                root,
                viewport.area.width(),
                self.generation,
                self.presentation.rendered_theme.clone(),
            ));
        }
        if let Some(area) = viewport.source {
            if self
                .source_page
                .as_ref()
                .is_none_or(|p| p.projection.revision() != revision || p.width != area.width())
            {
                self.generation = self.generation.wrapping_add(1);
                let projection = self
                    .source_page
                    .take()
                    .filter(|p| p.projection.revision() == revision)
                    .map(|p| p.projection)
                    .unwrap_or_else(|| SourceDocument::new(&self.editor));
                let document = projection.reader().clone();
                self.source_page = Some(Page::new(
                    projection,
                    document,
                    &self.renderer,
                    None,
                    area.width(),
                    self.generation,
                    self.presentation.source_theme(),
                ));
            }
        } else {
            self.source_page = None;
        }
    }

    pub(super) fn source_caret(page: &Page<SourceDocument>, at: usize) -> Option<Rect> {
        let p = page.projection.position_at(at)?;
        let layout = page.layout()?;
        if page.projection.line_range(p.block)?.is_empty() {
            let row = layout.block_bounds(p.block)?;
            let x = page.theme.margin;
            return Some(Rect::from_ltrb(
                x,
                row.start + 2.,
                x,
                (row.end - 2.).max(row.start + 3.),
            ));
        }
        layout.selection_caret_line(p.reader_position(0)?, false)
    }

    /// Virtual insertable rows after all rendered blocks. Never use a
    /// progressive prefix or an old revision as the base for a tail caret.
    pub(super) fn visual_tail_caret(&self, byte: usize) -> Option<Rect> {
        let page = self.page.as_ref().filter(|p| {
            self.mode == Mode::Visual
                && p.ready()
                && p.projection.revision() == self.editor.revision()
        })?;
        let row = page.projection.trailing_blank_slot(&self.editor, byte)?;
        let line = page.theme.body.line;
        let bottom = (page.layout()?.content_bottom() + 18.).max(line + 4.) + row as f32 * line;
        let x = page.theme.margin;
        Some(Rect::from_ltrb(x, bottom - line, x, bottom))
    }

    pub(super) fn rich_position_at(&self, byte: usize) -> Option<TextPosition> {
        let page = self.page.as_ref()
            .filter(|p| p.projection.revision() == self.editor.revision())?;
        page.projection.table_position_at(&self.editor, byte)
            .or_else(|| page.projection.code_position_at(&self.editor, byte))
            .or_else(|| page.projection.position_at(byte)?.reader_position(0))
    }

    pub(super) fn rich_caret(&self, byte: usize) -> Option<Rect> {
        let page = self
            .page
            .as_ref()
            .filter(|p| p.projection.revision() == self.editor.revision())?;
        self.rich_position_at(byte)
            .and_then(|p| page.layout()?.selection_caret_line(p, false))
            .or_else(|| self.visual_tail_caret(byte))
            .or_else(|| {
                if !page.projection.is_detached_blank_line(&self.editor, byte) {
                    return None;
                }
                let layout = page.layout()?;
                let next = page.projection.block_at_source(byte)?;
                let top = next
                    .checked_sub(1)
                    .and_then(|prev| layout.block_bounds(prev).map(|row| row.end))
                    .unwrap_or(0.)
                    + 1.;
                let bottom = (top + page.theme.body.line).min(layout.block_top(next)? - 1.);
                if bottom <= top {
                    return None;
                }
                let x = page.theme.margin;
                Some(Rect::from_ltrb(x, top, x, bottom))
            })
    }

    pub(super) fn rich_selection(&self) -> Option<(TextPosition, TextPosition)> {
        if self.mode == Mode::Split
            || self.preview_selection.is_some() && (self.blocked.is_some() || self.rendered_read_only())
        {
            return self.preview_selection;
        }
        let page = self
            .page
            .as_ref()
            .filter(|p| p.projection.revision() == self.editor.revision())?;
        let selection = self.editor.selection();
        if selection.range() == (self.editor.editable_start()..self.editor.source().len()) {
            return page
                .projection
                .reader()
                .full_selection()
                .map(|range| (range.anchor, range.focus));
        }
        Some((
            self.rich_position_at(selection.anchor)?,
            self.rich_position_at(selection.focus)?,
        ))
    }

    pub(super) fn draw(&mut self) -> std::io::Result<()> {
        self.sync_ime();
        let Some(v) = self.viewport() else {
            return Ok(());
        };
        let size = self.window.as_ref().unwrap().inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        self.prepare(v);
        self.sync_find();
        let short = self.editor.source().len() < 64 * 1024;
        if let Some((area, page)) = v.source.zip(self.source_page.as_mut()) {
            advance(page, &self.renderer, area, self.source_scroll, short);
        }
        if let Some(page) = self.page.as_mut() {
            advance(page, &self.renderer, v.area, self.rich_scroll, short);
        }
        self.clamp_measured_scrolls(v);
        if let Some(at) = self.reveal {
            match self.active {
                Target::Source => {
                    if let Some((area, p)) = v.source.zip(self.source_page.as_ref()) {
                        if let Some(line) = Self::source_caret(p, at) {
                            let previous = self.source_scroll;
                            reveal_y(&mut self.source_scroll, area.height(), line.bottom);
                            if self.source_scroll != previous {
                                self.request_scroll_sync(Target::Source);
                            }
                            self.reveal = None;
                        } else if p.ready() {
                            self.reveal = None;
                        }
                    }
                }
                Target::Rich if self.mode == Mode::Visual => {
                    let page = self.page.as_ref().unwrap();
                    let y = self.rich_caret(at).map(|p| p.bottom).or_else(|| {
                        // The document end has no real Reader block. Wait for
                        // the complete layout instead of revealing its nearest
                        // measured block and dropping the pending tail reveal.
                        if page
                            .projection
                            .trailing_blank_slot(&self.editor, at)
                            .is_some()
                        {
                            return None;
                        }
                        let block = page.projection.block_at_source(at)?;
                        Some(page.layout()?.block_top(block)? + 14.)
                    });
                    if let Some(y) = y {
                        reveal_y(&mut self.rich_scroll, v.area.height(), y);
                        self.reveal = None;
                    } else if page.ready() {
                        self.reveal = None;
                    }
                }
                Target::Rich => self.reveal = None,
            }
        }

        self.apply_scroll_sync(v);
        self.apply_outline_jump(v);
        self.reveal_find(v);
        let rich_bar = self.pane_scrollbar(v, Target::Rich);
        let source_bar = self.pane_scrollbar(v, Target::Source);
        let page = self.page.as_ref();
        let source = self.source_page.as_ref();
        let selection = self.editor.selection();
        let source_active = self.source_focused();
        let selected_rich = self.rich_selection();
        let caret_rich = (self.mode == Mode::Visual && self.editable())
            .then(|| self.rich_caret(selection.focus))
            .flatten();
        let caret_source = source
            .filter(|_| source_active && self.editable())
            .and_then(|p| Self::source_caret(p, selection.focus));
        // Inline composition is shaped by the same font fallback, never inserted until the IME commits.
        let marked = self.preedit.marked().and_then(|marked| {
            let (area, line) = if source_active {
                (v.source?, caret_source?)
            } else {
                (v.area, caret_rich?)
            };
            let x = line.left;
            let visual = (!source_active)
                .then(|| page.map(|p| (p.projection.as_ref(), selection.focus)))
                .flatten();
            let (composition, theme) =
                self.presentation.preedit(&marked.text, visual, source_active);
            let layout = self.renderer.layout_reader(
                composition.reader(),
                None,
                (area.width() - x - 10.).max(40.),
                &theme,
            );
            let selected = composition.reader().full_selection()?;
            let width = layout
                .selection_rects(selected.anchor, selected.focus)
                .iter()
                .map(|r| r.right)
                .fold(12_f32, f32::max);
            let position = |at| composition.position_at(at)?.reader_position(0);
            let target = marked.cursor.and_then(|(a, b)| position(a).zip(position(b)));
            Some(([x, line.top], layout, width, target))
        });
        #[cfg(feature = "editor-toolbar")]
        let hover_hint = self.toolbar_hover.and_then(|id| {
            let layout = self.configured_toolbar(v.width);
            let item = layout.item(id)?;
            let hint = item.tooltip.unwrap_or(item.label);
            use jade_markdown::editor::toolbar::{ConfiguredToolbarAction, ToolbarAction};
            if !item.enabled
                && self.mode == Mode::Visual
                && !self.editor.is_read_only()
                && matches!(
                    item.action,
                    ConfiguredToolbarAction::Builtin(ToolbarAction::Format(_))
                )
            {
                return Some(format!("{hint}：当前内容不支持此格式，可切换至源码。"));
            }
            Some(if item.shortcut.is_empty() {
                hint.to_owned()
            } else {
                format!("{hint}  ({})", item.shortcut)
            })
        });
        #[cfg(not(feature = "editor-toolbar"))]
        let hover_hint = self.toolbar_hover.map(|b| {
            let shortcut = b.shortcut();
            if shortcut.is_empty() {
                b.label(super::UI_LANGUAGE).to_owned()
            } else {
                format!("{}  ({shortcut})", b.label(super::UI_LANGUAGE))
            }
        });
        let pending_hint = (!self.editor.visual_typing().is_empty())
            .then_some("输入格式已选  下一次输入时应用，Esc 取消");
        let status = if !self.notice.is_empty() {
            self.notice.as_str()
        } else if let Some(hint) = &hover_hint {
            hint.as_str()
        } else if let Some(hint) = pending_hint {
            hint
        } else if self.editor.is_read_only() {
            "只读    可选择、复制和滚动"
        } else {
            match self.mode {
                Mode::Source => "源码    Ctrl+Z / Ctrl+Y 撤销与重做",
                Mode::Split => "双栏    Ctrl+Tab 切换焦点，可拖动中间分隔线",
                Mode::Visual => "可视化    Ctrl+B 加粗   Ctrl+I 斜体",
            }
        };
        let pressed_copy = self.render_copy_pressed();
        let rich = page.map(|page| Pane {
            area: v.area,
            layout: page.layout(),
            theme: &page.theme,
            scroll: self.rich_scroll,
            scrollbar: rich_bar,
            code_toolbar: Some((
                &self.font,
                view::document_point(v.area, self.pointer, self.rich_scroll).unwrap_or([-1., -1.]),
                pressed_copy,
            )),
            selection: selected_rich,
            search: self.find.overlay(Target::Rich),
            preedit: (!source_active)
                .then_some(marked.as_ref())
                .flatten()
                .map(|(at, layout, width, target)| view::PreeditPaint {
                    origin: *at,
                    layout,
                    width: *width,
                    target: *target,
                }),
        });
        let source_view = v.source.zip(source).map(|(area, p)| Pane {
            area,
            layout: p.layout(),
            theme: &p.theme,
            scroll: self.source_scroll,
            scrollbar: source_bar,
            code_toolbar: None,
            selection: positions(selection, |at| p.projection.position_at(at)),
            search: self.find.overlay(Target::Source),
            preedit: source_active
                .then_some(marked.as_ref())
                .flatten()
                .map(|(at, layout, width, target)| view::PreeditPaint {
                    origin: *at,
                    layout,
                    width: *width,
                    target: *target,
                }),
        });
        let toolbar = self.toolbar_state();
        let geometry = if source_active {
            v.source.zip(caret_source).map(|(area, line)| {
                (
                    area,
                    line.with_offset((area.left, area.top - self.source_scroll)),
                )
            })
        } else {
            caret_rich.map(|line| {
                (
                    v.area,
                    line.with_offset((v.area.left, v.area.top - self.rich_scroll)),
                )
            })
        };
        let composition_caret = marked.as_ref().and_then(|(_, layout, _, target)| {
            let (area, line) = geometry?;
            let (_, focus) = (*target)?;
            let cursor = layout.selection_caret_line(focus, false)?;
            // The composition is painted at the same document point with 5 px
            // left padding, so translate the system caret by that offset.
            Some((area, cursor.with_offset((line.left + 5., line.top))))
        });
        let caret = self.native_caret.as_mut().unwrap();
        let caret_geometry = if self.preedit.marked().is_some() {
            composition_caret
        } else {
            geometry.filter(|_| self.toolbar_focus.is_none() && selection.range().is_empty())
        };
        let placement = caret_geometry.and_then(|(area, line)| caret.placement(line, area, v.scale));
        let surface = self.surface.as_mut().unwrap();
        caret.present(placement, || {
            view::paint(
                surface,
                size.width,
                size.height,
                PaintFrame {
                    viewport: v,
                    mode: self.mode,
                    rich,
                    source: source_view,
                    editing_source: source_active,
                    status,
                    preedit_style: self.presentation.preedit_style,
                    toolbar,
                    #[cfg(feature = "editor-toolbar")]
                    toolbar_config: &self.toolbar_config,
                    #[cfg(feature = "editor-toolbar")]
                    toolbar_interaction: jade_markdown::editor::toolbar::ToolbarInteraction {
                        hovered: self.toolbar_hover,
                        pressed: self.pressed_button,
                        focused: self.toolbar_focus,
                    },
                    font: &self.font,
                },
            )
        })?;
        self.displayed = Some(Presented {
            projection: v,
            revision: self.editor.revision(),
            rich: page.map(|p| (p.generation, self.rich_scroll)),
            source: source.map(|p| (p.generation, self.source_scroll)),
        });
        let w = self.window.as_ref().unwrap();
        if self.preedit.may_place_candidate() {
            let visible = |&(area, line): &(Rect, Rect)| {
                line.left >= area.left
                    && line.left < area.right
                    && line.top >= area.top
                    && line.bottom <= area.bottom
            };
            if let Some((_, line)) = composition_caret.filter(visible).or(geometry.filter(visible)) {
                // Position a per-window native candidate popup, never a custom IME UI.
                w.set_ime_cursor_area(
                    LogicalPosition::new(line.left, line.top),
                    LogicalSize::new(2., line.height()),
                );
            }
        }
        if page.is_some_and(|p| !p.ready()) || source.is_some_and(|p| !p.ready()) {
            w.request_redraw();
        }
        self.present_accessibility(v);
        if self.view_updates.is_observed() {
            let view = EditorViewState {
                mode: self.mode,
                read_only: self.editor.is_read_only(),
                focus: if self.toolbar_focus.is_some() {
                    EditorViewFocus::Toolbar
                } else if self.active == Target::Source {
                    EditorViewFocus::Source
                } else {
                    EditorViewFocus::Rendered
                },
                source_scroll_y: v.source.map(|_| self.source_scroll),
                rendered_scroll_y: self.mode.has_rich().then_some(self.rich_scroll),
            };
            let shown = self.displayed.as_ref();
            self.view_updates.publish_scoped(EditorViewSnapshot {
                document: self.editor.document_token(),
                view,
                pending_format: self.editor.visual_typing(),
                source_presented: shown.is_some_and(|p| p.source.is_some()),
                rendered_presented: shown.is_some_and(|p| p.rich.is_some()),
            });
        }
        Ok(())
    }
}
