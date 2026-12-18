//! Browser DOM data derived from native parsed blocks, not a new parser.
use crate::core::{blocks::ReaderBlock, ImageSpec, Kind, ReaderDocument, Script, SharedBlock};
use pulldown_cmark::Alignment;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    revision: u64,
    blocks: Vec<Block<'a>>,
    outline: Vec<Heading<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Heading<'a> {
    block: usize,
    level: u8,
    text: std::borrow::Cow<'a, str>,
    source_start: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum Block<'a> {
    Text {
        runs: Vec<Run<'a>>,
        level: Option<u8>,
        quotes: usize,
        depth: usize,
        ordinal: Option<u64>,
        list: bool,
        checked: Option<bool>,
        align: &'static str,
    },
    Code {
        text: &'a str,
        language: Option<&'a str>,
    },
    Rule,
    Table {
        rows: Vec<Vec<Cell<'a>>>,
    },
    Image {
        dest: &'a str,
        alt: &'a str,
        width: Option<f32>,
        height: Option<f32>,
    },
}

#[derive(Serialize)]
struct Cell<'a> {
    head: bool,
    align: &'static str,
    runs: Vec<Run<'a>>,
}
#[derive(Serialize)]
struct Run<'a> {
    text: &'a str,
    href: Option<&'a str>,
    style: u8,
}

fn runs(block: &SharedBlock) -> Vec<Run<'_>> {
    block
        .styled_text()
        .map(|(text, s)| {
            let f = s.face;
            let flags = [
                f.bold,
                f.italic,
                f.code,
                f.underline,
                s.strike,
                f.highlight,
                f.script == Script::Sub,
                f.script == Script::Sup,
            ];
            Run {
                text,
                href: s.link.as_deref(),
                style: flags
                    .iter()
                    .enumerate()
                    .fold(0, |mask, (i, on)| mask | (u8::from(*on) << i)),
            }
        })
        .collect()
}

fn align(value: Alignment) -> &'static str {
    match value {
        Alignment::Right => "right",
        Alignment::Center => "center",
        _ => "left",
    }
}
fn image(spec: &ImageSpec) -> Block<'_> {
    Block::Image {
        dest: &spec.dest,
        alt: &spec.alt,
        width: spec.width,
        height: spec.height,
    }
}

pub(crate) fn snapshot(
    doc: &ReaderDocument,
    source: &str,
    revision: u64,
) -> serde_json::Result<String> {
    let (mut previous, mut visible) = (0, 0);
    let outline = doc
        .outline()
        .map(|h| {
            let source_start = h.source_range.and_then(|r| {
                let text = source.get(previous..r.start)?;
                // Raw UTF-8 offsets become textarea's LF-normalized UTF-16, once
                // per segment rather than rescanning the file for every heading.
                visible += text.encode_utf16().count()
                    - text.as_bytes().windows(2).filter(|b| *b == b"\r\n").count();
                previous = r.start;
                Some(visible)
            });
            Heading {
                block: h.id.block(),
                level: h.level,
                text: h.text,
                source_start,
            }
        })
        .collect();

    let blocks = doc
        .nodes
        .iter()
        .map(|node| match node {
            ReaderBlock::Basic(b) => match &b.kind {
                Kind::Rule => Block::Rule,
                Kind::Code => Block::Code {
                    text: b.display_text(),
                    language: b.language.as_deref(),
                },
                Kind::Image(spec) => image(spec),
                kind => Block::Text {
                    runs: runs(b),
                    level: match kind {
                        Kind::Heading(h) => Some(h.level),
                        _ => None,
                    },
                    quotes: b.quotes,
                    depth: b.depth,
                    list: b.marker.is_some(),
                    ordinal: b.marker.as_ref().and_then(|m| m.ordinal),
                    checked: b.marker.as_ref().and_then(|m| m.checked),
                    align: align(b.align),
                },
            },
            ReaderBlock::Image(img) => image(&img.spec),
            ReaderBlock::Table(table) => Block::Table {
                rows: table
                    .rows
                    .iter()
                    .map(|row| {
                        row.iter()
                            .enumerate()
                            .map(|(column, c)| Cell {
                                head: c.header(),
                                align: align(
                                    table.align.get(column).copied().unwrap_or(Alignment::None),
                                ),
                                runs: runs(c.block(doc.options)),
                            })
                            .collect()
                    })
                    .collect(),
            },
        })
        .collect();
    serde_json::to_string(&Snapshot {
        revision,
        blocks,
        outline,
    })
}
