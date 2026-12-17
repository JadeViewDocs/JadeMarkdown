//! Interactive tools for the Win32 demo. The library remains host-independent.
use super::Reader;
use jade_markdown::{ParseOptions, Theme};
use skia_safe::{Canvas, Color, Color4f, Contains, Font, Paint, Point, Rect};
use winit::keyboard::{Key, NamedKey};

pub(super) const WIDTH: f32 = 232.0;
const TOP: f32 = 38.0;
const INSET: f32 = 14.0;
const FIRST: f32 = 102.0;
const STEP: f32 = 42.0;

impl Reader {
    pub(super) fn sidebar_width(&self, width: f32) -> f32 {
        if self.tools_open && width >= 680.0 {
            WIDTH
        } else {
            0.0
        }
    }

    pub(super) fn on_sidebar(&self) -> bool {
        self.presented.and_then(|view| view.sidebar_left).is_some_and(|left| {
            self.pointer.x as f32 >= left && self.pointer.y as f32 >= TOP
        })
    }

    /// 鼠标是否位于当前已绘制的侧边栏设置行。
    pub(super) fn on_sidebar_row(&self) -> bool {
        if !self.on_sidebar() { return false; }
        let Some(left) = self.presented.and_then(|view| view.sidebar_left) else { return false };
        let x = self.pointer.x as f32 - left;
        let y = self.pointer.y as f32 - FIRST;
        (INSET..WIDTH - INSET).contains(&x)
            && y >= 0.0
            && y % STEP < 30.0
            && ((y / STEP) as usize) <= 8
    }

    pub(super) fn tools_key(&mut self, key: &Key) -> bool {
        if matches!(key, Key::Named(NamedKey::F12)) {
            self.tools_open = !self.tools_open;
            self.zoom_edit = None;
            self.invalidate();
            return true;
        }
        let Some(edit) = &mut self.zoom_edit else {
            return false;
        };
        match key {
            Key::Named(NamedKey::Enter) => {
                let parsed = edit.parse::<u16>().ok();
                self.zoom_edit = None;
                if let Some(value) = parsed {
                    self.set_zoom(f32::from(value) / 100.0);
                }
            }
            Key::Named(NamedKey::Escape) => self.zoom_edit = None,
            Key::Named(NamedKey::Backspace) => {
                edit.pop();
            }
            Key::Character(value)
                if edit.len() < 3 && value.len() == 1 && value.as_bytes()[0].is_ascii_digit() =>
            {
                edit.push_str(value);
            }
            _ => {}
        }
        true
    }

    pub(super) fn tools_click(&mut self, down: bool) -> bool {
        if !self.on_sidebar() {
            if down {
                self.zoom_edit = None;
            }
            return false;
        }
        self.pressed = None;
        self.pressed_copy = None;
        self.last_click = None;
        self.active_word = None;
        if !down {
            return true;
        }
        self.zoom_edit = None;
        let Some(n) = &self.native else { return true };
        let Some(left) = self.presented.and_then(|view| view.sidebar_left) else { return true };
        let x = self.pointer.x as f32 - left;
        let y = self.pointer.y as f32 - FIRST;
        if !(INSET..WIDTH - INSET).contains(&x) || y < 0.0 || y % STEP >= 30.0 {
            return true;
        }
        // Paint and hit testing share the same row origin, pitch and height.
        match (y / STEP) as usize {
            0 if x < INSET + 34.0 => self.set_zoom(self.zoom - 0.1),
            0 if x > WIDTH - INSET - 34.0 => self.set_zoom(self.zoom + 0.1),
            0 => {
                self.search = None;
                self.matches.clear();
                n.window.set_ime_allowed(false);
                self.zoom_edit = Some(String::new());
                return true;
            }
            1 => {
                let old = self.theme.clone();
                let light = old.background == Theme::dark().background;
                self.theme = if light {
                    light_theme(old)
                } else {
                    dark_colors(old)
                };
            }
            2 => {
                self.theme.wrap = !self.theme.wrap;
                self.scroll[0] = 0.0;
            }
            3 => self.theme.selection.enabled = !self.theme.selection.enabled,
            4 => self.theme.code_toolbar_enabled = !self.theme.code_toolbar_enabled,
            5 => {
                self.options.html = !self.options.html;
                self.reparse();
            }
            6 => self.theme.link.underline = !self.theme.link.underline,
            7 if x < WIDTH * 0.5 => self.theme.body.size = (self.theme.body.size - 1.0).max(8.0),
            7 => self.theme.body.size = (self.theme.body.size + 1.0).min(32.0),
            8 => {
                self.theme = default_theme();
                self.options = ParseOptions::default();
                self.reparse();
                self.zoom = 1.0;
                self.scroll = [0.0; 2];
                self.scroll_target = None;
            }
            _ => return true,
        }
        self.invalidate();
        true
    }
}

pub(super) fn default_theme() -> Theme {
    let mut theme = Theme::dark();
    theme.code_title.enabled = true;
    theme.code_copy.enabled = true;
    theme
}

fn light_theme(mut t: Theme) -> Theme {
    let palette = Theme::light();
    recolor(&mut t, &palette);
    t
}

fn dark_colors(mut t: Theme) -> Theme {
    let palette = Theme::dark();
    recolor(&mut t, &palette);
    t
}

fn recolor(theme: &mut Theme, palette: &Theme) {
    theme.ink = palette.ink;
    theme.muted = palette.muted;
    theme.background = palette.background;
    theme.panel = palette.panel;
    theme.outline = palette.outline;
    theme.heading_rule = palette.heading_rule;
    theme.selection.background = palette.selection.background;
    theme.selection.foreground = palette.selection.foreground;
    theme.link.color = palette.link.color;
    theme.table = palette.table;
    theme.code_inline_background = palette.code_inline_background;
    theme.mark_background = palette.mark_background;
    theme.search_highlight = palette.search_highlight;
    theme.active_search_highlight = palette.active_search_highlight;
    theme.code_title.color = palette.code_title.color;
    theme.code_copy.normal = palette.code_copy.normal;
    theme.code_copy.hovered = palette.code_copy.hovered;
    theme.code_copy.pressed = palette.code_copy.pressed;
}

pub(super) struct SidebarState<'a> {
    pub left: f32,
    pub height: f32,
    pub zoom: f32,
    pub edit: Option<&'a str>,
    pub pointer: [f32; 2],
    pub html: bool,
    pub backend: &'static str,
}

pub(super) fn paint(c: &Canvas, font: &Font, theme: &Theme, state: SidebarState<'_>) {
    let SidebarState {
        left,
        height,
        zoom,
        edit,
        pointer,
        html,
        backend,
    } = state;
    let panel = Rect::from_xywh(left, TOP, WIDTH, (height - TOP).max(0.0));
    c.save();
    c.clip_rect(panel, None, false);
    c.draw_rect(panel, &Paint::new(Color4f::from(theme.panel), None));
    c.draw_rect(
        Rect::from_xywh(left, TOP, 1.0, panel.height()),
        &Paint::new(Color4f::from(theme.outline), None),
    );
    let mut heading = font.clone();
    heading.set_size(18.0);
    label(c, "Debug tools", left + INSET, 65.0, &heading, theme.ink);
    label(
        c,
        backend,
        left + INSET,
        84.0,
        font,
        theme.ink,
    );

    let zoom_label = edit.map_or_else(
        || format!("{}%", (zoom * 100.0).round()),
        |s| format!("{s}|"),
    );
    let is_light = theme.background != Theme::dark().background;
    let on = |value| if value { "On" } else { "Off" };
    let labels = [
        format!("-          Zoom {zoom_label}          +"),
        format!("Theme     {}", if is_light { "Light" } else { "Dark" }),
        format!("Wrap     {}", on(theme.wrap)),
        format!("Selection     {}", on(theme.selection.enabled)),
        format!("Code toolbar     {}", on(theme.code_toolbar_enabled)),
        format!("HTML     {}", on(html)),
        format!("Link underline     {}", on(theme.link.underline)),
        format!("-        Body {:.0} px        +", theme.body.size),
        "Reset settings".into(),
    ];
    for (index, text) in labels.iter().enumerate() {
        let y = FIRST + index as f32 * STEP;
        let rect = Rect::from_xywh(left + INSET, y, WIDTH - INSET * 2.0, 30.0);
        let hover = rect.contains(Point::new(pointer[0], pointer[1]));
        let color = if hover || (index == 0 && edit.is_some()) {
            theme.outline
        } else {
            theme.background
        };
        let mut button = Paint::new(Color4f::from(color), None);
        button.set_anti_alias(true);
        c.draw_round_rect(rect, 5.0, 5.0, &button);
        label(c, text, rect.left + 10.0, y + 19.0, font, theme.ink);
    }
    label(
        c,
        "Click the zoom value to edit.",
        left + INSET,
        FIRST + STEP * 9.0 + 11.0,
        font,
        theme.ink,
    );
    c.restore();
}

fn label(c: &Canvas, text: &str, x: f32, y: f32, font: &Font, color: Color) {
    let mut paint = Paint::new(Color4f::from(color), None);
    paint.set_anti_alias(true);
    c.draw_str(text, (x, y), font, &paint);
}
