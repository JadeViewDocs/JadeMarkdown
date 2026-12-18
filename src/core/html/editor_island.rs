//! Strict editor subset; the ordinary HTML reader remains permissive.
use super::{Token, parse_tag, standalone_table};

pub(crate) fn closed_authoring_root(raw: &str) -> Option<&'static str> {
    let (Token::Start { name, .. }, _) = parse_tag(raw, 0)? else {
        return None;
    };
    let root = match name.as_str() {
        "div" => "div",
        "table" => "table",
        _ => return None,
    };
    let mut stack = Vec::new();
    let mut cursor = 0;
    while let Some(rel) = raw[cursor..].find('<') {
        let at = cursor + rel;
        let (tag, end) = parse_tag(raw, at)?;
        match tag {
            Token::Start {
                name,
                attrs,
                self_closing,
            } => {
                let name_allowed = match name.as_str() {
                    "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "ul"
                    | "ol" | "li" | "pre" => root == "div",
                    "table" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" => root == "table",
                    "span" | "strong" | "b" | "em" | "i" | "code" | "mark" | "s" | "strike"
                    | "del" | "u" | "sub" | "sup" | "br" => true,
                    _ => false,
                };
                if !name_allowed
                    || stack.len() >= 32
                    || attrs.iter().any(|(name, _)| {
                        !matches!(
                            name.as_str(),
                            "class" | "id" | "title" | "align" | "scope" | "rowspan" | "colspan"
                        )
                    })
                {
                    return None;
                }
                if name != "br" {
                    if self_closing {
                        return None;
                    }
                    stack.push(name);
                }
            }
            Token::End { name } => {
                let spelling = &raw[at + 2..end - 1];
                if !spelling.trim_end().eq_ignore_ascii_case(&name)
                    || stack.pop().as_deref() != Some(&name)
                {
                    return None;
                }
            }
            Token::Text(_) => return None,
        }
        cursor = end;
        if stack.is_empty() {
            // One explicitly closed root, not a valid-looking prefix of a
            // parser island that also consumed adjacent prose or a sibling.
            return (cursor == raw.len() && (root != "table" || standalone_table(raw).is_some()))
                .then_some(root);
        }
    }
    None
}
