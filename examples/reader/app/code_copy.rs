//! The reader draws its own code toolbar. The library only supplies block geometry and text.
use super::Reader;
use jade_markdown::{CodeBlock, CopyButtonState, Layout, Theme};
use skia_safe::{Canvas, Contains, Font, Point};
use std::ops::Range;

impl Reader {
    pub(super) fn copy_button_at(&self) -> Option<(CodeBlock<'_>, usize)> {
        if !self.theme.code_toolbar_enabled {
            return None;
        }
        let (layout, view, p) = self.presented_point()?;
        let font = &self.native.as_ref()?.code_font;
        let block = layout.code_blocks(p[1]..p[1] + 1.0).find(|b| {
            self.theme.code_copy.bounds(b.bounds, font)
                .is_some_and(|r| r.contains(Point::from((p[0], p[1]))))
        })?;
        Some((block, block.index + view.first))
    }

    pub(super) fn click_code_copy(&mut self, down: bool) -> bool {
        if down {
            self.pressed_copy = self.copy_button_at().map(|(_, index)| index);
            return self.pressed_copy.is_some();
        }
        let Some(pressed) = self.pressed_copy.take() else {
            return false;
        };
        if let Some((block, index)) = self.copy_button_at().filter(|(_, index)| *index == pressed) {
            let mut event = block.copy_event();
            if let jade_markdown::Event::CodeCopy { index: event_index, .. } = &mut event {
                *event_index = index;
            }
            if let Some((layout, _)) = self.presented_layout() {
                layout.emit(event);
            }
        }
        true
    }
}

pub(super) fn paint(
    canvas: &Canvas,
    layout: &Layout,
    visible: Range<f32>,
    point: [f32; 2],
    pressed: Option<usize>,
    theme: &Theme,
    font: &Font,
) {
    let style = &theme.code_copy;
    if !theme.code_toolbar_enabled || !style.enabled {
        return;
    }
    let pointer = Point::from((point[0], point[1]));
    for code in layout.code_blocks(visible.clone()) {
        let Some(r) = style.bounds(code.bounds, font) else {
            continue;
        };
        if r.top >= visible.end || r.bottom <= visible.start {
            continue;
        }
        let state = if !r.contains(pointer) {
            CopyButtonState::Normal
        } else if pressed == Some(code.index) {
            CopyButtonState::Pressed
        } else {
            CopyButtonState::Hovered
        };
        style.paint(canvas, r, font, state);
    }
}
