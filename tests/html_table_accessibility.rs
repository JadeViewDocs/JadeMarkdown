use jade_markdown::{AccessibilityRole as Role, ParseOptions, ReaderDocument};

fn read(document: &ReaderDocument) -> Vec<(Role, String)> {
    let mut result = Vec::new();
    let mut next = document.accessibility_edge(true);
    while let Some(id) = next {
        let node = document.accessibility_read(id).unwrap();
        let label = if node.role == Role::Link {
            node.label.trim()
        } else {
            node.label
        };
        result.push((node.role, label.to_owned()));
        assert!(result.len() < 100, "reading order did not advance");
        next = document.accessibility_neighbor(id, true);
    }
    result
}

#[test]
fn html_table_uses_the_shared_accessibility_grid_and_link_policy() {
    let source = concat!(
        "Before.\n\n",
        "<TABLE>\n<thead><tr><th>Header A</th><th scope=\"col\">Header B</th></tr></thead>\n",
        "<tbody><tr><td>中文 <a href=\"https://example.com\">safe link</a></td>",
        "<td colspan=\"1\"><a href=\"javascript:alert(1)\">unsafe link</a><script>ignored</script></td></tr></tbody>\n",
        "</TABLE>\n\nAfter.",
    );
    let nodes = read(&ReaderDocument::parse(source));
    assert_eq!(
        nodes,
        vec![
            (Role::Paragraph, "Before.".into()),
            (
                Role::Table {
                    rows: 2,
                    columns: 2
                },
                "".into()
            ),
            (
                Role::TableCell {
                    row: 0,
                    column: 0,
                    header: true
                },
                "Header A".into()
            ),
            (
                Role::TableCell {
                    row: 0,
                    column: 1,
                    header: true
                },
                "Header B".into()
            ),
            (
                Role::TableCell {
                    row: 1,
                    column: 0,
                    header: false
                },
                "中文 safe link".into()
            ),
            (Role::Link, "safe link".into()),
            (
                Role::TableCell {
                    row: 1,
                    column: 1,
                    header: false
                },
                "unsafe link".into()
            ),
            (Role::Paragraph, "After.".into()),
        ]
    );

    let disabled = read(&ReaderDocument::parse_with_options(
        source,
        ParseOptions { html: false },
    ));
    assert!(!disabled
        .iter()
        .any(|(role, _)| matches!(role, Role::Table { .. })));
    assert!(disabled.iter().any(|(_, label)| label.contains("<TABLE>")));
}

#[test]
fn data_only_rows_are_not_headers_and_unsupported_grids_fall_back_to_readable_rows() {
    let source = "<table><tr><td>A</td><td>B</td></tr></table>";
    let data_only = read(&ReaderDocument::parse(source));
    assert_eq!(
        data_only[0].0,
        Role::Table {
            rows: 1,
            columns: 2
        }
    );
    assert_eq!(
        data_only[1].0,
        Role::TableCell {
            row: 0,
            column: 0,
            header: false
        }
    );

    for source in [
        "<table><tr><td colspan=\"2\">Merged</td><td>Neighbor</td></tr></table>",
        "<table><tr><td rowspan=\"2\">Merged</td><td>Neighbor</td></tr></table>",
        "<table><tr><td>Merged</td><td>Neighbor<table><tr><td>Nested</td></tr></table></td></tr></table>",
    ] {
        let plain = read(&ReaderDocument::parse(source));
        assert!(!plain.iter().any(|(role, _)| matches!(role, Role::Table { .. })));
        assert!(plain.iter().any(|(_, label)| label == "Merged Neighbor"), "{plain:?}");
    }
}
