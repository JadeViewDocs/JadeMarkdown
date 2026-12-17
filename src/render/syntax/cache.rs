//! Width-independent code colors with a budget for source and span allocations.
use super::{highlight_until, luminance};
use crate::Theme;
use skia_safe::Color;
use std::{
    collections::HashMap,
    mem::size_of,
    ops::Range,
    sync::{Arc, Mutex, OnceLock},
};

type Span = (Range<usize>, Color);
pub(in crate::render) type HighlightSpans = Arc<Vec<Span>>;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    language: Option<String>,
    light: bool,
    ink: [u8; 4],
    syntax_theme: Option<String>,
    source: Arc<str>,
}

impl Key {
    fn bytes(&self) -> usize {
        self.source.len()
            + self.language.as_ref().map_or(0, String::capacity)
            + self.syntax_theme.as_ref().map_or(0, String::capacity)
    }
}

struct Entry {
    spans: HighlightSpans,
    weight: usize,
    used: u64,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    bytes: usize,
    tick: u64,
}

const LIMIT: usize = 128;
const BUDGET: usize = 2 * 1024 * 1024;
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

pub(in crate::render) fn span_bytes(spans: &HighlightSpans) -> usize {
    size_of::<Vec<Span>>() + 2 * size_of::<usize>() + spans.capacity() * size_of::<Span>()
}

pub(in crate::render) fn bytes() -> usize {
    CACHE.get().map_or(0, |cache| {
        cache.lock().unwrap_or_else(|e| e.into_inner()).bytes
    })
}

fn lock() -> std::sync::MutexGuard<'static, Cache> {
    CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

impl Cache {
    fn get(&mut self, key: &Key) -> Option<HighlightSpans> {
        let entry = self.entries.get_mut(key)?;
        self.tick += 1;
        entry.used = self.tick;
        Some(entry.spans.clone())
    }

    fn put(&mut self, key: Key, spans: HighlightSpans) {
        let weight = key.bytes() + span_bytes(&spans);
        if weight > BUDGET || self.get(&key).is_some() {
            return;
        }
        while self.entries.len() >= LIMIT || self.bytes > BUDGET - weight {
            let oldest = self
                .entries
                .values()
                .map(|entry| entry.used)
                .min()
                .expect("cache over budget");
            self.entries.retain(|_, entry| {
                let remove = entry.used == oldest;
                if remove {
                    self.bytes -= entry.weight;
                }
                !remove
            });
        }
        self.tick += 1;
        self.entries.insert(
            key,
            Entry {
                spans,
                weight,
                used: self.tick,
            },
        );
        self.bytes += weight;
    }
}

pub(in crate::render) fn highlight_spans(
    source: &Arc<str>,
    language: Option<&str>,
    theme: &Theme,
) -> HighlightSpans {
    highlight_spans_until(source, language, theme, &|| false).expect("uncancellable highlighting")
}

pub(in crate::render) fn highlight_spans_until(
    source: &Arc<str>,
    language: Option<&str>,
    theme: &Theme,
    canceled: &dyn Fn() -> bool,
) -> Option<HighlightSpans> {
    if canceled() {
        return None;
    }
    let key = (source.len() <= BUDGET).then(|| Key {
        language: language.map(|value| value.trim().to_ascii_lowercase()),
        light: luminance(theme.background) > 0.55,
        ink: [theme.ink.a(), theme.ink.r(), theme.ink.g(), theme.ink.b()],
        syntax_theme: theme
            .syntax_theme
            .as_ref()
            .map(|value| value.trim().to_owned()),
        source: source.clone(),
    });
    if let Some(cached) = key.as_ref().and_then(|key| lock().get(key)) {
        return (!canceled()).then_some(cached);
    }
    let mut spans: Vec<Span> = Vec::new();
    let mut offset = 0;
    for segment in highlight_until(source, language, theme, canceled) {
        let end = offset + segment.text.len();
        if end <= offset {
            continue;
        }
        match spans.last_mut() {
            Some((range, color)) if range.end == offset && *color == segment.color => {
                range.end = end
            }
            _ => spans.push((offset..end, segment.color)),
        }
        offset = end;
    }
    if canceled() {
        return None;
    }
    let spans = Arc::new(spans);
    if let Some(key) = key {
        lock().put(key, spans.clone());
    }
    Some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charges_allocated_spans_and_does_not_keep_an_oversized_entry() {
        let key = |source: &str| Key {
            language: None,
            light: false,
            ink: [255; 4],
            syntax_theme: None,
            source: source.into(),
        };
        let mut cache = Cache::default();
        let huge = Arc::new(Vec::with_capacity(BUDGET / size_of::<Span>() + 1));
        cache.put(key("x"), huge);
        assert_eq!(cache.bytes, 0);
        let spans = Arc::new(Vec::with_capacity(BUDGET / (2 * size_of::<Span>()) + 1));
        cache.put(key("a"), spans.clone());
        assert_eq!(cache.bytes, span_bytes(&spans) + 1);
        cache.put(key("b"), spans);
        assert!(cache.get(&key("a")).is_none());
        assert!(cache.get(&key("b")).is_some());
    }

    #[test]
    fn canceled_job_does_not_return_partial_colors() {
        let source = Arc::<str>::from("let v = 37;\n".repeat(40));
        let checks = std::cell::Cell::new(0);
        let result = highlight_spans_until(&source, Some("rust"), &Theme::dark(), &|| {
            checks.set(checks.get() + 1);
            checks.get() >= 5
        });
        assert!(result.is_none());
    }
}
