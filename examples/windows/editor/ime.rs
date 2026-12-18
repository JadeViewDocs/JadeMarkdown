//! One composition is bound to an editable surface and a committed source selection.
use super::{App, Mode, Selection, Target};
use jade_markdown::editor::EditCause;
use winit::event::Ime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Anchor {
    document: u64,
    revision: u64,
    mode: Mode,
    target: Target,
    selection: Selection,
}

pub(super) struct Marked {
    pub text: String,
    pub cursor: Option<(usize, usize)>,
}

impl Marked {
    fn new(text: String, cursor: Option<(usize, usize)>) -> Self {
        // Winit uses UTF-8 byte offsets; an invalid cursor must not reach Skia.
        let cursor = cursor.filter(|&(a, b)| text.is_char_boundary(a) && text.is_char_boundary(b));
        Self { text, cursor }
    }
}

struct Composition {
    anchor: Anchor,
    marked: Option<Marked>,
    cleared_for_commit: bool,
    needs_marked: bool,
}

#[derive(Default)]
pub(super) struct Session {
    focused: bool,
    allowed: bool,
    live: Option<Composition>,
}

impl Session {
    pub(super) fn is_some(&self) -> bool {
        // Windows can leave the IME enabled after emitting a result. Retain
        // the session token for its next marked string without blocking edits.
        self.live.as_ref().is_some_and(|live| !live.needs_marked)
    }

    pub(super) fn is_none(&self) -> bool {
        !self.is_some()
    }

    pub(super) fn marked(&self) -> Option<&Marked> {
        self.live.as_ref()?.marked.as_ref()
    }

    pub(super) fn may_place_candidate(&self) -> bool {
        self.allowed && self.is_some()
    }

    fn clear_if_stale(&mut self, anchor: Option<Anchor>) {
        if self
            .live
            .as_ref()
            .is_some_and(|live| Some(live.anchor) != anchor)
        {
            self.live = None;
        }
    }

    fn receive(&mut self, anchor: Option<Anchor>, event: Ime) -> Option<String> {
        self.clear_if_stale(anchor);
        match event {
            Ime::Enabled => {
                self.live = anchor.map(|anchor| Composition {
                    anchor,
                    marked: None,
                    cleared_for_commit: false,
                    needs_marked: false,
                });
            }
            Ime::Preedit(text, cursor) => {
                let live = self.live.as_mut()?;
                if text.is_empty() {
                    live.cleared_for_commit = !live.needs_marked;
                    live.marked = None;
                } else {
                    live.cleared_for_commit = false;
                    live.needs_marked = false;
                    live.marked = Some(Marked::new(text, cursor));
                }
            }
            Ime::Commit(text) => {
                let live = self.live.as_mut()?;
                if std::mem::take(&mut live.cleared_for_commit)
                    && !text.is_empty()
                    && !text.contains('\0')
                {
                    live.needs_marked = true;
                    live.marked = None;
                    return Some(text);
                }
            }
            Ime::Disabled => self.live = None,
        }
        None
    }
}

impl App {
    fn ime_base_anchor(&self) -> Option<Anchor> {
        if !self.preedit.focused || self.toolbar_focus.is_some() || !self.editable() {
            return None;
        }
        Some(Anchor {
            document: self.document_serial,
            revision: self.editor.revision(),
            mode: self.mode,
            target: self.active,
            selection: self.editor.selection(),
        })
    }

    pub(super) fn sync_ime(&mut self) {
        let anchor = self.ime_base_anchor();
        let allowed = anchor.is_some();
        self.preedit.clear_if_stale(anchor);
        if allowed != self.preedit.allowed {
            self.preedit.allowed = allowed;
            if let Some(window) = &self.window {
                window.set_ime_allowed(allowed);
            }
        }
    }

    pub(super) fn ime_focus(&mut self, focused: bool) {
        self.preedit.focused = focused;
        self.sync_ime();
    }

    pub(super) fn ime(&mut self, event: Ime) {
        let anchor = self.ime_base_anchor();
        let visual = (anchor.is_some() && self.mode == Mode::Visual)
            .then(|| self.ensure_visual_projection());
        // Use the actual current projection returned by the shared model.
        // The painted Page may be absent or still show the preceding revision.
        let anchor = anchor.filter(|_| {
            visual
                .as_ref()
                .is_none_or(|doc| doc.accepts_text(&self.editor))
        });
        if (matches!(event, Ime::Enabled) && anchor.is_some())
            || (matches!(event, Ime::Disabled) && self.preedit.is_some())
        {
            self.editor.end_typing_group();
        }
        if let Some(text) = self.preedit.receive(anchor, event) {
            // Winit can return a result and another preedit in one Windows
            // update. Only a genuine new marked string can arm the next result.
            let mut live = self.preedit.live.take().expect("accepted live composition");
            self.editor.end_typing_group();
            let result = if self.editing_source() {
                self.editor
                    .with_edit_cause(EditCause::ImeCommit, |editor| editor.insert_source(&text))
            } else {
                let projection = visual.expect("Visual IME acceptance uses a projection");
                self.editor.with_edit_cause(EditCause::ImeCommit, |editor| {
                    projection.insert(editor, &text)
                })
            };
            self.result(result);
            if let Some(anchor) = self.ime_base_anchor() {
                live.anchor = anchor;
                self.preedit.live = Some(live);
            }
        }
        self.redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor() -> Anchor {
        Anchor {
            document: 4,
            revision: 7,
            mode: Mode::Visual,
            target: Target::Rich,
            selection: Selection::caret(5),
        }
    }

    fn text(s: &str, cursor: Option<(usize, usize)>) -> Ime {
        Ime::Preedit(s.into(), cursor)
    }

    #[test]
    fn empty_preedit_does_not_lose_valid_commit_or_allow_duplicates() {
        let mut ime = Session {
            allowed: true,
            ..Session::default()
        };
        let at = Some(anchor());
        assert_eq!(ime.receive(at, Ime::Commit("orphan".into())), None);
        ime.receive(at, Ime::Enabled);
        assert!(ime.may_place_candidate());
        ime.receive(at, text("中👩‍💻", Some((0, 3))));
        assert_eq!(ime.marked().unwrap().cursor, Some((0, 3)));
        ime.receive(at, text("中👩‍💻", Some((1, 3))));
        assert_eq!(ime.marked().unwrap().cursor, None);
        ime.receive(at, text("", None));
        assert!(ime.marked().is_none());
        assert_eq!(
            ime.receive(at, Ime::Commit("中文".into())).as_deref(),
            Some("中文")
        );
        // A result doesn't require Disabled to restore ordinary editing or
        // stop candidate positioning; merely clearing twice cannot rearm it.
        assert!(ime.is_none() && !ime.may_place_candidate());
        ime.receive(at, text("", None));
        assert_eq!(ime.receive(at, Ime::Commit("duplicate".into())), None);
        assert!(ime.is_none() && !ime.may_place_candidate());
        ime.receive(at, text("🌿", Some((4, 4))));
        assert!(ime.is_some() && ime.may_place_candidate());
        ime.receive(at, text("", None));
        assert_eq!(
            ime.receive(at, Ime::Commit("🌿".into())).as_deref(),
            Some("🌿")
        );
        ime.receive(at, Ime::Disabled);
        assert!(ime.is_none());
    }

    #[test]
    fn changed_owner_and_focus_loss_drop_preedit_and_late_commit() {
        let from = anchor();
        for to in [
            None, // window/toolbar focus loss, readonly or uneditable hit
            Some(Anchor {
                revision: 8,
                ..from
            }),
            Some(Anchor {
                document: 5,
                ..from
            }),
            Some(Anchor {
                selection: Selection::caret(9),
                ..from
            }),
            Some(Anchor {
                mode: Mode::Split,
                target: Target::Source,
                ..from
            }),
        ] {
            let mut ime = Session::default();
            ime.receive(Some(from), Ime::Enabled);
            ime.receive(Some(from), text("你好", Some((3, 6))));
            ime.receive(Some(from), text("", None));
            assert_eq!(ime.receive(to, Ime::Commit("迟到".into())), None);
            assert!(ime.is_none());
            assert_eq!(ime.receive(Some(from), Ime::Commit("仍迟到".into())), None);
        }
    }
}
