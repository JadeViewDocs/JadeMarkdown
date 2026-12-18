//! Connect the library's code toolbar to the example's input and viewport.
use super::Reader;
use jade_markdown::{CodeBlock, Layout, Theme};
use skia_safe::{Canvas, Font};
use std::ops::Range;

impl Reader {
    pub(super) fn copy_button_at(&self) -> Option<(CodeBlock<'_>, usize)> {
        let (layout, view, point) = self.presented_point()?;
        let font = &self.native.as_ref()?.code_font;
        let block = layout.code_copy_at(point, &self.theme, font)?;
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
    layout.paint_code_copy(canvas, visible, point, pressed, theme, font);
}
