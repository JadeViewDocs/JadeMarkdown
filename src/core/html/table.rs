//! Translate a simple standalone HTML table to the shared rich document grid.
use super::{attr, parse_tag, render_blocks, tokenize, tree, Node, Token};
use crate::core::{table::{Table, TableCell}, Kind};
use pulldown_cmark::Alignment;

// The existing renderer is a rectangular grid with a single column-header
// row and text cells. Do not attempt to give unsupported HTML structures
// inaccurate cell relationships; the regular whitelist renderer flattens them.
pub(in crate::core) fn standalone_table(source: &str) -> Option<Table> {
    let source = source.trim_start();
    // Fast gate: unrelated HTML is left to the original parser un-tokenized.
    let prefix = source.get(..6)?;
    if !prefix.eq_ignore_ascii_case("<table") { return None; }
    let (Token::Start { name, self_closing: false, .. }, _) = parse_tag(source, 0)? else {
        return None;
    };
    if name != "table" { return None; }

    let root = tree(tokenize(source));
    let [Node::Element { name, children, .. }] = &significant(&root).collect::<Vec<_>>()[..] else {
        return None;
    };
    if name != "table" { return None; }
    let mut rows = Vec::new();
    for child in significant(children) {
        match child {
            Node::Element { name, children, .. }
                if matches!(name.as_str(), "thead" | "tbody" | "tfoot") =>
            {
                for row in significant(children) { rows.push(row); }
            }
            _ => rows.push(child),
        }
    }

    let mut grid = Vec::new();
    let mut width = None;
    for row in rows {
        let Node::Element { name, children, .. } = row else { return None; };
        if name != "tr" { return None; }
        let mut cells = Vec::new();
        let mut row_header = None;
        for cell in significant(children) {
            let Node::Element { name, attrs, children } = cell else { return None; };
            let header = match name.as_str() {
                "td" => false,
                "th" if grid.is_empty() => true,
                _ => return None,
            };
            if row_header.replace(header).is_some_and(|previous| previous != header)
                || ["rowspan", "colspan"].into_iter().any(|key| {
                    attr(attrs, key).is_some_and(|val| val.trim().parse::<usize>() != Ok(1))
                })
                || attr(attrs, "scope").is_some_and(|value| !value.trim().eq_ignore_ascii_case("col"))
                || contains_table(children)
            {
                return None;
            }
            let mut blocks = render_blocks(children, 0);
            let block = match blocks.len() {
                0 => Default::default(),
                1 if matches!(blocks[0].kind, Kind::Paragraph) => blocks.pop()?,
                _ => return None,
            };
            cells.push(TableCell::from_html(block, header));
        }
        if cells.is_empty() || width.replace(cells.len()).is_some_and(|n| n != cells.len()) {
            return None;
        }
        grid.push(cells);
    }
    Some(Table {
        align: vec![Alignment::None; width?],
        rows: grid,
        #[cfg(feature = "editor")]
        source_rows: None,
    })
}

fn significant(nodes: &[Node]) -> impl Iterator<Item = &Node> {
    nodes.iter().filter(|node| !matches!(node, Node::Text(text) if text.trim().is_empty()))
}

fn contains_table(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Element { name, children, .. } => name == "table" || contains_table(children),
        Node::Text(_) => false,
    })
}
