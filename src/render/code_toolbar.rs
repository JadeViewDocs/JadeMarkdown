//! Shared geometry and paint for a code block's Copy control.
use crate::{CodeBlock, CopyButtonState, Layout, Theme};
use skia_safe::{Canvas, Contains, Font, Point};
use std::ops::Range;

impl Layout {
    pub fn code_copy_at(&self, at: [f32; 2], theme: &Theme, font: &Font) -> Option<CodeBlock<'_>> {
        if !theme.code_toolbar_enabled || !theme.code_copy.enabled {
            return None;
        }
        self.code_blocks(at[1]..at[1] + 1.0).find(|block| {
            theme.code_copy.bounds(block.bounds, font)
                .is_some_and(|bounds| bounds.contains(Point::new(at[0], at[1])))
        })
    }

    pub fn paint_code_copy(
        &self,
        canvas: &Canvas,
        visible: Range<f32>,
        at: [f32; 2],
        pressed: Option<usize>,
        theme: &Theme,
        font: &Font,
    ) {
        let style = &theme.code_copy;
        if !theme.code_toolbar_enabled || !style.enabled {
            return;
        }
        let pointer = Point::new(at[0], at[1]);
        for code in self.code_blocks(visible.clone()) {
            let Some(bounds) = style.bounds(code.bounds, font) else { continue };
            if bounds.top >= visible.end || bounds.bottom <= visible.start {
                continue;
            }
            let state = if !bounds.contains(pointer) {
                CopyButtonState::Normal
            } else if pressed == Some(code.index) {
                CopyButtonState::Pressed
            } else {
                CopyButtonState::Hovered
            };
            style.paint(canvas, bounds, font, state);
        }
    }
}
