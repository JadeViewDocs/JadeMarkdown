//! Theme, typography and toolbar styles shared by hosts.

mod code_copy;
mod code_title;
mod theme;

pub(crate) use code_copy::DEFAULT_COPY_LABEL;
pub use code_copy::{CodeCopyStyle, CopyButtonPalette, CopyButtonState};
pub use code_title::CodeTitleStyle;
pub use theme::{Fonts, LinkStyle, LinkTipStyle, SelectionStyle, TableStyle, Theme, Type};
