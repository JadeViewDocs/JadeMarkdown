//! Bounded, source-addressed reader semantics. System accessibility adapters
//! own focus, document generations, screen transforms, and platform actions.
pub(crate) mod linear;
#[cfg(any(windows, all(target_os = "linux", feature = "linux-accessibility"), test))]
pub(crate) mod logical_text;
pub(crate) mod source;

// Keep the earlier integration paths available without compiling the adapters twice.
#[cfg(target_os = "windows")]
pub use crate::platform::windows::accessibility as windows;

#[cfg(all(target_os = "linux", feature = "linux-accessibility"))]
pub use crate::platform::linux::accessibility as linux;

/// Maximum nodes returned by one layout window, including its nearby margin.
pub const ACCESSIBILITY_MAX_NODES: usize = 128;

/// A stable address **within one parsed document**, independent of width and
/// which blocks are measured. Hosts namespace their platform IDs by document
/// generation. Do not interpret or serialize the opaque part value.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AccessibilityId {
    pub block: usize,
    pub part: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum AccessibilityRole {
    Paragraph,
    BlockQuote { depth: usize },
    Heading {
        level: u8,
    },
    Link,
    Image,
    ListItem {
        depth: usize,
        ordinal: Option<u64>,
    },
    Task {
        depth: usize,
        checked: bool,
    },
    Table {
        rows: usize,
        columns: usize,
    },
    TableCell {
        row: usize,
        column: usize,
        header: bool,
    },
    CodeBlock,
    CodeTitle,
    CodeCopy,
    Separator,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessibilityAction {
    Activate,
    Copy,
}

/// List and quote metadata from the parsed source, never from visible row indices.
/// A checked task is read-only unless a future explicit action is advertised.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AccessibilityContext {
    pub quote_depth: usize,
    pub list_depth: usize,
    pub list_ordinal: Option<u64>,
    pub position_in_set: Option<usize>,
    pub set_size: Option<usize>,
    pub checked: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessibilityTextScript {
    Normal,
    Subscript,
    Superscript,
}

/// UTF-16 offsets local to the queried accessibility text span. Keep formatting
/// separate from spoken labels, copying and actions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccessibilityTextStyle {
    pub range: std::ops::Range<usize>,
    pub bold: bool,
    pub italic: bool,
    pub inline_code: bool,
    pub underline: bool,
    pub highlight: bool,
    pub strike: bool,
    pub script: AccessibilityTextScript,
}

/// One exposed semantic item. Labels borrow parsed text or a static label;
/// hosts only copy the bounded snapshot if the system reads another thread.
#[derive(Clone, Copy, Debug)]
pub struct AccessibilityNode<'a> {
    pub id: AccessibilityId,
    /// Logical parent. It can be absent from a clipped snapshot; promote that
    /// child to the nearest retained ancestor or to the platform document.
    pub parent: Option<AccessibilityId>,
    pub role: AccessibilityRole,
    pub label: &'a str,
    /// [left, top, right, bottom] in layout-content logical coordinates, not
    /// screen coordinates. None means geometry is not currently known.
    pub bounds: Option<[f32; 4]>,
    pub action: Option<AccessibilityAction>,
}


/// Identity for the optional source-ordered reading projection. The original
/// semantic owner still owns activation and document membership. A nonzero
/// fragment identifies a disjoint source slice, independent of width.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct AccessibilityReadingId {
    pub owner: AccessibilityId,
    pub fragment: usize,
}

impl From<AccessibilityId> for AccessibilityReadingId {
    fn from(owner: AccessibilityId) -> Self {
        Self { owner, fragment: 0 }
    }
}

/// One spoken stop in the flat reader window. An actionable link has its
/// original semantic owner and is never repeated in plain-text labels.
#[derive(Clone, Copy, Debug)]
pub struct AccessibilityReadingNode<'a> {
    pub id: AccessibilityReadingId,
    pub node: AccessibilityNode<'a>,
}

/// A measured cluster of display text. Position and advance are logical
/// pixels measured in the run's writing direction, from its leading edge.
#[derive(Clone, Copy, Debug)]
pub struct AccessibilityTextCluster {
    pub utf8_len: u8,
    pub position: f32,
    pub advance: f32,
}

/// A contiguous, single-direction part of one painted line. The source
/// positions remain valid across widths; the line number and bounds do not.
#[derive(Debug)]
pub struct AccessibilityTextRun<'a> {
    pub owner: AccessibilityId,
    pub text: &'a str,
    pub start: crate::TextPosition,
    pub end: crate::TextPosition,
    pub line: usize,
    pub owner_offset: usize,
    pub hard_break_after: bool,
    pub bounds: [f32; 4],
    pub right_to_left: bool,
    pub clusters: Vec<AccessibilityTextCluster>,
}
