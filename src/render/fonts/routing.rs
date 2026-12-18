//! A streaming font lane per extended grapheme, fed to the same SkParagraph
//! builder as colors and markup. We never alter bytes or add layout characters.
use super::{Candidate, FontSet, Resolved};
use crate::Theme;
use regex_syntax::{
    hir::{Class, ClassUnicode, HirKind},
    Parser,
};
use skia_safe::textlayout::{ParagraphBuilder, TextStyle};
use std::{ops::Range, sync::OnceLock};
use unicode_segmentation::{GraphemeIndices, UnicodeSegmentation};

pub(super) enum Selector {
    Language(String),
    Script(ClassUnicode),
}

pub(super) fn script(tag: &str) -> Option<ClassUnicode> {
    property(&format!("scx={tag}"))
}

fn property(expr: &str) -> Option<ClassUnicode> {
    let hir = Parser::new().parse(&format!(r"\p{{{expr}}}")).ok()?;
    match hir.into_kind() {
        HirKind::Class(Class::Unicode(class)) => Some(class),
        _ => None,
    }
}

struct Properties {
    latin: ClassUnicode,
    han: ClassUnicode,
    kana: [ClassUnicode; 2],
    hangul: ClassUnicode,
    neutral: [ClassUnicode; 2],
    mark: ClassUnicode,
    presentation: ClassUnicode,
    pictograph: ClassUnicode,
}

fn properties() -> &'static Properties {
    static TABLES: OnceLock<Properties> = OnceLock::new();
    TABLES.get_or_init(|| {
        let p = |name| property(name).expect("built-in Unicode property");
        Properties {
            latin: p("sc=Latn"),
            han: p("sc=Hani"),
            kana: [p("sc=Hira"), p("sc=Kana")],
            hangul: p("sc=Hang"),
            neutral: [p("sc=Zyyy"), p("sc=Zinh")],
            mark: p("gc=M"),
            presentation: p("Emoji_Presentation"),
            pictograph: p("Extended_Pictographic"),
        }
    })
}

fn contains(class: &ClassUnicode, c: char) -> bool {
    let ranges = class.ranges();
    let index = ranges.partition_point(|r| r.end() < c);
    ranges.get(index).is_some_and(|r| r.start() <= c)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lane {
    Latin,
    Han,
    Kana,
    Hangul,
    Other,
    Neutral,
    Emoji,
    Code,
}

fn lane(cluster: &str, code: bool) -> (Lane, char) {
    let first = cluster.chars().next().unwrap_or(' ');
    // Almost all source code and many paragraphs are ASCII. Avoid the
    // Unicode table lookups in the common case (incl. a CRLF grapheme).
    if cluster.is_ascii() {
        return (
            if code {
                Lane::Code
            } else if first.is_ascii_alphabetic() {
                Lane::Latin
            } else {
                Lane::Neutral
            },
            first,
        );
    }
    let p = properties();
    // VS15 is an explicit text request. VS16 is not enough to make an arbitrary
    // letter or digit an emoji; ASCII keycaps need the enclosing keycap.
    if !cluster.contains('\u{fe0e}')
        && (cluster.chars().any(|c| contains(&p.presentation, c))
            || (cluster.contains('\u{fe0f}')
                && cluster.chars().any(|c| contains(&p.pictograph, c)))
            || (cluster.contains('\u{20e3}') && matches!(first, '0'..='9' | '#' | '*'))
            || (cluster.contains('\u{200d}')
                && cluster
                    .chars()
                    .filter(|&c| contains(&p.pictograph, c))
                    .nth(1)
                    .is_some()))
    {
        return (Lane::Emoji, first);
    }
    let base = cluster
        .chars()
        .find(|&c| {
            !contains(&p.mark, c) && !matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
        })
        .unwrap_or(first);
    let role = if code && (base.is_ascii() || contains(&p.latin, base)) {
        Lane::Code
    } else if contains(&p.latin, base) {
        Lane::Latin
    } else if contains(&p.han, base) {
        Lane::Han
    } else if p.kana.iter().any(|class| contains(class, base)) {
        Lane::Kana
    } else if contains(&p.hangul, base) {
        Lane::Hangul
    } else if p.neutral.iter().any(|class| contains(class, base)) {
        Lane::Neutral
    } else {
        Lane::Other
    };
    (role, base)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Choice<'a> {
    candidates: &'a [Candidate],
    locale: Option<&'a str>,
    body_in_code: bool,
    emoji: bool,
}

impl Resolved {
    fn choose(&self, lane: Lane, base: char, code: bool) -> Choice<'_> {
        let locale = self.locale.as_deref();
        let primary = locale.and_then(|tag| tag.split('-').next());
        let body_in_code = code && lane != Lane::Code;
        let select = |candidates, emoji| Choice {
            candidates,
            locale,
            body_in_code,
            emoji,
        };

        if lane == Lane::Emoji {
            return select(&self.emoji, true);
        }
        if lane == Lane::Code {
            return select(&self.code, false);
        }

        let language_scope = match primary {
            Some("zh") => lane == Lane::Han,
            Some("ja") => matches!(lane, Lane::Han | Lane::Kana),
            Some("ko") => matches!(lane, Lane::Han | Lane::Hangul),
            _ => true,
        };
        let language = language_scope
            .then(|| {
                let tag = locale?;
                self.rules
                    .iter()
                    .filter_map(|(selector, candidates)| {
                        let Selector::Language(rule) = selector else {
                            return None;
                        };
                        (!candidates.is_empty()
                            && (tag == rule
                                || tag
                                    .strip_prefix(rule)
                                    .is_some_and(|tail| tail.starts_with('-'))))
                        .then_some((rule.len(), candidates))
                    })
                    .max_by_key(|(specificity, _)| *specificity)
                    .map(|(_, candidates)| candidates.as_slice())
            })
            .flatten();
        let explicit = language.or_else(|| {
            self.rules.iter().find_map(|(selector, candidates)| {
                let Selector::Script(class) = selector else {
                    return None;
                };
                (!candidates.is_empty() && contains(class, base)).then_some(candidates.as_slice())
            })
        });
        let candidates = explicit.unwrap_or(match lane {
            // Never choose a Chinese face just because a Japanese or Korean
            // document contains Han characters.
            Lane::Han if !matches!(primary, Some("ja" | "ko")) => &self.chinese,
            Lane::Latin => &self.latin,
            Lane::Neutral if base.is_ascii() => &self.latin,
            _ => &[],
        });
        select(candidates, false)
    }
}

#[derive(Clone)]
struct Routed<'a> {
    range: Range<usize>,
    choice: Choice<'a>,
    sample: char,
}

/// Streams adjacent lanes, without building a per-glyph or full-document map.
/// Rich-text/colour spans can straddle a grapheme: both pieces inherit the
/// lane already selected when the grapheme entered the stream.
pub(in crate::render) struct RunWriter<'a> {
    fonts: &'a FontSet,
    source: &'a str,
    body: Option<&'a [String]>,
    offset: usize,
    graphemes: GraphemeIndices<'a>,
    current: Option<Routed<'a>>,
    last_ordinary: Option<(Lane, char)>,
}

impl<'a> RunWriter<'a> {
    pub(in crate::render) fn new(
        fonts: &'a FontSet,
        text: &'a str,
        theme: Option<&'a Theme>,
    ) -> Self {
        Self {
            fonts,
            source: text,
            body: theme.map(|t| t.fonts.body.as_slice()),
            offset: 0,
            graphemes: text.grapheme_indices(true),
            current: None,
            last_ordinary: None,
        }
    }

    pub(in crate::render) fn push(
        &mut self,
        builder: &mut ParagraphBuilder,
        style: &TextStyle,
        text: &str,
        code: bool,
    ) {
        self.push_routed(builder, style, text, code,
            #[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
            None,
        );
    }

    #[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
    pub(in crate::render) fn push_web(
        &mut self, builder: &mut ParagraphBuilder, style: &TextStyle, text: &str, code: bool,
        mut slot: impl FnMut(&mut ParagraphBuilder, &TextStyle, usize, &str) -> bool,
    ) {
        self.push_routed(builder, style, text, code, Some(&mut slot));
    }

    fn push_routed(
        &mut self, builder: &mut ParagraphBuilder, style: &TextStyle, text: &str, code: bool,
        #[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
        mut slot: Option<&mut dyn FnMut(&mut ParagraphBuilder, &TextStyle, usize, &str) -> bool>,
    ) {
        let Some(config) = self.fonts.resolved.as_deref() else {
            builder.push_style(style).add_text(text).pop();
            return;
        };
        let end = self.offset + text.len();
        debug_assert_eq!(self.source.get(self.offset..end), Some(text));
        let mut pending: Option<Routed<'_>> = None;
        while self.offset < end {
            if self
                .current
                .as_ref()
                .is_none_or(|r| self.offset >= r.range.end)
            {
                let Some((start, cluster)) = self.graphemes.next() else {
                    debug_assert!(false, "font routing must preserve the paragraph source");
                    break;
                };
                let (mut role, mut base) = lane(cluster, code);
                if role == Lane::Neutral && !code {
                    if let Some((previous, prior)) = self.last_ordinary {
                        role = previous;
                        base = prior;
                    }
                } else if !matches!(role, Lane::Emoji | Lane::Code | Lane::Neutral) {
                    self.last_ordinary = Some((role, base));
                }
                self.current = Some(Routed {
                    range: start..start + cluster.len(),
                    choice: config.choose(role, base, code),
                    sample: base,
                });
            }
            let record = self.current.as_ref().unwrap();
            let edge = record.range.end.min(end);
            #[cfg(all(target_os = "emscripten", feature = "web-host-glyphs"))]
            if record.choice.emoji && self.offset == record.range.start && edge == record.range.end && slot.is_some() {
                if let Some(chunk) = pending.take() { self.write(builder, style, chunk); }
                let cluster = &self.source[self.offset..edge];
                if slot.as_mut().unwrap()(builder, style, self.offset, cluster) {
                    self.offset = edge;
                    continue;
                }
            }
            let part = Routed {
                range: self.offset..edge,
                choice: record.choice,
                sample: record.sample,
            };
            match pending.as_mut() {
                Some(chunk) if chunk.choice == part.choice => chunk.range.end = edge,
                _ => {
                    if let Some(chunk) = pending.take() {
                        self.write(builder, style, chunk);
                    }
                    pending = Some(part);
                }
            }
            self.offset = edge;
        }
        if let Some(chunk) = pending {
            self.write(builder, style, chunk);
        }
    }

    fn write(&self, builder: &mut ParagraphBuilder, base: &TextStyle, run: Routed<'_>) {
        let mut style = base.clone();
        if let Some(locale) = run.choice.locale {
            style.set_locale(locale);
        }
        // Explicit rules replace the legacy lane family list for this source
        // span, not the paragraph. Always keep the native manager fallback.
        // For an early SystemDefault try the platform default family ahead
        // of the remaining named families (the emoji lane prefers emoji).
        if !run.choice.candidates.is_empty() || run.choice.emoji {
            let mut families = Vec::new();
            let options = run.choice.candidates;
            for (index, candidate) in options.iter().enumerate() {
                match candidate {
                    Candidate::Family(family) => families.push(family.clone()),
                    Candidate::System if run.choice.emoji || index + 1 < options.len() => {
                        if let Some(name) = self.system_family(base, &run) {
                            families.push(name);
                        }
                    }
                    Candidate::System => {}
                }
            }
            if families.is_empty() && (run.choice.emoji
                || options.iter().any(|option| matches!(option, Candidate::System)))
            {
                if let Some(name) = self.system_family(base, &run).filter(|name| !name.is_empty()) {
                    families.push(name);
                }
            }
            // A lone SystemDefault or unavailable Emoji fallback can produce
            // zero named families. Skia's ABI must not receive that empty
            // vector; retaining the base style still uses the font manager.
            if !families.is_empty() {
                style.set_font_families(&families);
            }
        } else if run.choice.body_in_code {
            if let Some(body) = self.body.filter(|body| !body.is_empty()) {
                style.set_font_families(body);
            }
        }
        builder
            .push_style(&style)
            .add_text(&self.source[run.range])
            .pop();
    }

    fn system_family(&self, base: &TextStyle, run: &Routed<'_>) -> Option<String> {
        let mut collection = self.fonts.collection.clone();
        let locale = run.choice.locale.unwrap_or("");
        let style = base.font_style();
        if run.choice.emoji {
            collection.default_emoji_fallback(run.sample as u32 as i32, style, locale)
        } else {
            collection.default_fallback()
        }
        .map(|face| face.family_name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_emoji_presentation_without_routing_ascii_numbers_as_emoji() {
        for sample in ["✈️", "🇨🇳", "👩🏽‍💻", "❤️", "1️⃣"] {
            assert_eq!(sample.graphemes(true).count(), 1, "{sample}");
            assert_eq!(lane(sample, false).0, Lane::Emoji, "{sample}");
        }
        for sample in ["✈︎", "❤️\u{fe0e}", "1", "#", "*"] {
            assert_ne!(lane(sample, false).0, Lane::Emoji, "{sample}");
        }
        assert_eq!(lane("e\u{301}", false).0, Lane::Latin);
        assert_eq!(lane("汉", true).0, Lane::Han);
        assert_eq!(lane("c", true).0, Lane::Code);
        assert_eq!(lane("ع", true).0, Lane::Other);
        assert_eq!(lane("क्ष", false).0, Lane::Other);
    }
}
