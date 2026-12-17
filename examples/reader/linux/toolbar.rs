//! Native X11 clipboard ownership and code-button input. Layout and styling stay in the crate.
use super::page::{Page, View};
use jade_markdown::{CopyButtonState, Theme};
use skia_safe::{Canvas, Contains, Font, FontMgr, FontStyle, Point};
use std::ops::Range;
use x11_clipboard::Clipboard;

pub(super) struct Toolbar {
    clipboard: Clipboard,
    font: Font,
    pressed: Option<usize>,
}

impl Toolbar {
    pub fn new() -> Option<Self> {
        let face = FontMgr::new().legacy_make_typeface(None, FontStyle::normal())?;
        // Hold the X11 selection owner for the lifetime of the reader. If it cannot be
        // created, leave the language labels on but do not draw an unusable Copy button.
        let clipboard = Clipboard::new()
            .inspect_err(|error| eprintln!("X11 clipboard unavailable: {error}"))
            .ok()?;
        Some(Self {
            clipboard,
            font: Font::new(face, 12.0),
            pressed: None,
        })
    }

    pub fn cancel(&mut self) {
        self.pressed = None;
    }

    pub fn click(&mut self, down: bool, page: &Page, point: [f32; 2], theme: &Theme) -> bool {
        let hovered = page
            .view()
            .and_then(|view| hit(&view, point, theme, &self.font));
        if down {
            self.pressed = hovered;
            return self.pressed.is_some();
        }
        let Some(pressed) = self.pressed.take() else {
            return false;
        };
        if let Some(text) = hovered
            .filter(|index| *index == pressed)
            .and_then(|index| page.code_source(index))
        {
            self.copy(text.into_owned());
        }
        true
    }

    pub fn copy(&self, text: String) {
        let atoms = &self.clipboard.setter.atoms;
        if let Err(error) = self.clipboard.store(atoms.clipboard, atoms.utf8_string, text.into_bytes()) {
            eprintln!("Could not copy code to the X11 clipboard: {error}");
        }
    }

    #[cfg(feature = "linux-accessibility")]
    pub fn copy_font(&self) -> &Font {
        &self.font
    }

    pub fn paint(
        &self,
        canvas: &Canvas,
        view: &View<'_>,
        visible: Range<f32>,
        [x, y]: [f32; 2],
        theme: &Theme,
    ) {
        if !theme.code_toolbar_enabled {
            return;
        }
        let pointer = Point::new(x, y + view.scroll);
        for block in view.layout.code_blocks(visible.clone()) {
            let Some(rect) = theme.code_copy.bounds(block.bounds, &self.font) else {
                continue;
            };
            if rect.top >= visible.end || rect.bottom <= visible.start {
                continue;
            }
            let state = if !rect.contains(pointer) {
                CopyButtonState::Normal
            } else if self.pressed == Some(view.first + block.index) {
                CopyButtonState::Pressed
            } else {
                CopyButtonState::Hovered
            };
            theme.code_copy.paint(canvas, rect, &self.font, state);
        }
    }
}

fn hit(view: &View<'_>, [x, y]: [f32; 2], theme: &Theme, font: &Font) -> Option<usize> {
    if !theme.code_toolbar_enabled {
        return None;
    }
    let y = y + view.scroll;
    let pointer = Point::new(x, y);
    view.layout.code_blocks(y..y + 1.0).find_map(|block| {
        let rect = theme.code_copy.bounds(block.bounds, font)?;
        rect.contains(pointer).then_some(view.first + block.index)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jade_markdown::{ReaderDocument, Renderer};

    #[test]
    fn hit_in_rebased_view_copies_the_right_original_code_body() {
        let doc = ReaderDocument::parse(concat!(
            "```text\nfirst\n```\n\n",
            "Between.\n\n",
            "```rust\nlet x = 42;\n    println!(\"中文\");\n\n```\n",
        ));
        let mut theme = Theme::dark();
        theme.code_title.enabled = true;
        theme.code_copy.enabled = true;
        let font = Font::new(
            FontMgr::new()
                .legacy_make_typeface(None, FontStyle::normal())
                .unwrap(),
            12.0,
        );
        let engine = Renderer::default();
        for width in [360.0, 520.0] {
            let first = 2;
            let layout = engine.layout_reader_window(&doc, None, width, &theme, first..3);
            let view = View {
                layout: &layout,
                first,
                scroll: 8.0,
            };
            let block = layout.code_blocks(0.0..500.0).next().unwrap();
            let rect = theme.code_copy.bounds(block.bounds, &font).unwrap();
            let point = [rect.center_x(), rect.center_y() - view.scroll];
            let index = hit(&view, point, &theme, &font).unwrap();
            assert_eq!(index, 2);
            assert_eq!(
                doc.code_source(index).as_deref(),
                Some("let x = 42;\n    println!(\"中文\");\n\n")
            );
            assert_eq!(hit(&view, [point[0], point[1] + 50.0], &theme, &font), None);
            theme.code_copy.enabled = false;
            assert_eq!(hit(&view, point, &theme, &font), None);
            theme.code_copy.enabled = true;
        }
    }
}
