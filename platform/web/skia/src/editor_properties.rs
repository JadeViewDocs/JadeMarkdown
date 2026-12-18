//! Revision-bound object values for the browser dialog. The shared Editor
//! decides which parts are editable and applies the single source transaction.
use jade_markdown::{
    editor::{
        DocumentToken, Editor, VisualDocument, VisualHtmlObject, VisualObject, VisualObjectEdit,
        VisualObjectKind,
    },
    TextPosition,
};
use serde_json::{json, Value};

pub(super) enum PropertyTarget {
    Html(VisualHtmlObject),
    Inline(VisualObject),
    Fence {
        document: DocumentToken,
        block: usize,
    },
}

impl PropertyTarget {
    pub(super) fn at(
        editor: &Editor,
        projection: &VisualDocument,
        position: TextPosition,
        inline_hit: bool,
        html_hit: bool,
        fence_hit: bool,
    ) -> Option<(Self, Value)> {
        if editor.is_read_only() {
            return None;
        }
        let block = position.block();
        if html_hit {
            if let Some(object) = projection.html_object_at(editor, block).ok().flatten() {
                let payload = json!({"kind":"html", "html":object.raw(editor).ok()?});
                return Some((Self::Html(object), payload));
            }
        }
        if inline_hit {
            if let Some(object) = projection.object_at(editor, position).ok().flatten() {
                let kind = match object.kind() {
                    VisualObjectKind::Link => "link",
                    VisualObjectKind::Image => "image",
                };
                let payload = json!({"kind":kind, "label":object.label(),
                    "canEditLabel":object.can_edit_label(), "destination":object.destination(),
                    "title":object.title()});
                return Some((Self::Inline(object), payload));
            }
        }
        if fence_hit {
            let info = projection.code_info(editor, block).ok()?;
            let language = info.split_whitespace().next().unwrap_or_default();
            return Some((
                Self::Fence {
                    document: editor.document_token(),
                    block,
                },
                json!({"kind":"fence", "language":language}),
            ));
        }
        None
    }

    pub(super) fn apply(
        &self,
        editor: &mut Editor,
        projection: &VisualDocument,
        values: &Value,
    ) -> Result<bool, String> {
        let required = |name: &str| values[name].as_str().ok_or("无效的属性值。");
        let optional = |name: &str| match values.get(name) {
            Some(value) => value.as_str().map(Some).ok_or("无效的属性值。"),
            None => Ok(None),
        };
        match self {
            Self::Html(object) => editor.replace_html_object(object, required("html")?),
            Self::Inline(object) => {
                let title = match values.get("title") {
                    Some(Value::Null) => Some(None),
                    Some(value) => Some(Some(value.as_str().ok_or("无效的标题。")?)),
                    None => None,
                };
                editor.edit_visual_object(
                    object,
                    VisualObjectEdit::Properties {
                        label: optional("label")?,
                        destination: optional("destination")?,
                        title,
                    },
                )
            }
            Self::Fence { document, block } => {
                if !document.is_current(editor) {
                    return Err("对象已改变，请重新打开属性。".into());
                }
                let language = required("language")?;
                projection.set_code_language(
                    editor,
                    *block,
                    (!language.is_empty()).then_some(language),
                )
            }
        }
        .map_err(|e| e.to_string())
    }
}
