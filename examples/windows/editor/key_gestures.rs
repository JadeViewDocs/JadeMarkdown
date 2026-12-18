//! Windows selection gestures and document Tab/word navigation policy.
use super::{App, Mode, Selection, Target, view};
use jade_markdown::{
    TextPosition,
    editor::{EditCause, VisualInput, word_edge},
};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::GetDoubleClickTime,
    WindowsAndMessaging::{GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK},
};
use winit::keyboard::NamedKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WordKey {
    document: u64,
    revision: u64,
    target: Target,
    word: (TextPosition, TextPosition),
}

struct Click {
    key: WordKey,
    point: [f32; 2],
    time: Instant,
    count: u8,
    tolerance: [f32; 2],
}

#[derive(Default)]
pub(super) struct ClickSequence(Option<Click>);

impl ClickSequence {
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }

    pub(super) fn moved(&mut self, point: [f32; 2]) {
        if self.0.as_ref().is_some_and(|last| !last.near(point)) {
            self.clear();
        }
    }

    fn press(
        &mut self,
        key: WordKey,
        point: [f32; 2],
        time: Instant,
        interval: Duration,
        tolerance: [f32; 2],
    ) -> u8 {
        let count = self
            .0
            .take()
            .filter(|last| {
                last.key == key && last.near(point) && time.duration_since(last.time) <= interval
            })
            .map_or(1, |last| last.count + 1);
        if count < 3 {
            self.0 = Some(Click {
                key,
                point,
                time,
                count,
                tolerance,
            });
        }
        count
    }
}

impl Click {
    fn near(&self, point: [f32; 2]) -> bool {
        (point[0] - self.point[0]).abs() <= self.tolerance[0]
            && (point[1] - self.point[1]).abs() <= self.tolerance[1]
    }
}

fn click_settings() -> (Duration, [f32; 2]) {
    unsafe {
        (
            Duration::from_millis(u64::from(GetDoubleClickTime())),
            [
                GetSystemMetrics(SM_CXDOUBLECLK).max(2) as f32 / 2.,
                GetSystemMetrics(SM_CYDOUBLECLK).max(2) as f32 / 2.,
            ],
        )
    }
}

impl App {
    fn clicked_word(&self, target: Target) -> Option<(usize, (TextPosition, TextPosition))> {
        let (layout, area, scroll) = self.committed_pane(target)?;
        let word = layout.word_at(view::document_point(area, self.pointer, scroll)?)?;
        Some((word.0.block(), word))
    }

    pub(super) fn select_repeated_click(&mut self, target: Target, hit: TextPosition) -> bool {
        if self.mods.shift_key() || self.mods.control_key() || self.mods.alt_key() {
            self.click_sequence.clear();
            return false;
        }
        let Some((block, word)) = self.clicked_word(target) else {
            self.click_sequence.clear();
            return false; // margin/spacing is not a word
        };
        if block != hit.block() {
            self.click_sequence.clear();
            return false;
        }
        let key = WordKey {
            document: self.document_serial,
            revision: self.editor.revision(),
            target,
            word,
        };
        let Some(scale) = self.viewport().map(|v| v.scale) else {
            return false;
        };
        let point = self.pointer.map(|at| at * scale);
        let (interval, tolerance) = click_settings();
        let count = self
            .click_sequence
            .press(key, point, Instant::now(), interval, tolerance);
        if count == 1 {
            return false;
        }
        let (a, b) = if count == 3 {
            self.committed_pane(target)
                .and_then(|(layout, _, _)| layout.expanded_selection_at(word.0))
                .unwrap_or(word)
        } else {
            word
        };
        let source_span = (target == Target::Source || self.mode == Mode::Visual)
            .then(|| {
                self.text_at(target, a, true)
                    .zip(self.text_at(target, b, false))
            })
            .flatten();
        if let Some((anchor, focus)) = source_span.filter(|(anchor, focus)| anchor < focus) {
            if self
                .editor
                .set_selection(Selection { anchor, focus })
                .is_err()
            {
                return false;
            }
            self.preview_selection = None;
            self.blocked = None;
        } else if target == Target::Rich {
            self.preview_selection = Some((a, b));
            if self.mode == Mode::Visual {
                self.blocked = self
                    .protected_rendered_caret(hit)
                    .or(Some(self.editor.selection().focus));
            }
        } else {
            return false;
        }
        self.drag = None;
        self.notice.clear();
        self.redraw();
        true
    }

    pub(super) fn directional_word(&self, at: usize, forward: bool) -> Option<usize> {
        if self.editing_source() {
            let start = self.editor.editable_start();
            return word_edge(
                &self.editor.source()[start..],
                at.checked_sub(start)?,
                forward,
            )
            .map(|pos| start + pos);
        }
        self.page
            .as_ref()?
            .projection
            .word_position(&self.editor, at, forward)
    }

    pub(super) fn delete_word(&mut self, forward: bool) {
        let selection = self.editor.selection();
        if !selection.range().is_empty() {
            self.delete(forward);
            return;
        }
        let result = if self.editing_source() {
            let Some(other) = self.directional_word(selection.focus, forward) else {
                return;
            };
            let range = other.min(selection.focus)..other.max(selection.focus);
            let after = Selection::caret(range.start);
            self.editor.with_edit_cause(EditCause::Structure, |editor| {
                editor.replace(editor.revision(), range, "", after)
            })
        } else {
            let page = self.ensure_visual_projection();
            self.editor.with_edit_cause(EditCause::Structure, |editor| {
                page.delete_word(editor, forward)
            })
        };
        self.result(result);
    }

    pub(super) fn tab_focus(&mut self, backward: bool) {
        if self.toolbar_key(NamedKey::F10) && backward {
            self.toolbar_key(NamedKey::End);
        }
    }

    pub(super) fn outdent_source_line(&mut self) -> bool {
        let selection = self.editor.selection();
        let base = self.editor.editable_start();
        let source = self.editor.source();
        let start = source[base..selection.range().start]
            .rfind(['\r', '\n'])
            .map_or(base, |i| base + i + 1);
        if source[start..selection.range().end].contains(['\r', '\n']) {
            return false; // Never partially outdent a multi-line selection.
        }
        let tail = &source[start..];
        let count = if tail.starts_with('\t') {
            1
        } else {
            tail.bytes().take(4).take_while(|&b| b == b' ').count()
        };
        if count == 0 {
            return false;
        }
        let rebase = |at: usize| at - count.min(at - start);
        let after = Selection {
            anchor: rebase(selection.anchor),
            focus: rebase(selection.focus),
        };
        let result = self.editor.with_edit_cause(EditCause::Structure, |editor| {
            editor.replace(editor.revision(), start..start + count, "", after)
        });
        self.result(result);
        true
    }

    pub(super) fn tab_document(&mut self, backward: bool) {
        if self.editing_source() {
            if !backward {
                self.insert("\t");
            } else if !self.outdent_source_line() {
                self.tab_focus(true);
            }
            return;
        }
        if self.tab_visual_cell(backward) || self.tab_visual_code(backward) {
            return;
        }
        if self.mode == Mode::Visual && self.editable() {
            let page = self.ensure_visual_projection();
            let action = if backward { VisualInput::Outdent } else { VisualInput::Indent };
            let result = self.editor.with_edit_cause(EditCause::Structure, |editor| {
                page.apply_visual_input(editor, action)
            });
            if result != Ok(false) {
                self.result(result);
                return;
            }
        }
        self.tab_focus(backward);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_streak_uses_same_word_time_and_system_rectangle_then_consumes_triple() {
        let mut clicks = ClickSequence::default();
        let time = Instant::now();
        let interval = Duration::from_millis(500);
        let word = jade_markdown::editor::VisualPosition {
            block: 0,
            utf16: 12,
        }
        .reader_position(0)
        .unwrap();
        let mut key = WordKey {
            document: 1,
            revision: 2,
            target: Target::Rich,
            word: (word, word),
        };
        let tolerance = [2., 2.];
        assert_eq!(clicks.press(key, [1., 1.], time, interval, tolerance), 1);
        assert_eq!(clicks.press(key, [2., 3.], time, interval, tolerance), 2);
        assert_eq!(clicks.press(key, [2., 3.], time, interval, tolerance), 3);
        assert_eq!(clicks.press(key, [2., 3.], time, interval, tolerance), 1);
        key.revision += 1;
        assert_eq!(clicks.press(key, [2., 3.], time, interval, tolerance), 1);
        clicks.moved([40., 40.]);
        assert_eq!(clicks.press(key, [2., 3.], time, interval, tolerance), 1);
        assert_eq!(
            clicks.press(
                key,
                [2., 3.],
                time + interval + Duration::from_millis(1),
                interval,
                tolerance
            ),
            1
        );
    }
}
