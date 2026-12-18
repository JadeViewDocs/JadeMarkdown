//! Shared document surfaces a host may mount independently of the optional toolbar.

use super::{DocumentToken, VisualTyping};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorLanguage {
    English,
    SimplifiedChinese,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorView {
    Source,
    Split,
    Visual,
}

impl EditorView {
    pub const CHOICES: [Self; 3] = [Self::Visual, Self::Source, Self::Split];

    pub fn label(self, language: EditorLanguage) -> &'static str {
        use EditorLanguage::*;
        match (self, language) {
            (Self::Source, English) => "Source only",
            (Self::Split, English) => "Split view",
            (Self::Visual, English) => "Visual editing",
            (Self::Source, SimplifiedChinese) => "仅源码",
            (Self::Split, SimplifiedChinese) => "双栏",
            (Self::Visual, SimplifiedChinese) => "可视化",
        }
    }

    pub fn has_source(self) -> bool {
        matches!(self, Self::Source | Self::Split)
    }

    pub fn has_rich(self) -> bool {
        self != Self::Source
    }

    pub fn rich_read_only(self) -> bool {
        self == Self::Split
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Visual => "Ctrl+1",
            Self::Source => "Ctrl+2",
            Self::Split => "Ctrl+3",
        }
    }
}

/// Logical focus within an editor surface, distinct from application/window activation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorViewFocus {
    Source,
    Rendered,
    Toolbar,
}

/// A committed host view, not a document edit or a demand to scroll.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorViewState {
    pub mode: EditorView,
    pub read_only: bool,
    pub focus: EditorViewFocus,
    pub source_scroll_y: Option<f32>,
    pub rendered_scroll_y: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorViewEvent {
    /// No previous state on the first commit to a newly attached observer.
    pub previous: Option<EditorViewState>,
    pub current: EditorViewState,
}

pub type EditorViewObserver = Box<dyn FnMut(EditorViewEvent)>;

/// A document-scoped view commit. The two booleans mean that a layout for the
/// current revision was presented in the pane; neither implies a full index.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorViewSnapshot {
    pub document: DocumentToken,
    pub view: EditorViewState,
    pub pending_format: VisualTyping,
    pub source_presented: bool,
    pub rendered_presented: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorViewCommit {
    pub sequence: u64,
    pub previous: Option<EditorViewSnapshot>,
    pub current: EditorViewSnapshot,
}

pub type EditorViewCommitObserver = Box<dyn FnMut(EditorViewCommit)>;
/// Optional host-side event adapter. Publish only after drawing or applying a
/// view change. It never owns a window, a document, or scroll geometry.
#[derive(Default)]
pub struct EditorViewUpdates {
    observer: Option<EditorViewObserver>,
    previous: Option<EditorViewState>,
    commit_observer: Option<EditorViewCommitObserver>,
    previous_commit: Option<EditorViewSnapshot>,
    sequence: u64,
}

impl EditorViewUpdates {
    pub fn set_observer(&mut self, observer: Option<EditorViewObserver>) {
        self.observer = observer;
        self.previous = None;
    }

    /// Observe revision-bearing committed frames, including changes in
    /// presentation readiness and pending formatting without a text edit.
    pub fn set_commit_observer(&mut self, observer: Option<EditorViewCommitObserver>) {
        self.commit_observer = observer;
        self.previous_commit = None;
    }

    pub fn publish_scoped(&mut self, current: EditorViewSnapshot) {
        self.publish(current.view);
        if let Some(observer) = &mut self.commit_observer {
            if self.previous_commit.as_ref() != Some(&current) {
                let previous = self.previous_commit.replace(current.clone());
                self.sequence = self.sequence.wrapping_add(1);
                observer(EditorViewCommit {
                    sequence: self.sequence,
                    previous,
                    current,
                });
            }
        }
    }
    pub fn is_observed(&self) -> bool {
        self.observer.is_some() || self.commit_observer.is_some()
    }

    pub fn publish(&mut self, current: EditorViewState) {
        if let Some(observer) = &mut self.observer {
            if self.previous != Some(current) {
                let previous = self.previous.replace(current);
                observer(EditorViewEvent { previous, current });
            }
        }
    }
}

#[cfg(test)]
mod scoped_tests {
    use super::*;
    use crate::editor::Editor;
    use std::sync::{Arc, Mutex};

    #[test]
    fn same_view_is_new_when_document_or_readiness_changes() {
        let mut updates = EditorViewUpdates::default();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let capture = recorded.clone();
        updates.set_commit_observer(Some(Box::new(move |event| {
            capture.lock().unwrap().push(event)
        })));
        assert!(updates.is_observed());
        let editor = Editor::new("one".into());
        let view = EditorViewState {
            mode: EditorView::Visual,
            read_only: false,
            focus: EditorViewFocus::Rendered,
            source_scroll_y: None,
            rendered_scroll_y: Some(0.),
        };
        let mut stage = EditorViewSnapshot {
            document: editor.document_token(),
            view,
            pending_format: VisualTyping::default(),
            source_presented: false,
            rendered_presented: false,
        };
        updates.publish_scoped(stage.clone());
        updates.publish_scoped(stage.clone());
        stage.rendered_presented = true;
        updates.publish_scoped(stage.clone());
        stage.document = Editor::new("two".into()).document_token();
        updates.publish_scoped(stage.clone());
        let recorded = recorded.lock().unwrap();
        assert_eq!(recorded.len(), 3);
        assert_eq!(recorded[2].current, stage);
        assert_eq!(recorded[2].previous.as_ref(), Some(&recorded[1].current));
        assert_eq!(recorded[2].sequence, recorded[0].sequence + 2);
    }
}
