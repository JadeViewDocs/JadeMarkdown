//! Browser bindings for the shared JadeMarkdown document model and editor.
#![allow(dead_code, unused_imports)]
#[path = "../../../src/core/mod.rs"]
mod core;
#[path = "../../../src/search.rs"]
mod search;
// The native anchor carries Skia geometry. A Web anchor only needs its block ID.
#[derive(Clone, Copy, Debug)]
struct ViewportAnchor(usize);
impl ViewportAnchor {
    fn for_block(block: usize) -> Self {
        Self(block)
    }
}
// The browser does not use the native disk-backed navigation index.
mod navigation {
    pub const MAX_BLOCKS: usize = 0;
}
mod editor {
    include!(concat!(env!("OUT_DIR"), "/shared_editor.rs"));
}
mod preview;

use core::{
    Document, HeadingId, OutlineHeading, ParseOptions, ReaderDocument, TextPosition, TextSelection,
};
use editor::{
    byte_to_utf16, normalized_source, source_to_view, utf16_to_byte, view_to_source, Editor,
    FormatSurface, MarkdownCommand, Selection,
};
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct BrowserEditor {
    editor: Editor,
    html: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct State<'a> {
    source: std::borrow::Cow<'a, str>,
    revision: u64,
    selection_start: usize,
    selection_end: usize,
    selection_direction: &'static str,
    can_undo: bool,
    can_redo: bool,
    dirty: bool,
}

fn js_error(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

fn selection_for(
    source: &str,
    start: usize,
    end: usize,
    backward: bool,
) -> Result<Selection, JsError> {
    let a = utf16_to_byte(source, start).ok_or_else(|| JsError::new("Invalid UTF-16 start"))?;
    let b = utf16_to_byte(source, end).ok_or_else(|| JsError::new("Invalid UTF-16 end"))?;
    Ok(if backward {
        Selection {
            anchor: b,
            focus: a,
        }
    } else {
        Selection {
            anchor: a,
            focus: b,
        }
    })
}

#[wasm_bindgen]
impl BrowserEditor {
    #[wasm_bindgen(constructor)]
    pub fn new(markdown: &str, allow_html: bool) -> Self {
        Self {
            editor: Editor::new(markdown.to_owned()),
            html: allow_html,
        }
    }

    #[wasm_bindgen(js_name = sourceText)]
    pub fn source_text(&self) -> String {
        self.editor.source().to_owned()
    }

    pub fn state(&self) -> Result<String, JsError> {
        let source = self.editor.source();
        let visible = normalized_source(source);
        let range = self.editor.selection().range();
        let offset = |byte| {
            source_to_view(source, byte)
                .and_then(|mapped| byte_to_utf16(&visible, mapped))
                .ok_or_else(|| JsError::new("Selection no longer has a source position"))
        };
        let state = State {
            selection_start: offset(range.start)?,
            selection_end: offset(range.end)?,
            selection_direction: if self.editor.selection().anchor > self.editor.selection().focus {
                "backward"
            } else {
                "forward"
            },
            source: visible,
            revision: self.editor.revision(),
            dirty: self.editor.is_dirty(),
            can_undo: self.editor.can_undo(),
            can_redo: self.editor.can_redo(),
        };
        serde_json::to_string(&state).map_err(js_error)
    }

    #[wasm_bindgen(js_name = applyInput)]
    pub fn apply_input(
        &mut self,
        revision: u32,
        value: &str,
        start: usize,
        end: usize,
        backward: bool,
    ) -> Result<bool, JsError> {
        let prev = normalized_source(self.editor.source()).into_owned();
        self.editor
            .apply_source_view(
                revision.into(),
                &prev,
                value,
                selection_for(value, start, end, backward)?,
            )
            .map_err(js_error)
    }

    pub fn format(
        &mut self,
        command: &str,
        start: usize,
        end: usize,
        backward: bool,
    ) -> Result<bool, JsError> {
        let cmd = match command {
            "bold" => MarkdownCommand::Bold,
            "italic" => MarkdownCommand::Italic,
            "heading" => MarkdownCommand::Heading(2),
            "quote" => MarkdownCommand::Quote,
            "bullet" => MarkdownCommand::UnorderedList,
            "ordered" => MarkdownCommand::OrderedList,
            "link" => MarkdownCommand::Link,
            "code" => MarkdownCommand::InlineCode,
            _ => return Err(JsError::new("Unsupported Markdown command")),
        };
        let raw = self.editor.source();
        let pos = selection_for(&normalized_source(raw), start, end, backward)?;
        let map = |i| view_to_source(raw, i).ok_or_else(|| JsError::new("Invalid source boundary"));
        let selection = Selection {
            anchor: map(pos.anchor)?,
            focus: map(pos.focus)?,
        };
        self.editor.set_selection(selection).map_err(js_error)?;
        self.editor
            .format(FormatSurface::Source, cmd)
            .map_err(js_error)
    }

    pub fn undo(&mut self) -> bool {
        self.editor.undo()
    }
    pub fn redo(&mut self) -> bool {
        self.editor.redo()
    }

    pub fn preview(&self) -> Result<String, JsError> {
        let source = &self.editor.source()[self.editor.editable_start()..];
        let doc = ReaderDocument::parse_with_options(source, ParseOptions { html: self.html });
        preview::snapshot(&doc, source, self.editor.revision()).map_err(js_error)
    }
}
