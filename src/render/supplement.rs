//! Paint table and image blocks with Skia's ordinary CPU drawing primitives.
use super::compact::{Pool, Source};
use super::document_search::SearchInk;
use super::fonts::FontSet;
use super::paragraph;
use crate::core::{
    blocks,
    table::{Table, TableCell},
    SharedBlock,
};
use crate::{ParseOptions, Theme};
use pulldown_cmark::Alignment;
use skia_safe::{
    Canvas, Color4f, Data, FilterMode, Image, Paint, Rect,
    SamplingOptions,
};
use std::{collections::HashMap, path::Path, rc::Rc, sync::Arc};

/// Share identical, already-shaped cells within one layout. Geometry is still
/// per cell; width, alignment and header styling must match before sharing.
#[derive(Default)]
pub(crate) struct CellCache {
    cells: HashMap<(u32, u8, usize), Rc<paragraph::Content>>,
}

impl CellCache {
    fn shape(
        &mut self,
        cell: Option<&TableCell>,
        width: f32,
        align: Alignment,
        fonts: &FontSet,
        theme: &Theme,
        options: ParseOptions,
        pool: &Pool,
    ) -> Rc<paragraph::Content> {
        // These addresses live in the document for the duration of one layout pass.
        let key = (
            width.to_bits(),
            align as u8,
            cell.map_or(0, |c| c as *const _ as usize),
        );
        if let Some(content) = self.cells.get(&key) {
            return Rc::clone(content);
        }
        let block = cell.map_or_else(
            || SharedBlock::from(crate::core::Block::default()),
            |cell| cell.block(options).clone(),
        );
        let mut shaped = paragraph::shape_aligned(fonts, &block, theme, width, align);
        shaped.park(pool, width, || Source::Block {
            block,
            align,
            inline: true,
        });
        let content = Rc::new(shaped);
        if self.cells.len() < 4096 {
            self.cells.insert(key, Rc::clone(&content));
        }
        content
    }
}

pub(crate) enum Extra {
    Table(Vec<Row>),
    Picture(Image, Rect),
}
pub(crate) struct Row {
    pub(super) rect: Rect,
    header: bool,
    pub(crate) pad: f32,
    pub(crate) cells: Vec<(Rect, Rc<paragraph::Content>)>,
}

impl Extra {
    pub fn width(&self) -> f32 {
        match self {
            Self::Table(rows) => rows.first().map_or(0.0, |r| r.rect.width()),
            Self::Picture(_, rect) => rect.width(),
        }
    }

    pub fn height(&self) -> f32 {
        match self {
            Self::Table(rows) => rows.last().map_or(0.0, |r| r.rect.bottom),
            Self::Picture(_, rect) => rect.height(),
        }
    }

    pub(super) fn paint(
        &self,
        canvas: &Canvas,
        [x, y]: [f32; 2],
        theme: &Theme,
        visible: &std::ops::Range<f32>,
        mut search: &[SearchInk],
        paint_text: &mut impl FnMut(&paragraph::Content, &Canvas, f32, f32),
    ) {
        match self {
            Self::Picture(image, rect) => {
                canvas.draw_image_rect_with_sampling_options(
                    image,
                    None,
                    rect.with_offset((x, y)),
                    SamplingOptions::from(FilterMode::Linear),
                    &Paint::default(),
                );
            }
            Self::Table(rows) => {
                let panel = Paint::new(Color4f::from(theme.table.header), None);
                let line = Paint::new(Color4f::from(theme.table.border), None);
                let edge = theme.table.border_width.max(0.0);
                let stripe = theme
                    .table
                    .stripe
                    .map(|c| Paint::new(Color4f::from(c), None));
                let first = rows.partition_point(|row| y + row.rect.bottom <= visible.start);
                for (i, row) in rows.iter().enumerate().skip(first) {
                    if row.rect.top + y >= visible.end {
                        break;
                    }
                    let (marks, remaining) = search.split_at(
                        search.partition_point(|ink| ink.row.is_some_and(|row| row <= i))
                    );
                    search = remaining;
                    if row.header {
                        canvas.draw_rect(row.rect.with_offset((x, y)), &panel);
                    }
                    if i % 2 == 1 {
                        if let Some(stripe) = &stripe {
                            canvas.draw_rect(row.rect.with_offset((x, y)), stripe);
                        }
                    }
                    for (rect, content) in &row.cells {
                        let r = rect.with_offset((x, y));
                        canvas.draw_rect(
                            Rect::from_xywh(r.right - edge, r.top, edge, r.height()),
                            &line,
                        );
                        if marks.is_empty() {
                            paint_text(content, canvas, r.left + row.pad, r.top + row.pad);
                        } else {
                            paragraph::paint_backgrounds(content, canvas, r.left + row.pad, r.top + row.pad);
                        }
                    }
                    if !marks.is_empty() {
                        SearchInk::paint_all(marks, canvas);
                        for (rect, content) in &row.cells {
                            paragraph::paint_foreground(content, canvas, x + rect.left + row.pad, y + rect.top + row.pad);
                        }
                    }
                    let r = row.rect.with_offset((x, y));
                    canvas.draw_rect(
                        Rect::from_xywh(r.left, r.bottom - edge, r.width(), edge),
                        &line,
                    );
                }
                if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
                    let table_rect = Rect::from_ltrb(
                        x + first.rect.left,
                        y + first.rect.top,
                        x + first.rect.right,
                        y + last.rect.bottom,
                    );
                    let mut border = Paint::new(Color4f::from(theme.table.border), None);
                    border
                        .set_anti_alias(true)
                        .set_stroke(true)
                        .set_stroke_width(edge);
                    if edge > 0.0 {
                        canvas.draw_rect(table_rect.with_inset((edge / 2.0, edge / 2.0)), &border);
                    }
                }
            }
        }
    }
}

pub(crate) fn table_row(
    fonts: &FontSet,
    source: &Table,
    row: &[Arc<TableCell>],
    y: f32,
    cache: &mut CellCache,
    pool: &Pool,
    width: f32,
    theme: &Theme,
    options: ParseOptions,
) -> Row {
    let header = row.first().is_some_and(|cell| cell.header());
    let n = source.align.len().max(1);
    let col = width / n as f32;
    let pad = theme.table.cell_padding.clamp(0.0, ((col - 1.0) / 2.0).max(0.0));
    let mut height = theme.body.line + pad * 2.0;
    let mut cells = Vec::with_capacity(n);
    for j in 0..n {
        let content = cache.shape(
            row.get(j).map(|cell| cell.as_ref()),
            (col - pad * 2.0).max(1.0),
            source.align.get(j).copied().unwrap_or(Alignment::None),
            fonts, theme, options, pool,
        );
        height = height.max(content.height() + pad * 2.0);
        cells.push((Rect::from_xywh(j as f32 * col, y, col, 0.0), content));
    }
    for (rect, _) in &mut cells {
        rect.bottom = y + height;
    }
    Row { rect: Rect::from_xywh(0.0, y, width, height), pad, cells, header }
}

/// 读取文档目录内受限大小的本地图片，缩放与对齐由 `scale_image` 处理。
pub(crate) fn image(root: &Path, dest: &str) -> Option<Image> {
    let path = blocks::local_image(root, dest)?;
    if path.metadata().ok()?.len() > 8 * 1024 * 1024 {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    Image::from_encoded(Data::new_copy(&data))
}

/// 按 HTML 的 width/height 与可用宽度缩放图片，并按对齐方式放置。
pub(crate) fn scale_image(
    img: Image,
    width: Option<f32>,
    height: Option<f32>,
    available: f32,
    align: Alignment,
) -> Option<Extra> {
    let (w, h) = (img.width(), img.height());
    if w <= 0 || h <= 0 || u64::try_from(w).ok()? * u64::try_from(h).ok()? > 16_000_000 {
        return None;
    }
    let natural_w = w as f32;
    let natural_h = h as f32;
    let available = available.clamp(1.0, 8192.0);
    let requested = match (width, height) {
        (Some(w), Some(h)) => Some((w / natural_w).min(h / natural_h)),
        (Some(w), None) => Some(w / natural_w),
        (None, Some(h)) => Some(h / natural_h),
        (None, None) => None,
    };
    let scale = requested
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(1.0)
        .min(available / natural_w);
    let draw_w = natural_w * scale;
    let draw_h = natural_h * scale;
    let x = match align {
        Alignment::Center => (available - draw_w).max(0.0) / 2.0,
        Alignment::Right => (available - draw_w).max(0.0),
        Alignment::Left | Alignment::None => 0.0,
    };
    Some(Extra::Picture(img, Rect::from_xywh(x, 0.0, draw_w, draw_h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_table_runs_share_content_but_keep_geometry_and_style() {
        let fonts = FontSet::default();
        let mut cache = CellCache::default();
        let theme = Theme::dark();
        let options = ParseOptions::default();
        let mut sources = crate::core::table::CellSources::default();
        let cell = sources.cell("sample", false);
        let header = sources.cell("sample", true);
        let mut get = |width, align, cell| {
            cache.shape(Some(cell), width, align, &fonts, &theme, options, &None)
        };
        let normal = get(100.0, Alignment::Left, cell.as_ref());
        assert!(Rc::ptr_eq(
            &normal,
            &get(100.0, Alignment::Left, cell.as_ref())
        ));
        assert!(!Rc::ptr_eq(
            &normal,
            &get(101.0, Alignment::Left, cell.as_ref())
        ));
        assert!(!Rc::ptr_eq(
            &normal,
            &get(100.0, Alignment::Right, cell.as_ref())
        ));
        assert!(!Rc::ptr_eq(
            &normal,
            &get(100.0, Alignment::Left, header.as_ref())
        ));
    }
}
