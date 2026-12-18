//! Shared document surfaces a host may mount independently of the optional toolbar.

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

/// Optional host-side event adapter. Publish only after drawing or applying a
/// view change. It never owns a window, a document, or scroll geometry.
#[derive(Default)]
pub struct EditorViewUpdates {
    observer: Option<EditorViewObserver>,
    previous: Option<EditorViewState>,
}

impl EditorViewUpdates {
    pub fn set_observer(&mut self, observer: Option<EditorViewObserver>) {
        self.observer = observer;
        self.previous = None;
    }

    pub fn is_observed(&self) -> bool {
        self.observer.is_some()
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
