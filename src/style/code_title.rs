//! Configurable language heading for a code block. Hosts may provide their own heading instead.
use skia_safe::{Canvas, Color, Color4f, Font, Paint, Rect};

const DEFAULT_FALLBACK: &str = "纯文本";

#[derive(Clone, Debug)]
pub struct CodeTitleStyle {
    pub enabled: bool,
    pub fallback: String,
    /// Overrides are matched against the fenced language token, case-insensitively.
    pub aliases: Vec<(String, String)>,
    pub color: Color,
    pub height: f32,
    pub inset: f32,
    pub font_size: f32,
}

impl Default for CodeTitleStyle {
    fn default() -> Self {
        Self {
            enabled: false,
            fallback: DEFAULT_FALLBACK.into(),
            aliases: Vec::new(),
            color: Color::from_rgb(154, 164, 178),
            height: 25.0,
            inset: 12.0,
            font_size: 12.0,
        }
    }
}

impl CodeTitleStyle {
    pub fn header_height(&self) -> f32 {
        if self.enabled {
            self.height.max(0.0) + 6.0
        } else {
            0.0
        }
    }

    pub fn label<'a>(&'a self, language: Option<&'a str>) -> &'a str {
        let Some(language) = language else {
            return &self.fallback;
        };
        if let Some((_, label)) = self
            .aliases
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(language))
        {
            return label;
        }
        Self::standard_label(Some(language), &self.fallback)
    }

    pub(crate) fn default_label(language: Option<&str>) -> &str {
        Self::standard_label(language, DEFAULT_FALLBACK)
    }

    fn standard_label<'a>(language: Option<&'a str>, fallback: &'a str) -> &'a str {
        let Some(language) = language else { return fallback };
        match language {
            "rust" | "rs" => "Rust",
            "python" | "py" => "Python",
            "javascript" | "js" => "JavaScript",
            "typescript" | "ts" => "TypeScript",
            "cpp" | "c++" => "C++",
            "c" => "C",
            "cs" | "csharp" => "C#",
            "html" => "HTML",
            "css" => "CSS",
            "json" => "JSON",
            "xml" => "XML",
            "bash" | "sh" => "Shell",
            "powershell" | "pwsh" | "ps1" => "PowerShell",
            "text" | "plain" | "plaintext" | "txt" => fallback,
            other => other,
        }
    }

    pub fn paint(
        &self,
        canvas: &Canvas,
        block: Rect,
        right: f32,
        language: Option<&str>,
        font: &Font,
    ) {
        if !self.enabled {
            return;
        }
        let left = block.left + self.inset.max(0.0);
        if right <= left {
            return;
        }
        let r = Rect::from_ltrb(
            left,
            block.top + 6.0,
            right,
            block.top + self.header_height(),
        );
        let mut font = font.clone();
        font.set_size(self.font_size.max(1.0));
        let (_, metrics) = font.metrics();
        let baseline = r.center_y() - (metrics.ascent + metrics.descent) / 2.0;
        let mut paint = Paint::new(Color4f::from(self.color), None);
        paint.set_anti_alias(true);
        canvas.save();
        canvas.clip_rect(r, None, false);
        canvas.draw_str(self.label(language), (left, baseline), &font, &paint);
        canvas.restore();
    }
}
