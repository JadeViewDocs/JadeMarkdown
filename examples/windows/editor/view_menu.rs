//! Mount the platform menu for the shared editor controls.
use super::{
    view::{self, Button, ControlId},
    App, Mode, UI_LANGUAGE,
};
use jade_markdown::platform::windows::editor_toolbar::{popup_menu, MenuItem};
use std::num::NonZeroIsize;

impl App {
    fn popup_command(
        &mut self,
        button: ControlId,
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
        if self.toolbar_height() == 0. {
            return;
        }
        let width = self.viewport().map_or(530., |v| v.width);
        #[cfg(feature = "editor-toolbar")]
        let Some(anchor) = self.configured_toolbar(width).view_anchor
        else {
            return;
        };
        #[cfg(not(feature = "editor-toolbar"))]
        let anchor = view::view_menu_bounds(width, self.toolbar_state());
        let names =
            Mode::CHOICES.map(|mode| format!("{}\t{}", mode.label(UI_LANGUAGE), mode.shortcut()));
        let items = names.each_ref().map(|label| MenuItem {
            label,
            enabled: true,
        });
        let checked = Mode::CHOICES.iter().position(|&mode| mode == self.mode);
        if let Some(index) =
            self.popup_command(view::builtin(Button::View), anchor, &items, checked)
        {
            self.switch(Mode::CHOICES[index]);
        }
    }

    #[cfg(feature = "editor-toolbar")]
    pub(super) fn show_overflow_menu(&mut self) {
        let Some(v) = self.viewport() else {
            return;
        };
        let layout = self.configured_toolbar(v.width);
        let names: Vec<_> = layout
            .overflow
            .iter()
            .map(|item| {
                if item.shortcut.is_empty() {
                    item.label.to_owned()
                } else {
                    format!("{}\t{}", item.label, item.shortcut)
                }
            })
            .collect();
        let ids: Vec<_> = layout
            .overflow
            .iter()
            .map(|item| (item.id, item.enabled))
            .collect();
        let items: Vec<_> = names
            .iter()
            .zip(&ids)
            .map(|(label, (_, enabled))| MenuItem {
                label,
                enabled: *enabled,
            })
            .collect();
        let overflow = view::builtin(Button::Overflow);
        let Some(bounds) = layout
            .items
            .iter()
            .find(|item| item.id == overflow && item.enabled)
            .map(|item| item.bounds)
        else {
            return;
        };
        if let Some(index) = self.popup_command(overflow, bounds, &items, None) {
            self.activate_control(ids[index].0);
        }
    }
}
