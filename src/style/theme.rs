//! MarkNative block and typography ratios, adapted to a 14 px desktop body.
use skia_safe::Color;

#[derive(Clone, Copy, Debug)]
pub struct Type {
    pub size: f32,
    pub line: f32,
}

#[derive(Clone, Debug)]
pub struct Fonts {
    pub body: Vec<String>,
    pub code: Vec<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct SelectionStyle {
    pub enabled: bool,
    pub background: Color,
    pub foreground: Option<Color>,
}

#[derive(Clone, Copy, Debug)]
pub struct LinkStyle {
    pub enabled: bool,
    pub color: Color,
    pub underline: bool,
}

/// 链接悬停提示框样式，类似浏览器左下角的状态提示。
#[derive(Clone, Copy, Debug)]
pub struct LinkTipStyle {
    pub enabled: bool,
    pub background: Color,
    pub foreground: Color,
    pub border: Color,
    pub font_size: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub radius: f32,
    /// 背景模糊半径（高斯 sigma）；`0` 关闭，配合半透明 `background` 呈现毛玻璃效果。
    pub blur: f32,
    /// 提示框最大宽度；超出时中间省略 URL 路径。
    pub max_width: f32,
    /// 提示框与链接区域之间的间距。
    pub offset: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct TableStyle {
    pub header: Color,
    pub stripe: Option<Color>,
    pub border: Color,
    pub border_width: f32,
    pub cell_padding: f32,
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub fonts: Fonts,
    pub selection: SelectionStyle,
    pub link: LinkStyle,
    pub link_tip: LinkTipStyle,
    pub wrap: bool,
    pub table: TableStyle,
    pub quote_rule_width: f32,
    pub rule_width: f32,
    pub code_corner: f32,
    pub code_inline_background: Color,
    /// HTML `<mark>` 高亮背景色。
    pub mark_background: Color,
    /// 代码高亮主题名（Two Face / bat 主题，如 `OneHalfDark`、`Monokai Extended`）；
    /// `None` 时使用内置的 IDE 风格深浅配色。仅启用 `syntax` feature 时生效。
    pub syntax_theme: Option<String>,
    /// 次要文字颜色，用于引用块、列表标记和六级标题。
    pub muted: Color,
    /// 一级/二级标题下方分隔线颜色；`None` 关闭。
    pub heading_rule: Option<Color>,
    /// 标题分隔线与标题文字、下方段落的间距。
    pub heading_rule_gap: f32,
    pub search_highlight: Color,
    pub active_search_highlight: Color,
    pub body: Type,
    /// Requested OpenType weight for non-bold prose (1–1000). Windows defaults
    /// to 500, other systems to 400. The selected font can use a nearby weight.
    /// Headings, Markdown bold, and code keep their own typography.
    pub body_weight: u16,
    pub heading: [Type; 6],
    pub code: Type,
    pub margin: f32,
    pub paragraph_gap: f32,
    pub heading_top: f32,
    pub heading_bottom: f32,
    pub item_gap: f32,
    pub list_indent: f32,
    pub code_padding: f32,
    /// Space above code text reserved for a host-provided toolbar.
    pub code_header_height: f32,
    pub code_toolbar_enabled: bool,
    pub code_copy: super::code_copy::CodeCopyStyle,
    pub code_title: super::code_title::CodeTitleStyle,
    pub quote_padding: f32,
    pub ink: Color,
    pub background: Color,
    pub panel: Color,
    pub outline: Color,
}

impl Theme {
    /// 深色预设，参考 Typora / GitHub Dark 的中性灰蓝配色与留白。
    pub fn dark() -> Self {
        let background = Color::from_rgb(29, 32, 37);
        let panel = Color::from_rgb(38, 43, 51);
        let outline = Color::from_rgb(59, 66, 77);
        let ink = Color::from_rgb(214, 220, 229);
        let muted = Color::from_rgb(154, 164, 178);
        let link = Color::from_rgb(88, 166, 255);
        Self {
            fonts: Fonts {
                body: ["Segoe UI", "Microsoft YaHei UI", "Segoe UI Emoji"]
                    .map(str::to_owned)
                    .to_vec(),
                code: ["Consolas", "Microsoft YaHei UI", "Segoe UI Emoji"]
                    .map(str::to_owned)
                    .to_vec(),
            },
            selection: SelectionStyle {
                enabled: true,
                background: Color::from_argb(112, 88, 166, 255),
                foreground: None,
            },
            link: LinkStyle {
                enabled: true,
                color: link,
                underline: true,
            },
            link_tip: LinkTipStyle {
                enabled: true,
                background: Color::from_argb(190, 8, 9, 11),
                foreground: Color::from_rgb(245, 246, 248),
                border: Color::from_argb(190, 8, 9, 11),
                font_size: 13.0,
                padding_x: 6.0,
                padding_y: 3.0,
                radius: 6.0,
                blur: 12.0,
                max_width: 520.0,
                offset: 6.0,
            },
            wrap: true,
            table: TableStyle {
                header: panel,
                stripe: Some(Color::from_rgb(33, 37, 44)),
                border: outline,
                border_width: 1.0,
                cell_padding: 8.0,
            },
            quote_rule_width: 3.0,
            rule_width: 1.0,
            code_corner: 8.0,
            code_inline_background: Color::from_rgb(51, 58, 70),
            mark_background: Color::from_rgb(91, 74, 24),
            syntax_theme: None,
            muted,
            heading_rule: Some(outline),
            heading_rule_gap: 6.0,
            search_highlight: Color::from_argb(110, 210, 158, 50),
            active_search_highlight: Color::from_argb(165, 245, 164, 42),
            body: Type {
                size: 15.0,
                line: 24.0,
            },
            body_weight: if cfg!(target_os = "windows") { 500 } else { 400 },
            heading: [
                (28.0, 38.0),
                (22.0, 31.0),
                (18.0, 27.0),
                (16.0, 24.0),
                (15.0, 23.0),
                (15.0, 23.0),
            ]
            .map(|(size, line)| Type { size, line }),
            code: Type {
                size: 13.0,
                line: 20.0,
            },
            margin: 28.0,
            paragraph_gap: 14.0,
            heading_top: 24.0,
            heading_bottom: 10.0,
            item_gap: 6.0,
            list_indent: 20.0,
            code_padding: 16.0,
            code_header_height: 0.0,
            code_toolbar_enabled: true,
            code_copy: super::code_copy::CodeCopyStyle::default(),
            code_title: super::code_title::CodeTitleStyle::default(),
            quote_padding: 10.0,
            ink,
            background,
            panel,
            outline,
        }
    }

    /// 浅色主题预设，参考 Typora / GitHub 的白色纸张配色与留白。
    pub fn light() -> Self {
        let mut theme = Self::dark();
        theme.ink = Color::from_rgb(36, 41, 47);
        theme.muted = Color::from_rgb(101, 109, 118);
        theme.background = Color::from_rgb(255, 255, 255);
        theme.panel = Color::from_rgb(244, 246, 248);
        theme.outline = Color::from_rgb(208, 215, 222);
        theme.heading_rule = Some(Color::from_rgb(216, 222, 228));
        theme.table = TableStyle {
            header: theme.panel,
            stripe: Some(Color::from_rgb(250, 251, 252)),
            border: theme.outline,
            border_width: 1.0,
            cell_padding: 8.0,
        };
        theme.code_inline_background = Color::from_rgb(231, 235, 240);
        theme.mark_background = Color::from_rgb(255, 248, 197);
        theme.link.color = Color::from_rgb(9, 105, 218);
        theme.selection.background = Color::from_argb(102, 9, 105, 218);
        theme.search_highlight = Color::from_argb(110, 255, 212, 0);
        theme.active_search_highlight = Color::from_argb(165, 255, 196, 0);
        theme.code_title.color = Color::from_rgb(87, 96, 106);
        theme.code_copy.normal.fill = theme.panel;
        theme.code_copy.normal.outline = Color::from_rgb(208, 215, 222);
        theme.code_copy.normal.ink = Color::from_rgb(87, 96, 106);
        theme.code_copy.hovered.fill = Color::from_rgb(255, 255, 255);
        theme.code_copy.hovered.outline = Color::from_rgb(175, 184, 193);
        theme.code_copy.hovered.ink = Color::from_rgb(36, 41, 47);
        theme.code_copy.pressed.fill = Color::from_rgb(221, 232, 244);
        theme.code_copy.pressed.outline = Color::from_rgb(84, 134, 194);
        theme.code_copy.pressed.ink = Color::from_rgb(9, 65, 132);
        theme
    }
}
