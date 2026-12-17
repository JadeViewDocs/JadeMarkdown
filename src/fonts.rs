//! Direct font configuration. Font sources are applied to a single Renderer;
//! applications do not register global font IDs.
use std::{fmt, io, path::PathBuf, sync::Arc};

/// A candidate in a font fallback chain.
#[derive(Clone)]
#[non_exhaustive]
pub enum FontSource {
    /// Try the platform default font. Native glyph fallback remains available
    /// even when this candidate is omitted.
    SystemDefault,
    /// Installed system family name, in priority order. Not a file path.
    Family(String),
    File {
        path: PathBuf,
        face_index: u32,
    },
    Bytes {
        data: Arc<[u8]>,
        face_index: u32,
    },
}

impl FontSource {
    pub fn system_default() -> Self {
        Self::SystemDefault
    }
    pub fn family(name: impl Into<String>) -> Self {
        Self::Family(name.into())
    }
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self::file_face(path, 0)
    }
    pub fn file_face(path: impl Into<PathBuf>, face_index: u32) -> Self {
        Self::File {
            path: path.into(),
            face_index,
        }
    }
    pub fn bytes(data: impl Into<Arc<[u8]>>) -> Self {
        Self::bytes_face(data, 0)
    }
    pub fn bytes_face(data: impl Into<Arc<[u8]>>, face_index: u32) -> Self {
        Self::Bytes {
            data: data.into(),
            face_index,
        }
    }
}

impl fmt::Debug for FontSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SystemDefault => f.write_str("SystemDefault"),
            Self::Family(name) => f.debug_tuple("Family").field(name).finish(),
            Self::File { path, face_index } => f
                .debug_struct("File")
                .field("path", path)
                .field("face_index", face_index)
                .finish(),
            Self::Bytes { data, face_index } => f
                .debug_struct("Bytes")
                .field("length", &data.len())
                .field("face_index", face_index)
                .finish(),
        }
    }
}

/// Match an explicitly supplied document locale or a Unicode writing system.
/// Script names use ISO 15924 (for example Arab, Deva, Grek).
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontSelector {
    Language(String),
    Script(String),
}

#[derive(Clone, Debug)]
pub struct FontRule {
    pub selector: FontSelector,
    pub candidates: Vec<FontSource>,
}

impl FontRule {
    pub fn language(language: impl Into<String>, candidates: Vec<FontSource>) -> Self {
        Self {
            selector: FontSelector::Language(language.into()),
            candidates,
        }
    }
    pub fn script(script: impl Into<String>, candidates: Vec<FontSource>) -> Self {
        Self {
            selector: FontSelector::Script(script.into()),
            candidates,
        }
    }
}

/// Ordered family preferences. Empty candidates retain theme/native fallback.
/// Profiles affect only renderers explicitly configured with them.
#[derive(Clone, Debug, Default)]
pub struct FontConfig {
    pub chinese: Vec<FontSource>,
    pub latin: Vec<FontSource>,
    pub emoji: Vec<FontSource>,
    pub code: Vec<FontSource>,
    /// Page/document language for font selection; doesn't alter character order.
    pub locale: Option<String>,
    pub rules: Vec<FontRule>,
    /// Caller-supplied version of actual installed fonts and fallback policy.
    /// Leave unset when not known. The font snapshot then has no persistent key.
    pub system_font_revision: Option<String>,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum FontConfigError {
    InvalidFamily,
    InvalidLocale(String),
    InvalidScript(String),
    SourceTooLarge,
    TooManyCandidates,
    InvalidFaceIndex(u32),
    InvalidFont { face_index: u32 },
    ReadFont { path: PathBuf, error: io::Error },
}

impl fmt::Display for FontConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFamily => f.write_str("Invalid font family name"),
            Self::InvalidLocale(name) => write!(f, "Invalid font language tag: {name}"),
            Self::InvalidScript(name) => write!(f, "Invalid font script tag: {name}"),
            Self::SourceTooLarge => f.write_str("Font data exceeds the configuration budget"),
            Self::TooManyCandidates => f.write_str("Too many font candidates"),
            Self::InvalidFaceIndex(index) => write!(f, "Invalid font face index {index}"),
            Self::InvalidFont { face_index } => write!(f, "Could not load font face {face_index}"),
            Self::ReadFont { path, error } => {
                write!(f, "Could not read font {}: {error}", path.display())
            }
        }
    }
}

impl std::error::Error for FontConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ReadFont { error, .. } => Some(error),
            _ => None,
        }
    }
}
