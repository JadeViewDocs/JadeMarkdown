//! Input and OS actions live in the host, separate from document rendering.
use super::view::scroll_thumb;
use super::Reader;
use jade_markdown::{skia::Rect, Event, Layout, NoticeStatus, TextPosition};
use std::time::Instant;

#[derive(Clone, Copy)]
pub(super) struct Press {
    pointer: PhysicalPosition<f64>,
    pub(super) anchor: Option<TextPosition>,
    pub(super) defer_document_focus: bool,
}

impl Press {
    fn distance(self, p: PhysicalPosition<f64>, factor: f32) -> f64 {
        ((p.x - self.pointer.x).abs() + (p.y - self.pointer.y).abs()) / f64::from(factor)
    }
}

#[derive(Clone, Copy)]
pub(super) struct ScrollDrag {
    horizontal: bool,
    grab: f32,
}

fn within(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
}
use winit::{
    dpi::PhysicalPosition,
    event::{KeyEvent, MouseScrollDelta},
    keyboard::{Key, NamedKey},
};

impl Reader {
    pub(super) fn key(&mut self, event: &KeyEvent) {
        let KeyEvent {
            logical_key: key,
            text,
            ..
        } = event;
        if self.tools_key(key) {
            return;
        }
        if self.modifiers.control_key() {
            let Key::Character(c) = key else { return };
            match c.to_ascii_lowercase().as_str() {
                "o" => {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Markdown", &["md", "markdown", "txt"])
                        .pick_file()
                    {
                        if let Err(e) = self.load(&path) {
                            self.status = e.to_string();
                        }
                    }
                }
                "f" => {
                    self.search.get_or_insert_with(String::new);
                    if let Some(n) = &self.native {
                        n.window.set_ime_allowed(true);
                    }
                }
                "c" => {
                    if self.copy_selected_picture() {
                        return;
                    }
                    let text = self.selected_text();
                    if !text.is_empty() {
                        match self.copy_text(&text) {
                            Ok(()) => self.notify(NoticeStatus::Success, "Copied text"),
                            Err(error) => self
                                .notify(NoticeStatus::Failure, format!("Could not copy: {error}")),
                        }
                    }
                }
                "+" | "=" => self.set_zoom(self.zoom * 1.1),
                "-" => self.set_zoom(self.zoom / 1.1),
                "0" => self.set_zoom(1.0),
                _ => {}
            }
            return;
        }
        if self.modifiers.alt_key()
            && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("c"))
        {
            self.theme.code_toolbar_enabled = !self.theme.code_toolbar_enabled;
            self.invalidate();
            return;
        }
        if self.modifiers.alt_key()
            && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("z"))
        {
            self.theme.wrap = !self.theme.wrap;
            self.scroll[0] = 0.0;
            self.invalidate();
            return;
        }
        if self.modifiers.alt_key()
            && matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("h"))
        {
            self.options.html = !self.options.html;
            self.reparse();
            return;
        }
        if matches!(key, Key::Named(NamedKey::Escape)) {
            self.search = None;
            self.matches.clear();
            self.selection = None;
            self.active_word = None;
            self.picture_selection = None;
            self.last_click = None;
            if let Some(n) = &self.native {
                n.window.set_ime_allowed(false);
            }
            return;
        }
        if matches!(key, Key::Named(NamedKey::F3))
            || self.search.is_some() && matches!(key, Key::Named(NamedKey::Enter))
        {
            if !self.matches.is_empty() {
                let len = self.matches.len();
                self.active_match = (self.active_match
                    + if self.modifiers.shift_key() {
                        len - 1
                    } else {
                        1
                    })
                    % len;
                self.reveal_hit();
            }
            return;
        }
        if self.search.is_some() {
            if matches!(key, Key::Named(NamedKey::Backspace)) {
                if let Some(s) = &mut self.search {
                    s.pop();
                }
                self.refresh_search();
                self.reveal_hit();
            } else if let Some(s) = text {
                self.search_add(s);
            }
            return;
        }
        match key {
            Key::Named(NamedKey::Home) => self.request_scroll(0.0),
            Key::Named(NamedKey::End) => self.jump_to_end(),
            Key::Named(NamedKey::ArrowUp) => self.scroll_by(-35.0),
            Key::Named(NamedKey::ArrowDown) => self.scroll_by(35.0),
            Key::Named(NamedKey::ArrowLeft) => self.scroll[0] -= 35.0,
            Key::Named(NamedKey::ArrowRight) => self.scroll[0] += 35.0,
            Key::Named(NamedKey::PageUp) => self.scroll_page(-1.0),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => self.scroll_page(1.0),
            _ => {}
        }
    }

    pub(super) fn scroll_page(&mut self, pages: f32) {
        self.scroll_by(pages * 0.9 * self.viewport()[1]);
    }

    pub(super) fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(0.5, 3.0);
        self.invalidate();
    }

    pub(super) fn wheel(&mut self, delta: MouseScrollDelta) {
        if self.on_sidebar() {
            return;
        }
        self.end_when_ready = false;
        self.active_word = None;
        self.last_click = None;
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x * 48.0, y * 48.0),
            MouseScrollDelta::PixelDelta(p) => {
                let factor = self.presented.map_or_else(|| self.factor(), |view| view.factor);
                (p.x as f32 / factor, p.y as f32 / factor)
            }
        };
        if self.modifiers.control_key() {
            self.set_zoom(self.zoom * (y / 480.0).exp());
            return;
        }
        if self.modifiers.shift_key() {
            self.scroll[0] -= x + y;
        } else {
            self.scroll[0] -= x;
            if y != 0.0 { self.scroll_by(-y); }
        }
    }

    fn on_scrollbar(&self) -> bool {
        let Some(shown) = self.presented_scroll() else { return false };
        let (vertical, horizontal) = shown.tracks;
        let limits = shown.bounds;
        let x = self.pointer.x as f32;
        let y = self.pointer.y as f32;
        (limits[1] > 0.0 && within(vertical, x, y)) || (limits[0] > 0.0 && within(horizontal, x, y))
    }

    fn scrollbar_press(&mut self) -> bool {
        let Some(shown) = self.presented_scroll() else { return false };
        let (vertical, horizontal) = shown.tracks;
        let limits = shown.bounds;
        let view = shown.extent;
        let x = self.pointer.x as f32;
        let y = self.pointer.y as f32;
        for (horizontal_bar, track, max, span) in [
            (false, vertical, limits[1], view[1]),
            (true, horizontal, limits[0], view[0]),
        ] {
            if max <= 0.0 || !within(track, x, y) {
                continue;
            }
            let current = shown.offsets[usize::from(!horizontal_bar)];
            let Some(thumb) = scroll_thumb(track, current, max, span, horizontal_bar) else {
                continue;
            };
            let coord = if horizontal_bar { x } else { y };
            let thumb_start = if horizontal_bar {
                thumb.left
            } else {
                thumb.top
            };
            let thumb_len = if horizontal_bar {
                thumb.width()
            } else {
                thumb.height()
            };
            let len = if horizontal_bar {
                track.width()
            } else {
                track.height()
            };
            let origin = if horizontal_bar {
                track.left
            } else {
                track.top
            };
            let travel = (len - thumb_len).max(1.0);
            let in_thumb = coord >= thumb_start && coord <= thumb_start + thumb_len;
            let grab = if in_thumb {
                coord - thumb_start
            } else {
                thumb_len * 0.5
            };
            if !in_thumb {
                let value = ((coord - grab - origin) / travel * max).clamp(0.0, max);
                if horizontal_bar {
                    self.scroll[0] = value;
                } else {
                    self.request_scroll(value);
                }
            }
            self.scroll_drag = Some(ScrollDrag {
                horizontal: horizontal_bar,
                grab,
            });
            return true;
        }
        false
    }

    fn drag_scrollbar(&mut self) -> bool {
        let Some(drag) = self.scroll_drag else {
            return false;
        };
        let Some(shown) = self.presented_scroll() else { return false };
        let (vertical, horizontal) = shown.tracks;
        let track = if drag.horizontal {
            horizontal
        } else {
            vertical
        };
        let limits = shown.bounds;
        let view = shown.extent;
        let max = if drag.horizontal {
            limits[0]
        } else {
            limits[1]
        };
        let span = if drag.horizontal { view[0] } else { view[1] };
        let current = shown.offsets[usize::from(!drag.horizontal)];
        let Some(thumb) = scroll_thumb(track, current, max, span, drag.horizontal) else {
            self.scroll_drag = None;
            return false;
        };
        let thumb_len = if drag.horizontal {
            thumb.width()
        } else {
            thumb.height()
        };
        let len = if drag.horizontal {
            track.width()
        } else {
            track.height()
        };
        let origin = if drag.horizontal {
            track.left
        } else {
            track.top
        };
        let coord = if drag.horizontal {
            self.pointer.x as f32
        } else {
            self.pointer.y as f32
        };
        let travel = (len - thumb_len).max(1.0);
        let value = ((coord - drag.grab - origin) / travel * max).clamp(0.0, max);
        if drag.horizontal {
            self.scroll[0] = value;
        } else {
            self.request_scroll(value);
        }
        true
    }

    pub(super) fn move_pointer(&mut self, position: PhysicalPosition<f64>) {
        self.pointer = position;
        if self.drag_scrollbar() {
            if let Some(native) = &self.native {
                native.window.set_cursor(winit::window::CursorIcon::Default);
            }
            return;
        }
        if self.on_toolbar() || self.on_sidebar() {
            if let Some(native) = &self.native {
                let icon = if self.on_sidebar_row() {
                    winit::window::CursorIcon::Pointer
                } else {
                    winit::window::CursorIcon::Default
                };
                native.window.set_cursor(icon);
            }
            return;
        }
        if self.on_scrollbar() {
            if let Some(native) = &self.native {
                native.window.set_cursor(winit::window::CursorIcon::Default);
            }
            return;
        }
        if self.theme.selection.enabled {
            if let Some(press) = self.pressed {
                if let Some((layout, view, at)) = self.presented_point() {
                    if press.distance(position, view.factor) > 3.0 {
                        let to = layout.hit(at).and_then(|at| at.with_block_base(view.first));
                        if press.defer_document_focus {
                            self.accessibility.focus_text_at(press.anchor);
                            if let Some(pressed) = &mut self.pressed {
                                pressed.defer_document_focus = false;
                            }
                        }
                        self.last_click = None;
                        self.active_word = None;
                        self.picture_selection = None;
                        self.selection = press.anchor.zip(to);
                    }
                }
            }
        }
        if let Some(native) = &self.native {
            use winit::window::CursorIcon;
            let icon = match self.presented_point() {
                Some((layout, _, at)) if self.copy_button_at().is_some() || layout.link_at(at).is_some() => CursorIcon::Pointer,
                Some((layout, _, at)) if self.theme.selection.enabled && layout.picture_at(at).is_none() => CursorIcon::Text,
                _ => CursorIcon::Default,
            };
            native.window.set_cursor(icon);
        }
    }

    pub(super) fn left_click(&mut self, down: bool, now: Instant) {
        if down && self.jump.hot.is_none() {
            self.jump.target = None;
        }
        if !down && self.scroll_drag.take().is_some() {
            self.pressed = None;
            self.last_click = None;
            return;
        }
        if self.tools_click(down) {
            return;
        }
        if down && self.scrollbar_press() {
            self.pressed = None;
            self.last_click = None;
            self.pressed_copy = None;
            return;
        }
        if self.click_code_copy(down) {
            self.pressed = None;
            self.last_click = None;
            return;
        }
        if self.on_toolbar() {
            self.pressed = None;
            self.last_click = None;
            return;
        }
        if down {
            let active = self.accessibility.needed();
            self.pressed = self.presented_point().map(|(layout, view, at)| Press {
                pointer: self.pointer,
                anchor: layout.hit(at).and_then(|at| at.with_block_base(view.first)),
                // Let a genuine image click own focus on release, not hover or drag.
                defer_document_focus: active && layout.picture_at(at).is_some(),
            });
            return;
        }
        let Some(start) = self.pressed.take() else { return };
        let Some((layout, view, at)) = self.presented_point() else {
            self.last_click = None;
            return;
        };
        if start.distance(self.pointer, view.factor) > 3.0 {
            self.last_click = None;
            return;
        }
        if let Some(event) = layout.click_with_block_base(at, view.first) {
            if let Event::ImageClick { index, .. } = event {
                if self.search.is_none() && self.zoom_edit.is_none() {
                    self.accessibility.focus_picture(self.revision.document, index);
                }
            }
            self.last_click = None;
            self.selection = None;
            self.active_word = None;
            return;
        }
        if self.theme.selection.enabled {
            let (interval, dx, dy) = click_settings();
            let (mut armed, mut selection) = (self.active_word, self.selection);
            let double = self.last_click.is_some_and(|(t, p)| {
                now.duration_since(t) <= interval
                    && (p.x - self.pointer.x).abs() <= dx
                    && (p.y - self.pointer.y).abs() <= dy
            });
            let expanded = update_click_selection(
                layout, at, view.first, double, (now, interval), &mut armed, &mut selection,
            );
            self.active_word = armed;
            self.selection = selection;
            self.last_click = (!double && !expanded).then_some((now, self.pointer));
        }
    }

    pub(super) fn selected_text(&self) -> String {
        let Some((a, b)) = self.selection else { return String::new() };
        if self.presented.is_none_or(|view| !view.hot) {
            if let Some(index) = self.index_layout() {
                if a.block().max(b.block()) < index.block_at(f32::INFINITY) {
                    return index.selected_text(a, b);
                }
            }
        }
        self.presented_layout().and_then(|(layout, view)| {
            layout.local_selection(a, b, view.first).map(|(a, b)| layout.selected_text(a, b))
        }).unwrap_or_default()
    }

    pub(super) fn search_add(&mut self, text: &str) {
        if let Some(query) = &mut self.search {
            query.extend(
                text.chars()
                    .filter(|c| !c.is_control())
                    .take(256usize.saturating_sub(query.len())),
            );
            self.refresh_search();
            self.reveal_hit();
        }
    }

    pub(super) fn refresh_search(&mut self) {
        self.matches = self
            .index_layout()
            .zip(self.search.as_ref())
            .map_or_else(Vec::new, |(layout, q)| layout.find(q));
        self.active_match = 0;
    }

    fn reveal_hit(&mut self) {
        if let Some(rect) = self
            .index_layout()
            .zip(self.matches.get(self.active_match))
            .and_then(|(l, m)| l.match_rects(m).first().copied())
        {
            self.request_scroll((rect.top - 48.0).max(0.0));
            if !self.theme.wrap {
                self.scroll[0] = (rect.left - 48.0).max(0.0);
            }
        }
    }
}

type Span = (TextPosition, TextPosition);
pub(super) type ArmedWord = (Instant, Span);

fn update_click_selection(
    layout: &Layout,
    point: [f32; 2],
    first: usize,
    double: bool,
    timing: (Instant, std::time::Duration),
    active_word: &mut Option<ArmedWord>,
    selection: &mut Option<Span>,
) -> bool {
    let (now, interval) = timing;
    let absolute = |(a, b): Span| a.with_block_base(first).zip(b.with_block_base(first));
    let here = || layout.word_at(point).and_then(absolute);
    if let Some((at, word)) = active_word.take() {
        // The arm belongs to one word and is consumed by this click, even on timeout.
        if now.duration_since(at) <= interval && here() == Some(word) {
            *selection = word.0.relative_to_block(first)
                .and_then(|pos| layout.expanded_selection_at(pos))
                .and_then(absolute).or(Some(word));
            return true;
        }
    }
    *selection = if double { here() } else { None };
    *active_word = selection.map(|word| (now, word));
    false
}

fn click_settings() -> (std::time::Duration, f64, f64) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDoubleClickTime() -> u32;
        fn GetSystemMetrics(index: i32) -> i32;
    }
    // Use the system double-click interval and physical rectangle for native input.
    let (delay, dx, dy) = unsafe {
        (
            GetDoubleClickTime(),
            GetSystemMetrics(36),
            GetSystemMetrics(37),
        )
    };
    (
        std::time::Duration::from_millis(u64::from(delay)),
        f64::from(dx.max(2)) * 0.5,
        f64::from(dy.max(2)) * 0.5,
    )
}

pub(super) fn open_http(url: &str) -> Result<(), &'static str> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.chars().any(|c| c.is_control())
    {
        return Err("Only HTTP and HTTPS links are opened");
    }
    let verb: Vec<_> = "open".encode_utf16().chain([0]).collect();
    let url: Vec<_> = url.encode_utf16().chain([0]).collect();
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            verb: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    // SAFETY: NUL terminated, HTTP(S) only, no shell command or arguments; called on intentional click.
    let ok = unsafe {
        ShellExecuteW(
            0,
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    if ok > 32 {
        Ok(())
    } else {
        Err("The browser could not open this link")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jade_markdown::{ReaderDocument, Renderer, Theme};
    use std::time::Duration;

    fn point(layout: &Layout, word: &str) -> [f32; 2] {
        let rect = layout.match_rects(&layout.find(word)[0])[0];
        [rect.center_x(), rect.center_y()]
    }

    #[test]
    fn double_then_one_click_in_code_expands_to_one_source_line() {
        let line = "    let closer = \"中文 👩🏽‍💻\"; // long comment soft wraps";
        let source =
            format!("\x60\x60\x60rust\nlet previous = 1;\n{line}\nlet next = 3;\n\x60\x60\x60");
        let doc = ReaderDocument::parse(&source);
        let layout = Renderer::default().layout_reader(&doc, None, 180.0, &Theme::dark());
        let p = point(&layout, "closer");
        let start = Instant::now();
        let delay = Duration::from_millis(500);
        let mut anchor = None;
        let mut pick = None;
        assert!(!update_click_selection(
            &layout,
            p,
            0, true,
            (start, delay),
            &mut anchor,
            &mut pick
        ));
        assert_eq!(
            pick.map(|(a, b)| layout.selected_text(a, b)).as_deref(),
            Some("closer")
        );
        assert!(update_click_selection(
            &layout,
            p,
            0, false,
            (start + delay / 2, delay),
            &mut anchor,
            &mut pick
        ));
        let (a, b) = pick.unwrap();
        assert_eq!(layout.selected_text(a, b), line);
        assert!(layout
            .selection_rects(a, b)
            .iter()
            .any(|r| r.top > layout.selection_rects(a, b)[0].top + 4.0));
    }

    #[test]
    fn timely_single_click_expands_but_late_or_different_click_cancels() {
        let doc = ReaderDocument::parse(
            "First paragraph wraps because it has several words.\n\nSecond paragraph.",
        );
        let layout = Renderer::default().layout_reader(&doc, None, 165.0, &Theme::dark());
        let start = Instant::now();
        let delay = Duration::from_millis(500);
        let mut anchor = None;
        let mut pick = None;
        let mut click = |word, double, millis| {
            update_click_selection(
                &layout,
                point(&layout, word),
                0,
                double,
                (start + Duration::from_millis(millis), delay),
                &mut anchor,
                &mut pick,
            );
            pick.map(|(a, b)| layout.selected_text(a, b))
        };
        assert_eq!(click("First", true, 0).as_deref(), Some("First"));
        assert_eq!(
            click("First", false, 220).as_deref(),
            Some("First paragraph wraps because it has several words.")
        );
        assert_eq!(click("First", false, 400), None);
        assert_eq!(click("First", true, 1000).as_deref(), Some("First"));
        assert_eq!(click("First", false, 1501), None);
        assert_eq!(click("First", true, 2000).as_deref(), Some("First"));
        assert_eq!(click("wraps", false, 2200), None);
        assert_eq!(click("Second", true, 3000).as_deref(), Some("Second"));
    }
}
