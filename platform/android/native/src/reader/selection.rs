//! One moving document endpoint for an entire touch stream, even after it crosses the other.
use super::{Reader, TextSelection};

impl Reader {
    pub fn drag_selection(&mut self, gesture: i64, start: bool, x_px: f32, y_px: f32) {
        let Some(view) = &self.view else { return };
        if !x_px.is_finite() || !y_px.is_finite() {
            return;
        }
        let fixed = match self.selection_drag {
            Some((id, fixed)) if id == gesture => fixed,
            _ => {
                let Some(range) = self.selection.range() else { return };
                let (a, b) = range.ordered();
                // The handle is selected once, against the last presented frame.
                // Do not exchange the fixed endpoint when the moving one reverses.
                let fixed = if start { b } else { a };
                self.selection_drag = Some((gesture, fixed));
                fixed
            }
        };
        let x = (x_px / view.density).clamp(0.0, view.width);
        let y = (y_px / view.density).clamp(0.0, view.height) + view.scroll;
        let layout = view.window.measured();
        if let Some(hit) = layout.hit([x, y]).and_then(|at| at.with_block_base(view.first)) {
            self.selection.set(Some(TextSelection::new(fixed, hit)));
        }
    }

    /// Capture only endpoints visible in this exact frame. Missing endpoints are
    /// not clamped to the viewport edge, where they could intercept a normal pan.
    pub fn selection_carets(&self) -> Option<[f32; 4]> {
        let selection = self.selection.range()?;
        if selection.is_empty() {
            return None;
        }
        let view = self.view.as_ref()?;
        let layout = view.window.measured();
        let (a, b) = selection.ordered();
        let caret = |at: super::TextPosition, end| {
            let [x, y] = layout.selection_caret(at.relative_to_block(view.first)?, end)?;
            let y = y - view.scroll;
            if !(0.0..=view.width).contains(&x) || !(0.0..view.height).contains(&y) {
                return None;
            }
            Some([x * view.density, y * view.density])
        };
        let [ax, ay] = caret(a, false).unwrap_or([f32::NAN; 2]);
        let [bx, by] = caret(b, true).unwrap_or([f32::NAN; 2]);
        Some([ax, ay, bx, by])
    }
}
