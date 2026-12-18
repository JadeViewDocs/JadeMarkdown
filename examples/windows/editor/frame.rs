use super::{
    view::{self, Page, PaintFrame, Pane, Viewport},
    App, Mode, Presented, Target,
};
use jade_markdown::{
    editor::{Editor, Selection, SourceDocument, VisualDocument, VisualPosition},
    skia::Rect,
    Layout, Renderer, TextPosition, Theme,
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

fn advance<P>(page: &mut Page<P>, renderer: &Renderer, area: Rect, scroll: &mut f32, short: bool) {
    let desired = *scroll + area.height() + 28.;
    let early = short && page.layout().is_none_or(|l| l.content_bottom() < desired);
    page.advance(renderer, desired, early);
    let content = page.layout().map_or(0., Layout::content_bottom);
    *scroll = scroll.min((content + 32. - area.height()).max(0.));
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
        if self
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
                .unwrap_or_else(|| VisualDocument::new(&self.editor, Default::default()));
            let document = projection.reader().clone();
            self.page = Some(Page::new(
                projection,
                document,
                &self.renderer,
                root,
                viewport.area.width(),
                self.generation,
                Theme::light(),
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
                    view::source_theme(),
                ));
            }
        } else {
            self.source_page = None;
        }
    }

    pub(super) fn source_caret(page: &Page<SourceDocument>, at: usize) -> Option<[f32; 2]> {
        let p = page.projection.position_at(at)?;
        let layout = page.layout()?;
        if page.projection.line_range(p.block)?.is_empty() {
            return Some([
                page.theme.margin,
                layout.block_top(p.block)? + page.theme.body.line - 4.,
            ]);
        }
        layout.selection_caret(p.reader_position(0)?, false)
    }

    pub(super) fn rich_caret(&self, byte: usize) -> Option<[f32; 2]> {
        let page = self.page.as_ref()?;
        page.projection
            .position_at(byte)
            .and_then(|p| page.layout()?.selection_caret(p.reader_position(0)?, false))
            .or_else(|| {
                (page.projection.accepts_text(&self.editor)
                    && page.ready()
                    && byte == self.editor.source().len())
                .then(|| {
                    [
                        16.,
                        (page.layout().map_or(0., Layout::content_bottom) + 18.).max(28.),
                    ]
                })
            })
    }

    pub(super) fn draw(&mut self) -> std::io::Result<()> {
        let Some(v) = self.viewport() else {
            return Ok(());
        };
        let size = self.window.as_ref().unwrap().inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        self.prepare(v);
        let short = self.editor.source().len() < 64 * 1024;
        if let Some((area, page)) = v.source.zip(self.source_page.as_mut()) {
            advance(page, &self.renderer, area, &mut self.source_scroll, short);
        }
        advance(
            self.page.as_mut().unwrap(),
            &self.renderer,
            v.area,
            &mut self.rich_scroll,
            short,
        );
        if let Some(at) = self.reveal {
            match self.active {
                Target::Source => {
                    if let Some((area, p)) = v.source.zip(self.source_page.as_ref()) {
                        if let Some([_, y]) = Self::source_caret(p, at) {
                            reveal_y(&mut self.source_scroll, area.height(), y);
                            self.reveal = None;
                        } else if p.ready() {
                            self.reveal = None;
                        }
                    }
                }
                Target::Rich if self.mode == Mode::Visual => {
                    let page = self.page.as_ref().unwrap();
                    let y = self.rich_caret(at).map(|p| p[1]).or_else(|| {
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

        let page = self.page.as_ref().unwrap();
        let source = self.source_page.as_ref();
        let selection = self.editor.selection();
        let source_active = self.active == Target::Source;
        let selected_rich = if self.mode == Mode::Split {
            self.preview_selection
        } else {
            positions(selection, |at| page.projection.position_at(at))
        };
        let caret_rich = (self.mode == Mode::Visual && self.editable())
            .then(|| self.rich_caret(selection.focus))
            .flatten();
        let caret_source = source
            .filter(|_| source_active)
            .and_then(|p| Self::source_caret(p, selection.focus));
        // Inline composition is shaped by the same font fallback, never inserted until the IME commits.
        let marked = self.preedit.as_ref().and_then(|text| {
            let (area, [x, _]) = if source_active {
                (v.source?, caret_source?)
            } else {
                (v.area, caret_rich?)
            };
            let composition = SourceDocument::new(&Editor::new(text.clone()));
            let mut theme = view::source_theme();
            theme.margin = 0.;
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
            Some((layout, width))
        });
        let status = if !self.notice.is_empty() {
            self.notice.as_str()
        } else if self.mode == Mode::Split {
            "F6: Visual   •   Ctrl+Tab: switch panes   •   Preview: read-only"
        } else {
            "F6: Split   •   Ctrl+B / Ctrl+I: Format   •   Ctrl+Z / Ctrl+Y: Undo / Redo"
        };
        let rich = Pane {
            area: v.area,
            layout: page.layout(),
            theme: &page.theme,
            scroll: self.rich_scroll,
            selection: selected_rich,
            caret: caret_rich,
            preedit: (!source_active)
                .then_some(marked.as_ref())
                .flatten()
                .map(|(l, width)| (l, *width)),
        };
        let source_view = v.source.zip(source).map(|(area, p)| Pane {
            area,
            layout: p.layout(),
            theme: &p.theme,
            scroll: self.source_scroll,
            selection: positions(selection, |at| p.projection.position_at(at)),
            caret: caret_source,
            preedit: source_active
                .then_some(marked.as_ref())
                .flatten()
                .map(|(l, width)| (l, *width)),
        });
        view::paint(
            self.surface.as_mut().unwrap(),
            size.width,
            size.height,
            PaintFrame {
                viewport: v,
                mode: self.mode,
                rich,
                source: source_view,
                editing_source: source_active,
                status,
                blocked: self.blocked.is_some(),
                font: &self.font,
            },
        )?;
        self.displayed = Some(Presented {
            projection: v,
            revision: self.editor.revision(),
            rich: (page.generation, self.rich_scroll),
            source: source.map(|p| (p.generation, self.source_scroll)),
        });
        let w = self.window.as_ref().unwrap();
        let geometry = if source_active {
            v.source
                .zip(caret_source)
                .map(|(a, c)| (a, c, self.source_scroll))
        } else {
            caret_rich.map(|c| (v.area, c, self.rich_scroll))
        };
        if let Some((area, [x, y], offset)) = geometry {
            w.set_ime_cursor_area(
                LogicalPosition::new(area.left + x, area.top + y - offset - 16.),
                LogicalSize::new(2., 19.),
            );
        }
        if !page.ready() || source.is_some_and(|p| !p.ready()) {
            w.request_redraw();
        }
        self.present_accessibility(v);
        Ok(())
    }
}
