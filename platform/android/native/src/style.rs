use jade_markdown::Theme;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Style {
    pub text_scale: f32,
    pub dark: bool,
    pub toolbar: bool,
}

impl Style {
    pub fn theme(self) -> Theme {
        let mut theme = if self.dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        theme.fonts.body = vec!["sans-serif".into()];
        theme.fonts.code = vec!["monospace".into(), "sans-serif".into()];
        theme.margin = 16.0;
        theme.code_padding = 12.0;
        theme.paragraph_gap = 12.0;
        theme.heading_top = 16.0;
        theme.code_toolbar_enabled = self.toolbar;
        theme.code_copy.enabled = self.toolbar;
        theme.code_title.enabled = self.toolbar;
        for ty in theme
            .heading
            .iter_mut()
            .chain([&mut theme.body, &mut theme.code])
        {
            ty.size *= self.text_scale;
            ty.line *= self.text_scale;
        }
        theme.code_copy.font_size *= self.text_scale;
        theme.code_title.font_size *= self.text_scale;
        theme.code_copy.height = 36.0_f32.max(theme.code_copy.font_size * 1.6);
        theme.code_title.height = theme.code_copy.height;
        theme
    }
}
