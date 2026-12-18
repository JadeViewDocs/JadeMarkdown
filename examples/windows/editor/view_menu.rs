//! Mount the platform menu for the shared editor controls.
use super::{
    view::{self, Button},
    App, Mode, UI_LANGUAGE,
};
use jade_markdown::platform::windows::editor_toolbar::{popup_menu, MenuItem};
use std::num::NonZeroIsize;

impl App {
    fn popup_command(
        &mut self,
        button: Button,
        bounds: jade_markdown::skia::Rect,
        items: &[MenuItem<'_>],
        radio: Option<usize>,
    ) -> Option<usize> {
        if self.preedit.is_some() {
            self.notice = "请先完成输入法选词。".into();
            self.redraw();
            return None;
        }
        let v = self.viewport()?;
        let anchor = [
            (bounds.left * v.scale).round() as i32,
            ((bounds.bottom + 3.) * v.scale).round() as i32,
        ];
        self.clear_caret();
        self.open_menu = Some(button);
        self.present_accessibility(v);
        // This example owns the live HWND; Windows presents and navigates the menu.
        let result = unsafe { popup_menu(NonZeroIsize::new(self.hwnd)?, anchor, items, radio) };
        self.open_menu = None;
        self.redraw();
        match result {
            Ok(index) => index,
            Err(error) => {
                self.notice = error.to_string();
                None
            }
        }
    }

    pub(super) fn show_view_menu(&mut self) {
        let state = self.toolbar_state();
        let width = self.viewport().map_or(530., |v| v.width);
        let names =
            Mode::CHOICES.map(|mode| format!("{}\t{}", mode.label(UI_LANGUAGE), mode.shortcut()));
        let items = names.each_ref().map(|label| MenuItem {
            label,
            enabled: true,
        });
        let checked = Mode::CHOICES.iter().position(|&mode| mode == self.mode);
        if let Some(index) = self.popup_command(
            Button::View,
            view::view_menu_bounds(width, state),
            &items,
            checked,
        ) {
            self.switch(Mode::CHOICES[index]);
        }
    }

    #[cfg(feature = "editor-toolbar")]
    pub(super) fn show_overflow_menu(&mut self) {
        let Some(v) = self.viewport() else {
            return;
        };
        let state = self.toolbar_state();
        let layout = jade_markdown::editor::toolbar::layout_toolbar(v.width, state);
        let names: Vec<_> = layout
            .overflow
            .iter()
            .map(|button| {
                let (label, shortcut) = (button.label(UI_LANGUAGE), button.shortcut());
                if shortcut.is_empty() {
                    label.to_owned()
                } else {
                    format!("{label}\t{shortcut}")
                }
            })
            .collect();
        let items: Vec<_> = names
            .iter()
            .zip(&layout.overflow)
            .map(|(label, &button)| MenuItem {
                label,
                enabled: state.enabled(button),
            })
            .collect();
        if !items.iter().any(|item| item.enabled) {
            return;
        }
        let bounds = layout
            .item(Button::Overflow)
            .map_or(layout.view_anchor, |item| item.bounds);
        if let Some(index) = self.popup_command(Button::Overflow, bounds, &items, None) {
            self.button(layout.overflow[index]);
        }
    }
}
