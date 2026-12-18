//! Shared document surfaces a host may mount independently of the optional toolbar.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorLanguage {
    English,
    SimplifiedChinese,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorView {
    Source,
    ReadOnly,
    Split,
    Visual,
}

impl EditorView {
    pub const CHOICES: [Self; 4] = [Self::Source, Self::ReadOnly, Self::Split, Self::Visual];

    pub fn label(self, language: EditorLanguage) -> &'static str {
        use EditorLanguage::*;
        match (self, language) {
            (Self::Source, English) => "Source only",
            (Self::ReadOnly, English) => "Read only",
            (Self::Split, English) => "Split view",
            (Self::Visual, English) => "Visual editing",
            (Self::Source, SimplifiedChinese) => "仅源码",
            (Self::ReadOnly, SimplifiedChinese) => "只读",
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
        matches!(self, Self::ReadOnly | Self::Split)
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Source => "Ctrl+1",
            Self::ReadOnly => "Ctrl+2",
            Self::Split => "Ctrl+3",
            Self::Visual => "Ctrl+4",
        }
    }
}
