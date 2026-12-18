//! Minimal HTML tokenizer and whitelist translation for embedded Markdown HTML.
//!
//! 这里不执行脚本、不解析 CSS，也不构建完整 DOM：只把白名单标签转译成现有文档模型。

use super::{model::ListState, Block, Face, Heading, ImageSpec, Kind, Marker, Run, Script};
use pulldown_cmark::Alignment;

mod table;
pub(super) use table::standalone_table;
#[cfg(feature = "editor")]
pub(super) mod editor_island;

/// 丢弃标签及其内部内容的外部元素。
const DROPPED: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "noscript", "template", "svg",
];

/// HTML 空元素，没有闭合标签。
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// 遇到这些块级起始标签时隐式闭合未闭合的 `<p>`。
const BLOCK_START: &[&str] = &[
    "address", "article", "aside", "blockquote", "center", "details", "div", "dl", "fieldset",
    "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr",
    "li", "main", "nav", "ol", "p", "pre", "section", "summary", "table", "ul",
];

#[derive(Clone, Debug)]
enum Token {
    Start {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    End {
        name: String,
    },
    Text(String),
}

/// Markdown 行内 HTML 事件对应的单个标签动作。
#[derive(Clone, Debug)]
pub(crate) enum InlineAction {
    Start {
        name: String,
        attrs: Vec<(String, String)>,
    },
    End {
        name: String,
    },
}

/// 解析行内 HTML 事件中的单个标签；注释和伪标签返回 None。
pub(crate) fn inline_action(raw: &str) -> Option<InlineAction> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('<') {
        return None;
    }
    let (token, end) = parse_tag(trimmed, 0)?;
    if end != trimmed.len() {
        return None;
    }
    match token {
        Token::Start { name, attrs, .. } => Some(InlineAction::Start { name, attrs }),
        Token::End { name } => Some(InlineAction::End { name }),
        Token::Text(_) => None,
    }
}

/// 读取属性值（属性名已统一为小写）。
pub(crate) fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// 解析 align 属性，未知值保持继承。
pub(crate) fn parse_align(raw: &str) -> Option<Alignment> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" => Some(Alignment::Left),
        "center" => Some(Alignment::Center),
        "right" => Some(Alignment::Right),
        _ => None,
    }
}

/// 解析 HTML 像素长度（允许带 px 后缀），非法或非正值忽略。
pub(crate) fn parse_length(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    let body = trimmed
        .strip_suffix("px")
        .or_else(|| trimmed.strip_suffix("PX"))
        .unwrap_or(trimmed)
        .trim();
    let value = body.parse::<f32>().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

/// 过滤 javascript:/vbscript:/data: 等危险链接协议。
pub(crate) fn safe_href(raw: &str) -> Option<String> {
    let href = raw.trim();
    if href.is_empty() {
        return None;
    }
    let compact: String = href
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect();
    let lower = compact.to_ascii_lowercase();
    if ["javascript:", "vbscript:", "data:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return None;
    }
    Some(href.to_owned())
}

/// 把一段 HTML 块转译为文档模型中的块列表。
pub(crate) fn blocks(html: &str, quotes: usize) -> Vec<Block> {
    render_blocks(&tree(tokenize(html)), quotes)
}

fn render_blocks(nodes: &[Node], quotes: usize) -> Vec<Block> {
    let mut renderer = HtmlRenderer {
        out: Vec::new(),
        current: None,
        align: Alignment::None,
        quotes,
        depth: 0,
        marker: None,
        lists: Vec::new(),
        pending_space: false,
        next_link_start: false,
    };
    renderer.render(nodes, &Style::default());
    renderer.flush();
    renderer.out
}

fn tokenize(html: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let next = html[i..].find('<').map_or(html.len(), |offset| i + offset);
            tokens.push(Token::Text(decode_entities(&html[i..next])));
            i = next;
            continue;
        }
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i = skip_comment(html, i);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i = rest.find('>').map_or(html.len(), |offset| i + offset + 1);
            continue;
        }
        let Some((token, next)) = parse_tag(html, i) else {
            tokens.push(Token::Text("<".into()));
            i += 1;
            continue;
        };
        match token {
            Token::Start {
                name, self_closing, ..
            } if DROPPED.contains(&name.as_str()) => {
                let void = self_closing || VOID.contains(&name.as_str());
                i = if void {
                    next
                } else if matches!(name.as_str(), "script" | "style" | "iframe" | "noscript") {
                    // RCDATA/RAWTEXT 同 html5ever：内容按原始文本处理，遇到同名结束标签即停止。
                    skip_raw_text(html, next, &name)
                } else {
                    skip_element(html, next, &name)
                };
            }
            other => {
                tokens.push(other);
                i = next;
            }
        }
    }
    tokens
}

/// 解析从 `pos` 开始的单个标签，返回标签与结束偏移。
fn parse_tag(source: &str, pos: usize) -> Option<(Token, usize)> {
    let bytes = source.as_bytes();
    let mut i = pos.checked_add(1)?;
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    if !bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let name_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b':' | b'_'))
    {
        i += 1;
    }
    let name = source[name_start..i].to_ascii_lowercase();
    if closing {
        let end = source[i..].find('>')? + i;
        return Some((Token::End { name }, end + 1));
    }
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        match bytes.get(i) {
            None => return None,
            Some(b'>') => {
                i += 1;
                break;
            }
            Some(b'/') if bytes.get(i + 1) == Some(&b'>') => {
                self_closing = true;
                i += 2;
                break;
            }
            Some(b'/') => i += 1,
            Some(_) => {
                let attr_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b'=' | b'>' | b'/')
                {
                    i += 1;
                }
                if i == attr_start {
                    i += 1;
                    continue;
                }
                let attr_name = source[attr_start..i].to_ascii_lowercase();
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let mut value = String::new();
                if bytes.get(i) == Some(&b'=') {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    match bytes.get(i) {
                        Some(&quote) if quote == b'"' || quote == b'\'' => {
                            i += 1;
                            let value_start = i;
                            while i < bytes.len() && bytes[i] != quote {
                                i += 1;
                            }
                            if i >= bytes.len() {
                                return None;
                            }
                            value = decode_entities(&source[value_start..i]);
                            i += 1;
                        }
                        Some(_) => {
                            let value_start = i;
                            while i < bytes.len()
                                && !bytes[i].is_ascii_whitespace()
                                && bytes[i] != b'>'
                            {
                                i += 1;
                            }
                            value = decode_entities(&source[value_start..i]);
                        }
                        None => return None,
                    }
                }
                attrs.push((attr_name, value));
            }
        }
    }
    Some((
        Token::Start {
            name,
            attrs,
            self_closing,
        },
        i,
    ))
}

fn skip_comment(html: &str, start: usize) -> usize {
    let body = &html[start + 4..];
    if body.starts_with('>') {
        return start + 5;
    }
    if body.starts_with("->") {
        return start + 6;
    }
    let end = [body.find("-->"), body.find("--!>")]
        .into_iter()
        .flatten()
        .min();
    match end {
        Some(offset) => {
            let marker = if body[offset..].starts_with("--!>") {
                4
            } else {
                3
            };
            start + 4 + offset + marker
        }
        None => html.len(),
    }
}

fn tag_boundary(lower: &str, at: usize) -> bool {
    lower
        .as_bytes()
        .get(at)
        .is_none_or(|byte| byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/'))
}

/// 外部标签为原始文本元素时，内容直到第一个同名闭合标签结束。
fn skip_raw_text(html: &str, from: usize, name: &str) -> usize {
    let lower = html[from..].to_ascii_lowercase();
    let close = format!("</{name}");
    let mut cursor = 0usize;
    while let Some(offset) = lower[cursor..].find(&close) {
        let at = cursor + offset;
        if tag_boundary(&lower, at + close.len()) {
            let end = lower[at..]
                .find('>')
                .map_or(lower.len(), |tail| at + tail + 1);
            return from + end;
        }
        cursor = at + 1;
    }
    html.len()
}

/// 跳过外部元素的全部内容直到匹配的闭合标签之后。
fn skip_element(html: &str, from: usize, name: &str) -> usize {
    let lower = html[from..].to_ascii_lowercase();
    let close = format!("</{name}");
    let open = format!("<{name}");
    let mut depth = 1usize;
    let mut cursor = 0usize;
    while let Some(offset) = lower[cursor..].find('<') {
        let at = cursor + offset;
        if lower[at..].starts_with(&close) && tag_boundary(&lower, at + close.len()) {
            depth -= 1;
            if depth == 0 {
                let end = lower[at..]
                    .find('>')
                    .map_or(lower.len(), |tail| at + tail + 1);
                return from + end;
            }
        } else if lower[at..].starts_with(&open) && tag_boundary(&lower, at + open.len()) {
            depth += 1;
        }
        cursor = at + 1;
    }
    html.len()
}

fn decode_entities(input: &str) -> String {
    let cleaned;
    let input = if input.contains('\r') || input.contains('\0') {
        cleaned = input
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\0', "\u{FFFD}");
        cleaned.as_str()
    } else {
        input
    };
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        if let Some((ch, consumed)) = decode_numeric(tail) {
            out.push(ch);
            rest = &tail[consumed..];
            continue;
        }
        let entity = tail
            .find(';')
            .filter(|&end| end <= 32)
            .and_then(|end| entity_char(&tail[1..end]).map(|ch| (ch, end + 1)));
        match entity {
            Some((ch, consumed)) => {
                out.push(ch);
                rest = &tail[consumed..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// HTML5 数字字符引用：允许省略分号，非法码点回退为 U+FFFD。
fn decode_numeric(tail: &str) -> Option<(char, usize)> {
    let bytes = tail.as_bytes();
    if bytes.get(0..2) != Some(b"&#") {
        return None;
    }
    let mut i = 2;
    let radix = if matches!(bytes.get(i).copied(), Some(b'x' | b'X')) {
        i += 1;
        16
    } else {
        10
    };
    let mut digits = 0usize;
    let mut value = 0u32;
    let mut overflow = false;
    while let Some(byte) = bytes.get(i).copied() {
        let Some(digit) = (byte as char).to_digit(radix) else {
            break;
        };
        digits += 1;
        if !overflow {
            match value.checked_mul(radix).and_then(|v| v.checked_add(digit)) {
                Some(next) if next <= 0x10FFFF => value = next,
                _ => overflow = true,
            }
        }
        i += 1;
    }
    if digits == 0 {
        return None;
    }
    if bytes.get(i) == Some(&b';') {
        i += 1;
    }
    let ch = if overflow {
        '\u{FFFD}'
    } else {
        numeric_char(value)
    };
    Some((ch, i))
}

fn numeric_char(code: u32) -> char {
    match code {
        0 | 0xD800..=0xDFFF => '\u{FFFD}',
        0x80..=0x9F => c1_replacement(code),
        _ => char::from_u32(code).unwrap_or('\u{FFFD}'),
    }
}

fn c1_replacement(code: u32) -> char {
    match code {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        _ => char::from_u32(code).unwrap_or('\u{FFFD}'),
    }
}

fn entity_char(body: &str) -> Option<char> {
    Some(match body {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{00A0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "middot" => '·',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bull" => '•',
        "times" => '×',
        "divide" => '÷',
        "deg" => '°',
        "plusmn" => '±',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "harr" => '↔',
        "hearts" => '♥',
        "check" => '✓',
        "cross" => '✗',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "zwj" => '\u{200D}',
        "zwnj" => '\u{200C}',
        _ => return None,
    })
}

enum Node {
    Text(String),
    Element {
        name: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
    },
}

struct Open {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

fn tree(tokens: Vec<Token>) -> Vec<Node> {
    let mut root = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    for token in tokens {
        match token {
            Token::Text(text) => {
                let children = match stack.last_mut() {
                    Some(open) => &mut open.children,
                    None => &mut root,
                };
                if let Some(Node::Text(last)) = children.last_mut() {
                    last.push_str(&text);
                } else {
                    children.push(Node::Text(text));
                }
            }
            Token::Start {
                name,
                attrs,
                self_closing,
            } => {
                if BLOCK_START.contains(&name.as_str())
                    && stack
                        .last()
                        .is_some_and(|open| open.name == "p" || is_heading(&open.name))
                {
                    close_top(&mut root, &mut stack);
                }
                if name == "li" && stack.last().is_some_and(|open| open.name == "li") {
                    close_top(&mut root, &mut stack);
                }
                if self_closing || VOID.contains(&name.as_str()) {
                    let node = Node::Element {
                        name,
                        attrs,
                        children: Vec::new(),
                    };
                    match stack.last_mut() {
                        Some(open) => open.children.push(node),
                        None => root.push(node),
                    }
                } else {
                    stack.push(Open {
                        name,
                        attrs,
                        children: Vec::new(),
                    });
                }
            }
            Token::End { name } => {
                if let Some(pos) = stack.iter().rposition(|open| open.name == name) {
                    while stack.len() > pos {
                        close_top(&mut root, &mut stack);
                    }
                }
            }
        }
    }
    while !stack.is_empty() {
        close_top(&mut root, &mut stack);
    }
    root
}

fn is_heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn close_top(root: &mut Vec<Node>, stack: &mut Vec<Open>) {
    if let Some(open) = stack.pop() {
        let node = Node::Element {
            name: open.name,
            attrs: open.attrs,
            children: open.children,
        };
        match stack.last_mut() {
            Some(parent) => parent.children.push(node),
            None => root.push(node),
        }
    }
}

#[derive(Clone, Default)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    highlight: bool,
    script: Script,
    link: Option<String>,
}

struct HtmlRenderer {
    out: Vec<Block>,
    current: Option<Block>,
    align: Alignment,
    quotes: usize,
    depth: usize,
    marker: Option<Marker>,
    lists: Vec<ListState>,
    pending_space: bool,
    next_link_start: bool,
}

impl HtmlRenderer {
    fn render(&mut self, nodes: &[Node], style: &Style) {
        for node in nodes {
            match node {
                Node::Text(text) => self.push_text(text, style),
                Node::Element {
                    name,
                    attrs,
                    children,
                } => self.element(name, attrs, children, style),
            }
        }
    }

    fn styled(&mut self, children: &[Node], style: &Style, update: impl FnOnce(&mut Style)) {
        let mut next = style.clone();
        update(&mut next);
        self.render(children, &next);
    }

    #[allow(clippy::too_many_lines)]
    fn element(
        &mut self,
        name: &str,
        attrs: &[(String, String)],
        children: &[Node],
        style: &Style,
    ) {
        match name {
            "b" | "strong" => self.styled(children, style, |next| next.bold = true),
            "i" | "em" => self.styled(children, style, |next| next.italic = true),
            "u" => self.styled(children, style, |next| next.underline = true),
            "s" | "del" | "strike" => self.styled(children, style, |next| next.strike = true),
            "code" | "kbd" | "samp" | "tt" => {
                self.styled(children, style, |next| next.code = true)
            }
            "mark" => self.styled(children, style, |next| next.highlight = true),
            "sub" => self.styled(children, style, |next| next.script = Script::Sub),
            "sup" => self.styled(children, style, |next| next.script = Script::Sup),
            "a" => {
                if let Some(href) = attr(attrs, "href").and_then(safe_href) {
                    self.next_link_start = true;
                    self.styled(children, style, |next| next.link = Some(href));
                    self.next_link_start = style.link.is_some();
                } else {
                    self.render(children, style);
                }
            }
            "br" => self.push_break(style),
            "img" => self.image(attrs),
            "p" | "div" | "center" => {
                self.flush();
                let previous = self.align;
                if name == "center" {
                    self.align = Alignment::Center;
                } else if let Some(align) = attr(attrs, "align").and_then(parse_align) {
                    self.align = align;
                }
                self.render(children, style);
                self.flush();
                self.align = previous;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                let previous = self.align;
                if let Some(align) = attr(attrs, "align").and_then(parse_align) {
                    self.align = align;
                }
                let level = name
                    .as_bytes()
                    .get(1)
                    .map_or(1, |digit| digit.saturating_sub(b'0'));
                let marker = self.marker.take();
                self.current = Some(Block {
                    kind: Kind::Heading(Heading { level, source_range: None }),
                    align: self.align,
                    quotes: self.quotes,
                    depth: self.depth,
                    marker,
                    ..Block::default()
                });
                self.render(children, style);
                self.flush();
                self.align = previous;
            }
            "blockquote" => {
                self.flush();
                self.quotes += 1;
                self.render(children, style);
                self.flush();
                self.quotes = self.quotes.saturating_sub(1);
            }
            "ul" | "ol" => {
                self.flush();
                self.depth += 1;
                let start = (name == "ol").then(|| attr(attrs, "start")
                    .and_then(|value| value.trim().parse::<u64>().ok())
                    .unwrap_or(1));
                self.lists.push(ListState::new(start));
                self.render(children, style);
                self.flush();
                self.lists.pop();
                self.depth = self.depth.saturating_sub(1);
            }
            "li" => {
                self.flush();
                let marker = self.next_marker();
                let previous = self.marker.replace(marker);
                self.render(children, style);
                self.flush();
                self.marker = previous;
            }
            "pre" => {
                self.flush();
                let (text, language) = extract_pre(children);
                let marker = self.marker.take();
                self.out.push(Block {
                    kind: Kind::Code,
                    language,
                    runs: vec![Run {
                        text,
                        face: Face {
                            code: true,
                            ..Face::default()
                        },
                        link: None,
                        link_start: false,
                        strike: false,
                    }],
                    align: self.align,
                    quotes: self.quotes,
                    depth: self.depth,
                    marker,
                    #[cfg(feature = "editor")]
                    inline_sources: Vec::new(),
                });
            }
            "hr" => {
                self.flush();
                let marker = self.marker.take();
                self.out.push(Block {
                    kind: Kind::Rule,
                    align: self.align,
                    quotes: self.quotes,
                    depth: self.depth,
                    marker,
                    ..Block::default()
                });
            }
            // Unsupported tables remain readable in source order. Separate
            // neighboring cells and rows rather than concatenating labels.
            "table" | "tr" | "caption" => {
                self.flush();
                self.render(children, style);
                self.flush();
            }
            "th" | "td" => {
                self.pending_space = true;
                self.render(children, style);
                self.pending_space = true;
            }
            "details" => {
                self.flush();
                self.render(children, style);
                self.flush();
            }
            "summary" => {
                self.flush();
                self.styled(children, style, |next| next.bold = true);
                self.flush();
            }
            _ => self.render(children, style),
        }
    }

    fn next_marker(&mut self) -> Marker {
        self.lists.last_mut().map_or_else(
            || ListState::default().item(),
            ListState::item,
        )
    }

    fn ensure(&mut self) -> &mut Block {
        if self.current.is_none() {
            let marker = self.marker.take();
            self.current = Some(Block {
                kind: Kind::Paragraph,
                align: self.align,
                quotes: self.quotes,
                depth: self.depth,
                marker,
                ..Block::default()
            });
        }
        self.current.as_mut().expect("current block opened above")
    }

    fn has_content(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|block| block.runs.iter().any(|run| !run.text.is_empty()))
    }

    fn ends_with_break(&self) -> bool {
        self.current
            .as_ref()
            .and_then(|block| block.runs.last())
            .is_some_and(|run| run.text.ends_with('\n'))
    }

    fn push_text(&mut self, text: &str, style: &Style) {
        if text.is_empty() {
            return;
        }
        let mut out = String::new();
        for ch in text.chars() {
            if is_html_space(ch) {
                self.pending_space = true;
                continue;
            }
            if self.pending_space {
                self.pending_space = false;
                if (self.has_content() || !out.is_empty()) && !self.ends_with_break() {
                    out.push(' ');
                }
            }
            out.push(ch);
        }
        if !out.is_empty() {
            self.append_run(&out, style);
        }
    }

    fn push_break(&mut self, style: &Style) {
        if self.has_content() {
            self.pending_space = false;
            self.append_run("\n", style);
        }
    }

    fn append_run(&mut self, text: &str, style: &Style) {
        let face = Face {
            bold: style.bold,
            italic: style.italic,
            code: style.code,
            underline: style.underline,
            highlight: style.highlight,
            script: style.script,
        };
        let link_start = std::mem::take(&mut self.next_link_start) && style.link.is_some();
        let block = self.ensure();
        if let Some(last) = block
            .runs
            .last_mut()
            .filter(|run| !link_start && run.face == face && run.link == style.link && run.strike == style.strike)
        {
            last.text.push_str(text);
        } else {
            block.runs.push(Run {
                text: text.to_owned(),
                face,
                link: style.link.clone(),
                link_start,
                strike: style.strike,
            });
        }
    }

    fn flush(&mut self) {
        self.pending_space = false;
        let Some(mut block) = self.current.take() else {
            return;
        };
        if matches!(block.kind, Kind::Paragraph | Kind::Heading(_)) {
            while let Some(last) = block.runs.last_mut() {
                let cut = last.text.trim_end_matches([' ', '\t', '\r', '\n']).len();
                if cut == last.text.len() {
                    break;
                }
                last.text.truncate(cut);
                if !last.text.is_empty() {
                    break;
                }
                block.runs.pop();
            }
        }
        if !block.runs.is_empty()
            || block.marker.is_some()
            || matches!(block.kind, Kind::Rule | Kind::Image(_))
        {
            self.out.push(block);
        }
    }

    fn image(&mut self, attrs: &[(String, String)]) {
        let Some(src) = attr(attrs, "src")
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        self.flush();
        let align = attr(attrs, "align")
            .and_then(parse_align)
            .unwrap_or(self.align);
        let marker = self.marker.take();
        self.out.push(Block {
            kind: Kind::Image(ImageSpec {
                dest: src.to_owned(),
                alt: attr(attrs, "alt").unwrap_or_default().to_owned(),
                width: attr(attrs, "width").and_then(parse_length),
                height: attr(attrs, "height").and_then(parse_length),
            }),
            align,
            quotes: self.quotes,
            depth: self.depth,
            marker,
            ..Block::default()
        });
    }
}

/// HTML 折叠空白只针对 ASCII 空白，避免误伤 `&nbsp;` 和全角空格。
fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{0C}' | '\r')
}

fn extract_pre(nodes: &[Node]) -> (String, Option<String>) {
    fn walk(nodes: &[Node], text: &mut String, language: &mut Option<String>) {
        for node in nodes {
            match node {
                Node::Text(part) => text.push_str(part),
                Node::Element {
                    name,
                    attrs,
                    children,
                } => {
                    if name == "br" {
                        text.push('\n');
                        continue;
                    }
                    if name == "code" && language.is_none() {
                        *language = attr(attrs, "class").and_then(code_language);
                    }
                    walk(children, text, language);
                }
            }
        }
    }
    let mut text = String::new();
    let mut language = None;
    walk(nodes, &mut text, &mut language);
    if let Some(rest) = text.strip_prefix('\n') {
        text = rest.to_owned();
    }
    (text, language)
}

fn code_language(class: &str) -> Option<String> {
    class
        .split_whitespace()
        .find_map(|part| part.strip_prefix("language-"))
        .filter(|language| !language.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(block: &Block) -> String {
        block.runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn inline_styles_and_entities_translate() {
        let out = blocks(
            "<p><b>粗</b><i>斜</i><u>线</u><s>删</s><code>码</code><mark>亮</mark><sub>2</sub><sup>3</sup><a href=\"https://example.com\">链</a> &amp; &#x4e2d;</p>",
            0,
        );
        assert_eq!(out.len(), 1);
        let runs = &out[0].runs;
        let face = |text: &str| {
            runs.iter()
                .find(|run| run.text == text)
                .expect("missing run")
                .face
        };
        assert!(face("粗").bold);
        assert!(face("斜").italic);
        assert!(face("线").underline);
        assert!(face("码").code);
        assert!(face("亮").highlight);
        assert_eq!(face("2").script, Script::Sub);
        assert_eq!(face("3").script, Script::Sup);
        let struck = runs.iter().find(|run| run.text == "删").expect("strike run");
        assert!(struck.strike);
        let link = runs.iter().find(|run| run.text == "链").expect("link run");
        assert_eq!(link.link.as_deref(), Some("https://example.com"));
        assert!(plain(&out[0]).contains("& 中"));
    }

    #[test]
    fn dropped_elements_and_comments_disappear() {
        let out = blocks(
            "<div>前<!-- 隐藏 --><script>alert(1)</script><style>.x{}</style>后</div>",
            0,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(plain(&out[0]), "前后");
    }

    #[test]
    fn unknown_tags_keep_text_and_ignore_style() {
        let out = blocks(
            "<div style=\"color:red\"><custom>保留</custom>文字</div>",
            0,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(plain(&out[0]), "保留文字");
    }

    #[test]
    fn block_elements_map_to_reader_blocks() {
        let out = blocks(
            "<div align=center><strong>标题</strong><br>说明</div><p align=\"right\">右</p><blockquote><p>引</p></blockquote><ul><li>一</li><li>二</li></ul><ol start=\"3\"><li>三</li></ol><pre><code class=\"language-rust\">let x = 1 &lt; 2;</code></pre><hr>",
            0,
        );
        assert_eq!(out.len(), 8);
        assert_eq!(out[0].align, Alignment::Center);
        assert_eq!(plain(&out[0]), "标题\n说明");
        assert_eq!(out[1].align, Alignment::Right);
        assert_eq!(plain(&out[1]), "右");
        assert_eq!(out[2].quotes, 1);
        assert_eq!(plain(&out[2]), "引");
        assert_eq!(out[3].marker.as_ref().map(|marker| marker.ordinal), Some(None));
        assert_eq!(out[3].depth, 1);
        assert_eq!(plain(&out[4]), "二");
        assert_eq!(out[5].marker.as_ref().and_then(|marker| marker.ordinal), Some(3));
        assert!(matches!(out[6].kind, Kind::Code));
        assert_eq!(out[6].language.as_deref(), Some("rust"));
        assert_eq!(plain(&out[6]), "let x = 1 < 2;");
        assert!(matches!(out[7].kind, Kind::Rule));
    }

    #[test]
    fn raw_text_elements_end_at_first_closing_tag() {
        let out = blocks(
            "<div>前<script>var s = \"<script>\";</script>中<style>.x::after{content:\"<b>\"}</style>后</div>",
            0,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(plain(&out[0]), "前中后");
    }

    #[test]
    fn entities_follow_html_numeric_rules_and_keep_unicode_spaces() {
        let out = blocks("<p>a&nbsp;b\u{3000}c &#0; &#128; &#x20AC; &#65</p>", 0);
        assert_eq!(out.len(), 1);
        assert_eq!(
            plain(&out[0]),
            "a\u{00A0}b\u{3000}c \u{FFFD} € € A"
        );
    }

    #[test]
    fn comments_and_newlines_follow_html_rules() {
        let out = blocks("<div>a<!-->b<!--->c</div><pre>第一行\r\n第二行\r第三行</pre>", 0);
        assert_eq!(out.len(), 2);
        assert_eq!(plain(&out[0]), "abc");
        assert_eq!(plain(&out[1]), "第一行\n第二行\n第三行");
    }

    #[test]
    fn block_start_closes_open_paragraph_and_heading() {
        let out = blocks("<h2>标题<p>正文</p><ul><li>一<li>二</ul>", 0);
        assert_eq!(out.len(), 4);
        assert!(matches!(out[0].kind, Kind::Heading(Heading { level: 2, .. })));
        assert_eq!(plain(&out[0]), "标题");
        assert_eq!(plain(&out[1]), "正文");
        assert_eq!(plain(&out[2]), "一");
        assert_eq!(plain(&out[3]), "二");
    }
}
