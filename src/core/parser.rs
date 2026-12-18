//! Translate pulldown-cmark events into owned nodes once per document.

use super::{html, model::ListState, Block, Document, Face, Heading, ImageSpec, Kind, Marker, ParseOptions, Run, Script};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::ops::Range;
#[cfg(feature = "editor")]
use super::model::{InlineSource, InlineSourceKind};

struct Item {
    marker: Option<Marker>,
    depth: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HtmlEffect {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Highlight,
    Sub,
    Sup,
    Link,
    Drop,
}

struct HtmlFrame {
    name: String,
    effect: HtmlEffect,
    href: Option<String>,
    #[cfg(feature = "editor")]
    source: Option<(usize, usize, usize)>,
}

#[derive(Default)]
struct Builder {
    document: Document,
    current: Option<Block>,
    lists: Vec<ListState>,
    items: Vec<Item>,
    quotes: usize,
    bold: usize,
    italic: usize,
    strike: usize,
    link: Option<String>,
    next_link_start: bool,
    code_block: bool,
    html_block: Option<String>,
    html: Vec<HtmlFrame>,
    options: ParseOptions,
    #[cfg(feature = "editor")]
    origins: Option<Vec<Range<usize>>>,
    event_range: Option<Range<usize>>,
    #[cfg(feature = "editor")]
    block_range: Option<Range<usize>>,
    #[cfg(feature = "editor")]
    item_single_line: bool,
    #[cfg(feature = "editor")]
    current_bytes: usize,
    #[cfg(feature = "editor")]
    link_origin: Option<(InlineSourceKind, usize, usize, Range<usize>)>,
}

const BASIC_OPTIONS: Options = Options::ENABLE_TASKLISTS
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_FOOTNOTES);

impl Document {
    /// Parse Markdown with GFM task markers and whitelisted HTML enabled.
    pub fn parse(markdown: &str) -> Self {
        Self::parse_with_options(markdown, ParseOptions::default())
    }

    /// 按指定选项解析 Markdown；`options.html` 控制内嵌 HTML 转译开关。
    pub fn parse_with_options(markdown: &str, options: ParseOptions) -> Self {
        let mut builder = Builder {
            options,
            ..Builder::default()
        };
        for (event, range) in Parser::new_ext(markdown, BASIC_OPTIONS).into_offset_iter() {
            builder.event_range = Some(range);
            builder.event(event);
        }
        builder.flush();
        builder.document
    }

    #[cfg(feature = "editor")]
    pub(crate) fn parse_with_origins(markdown: &str, options: ParseOptions) -> (Self, Vec<Range<usize>>) {
        let mut builder = Builder {
            options,
            origins: Some(Vec::new()),
            ..Builder::default()
        };
        for (event, range) in Parser::new_ext(markdown, BASIC_OPTIONS).into_offset_iter() {
            if matches!(event, Event::Start(Tag::Item)) {
                builder.item_single_line = markdown.get(range.clone()).is_some_and(|item| {
                    !item.trim_end_matches(['\r', '\n']).contains(['\r', '\n'])
                });
            }
            builder.event_range = Some(range);
            builder.event(event);
        }
        builder.flush();
        (builder.document, builder.origins.unwrap())
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

impl Builder {
    fn open(&mut self, kind: Kind) {
        if self.current.is_none() {
            #[cfg(feature = "editor")]
            if self.origins.is_some() {
                self.block_range.clone_from(&self.event_range);
            }
            let marker = self.items.last_mut().and_then(|item| item.marker.take());
            let depth = self.items.last().map_or(0, |item| item.depth);
            self.current = Some(Block {
                kind,
                depth,
                marker,
                quotes: self.quotes,
                ..Block::default()
            });
        }
    }

    fn push(&mut self, text: &str, code: bool) {
        if text.is_empty() || self.in_drop() {
            return;
        }
        self.open(if self.code_block {
            Kind::Code
        } else {
            Kind::Paragraph
        });
        let face = Face {
            bold: self.bold > 0 || self.has_effect(HtmlEffect::Bold),
            italic: self.italic > 0 || self.has_effect(HtmlEffect::Italic),
            code: code || self.code_block || self.has_effect(HtmlEffect::Code),
            underline: self.has_effect(HtmlEffect::Underline),
            highlight: self.has_effect(HtmlEffect::Highlight),
            script: self.script(),
        };
        let strike = self.strike > 0 || self.has_effect(HtmlEffect::Strike);
        let link = self.link.clone().or_else(|| self.html_link());
        let link_start = std::mem::take(&mut self.next_link_start) && link.is_some();
        #[cfg(feature = "editor")]
        if let (Some(block), Some(event)) = (self.block_range.as_mut(), self.event_range.as_ref()) {
            block.start = block.start.min(event.start);
            block.end = block.end.max(event.end);
            self.current_bytes += text.len();
        }
        let block = self.current.as_mut().expect("opened above");
        if let Some(last) = block
            .runs
            .last_mut()
            .filter(|r| !link_start && r.face == face && r.link == link && r.strike == strike)
        {
            last.text.push_str(text);
        } else {
            block.runs.push(Run {
                text: text.into(),
                face,
                link,
                link_start,
                strike,
            });
        }
    }

    fn literal_html(&mut self, source: &str) {
        let text = source.trim_end_matches(['\r', '\n']);
        if text.trim().is_empty() {
            return;
        }
        self.push(text, false);
        self.flush();
    }

    fn flush(&mut self) {
        if let Some(block) = self.current.take() {
            #[cfg(feature = "editor")]
            { self.current_bytes = 0; }
            if !block.runs.is_empty()
                || block.marker.is_some()
                || matches!(block.kind, Kind::Rule | Kind::Image(_))
            {
                #[cfg(feature = "editor")]
                if let Some(origins) = &mut self.origins {
                    origins.push(self.block_range.take().unwrap_or_default());
                }
                self.document.blocks.push(block);
            }
        }
    }

    #[cfg(feature = "editor")]
    fn record_inline(&mut self, kind: InlineSourceKind, start: usize, raw: Option<Range<usize>>) {
        if let (Some(block), Some(raw)) = (self.current.as_mut(), raw) {
            if self.origins.is_some() && start <= self.current_bytes {
                block.inline_sources.push(InlineSource { kind, raw, displayed: start..self.current_bytes });
            }
        }
    }

    fn append_external(&mut self, blocks: impl IntoIterator<Item = Block>) {
        for block in blocks {
            #[cfg(feature = "editor")]
            if let Some(origins) = &mut self.origins {
                origins.push(self.event_range.clone().unwrap_or_default());
            }
            self.document.blocks.push(block);
        }
    }

    fn has_effect(&self, effect: HtmlEffect) -> bool {
        self.html.iter().any(|frame| frame.effect == effect)
    }

    fn in_drop(&self) -> bool {
        self.has_effect(HtmlEffect::Drop)
    }

    fn script(&self) -> Script {
        let mut script = Script::Normal;
        for frame in &self.html {
            match frame.effect {
                HtmlEffect::Sub => script = Script::Sub,
                HtmlEffect::Sup => script = Script::Sup,
                _ => {}
            }
        }
        script
    }

    fn html_link(&self) -> Option<String> {
        self.html.iter().rev().find_map(|frame| frame.href.clone())
    }

    fn inline_html(&mut self, raw: &str) {
        let Some(action) = html::inline_action(raw) else {
            return;
        };
        match action {
            html::InlineAction::Start { name, attrs } => self.inline_start(&name, &attrs),
            html::InlineAction::End { name } => {
                if let Some(pos) = self.html.iter().rposition(|frame| frame.name == name) {
                    let closing_link = self.html[pos].effect == HtmlEffect::Link;
                    #[cfg(feature = "editor")]
                    if let Some((block, display, start)) = self.html[pos].source {
                        if block == self.document.blocks.len() {
                            let raw = self.event_range.as_ref().map(|end| start..end.end);
                            self.record_inline(InlineSourceKind::Html, display, raw);
                        }
                    }
                    self.html.truncate(pos);
                    if closing_link {
                        self.next_link_start = self.html_link().is_some();
                    }
                }
            }
        }
    }

    fn inline_start(&mut self, name: &str, attrs: &[(String, String)]) {
        #[cfg(feature = "editor")]
        let source = self.event_range.as_ref().filter(|_| self.origins.is_some())
            .map(|raw| (self.document.blocks.len(), self.current_bytes, raw.start));
        if self.in_drop() {
            if is_drop_element(name) {
                self.html.push(HtmlFrame {
                    name: name.to_owned(),
                    effect: HtmlEffect::Drop,
                    href: None,
                    #[cfg(feature = "editor")]
                    source,
                });
            }
            return;
        }
        let effect = match name {
            "b" | "strong" => Some(HtmlEffect::Bold),
            "i" | "em" => Some(HtmlEffect::Italic),
            "u" => Some(HtmlEffect::Underline),
            "s" | "del" | "strike" => Some(HtmlEffect::Strike),
            "code" | "kbd" | "samp" | "tt" => Some(HtmlEffect::Code),
            "mark" => Some(HtmlEffect::Highlight),
            "sub" => Some(HtmlEffect::Sub),
            "sup" => Some(HtmlEffect::Sup),
            _ if is_drop_element(name) => Some(HtmlEffect::Drop),
            _ => None,
        };
        if let Some(effect) = effect {
            self.html.push(HtmlFrame {
                name: name.to_owned(),
                effect,
                href: None,
                #[cfg(feature = "editor")]
                source,
            });
            return;
        }
        match name {
            "br" => self.push("\n", false),
            "a" => {
                if let Some(href) = html::attr(attrs, "href").and_then(html::safe_href) {
                    self.html.push(HtmlFrame {
                        name: name.to_owned(),
                        effect: HtmlEffect::Link,
                        href: Some(href),
                        #[cfg(feature = "editor")]
                        source,
                    });
                    self.next_link_start = true;
                }
            }
            "img" => self.inline_image(attrs),
            _ => {}
        }
    }

    fn inline_image(&mut self, attrs: &[(String, String)]) {
        let Some(src) = html::attr(attrs, "src")
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        self.flush();
        let marker = self.items.last_mut().and_then(|item| item.marker.take());
        let depth = self.items.last().map_or(0, |item| item.depth);
        self.append_external([Block {
            kind: Kind::Image(ImageSpec {
                dest: src.to_owned(),
                alt: html::attr(attrs, "alt").unwrap_or_default().to_owned(),
                width: html::attr(attrs, "width").and_then(html::parse_length),
                height: html::attr(attrs, "height").and_then(html::parse_length),
            }),
            align: html::attr(attrs, "align")
                .and_then(html::parse_align)
                .unwrap_or(Alignment::None),
            quotes: self.quotes,
            depth,
            marker,
            ..Block::default()
        }]);
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(Tag::HtmlBlock) => {
                self.flush();
                self.html_block = Some(String::new());
            }
            Event::End(TagEnd::HtmlBlock) => {
                if let Some(source) = self.html_block.take() {
                    if self.options.html {
                        self.append_external(html::blocks(&source, self.quotes));
                    } else {
                        self.literal_html(&source);
                    }
                }
                self.html.clear();
            }
            Event::Html(line) => {
                if let Some(source) = self.html_block.as_mut() {
                    source.push_str(&line);
                } else if self.options.html {
                    self.flush();
                    self.append_external(html::blocks(&line, self.quotes));
                } else {
                    self.literal_html(&line);
                }
            }
            Event::Start(Tag::Paragraph) => self.open(Kind::Paragraph),
            Event::Start(Tag::Heading { level, .. }) => {
                self.flush();
                self.open(Kind::Heading(Heading { level: match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                }, source_range: self.event_range.clone() }));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                self.flush();
                self.code_block = true;
                self.open(Kind::Code);
                if let (CodeBlockKind::Fenced(info), Some(block)) = (kind, self.current.as_mut()) {
                    block.language = info.split_whitespace().next().map(str::to_owned);
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                self.flush();
                self.quotes += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                self.flush();
                self.quotes = self.quotes.saturating_sub(1);
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => {
                self.flush();
                self.html.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                self.flush();
                self.code_block = false;
            }
            Event::Start(Tag::Strong) => self.bold += 1,
            Event::End(TagEnd::Strong) => self.bold = self.bold.saturating_sub(1),
            Event::Start(Tag::Emphasis) => self.italic += 1,
            Event::End(TagEnd::Emphasis) => self.italic = self.italic.saturating_sub(1),
            Event::Start(Tag::Strikethrough) => self.strike += 1,
            Event::End(TagEnd::Strikethrough) => self.strike = self.strike.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, link_type, .. }) => {
                #[cfg(not(feature = "editor"))]
                let _ = link_type;
                #[cfg(feature = "editor")]
                if self.origins.is_some() {
                    let kind = if link_type == pulldown_cmark::LinkType::Inline { InlineSourceKind::InlineLink } else { InlineSourceKind::Link };
                    self.link_origin = self.event_range.clone().map(|raw| (kind, self.document.blocks.len(), self.current_bytes, raw));
                }
                self.link = Some(dest_url.into_string());
                self.next_link_start = true;
            }
            Event::End(TagEnd::Link) => {
                #[cfg(feature = "editor")]
                if let Some((kind, block, start, raw)) = self.link_origin.take() {
                    if block == self.document.blocks.len() {
                        self.record_inline(kind, start, Some(raw));
                    }
                }
                self.link = None;
                self.next_link_start = self.html_link().is_some();
            }
            Event::FootnoteReference(label) => {
                #[cfg(feature = "editor")]
                let start = self.current_bytes;
                self.push(&format!("[{label}]"), false);
                #[cfg(feature = "editor")]
                self.record_inline(InlineSourceKind::Footnote, start, self.event_range.clone());
            }
            Event::Start(Tag::FootnoteDefinition(label)) => {
                self.flush();
                self.open(Kind::Paragraph);
                self.push(&format!("[{label}]: "), false);
                #[cfg(feature = "editor")]
                self.record_inline(InlineSourceKind::Footnote, 0, self.event_range.clone());
            }
            Event::End(TagEnd::FootnoteDefinition) => self.flush(),
            Event::Start(Tag::List(start)) => {
                self.flush();
                self.lists.push(ListState::new(start));
            }
            Event::End(TagEnd::List(_)) => {
                self.flush();
                self.lists.pop();
            }
            Event::Start(Tag::Item) => {
                self.flush();
                let marker = self.lists.last_mut().map_or_else(
                    || ListState::default().item(),
                    ListState::item,
                );
                #[cfg(feature = "editor")]
                let marker = {
                    let mut marker = marker;
                    marker.source_single_line = self.item_single_line;
                    if self.origins.is_some() {
                        marker.source_item = self.event_range.clone();
                    }
                    marker
                };
                self.items.push(Item {
                    marker: Some(marker),
                    depth: self.lists.len(),
                });
            }
            Event::End(TagEnd::Item) => {
                if self.items.last().is_some_and(|i| i.marker.is_some()) {
                    self.open(Kind::Paragraph);
                }
                self.flush();
                self.html.clear();
                self.items.pop();
            }
            Event::TaskListMarker(checked) => {
                let marker = if let Some(block) = self.current.as_mut() {
                    &mut block.marker
                } else if let Some(item) = self.items.last_mut() {
                    &mut item.marker
                } else {
                    return;
                };
                let _marker = Marker::set_task(marker, checked);
                #[cfg(feature = "editor")]
                if self.origins.is_some() {
                    _marker.source_task_marker = self
                        .event_range
                        .as_ref()
                        .filter(|range| range.len() == 3)
                        .map(|range| range.start);
                }
            }
            Event::Text(text) => self.push(&text, false),
            Event::Code(text) => {
                #[cfg(feature = "editor")]
                let start = self.current_bytes;
                self.push(&text, true);
                #[cfg(feature = "editor")]
                self.record_inline(InlineSourceKind::Code, start, self.event_range.clone());
            }
            Event::InlineHtml(raw) => {
                #[cfg(feature = "editor")]
                let (block, start) = (self.document.blocks.len(), self.current_bytes);
                if self.options.html {
                    self.inline_html(&raw);
                } else {
                    self.push(&raw, false);
                }
                #[cfg(feature = "editor")]
                if self.document.blocks.len() == block {
                    self.record_inline(InlineSourceKind::Html, start, self.event_range.clone());
                }
            }
            Event::SoftBreak => self.push(" ", false),
            Event::HardBreak => self.push("\n", false),
            Event::Rule => {
                self.flush();
                self.open(Kind::Rule);
                self.flush();
            }
            _ => {}
        }
    }
}

fn is_drop_element(name: &str) -> bool {
    matches!(
        name,
        "script" | "style" | "iframe" | "object" | "noscript" | "template" | "svg"
    )
}
