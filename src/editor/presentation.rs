//! Bind a host's existing reader settings to both rendered editor views.
//! Font fallback belongs to the same caller-configured Renderer, not to this type.
use super::{Editor, SourceDocument, VisualDocument};
use crate::{ParseOptions, Theme};

#[derive(Clone, Debug)]
pub struct EditorPresentation {
    /// Exactly the same Theme that the host uses in its Reader.
    pub rendered_theme: Theme,
    pub parse_options: ParseOptions,
    /// Optional explicit literal-source override. Rendered views never read it.
    pub source_theme_override: Option<Theme>,
}

impl EditorPresentation {
    pub fn new(rendered_theme: Theme, parse_options: ParseOptions) -> Self {
        Self {
            rendered_theme,
            parse_options,
            source_theme_override: None,
        }
    }

    pub fn visual_document(&self, editor: &Editor) -> VisualDocument {
        VisualDocument::new(editor, self.parse_options)
    }

    pub fn source_theme(&self) -> Theme {
        if let Some(theme) = &self.source_theme_override {
            return theme.clone();
        }
        let mut theme = self.rendered_theme.clone();
        // Literal source uses the host's code font family by default and has
        // no Markdown paragraph gaps. It keeps the host's colors and wrapping.
        theme.fonts.body = theme.fonts.code.clone();
        theme.body.line = theme.code.line + 2.;
        theme.margin = 14.;
        theme.paragraph_gap = 0.;
        theme.code_toolbar_enabled = false;
        theme
    }

    /// Shape an IME's provisional characters without parsing them as Markdown
    /// or inserting them into the document. A visual caret inherits its
    /// paragraph/heading type and emphasis from the parsed content.
    pub fn preedit(
        &self,
        text: &str,
        visual: Option<(&VisualDocument, usize)>,
        source: bool,
    ) -> (SourceDocument, Theme) {
        let mut theme = if source {
            self.source_theme()
        } else {
            self.rendered_theme.clone()
        };
        theme.margin = 0.;
        theme.paragraph_gap = 0.;
        // The overlay needs geometry even when a host doesn't paint a persistent selection.
        theme.selection.enabled = true;
        let (face, strike, heading) = if source {
            Default::default()
        } else {
            visual
                .and_then(|(doc, at)| doc.composition_style(at))
                .unwrap_or_default()
        };
        if let Some(level) = heading {
            theme.body = theme.heading[usize::from(level.saturating_sub(1)).min(5)];
            if level == 6 {
                theme.ink = theme.muted;
            }
        }
        (SourceDocument::literal(text, 0, 0, face, strike), theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skia::{surfaces, Color, EncodedImageFormat};
    use crate::{core::blocks::ReaderBlock, FontConfig, FontSource, ReaderDocument, Renderer};

    #[test]
    fn edited_preview_reuses_reader_options_styles_and_font_configuration() {
        let mut theme = Theme::dark();
        theme.body.size = 18.;
        theme.body.line = 27.;
        theme.body_weight = 525;
        theme.heading[0].size = 31.;
        theme.wrap = false;
        theme.link.underline = false;
        theme.paragraph_gap = 6.;
        theme.table.cell_padding = 4.;
        theme.code_title.enabled = true;
        theme.code_copy.enabled = false;
        let appearance = EditorPresentation::new(theme.clone(), ParseOptions { html: false });
        let source = "# Bold标题\n\n[链接](https://example.com) **正文** <mark>标记</mark> 😀\n\n|a|b|\n|-|-|\n|c|d|\n\n```text\nhello\n```\n";
        let renderer = Renderer::default()
            .with_font_config(&FontConfig {
                latin: vec![FontSource::system_default()],
                locale: Some("zh-Hans".into()),
                ..Default::default()
            })
            .unwrap();
        let standalone = ReaderDocument::parse_with_options(source, appearance.parse_options);
        let projected = appearance.visual_document(&Editor::new(source.into()));
        let raster = |doc: &ReaderDocument, theme: &Theme| {
            let layout = renderer.layout_reader(doc, None, 495., theme);
            let mut surface = surfaces::raster_n32_premul((495, 490)).unwrap();
            surface.canvas().clear(theme.background);
            layout.paint(surface.canvas(), 0. ..490., theme);
            let png = surface
                .image_snapshot()
                .encode(None, EncodedImageFormat::PNG, None)
                .unwrap();
            (layout.size(), png.as_bytes().to_vec())
        };
        assert_eq!(
            raster(&standalone, &theme),
            raster(projected.reader(), &appearance.rendered_theme)
        );
        let mut appearance = appearance;
        let mut explicit_source = Theme::light();
        explicit_source.body.size = 23.;
        explicit_source.ink = Color::GREEN;
        appearance.source_theme_override = Some(explicit_source);
        assert_eq!(appearance.source_theme().body.size, 23.);
        assert_eq!(appearance.rendered_theme.body.size, 18.);
        assert_eq!(appearance.rendered_theme.body_weight, 525);
        assert_ne!(appearance.rendered_theme.ink, Color::GREEN);
    }

    #[test]
    fn preedit_preserves_effective_heading_and_emphasis_without_parsing_input() {
        let editor = Editor::new("# 标题\n\n普通 **加粗** 和 *斜体*".into());
        let appearance = EditorPresentation::new(Theme::light(), ParseOptions::default());
        let p = appearance.visual_document(&editor);
        let probe = |search, source| {
            let at = editor.source().find(search).unwrap();
            let (projection, theme) = appearance.preedit("**候选😀**", Some((&p, at)), source);
            let ReaderBlock::Basic(block) = &projection.reader().nodes[0] else {
                panic!("not text");
            };
            let (text, style) = block.styled_text().next().unwrap();
            assert_eq!(text, "**候选😀**");
            (
                theme.body.size,
                style.face.bold,
                style.face.italic,
                theme.fonts.body,
            )
        };
        let (heading, bold, italic, fonts) = probe("标题", false);
        assert_eq!(heading, appearance.rendered_theme.heading[0].size);
        assert!(bold && !italic);
        assert_eq!(fonts, appearance.rendered_theme.fonts.body);
        assert!(probe("加粗", false).1);
        assert!(probe("斜体", false).2);
        let source = probe("标题", true);
        assert!(!source.1 && !source.2);
        assert_eq!(source.3, appearance.rendered_theme.fonts.code);
    }
}
