//! 可选的代码块语法高亮，语法与主题来自开源项目 bat / Two Face。
mod cache;
pub(super) use cache::{bytes as cached_span_bytes, highlight_spans, highlight_spans_until, span_bytes, HighlightSpans};

use crate::Theme;
use skia_safe::Color;
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::Theme as SyntaxTheme;
use syntect::parsing::{ParseState, Scope, ScopeStack, ScopeStackOp, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use two_face::theme::LazyThemeSet;

struct Assets {
    syntaxes: SyntaxSet,
    themes: LazyThemeSet,
    load: Duration,
}

static ASSETS: OnceLock<Assets> = OnceLock::new();

fn assets() -> &'static Assets {
    ASSETS.get_or_init(|| {
        let start = Instant::now();
        let syntaxes = two_face::syntax::extra_newlines();
        let themes = two_face::theme::extra().into();
        Assets { syntaxes, themes, load: start.elapsed() }
    })
}

pub(super) fn asset_init_time() -> Option<Duration> {
    ASSETS.get().map(|assets| assets.load)
}

/// 一条带颜色的代码文本片段。
pub(crate) struct Segment<'a> {
    pub(crate) text: &'a str,
    pub(crate) color: Color,
}

/// 按语言高亮代码；无法识别语言时回退为普通代码文字颜色。
pub(crate) fn highlight<'a>(code: &'a str, language: Option<&str>, theme: &Theme) -> Vec<Segment<'a>> {
    highlight_until(code, language, theme, &|| false)
}

fn highlight_until<'a>(
    code: &'a str,
    language: Option<&str>,
    theme: &Theme,
    canceled: &dyn Fn() -> bool,
) -> Vec<Segment<'a>> {
    if language.is_some_and(is_powershell) {
        return highlight_powershell(code, theme, canceled);
    }
    let assets = assets();
    let Some(syntax) = language.and_then(|lang| find_syntax(&assets.syntaxes, lang)) else {
        return plain(code, theme.ink);
    };
    if let Some(name) = theme.syntax_theme.as_deref() {
        if let Some(syntax_theme) = assets.themes.get(name.trim()) {
            return highlight_with_theme(code, syntax, &assets.syntaxes, syntax_theme, theme, canceled);
        }
    }
    highlight_with_palette(code, syntax, &assets.syntaxes, theme, canceled)
}

/// 使用 Two Face 内置主题着色（`Theme::syntax_theme` 指定主题名时）。
fn highlight_with_theme<'a>(
    code: &'a str,
    syntax: &SyntaxReference,
    syntaxes: &SyntaxSet,
    syntax_theme: &SyntaxTheme,
    theme: &Theme,
    canceled: &dyn Fn() -> bool,
) -> Vec<Segment<'a>> {
    let mut highlighter = HighlightLines::new(syntax, syntax_theme);
    let mut segments = Vec::new();
    for line in LinesWithEndings::from(code) {
        if canceled() { return Vec::new(); }
        match highlighter.highlight_line(line, syntaxes) {
            Ok(regions) => {
                for (style, text) in regions {
                    if !text.is_empty() {
                        segments.push(Segment {
                            text,
                            color: to_color(style.foreground),
                        });
                    }
                }
            }
            Err(_) => segments.push(Segment {
                text: line,
                color: theme.ink,
            }),
        }
    }
    if segments.is_empty() && !code.is_empty() {
        plain(code, theme.ink)
    } else {
        segments
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Comment,
    Keyword,
    String,
    Number,
    Constant,
    MacroToken,
    TypeName,
    Function,
    Variable,
    Property,
    Operator,
    Punctuation,
}

struct Palette {
    comment: Color,
    keyword: Color,
    string: Color,
    number: Color,
    constant: Color,
    macro_token: Color,
    type_name: Color,
    function: Color,
    variable: Color,
    property: Color,
    operator: Color,
    punctuation: Color,
}

impl Palette {
    fn color(&self, class: Class) -> Color {
        match class {
            Class::Comment => self.comment,
            Class::Keyword => self.keyword,
            Class::String => self.string,
            Class::Number => self.number,
            Class::Constant => self.constant,
            Class::MacroToken => self.macro_token,
            Class::TypeName => self.type_name,
            Class::Function => self.function,
            Class::Variable => self.variable,
            Class::Property => self.property,
            Class::Operator => self.operator,
            Class::Punctuation => self.punctuation,
        }
    }
}

/// 默认语义配色，参考桌面 IDE 的代码渲染：关键字紫、变量浅金、类型青、函数橙、字符串绿。
fn palette(theme: &Theme) -> Palette {
    if luminance(theme.background) > 0.55 {
        Palette {
            comment: Color::from_rgb(107, 114, 128),
            keyword: Color::from_rgb(124, 58, 237),
            string: Color::from_rgb(21, 128, 61),
            number: Color::from_rgb(194, 65, 12),
            constant: Color::from_rgb(180, 83, 9),
            macro_token: Color::from_rgb(37, 99, 235),
            type_name: Color::from_rgb(15, 118, 110),
            function: Color::from_rgb(37, 99, 235),
            variable: Color::from_rgb(31, 41, 55),
            property: Color::from_rgb(8, 145, 178),
            operator: Color::from_rgb(71, 85, 105),
            punctuation: Color::from_rgb(100, 116, 139),
        }
    } else {
        Palette {
            comment: Color::from_rgb(127, 134, 148),
            keyword: Color::from_rgb(179, 140, 255),
            string: Color::from_rgb(130, 217, 159),
            number: Color::from_rgb(242, 140, 77),
            constant: Color::from_rgb(128, 187, 255),
            macro_token: Color::from_rgb(128, 187, 255),
            type_name: Color::from_rgb(129, 207, 224),
            function: Color::from_rgb(242, 157, 121),
            variable: Color::from_rgb(222, 212, 126),
            property: Color::from_rgb(214, 220, 229),
            operator: Color::from_rgb(201, 207, 217),
            punctuation: Color::from_rgb(164, 172, 185),
        }
    }
}

fn highlight_with_palette<'a>(
    code: &'a str,
    syntax: &SyntaxReference,
    syntaxes: &SyntaxSet,
    theme: &Theme,
    canceled: &dyn Fn() -> bool,
) -> Vec<Segment<'a>> {
    let palette = palette(theme);
    let ink = theme.ink;
    let rust = syntax.name.eq_ignore_ascii_case("Rust");
    let mut ranges: Vec<(usize, usize, Color)> = Vec::new();
    let mut state = ParseState::new(syntax);
    let mut line_start = 0usize;
    for raw_line in LinesWithEndings::from(code) {
        if canceled() { return Vec::new(); }
        let line_len = raw_line.len();
        let terminated = raw_line.ends_with('\n');
        let mut buffer = String::new();
        let parse_input = if terminated {
            raw_line
        } else {
            // 行注释等作用域需要行尾换行才会弹出，最后一行缺失时临时补上。
            buffer.push_str(raw_line);
            buffer.push('\n');
            buffer.as_str()
        };
        match state.parse_line(parse_input, syntaxes) {
            Ok(ops) => push_line_ranges(
                &mut ranges,
                raw_line,
                line_start,
                &ops,
                rust,
                &palette,
                ink,
            ),
            Err(_) => push_range(&mut ranges, line_start, line_start + line_len, ink),
        }
        line_start += line_len;
    }
    ranges
        .into_iter()
        .filter(|(start, end, _)| end > start)
        .map(|(start, end, color)| Segment {
            text: &code[start..end],
            color,
        })
        .collect()
}

fn push_line_ranges(
    out: &mut Vec<(usize, usize, Color)>,
    line: &str,
    line_start: usize,
    ops: &[(usize, ScopeStackOp)],
    rust: bool,
    palette: &Palette,
    ink: Color,
) {
    let valid = line.len();
    let mark = out.len();
    let mut stack = ScopeStack::new();
    let mut spans: Vec<(usize, usize, Option<Class>)> = Vec::new();
    let mut cursor = 0usize;
    for (index, (start, op)) in ops.iter().enumerate() {
        if stack.apply(op).is_err() {
            out.truncate(mark);
            push_range(out, line_start, line_start + valid, ink);
            return;
        }
        let start = (*start).min(valid);
        let end = ops.get(index + 1).map_or(valid, |next| next.0).min(valid);
        if end <= start {
            continue;
        }
        if start > cursor {
            spans.push((cursor, start, None));
        }
        spans.push((start, end, classify_scopes(&stack)));
        cursor = end;
    }
    if cursor < valid {
        spans.push((cursor, valid, None));
    }
    let mut prev = Prev::default();
    for (start, end, class) in spans {
        if let Some(class) = class {
            push_range(
                out,
                line_start + start,
                line_start + end,
                palette.color(class),
            );
            update_prev(&mut prev, &line[start..end]);
        } else if rust {
            push_rust_plain(
                out,
                line,
                start..end,
                line_start,
                &mut prev,
                palette,
                ink,
            );
        } else {
            push_range(out, line_start + start, line_start + end, ink);
            update_prev(&mut prev, &line[start..end]);
        }
    }
}

fn push_range(out: &mut Vec<(usize, usize, Color)>, start: usize, end: usize, color: Color) {
    if end <= start {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.1 == start && last.2 == color {
            last.1 = end;
            return;
        }
    }
    out.push((start, end, color));
}

#[derive(Clone, Copy, Default)]
struct Prev {
    dot: bool,
    path: bool,
}

fn update_prev(prev: &mut Prev, text: &str) {
    let mut chars = text.chars().rev().filter(|c| !c.is_whitespace());
    let Some(last) = chars.next() else {
        return;
    };
    prev.dot = last == '.';
    prev.path = last == ':' && chars.next() == Some(':');
}

/// Rust 的 TextMate 语法不给类型标注和关联调用打类型/函数作用域，这里按源码形态补齐。
fn push_rust_plain(
    out: &mut Vec<(usize, usize, Color)>,
    line: &str,
    range: std::ops::Range<usize>,
    line_start: usize,
    prev: &mut Prev,
    palette: &Palette,
    ink: Color,
) {
    let start = range.start;
    let end = range.end;
    let mut i = start;
    while i < end {
        let Some(ch) = line[i..end].chars().next() else {
            break;
        };
        let next = i + ch.len_utf8();
        if ch.is_whitespace() {
            let mut j = next;
            while j < end {
                let Some(c) = line[j..end].chars().next() else {
                    break;
                };
                if !c.is_whitespace() {
                    break;
                }
                j += c.len_utf8();
            }
            push_range(out, line_start + i, line_start + j, ink);
            i = j;
        } else if is_ident_start(ch) {
            let mut j = next;
            while j < end {
                let Some(c) = line[j..end].chars().next() else {
                    break;
                };
                if !is_ident_continue(c) {
                    break;
                }
                j += c.len_utf8();
            }
            let word = &line[i..j];
            let following = line[j..].chars().next();
            let class = classify_rust_word(word, following, *prev);
            push_range(
                out,
                line_start + i,
                line_start + j,
                palette.color(class),
            );
            prev.dot = false;
            prev.path = false;
            i = j;
        } else {
            let mut j = next;
            while j < end {
                let Some(c) = line[j..end].chars().next() else {
                    break;
                };
                if c.is_whitespace() || is_ident_start(c) {
                    break;
                }
                j += c.len_utf8();
            }
            let slice = &line[i..j];
            let color = if slice.chars().all(is_operator_char) {
                palette.operator
            } else {
                palette.punctuation
            };
            push_range(out, line_start + i, line_start + j, color);
            update_prev(prev, slice);
            i = j;
        }
    }
}

fn classify_rust_word(word: &str, following: Option<char>, prev: Prev) -> Class {
    if following == Some('!') {
        return Class::MacroToken;
    }
    if following == Some('(') {
        return Class::Function;
    }
    if prev.dot {
        return Class::Property;
    }
    if is_rust_constant(word) {
        return Class::Constant;
    }
    if word.chars().next().is_some_and(char::is_uppercase) || prev.path {
        return Class::TypeName;
    }
    Class::Variable
}

fn is_rust_constant(word: &str) -> bool {
    matches!(word, "None" | "Some" | "Ok" | "Err")
        || (word.len() >= 2
            && word.chars().any(|c| c.is_ascii_uppercase())
            && !word.chars().any(|c| c.is_ascii_lowercase()))
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

fn is_operator_char(c: char) -> bool {
    matches!(
        c,
        '=' | '+' | '-' | '*' | '/' | '%' | '&' | '|' | '^' | '!' | '<' | '>' | '?'
    )
}

thread_local! {
    // Scope::to_string 每次都需加全局锁并分配字符串，按 Scope 句柄缓存分类结果。
    static SCOPE_CLASSES: RefCell<HashMap<Scope, Option<Class>>> = RefCell::new(HashMap::new());
}

fn scope_class(scope: Scope) -> Option<Class> {
    let cached = SCOPE_CLASSES.with(|cell| cell.borrow().get(&scope).copied());
    if let Some(class) = cached {
        return class;
    }
    let class = classify_scope(&scope.to_string());
    SCOPE_CLASSES.with(|cell| {
        cell.borrow_mut().insert(scope, class);
    });
    class
}

fn classify_scopes(stack: &ScopeStack) -> Option<Class> {
    let mut punctuation = None;
    for &scope in stack.as_slice().iter().rev() {
        let Some(class) = scope_class(scope) else {
            continue;
        };
        if class == Class::Punctuation {
            punctuation.get_or_insert(class);
        } else {
            return Some(class);
        }
    }
    punctuation
}

fn classify_scope(name: &str) -> Option<Class> {
    if name.starts_with("comment") {
        return Some(Class::Comment);
    }
    if name.starts_with("string") || name.starts_with("constant.character.escape") {
        return Some(Class::String);
    }
    if name.starts_with("constant.numeric") {
        return Some(Class::Number);
    }
    if name.starts_with("constant.language")
        || name.starts_with("constant.other")
        || name.starts_with("support.constant")
    {
        return Some(Class::Constant);
    }
    if name.starts_with("support.macro") || name.starts_with("entity.name.macro") {
        return Some(Class::MacroToken);
    }
    if name.starts_with("keyword.operator") {
        return Some(Class::Operator);
    }
    if name.starts_with("keyword")
        || name.starts_with("storage")
        || name.starts_with("entity.name.tag")
    {
        return Some(Class::Keyword);
    }
    if name.starts_with("entity.name.function")
        || name.starts_with("support.function")
        || name.starts_with("variable.function")
        || name.starts_with("meta.function-call")
    {
        return Some(Class::Function);
    }
    if name.starts_with("entity.name.type")
        || name.starts_with("entity.name.class")
        || name.starts_with("entity.name.struct")
        || name.starts_with("entity.name.enum")
        || name.starts_with("entity.name.trait")
        || name.starts_with("entity.name.interface")
        || name.starts_with("entity.name.module")
        || name.starts_with("entity.name.namespace")
        || name.starts_with("entity.other.inherited-class")
        || name.starts_with("support.type")
        || name.starts_with("support.class")
    {
        return Some(Class::TypeName);
    }
    if name.starts_with("variable.other.member")
        || name.starts_with("variable.other.property")
        || name.starts_with("variable.other.object")
        || name.starts_with("support.type.property-name")
        || name.starts_with("entity.other.attribute-name")
        || name.starts_with("meta.object-literal.key")
    {
        return Some(Class::Property);
    }
    if name.starts_with("variable") || name.starts_with("meta.definition.variable") {
        return Some(Class::Variable);
    }
    if name.starts_with("punctuation") {
        return Some(Class::Punctuation);
    }
    None
}

/// 判断该语言是否会被语法着色；未知语言直接使用普通文字颜色。
pub(crate) fn can_highlight(language: Option<&str>) -> bool {
    if language.is_some_and(is_powershell) {
        return true;
    }
    let Some(language) = language else {
        return false;
    };
    find_syntax(&assets().syntaxes, language).is_some()
}

fn plain(text: &str, color: Color) -> Vec<Segment<'_>> {
    vec![Segment { text, color }]
}

fn is_powershell(language: &str) -> bool {
    let token = language
        .trim()
        .split(|c: char| c == ',' || c.is_whitespace())
        .next()
        .unwrap_or("");
    matches!(
        token.to_ascii_lowercase().as_str(),
        "powershell" | "pwsh" | "ps1" | "posh"
    )
}

struct PowerShellPalette {
    comment: Color,
    string: Color,
    keyword: Color,
    function: Color,
    variable: Color,
    parameter: Color,
    number: Color,
}

fn powershell_palette(theme: &Theme) -> PowerShellPalette {
    let base = palette(theme);
    PowerShellPalette {
        comment: base.comment,
        string: base.string,
        keyword: base.keyword,
        function: base.function,
        variable: base.variable,
        parameter: base.number,
        number: base.number,
    }
}

fn is_powershell_keyword(word: &str) -> bool {
    matches!(
        word,
        "if" | "else"
            | "elseif"
            | "switch"
            | "foreach"
            | "for"
            | "while"
            | "do"
            | "until"
            | "break"
            | "continue"
            | "return"
            | "function"
            | "filter"
            | "param"
            | "begin"
            | "process"
            | "end"
            | "class"
            | "enum"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "trap"
            | "using"
            | "in"
            | "exit"
            | "workflow"
            | "parallel"
            | "sequence"
            | "inlinescript"
            | "data"
            | "configuration"
            | "default"
            | "dynamicparam"
    )
}

fn is_powershell_operator(word: &str) -> bool {
    matches!(
        word,
        "eq" | "ne"
            | "gt"
            | "ge"
            | "lt"
            | "le"
            | "like"
            | "notlike"
            | "match"
            | "notmatch"
            | "replace"
            | "contains"
            | "notcontains"
            | "in"
            | "notin"
            | "is"
            | "isnot"
            | "as"
            | "and"
            | "or"
            | "xor"
            | "not"
            | "band"
            | "bor"
            | "bxor"
            | "shl"
            | "shr"
    )
}

/// Two Face 未内置 PowerShell 语法，这里按 One Half 配色做轻量高亮。
fn highlight_powershell<'a>(code: &'a str, theme: &Theme, canceled: &dyn Fn() -> bool) -> Vec<Segment<'a>> {
    let palette = powershell_palette(theme);
    let ink = theme.ink;
    let bytes = code.as_bytes();
    let mut spans: Vec<(usize, usize, Color)> = Vec::new();
    let mut push = |start: usize, end: usize, color: Color| {
        if end <= start {
            return;
        }
        if let Some(last) = spans.last_mut() {
            if last.1 == start && last.2 == color {
                last.1 = end;
                return;
            }
        }
        spans.push((start, end, color));
    };
    let mut expect_command = true;
    let (mut i, mut check_at) = (0, 0);
    while i < code.len() {
        if i >= check_at {
            if canceled() { return Vec::new(); }
            check_at = i.saturating_add(4096);
        }
        let b = bytes[i];
        let step = |at: usize| {
            code[at..]
                .chars()
                .next()
                .map_or(1, char::len_utf8)
        };
        if b == b'\r' || b == b'\n' {
            push(i, i + 1, ink);
            expect_command = true;
            i += 1;
        } else if b == b'#' {
            let mut j = i + 1;
            while j < code.len() && bytes[j] != b'\n' && bytes[j] != b'\r' {
                j += 1;
            }
            push(i, j, palette.comment);
            i = j;
        } else if b == b'"' || b == b'\'' {
            let quote = b;
            let mut j = i + 1;
            while j < code.len() {
                let c = bytes[j];
                if quote == b'"' && c == b'`' {
                    j += 1;
                    if j < code.len() {
                        j += step(j);
                    }
                    continue;
                }
                if c == quote {
                    if j + 1 < code.len() && bytes[j + 1] == quote {
                        j += 2;
                        continue;
                    }
                    j += 1;
                    break;
                }
                j += step(j);
            }
            push(i, j, palette.string);
            expect_command = false;
            i = j;
        } else if b == b'$' {
            let mut j = i + 1;
            if j < code.len() && bytes[j] == b'{' {
                j += 1;
                while j < code.len() && bytes[j] != b'}' {
                    j += step(j);
                }
                if j < code.len() {
                    j += 1;
                }
            } else {
                while j < code.len()
                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b':')
                {
                    j += 1;
                }
            }
            let end = j.max(i + 1);
            push(i, end, if end > i + 1 { palette.variable } else { ink });
            expect_command = false;
            i = end;
        } else if b == b'-' && i + 1 < code.len() && bytes[i + 1].is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < code.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            let word = code[i + 1..j].to_ascii_lowercase();
            let color = if is_powershell_operator(&word) {
                palette.keyword
            } else {
                palette.parameter
            };
            push(i, j, color);
            expect_command = false;
            i = j;
        } else if b.is_ascii_digit()
            || (b == b'-' && i + 1 < code.len() && bytes[i + 1].is_ascii_digit())
        {
            let mut j = i + 1;
            while j < code.len()
                && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'.' | b'_'))
            {
                j += 1;
            }
            push(i, j, palette.number);
            expect_command = false;
            i = j;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let mut j = i;
            while j < code.len()
                && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
            {
                j += 1;
            }
            let word = &code[i..j];
            let lower = word.to_ascii_lowercase();
            let color = if is_powershell_keyword(&lower) {
                palette.keyword
            } else if expect_command || word.contains('-') {
                palette.function
            } else {
                ink
            };
            push(i, j, color);
            expect_command = is_powershell_keyword(&lower);
            i = j;
        } else {
            let end = i + step(i);
            if matches!(b, b'|' | b'=' | b';' | b'(' | b'{' | b'&') {
                expect_command = true;
            }
            let color = match b {
                b'|' | b'=' | b';' | b'&' | b'+' | b'*' | b'/' | b'%' | b'!' => palette.keyword,
                _ => ink,
            };
            push(i, end, color);
            i = end;
        }
    }
    spans
        .into_iter()
        .map(|(start, end, color)| Segment {
            text: &code[start..end],
            color,
        })
        .collect()
}

fn find_syntax<'a>(set: &'a SyntaxSet, language: &str) -> Option<&'a SyntaxReference> {
    let token = language
        .trim()
        .split(|c: char| c == ',' || c.is_whitespace())
        .next()?;
    if token.is_empty() {
        return None;
    }
    if let Some(found) = set.find_syntax_by_token(token) {
        return Some(found);
    }
    let lower = token.to_ascii_lowercase();
    let alias = match lower.as_str() {
        "c++" | "cc" | "cxx" => "cpp",
        // Two Face exposes C# under its file extension, not the fenced csharp token.
        "c#" | "cs" | "csharp" => "cs",
        "shell" => "bash",
        "yml" => "yaml",
        "md" => "markdown",
        "jsx" | "mjs" | "cjs" => "javascript",
        "ts" | "tsx" => "typescript",
        "pwsh" | "ps1" => "powershell",
        "htm" => "html",
        _ => return None,
    };
    set.find_syntax_by_token(alias)
}

fn luminance(color: Color) -> f32 {
    (0.2126 * f32::from(color.r()) + 0.7152 * f32::from(color.g()) + 0.0722 * f32::from(color.b()))
        / 255.0
}

fn to_color(color: syntect::highlighting::Color) -> Color {
    Color::from_argb(color.a, color.r, color.g, color.b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn highlights_known_language_and_preserves_text() {
        let theme = Theme::dark();
        let code = "fn main() {\n    let answer = 42; // 注释\n}\n";
        let segments = highlight(code, Some("rust"), &theme);
        let rebuilt: String = segments.iter().map(|segment| segment.text).collect();
        assert_eq!(rebuilt, code);
        let colors: HashSet<_> = segments
            .iter()
            .map(|segment| (segment.color.r(), segment.color.g(), segment.color.b()))
            .collect();
        assert!(colors.len() > 1, "Rust code should use multiple token colors");
    }

    #[test]
    fn unknown_language_uses_plain_ink() {
        let theme = Theme::dark();
        let segments = highlight("plain text", Some("not-a-language"), &theme);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].text, "plain text");
        assert_eq!(segments[0].color, theme.ink);
    }

    #[test]
    fn powershell_highlights_commands_variables_and_strings() {
        let theme = Theme::dark();
        let code = "$items = Get-ChildItem -Path . | Where-Object { $_.Name -like '*.rs' }\nWrite-Host \"Done\" # 注释\n";
        let segments = highlight(code, Some("powershell"), &theme);
        let rebuilt: String = segments.iter().map(|segment| segment.text).collect();
        assert_eq!(rebuilt, code);
        let colors: HashSet<_> = segments
            .iter()
            .map(|segment| (segment.color.r(), segment.color.g(), segment.color.b()))
            .collect();
        assert!(colors.len() >= 4, "PowerShell should use several token colors");
        assert!(segments
            .iter()
            .any(|segment| segment.text == "\"Done\"" && segment.color != theme.ink));
    }

    #[test]
    fn rust_uses_ide_like_token_classes() {
        let theme = Theme::dark();
        let palette = palette(&theme);
        let code = "fn demo(value: Widget) -> i32 {\n    let count = Widget::build(value, 42);\n    true\n}\n";
        let segments = highlight(code, Some("rust"), &theme);
        let rebuilt: String = segments.iter().map(|segment| segment.text).collect();
        assert_eq!(rebuilt, code);
        let has = |color: Color| segments.iter().any(|segment| segment.color == color);
        assert!(has(palette.keyword), "fn/let should use keyword color");
        assert!(has(palette.type_name), "Widget should use type color");
        assert!(has(palette.function), "demo/build should use function color");
        assert!(has(palette.number), "42 should use number color");
        assert!(has(palette.constant), "true should use constant color");
    }

    #[test]
    fn explicit_two_face_theme_overrides_palette() {
        let mut theme = Theme::dark();
        let code = "fn main() { let answer = 42; }\n";
        let default_segments = highlight(code, Some("rust"), &theme);
        theme.syntax_theme = Some("base16-ocean.dark".to_owned());
        let themed_segments = highlight(code, Some("rust"), &theme);
        assert_eq!(
            themed_segments
                .iter()
                .map(|segment| segment.text)
                .collect::<String>(),
            code
        );
        let colors: HashSet<_> = themed_segments
            .iter()
            .map(|segment| (segment.color.r(), segment.color.g(), segment.color.b()))
            .collect();
        assert!(
            colors.len() > 1,
            "explicit Two Face theme should still highlight multiple tokens"
        );
        let default_colors: HashSet<_> = default_segments
            .iter()
            .map(|segment| (segment.color.r(), segment.color.g(), segment.color.b()))
            .collect();
        assert_ne!(colors, default_colors);
    }
}

#[cfg(test)]
mod csharp_fence_regression {
    use super::*;

    #[test]
    fn repository_csharp_fence_has_colored_tokens_and_aliases() {
        let example = include_str!("../../examples/code-samples.md").replace("\r\n", "\n");
        let body = example.split_once("```csharp\n").unwrap().1.split_once("\n```").unwrap().0;
        let syntax = &assets().syntaxes;
        for name in ["csharp", "cs", "C#", "CSharp", "C# linenos"] {
            assert_eq!(find_syntax(syntax, name).map(|grammar| grammar.name.as_str()), Some("C#"));
            assert!(can_highlight(Some(name)), "{name}");
            let theme = Theme::dark();
            let segments = highlight(body, Some(name), &theme);
            assert_eq!(segments.iter().map(|seg|seg.text).collect::<String>(), body);
            assert!(segments.iter().any(|seg| seg.color != theme.ink && seg.text.contains("public")),
                "C# keyword needs a real semantic color: {name}");
        }
    }
}
