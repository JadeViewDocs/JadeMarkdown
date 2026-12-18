use jade_markdown::{
    skia::{surfaces, Color, Image},
    AccessibilityAction as Action, AccessibilityRole as Role, Event, ImageLoader, ReaderDocument,
    Renderer, Theme, ACCESSIBILITY_MAX_NODES,
};
use std::sync::Arc;

struct FixtureImage;
impl ImageLoader for FixtureImage {
    fn load(&self, dest: &str) -> Option<Image> {
        if dest != "photo.png" {
            return None;
        }
        let mut image = surfaces::raster_n32_premul((16, 12))?;
        image.canvas().clear(Color::BLUE);
        Some(image.image_snapshot())
    }
}

#[test]
fn reads_source_roles_and_dispatches_real_link_and_code_events() {
    let document = ReaderDocument::parse(&format!(
        "# 概况\n\n访问 [Guide **now**](https://example.org/) 及行内代码 {mark}你好{mark}。\n\n\
         1. 第一项\n\n- [x] 完成\n\n![图片说明](photo.png)\n\n\
         |选择|含义|\n|-|-|\n|拿到|[查表](https://example.net/)|\n\n\
         {fence}rust\nlet emoji = \"🌱\";\n\n{fence}\n\n---",
        mark = char::from(96),
        fence = char::from(96).to_string().repeat(3),
    ));
    let renderer = Renderer::default().with_image_loader(Arc::new(FixtureImage));
    let mut theme = Theme::light();
    theme.code_toolbar_enabled = true;
    theme.code_copy.enabled = true;
    let layout = renderer.layout_reader(&document, None, 640.0, &theme);
    let nodes = layout.accessibility_window(&document, 0, 0.0..layout.size()[1]);
    let locate = |label| nodes.iter().find(|node| node.label == label).unwrap();
    assert_eq!(locate("概况").role, Role::Heading { level: 1 });
    assert!(locate("图片说明").bounds.is_some());
    assert_eq!(locate("图片说明").role, Role::Image);
    assert_eq!(
        locate("第一项").role,
        Role::ListItem {
            depth: 1,
            ordinal: Some(1)
        }
    );
    assert!(matches!(
        locate("完成").role,
        Role::Task { checked: true, .. }
    ));
    assert!(nodes.iter().any(|n| n.label.contains("及行内代码 你好。")));
    let header = locate("选择");
    let table = nodes
        .iter()
        .find(|n| {
            matches!(
                n.role,
                Role::Table {
                    rows: 2,
                    columns: 2
                }
            )
        })
        .unwrap();
    assert_eq!(
        header.role,
        Role::TableCell {
            row: 0,
            column: 0,
            header: true
        }
    );
    assert_eq!(header.parent, Some(table.id));
    let link = locate("Guide now");
    assert_eq!(link.action, Some(Action::Activate));
    let [x0, y0, x1, y1] = link.bounds.unwrap();
    assert!(x0 < x1 && y0 < y1);
    assert_eq!(
        layout.link_at([(x0 + x1) * 0.5, (y0 + y1) * 0.5]),
        Some("https://example.org/")
    );
    assert!(
        matches!(document.accessibility_action(link.id, Action::Activate),
        Some(Event::LinkClick { url, .. }) if url == "https://example.org/")
    );
    assert!(document
        .accessibility_action(link.id, Action::Copy)
        .is_none());
    let cell_link = nodes
        .iter()
        .find(|n| n.label == "查表" && n.role == Role::Link)
        .unwrap();
    assert!(
        matches!(document.accessibility_action(cell_link.id, Action::Activate),
        Some(Event::LinkClick { url, .. }) if url == "https://example.net/")
    );
    let copy = nodes.iter().find(|n| n.role == Role::CodeCopy).unwrap();
    assert!(copy.bounds.is_some());
    assert!(
        matches!(document.accessibility_action(copy.id, Action::Copy),
        Some(Event::CodeCopy { language, text, .. })
        if language.as_deref() == Some("rust") && text == "let emoji = \"🌱\";\n\n")
    );
    assert!(nodes.iter().any(|n| n.role == Role::Separator));
    let selected = document.full_selection().unwrap();
    assert!(document.selected_text(selected).contains("Guide now"));
    assert_eq!(document.find_text("Guide", || false).unwrap().hits.len(), 1);

    theme.code_copy.enabled = false;
    let hidden = renderer.layout_reader(&document, None, 640.0, &theme);
    assert!(hidden
        .accessibility_window(&document, 0, 0.0..hidden.size()[1])
        .iter()
        .all(|n| n.role != Role::CodeCopy && n.action != Some(Action::Copy)));
}

#[test]
fn isolated_window_restores_offscreen_focus_after_width_change() {
    let mut source = String::from("# Beginning\n\n");
    for block in 0..1000 {
        source.push_str(&format!(
            "Row {block} 中文正文 with a [guide](https://example.org).\n\n"
        ));
    }
    source.push_str("## 最后标题\n\n最后一段");
    let document = Arc::new(ReaderDocument::parse(&source));
    let renderer = Renderer::default();
    let theme = Theme::light();
    let first = document.accessibility_edge(true).unwrap();
    let tail = document.accessibility_heading(Some(first), true).unwrap();
    assert!(tail.block > 1000);
    let next = document.accessibility_neighbor(tail, true).unwrap();
    assert_eq!(document.accessibility_neighbor(next, false), Some(tail));
    assert_eq!(
        document.accessibility_heading(Some(tail), false),
        Some(first)
    );
    let base = tail.block - 2;
    let anchor = document.accessibility_anchor(tail).unwrap();
    for width in [210.0, 510.0] {
        let mut window =
            renderer.start_window_layout(document.clone(), None, width, theme.clone(), base);
        let top = renderer.measure_window(&mut window, Some(anchor), 130.0);
        let visible = window
            .measured()
            .accessibility_window(&document, base, top..top + 90.0);
        let item = visible.iter().find(|node| node.id == tail).unwrap();
        assert_eq!(item.role, Role::Heading { level: 2 });
        assert_eq!(item.label, "最后标题");
        assert!(item.bounds.is_some());
        assert!(visible.iter().all(|node| node.id.block >= base));
    }
}

#[test]
fn offscreen_table_cell_resolves_without_an_offscreen_tree() {
    let mut source = String::from("# Before\n\n| Key | Value |\n|---|---|\n");
    for row in 0..300 {
        source.push_str(&format!("| cell {row} | value {row} |\n"));
    }
    let document = Arc::new(ReaderDocument::parse(&source));
    let theme = Theme::light();
    let renderer = Renderer::default();
    let id = document
        .accessibility_neighbor(document.accessibility_edge(true).unwrap(), true)
        .unwrap();
    let mut target = id;
    for _ in 0..203 {
        target = document.accessibility_neighbor(target, true).unwrap();
    }
    let anchor = document.accessibility_anchor(target).unwrap();
    assert_eq!(anchor.block(), id.block);
    let mut window = renderer.start_window_layout(document.clone(), None, 360.0, theme, id.block);
    let initial = renderer.measure_window(&mut window, None, 100.0);
    let first =
        window
            .measured()
            .accessibility_window(&document, id.block, initial..initial + 100.0);
    assert!(first.iter().all(|node| node.id != target));
    let at = renderer.measure_window(&mut window, Some(anchor), 120.0);
    let after = window
        .measured()
        .accessibility_window(&document, id.block, at..at + 120.0);
    let cell = after.iter().find(|node| node.id == target).unwrap();
    assert!(matches!(
        cell.role,
        Role::TableCell {
            row: 101,
            column: 0,
            header: false
        }
    ));
}

#[test]
fn dense_view_and_long_labels_have_fixed_bounds_and_focus_admission() {
    let source = (0..180)
        .map(|i| format!("[x](https://example.org/{i}) "))
        .collect::<String>();
    let document = ReaderDocument::parse(&source);
    let renderer = Renderer::default();
    let layout = renderer.layout_reader(&document, None, 7600.0, &Theme::light());
    let window = layout.accessibility_window(&document, 0, 0.0..layout.size()[1]);
    assert_eq!(window.len(), ACCESSIBILITY_MAX_NODES);
    let target = document.accessibility_edge(false).unwrap();
    assert!(!window.iter().any(|n| n.id == target));
    let admitted =
        layout.accessibility_window_with_focus(&document, 0, 0.0..layout.size()[1], Some(target));
    assert_eq!(admitted.len(), ACCESSIBILITY_MAX_NODES);
    assert!(admitted.iter().any(|n| n.id == target));
    assert!(admitted.windows(2).all(|w| w[0].id < w[1].id));

    // One large source paragraph is exposed as addressable text chunks, not
    // cloned as an oversized accessibility label.
    let document = ReaderDocument::parse(&"A phrase with 中文 and emoji 🌱. ".repeat(430));
    let layout = renderer.layout_reader(&document, None, 280.0, &Theme::light());
    let initial = document.accessibility_edge(true).unwrap();
    let next = document.accessibility_neighbor(initial, true).unwrap();
    assert_eq!(initial.block, next.block);
    let target = document.accessibility_edge(false).unwrap();
    let pos = layout
        .viewport_offset(document.accessibility_anchor(target).unwrap(), 0)
        .unwrap();
    let snapshot = layout.accessibility_window(&document, 0, pos..pos + 100.0);
    assert!(snapshot.iter().any(|n| n.id == target));
    assert!(snapshot.iter().all(|n| n.label.len() <= 1027));
}

#[test]
fn ten_mib_document_navigates_to_the_tail_without_semantic_tree_or_prefix_layout() {
    let row = "普通正文与 English words. ".repeat(7) + "\n\n";
    let mut source = row.repeat((10 * 1024 * 1024) / row.len() + 1);
    source.push_str("# FINAL HEADING\n\nTail paragraph.");
    assert!(source.len() >= 10 * 1024 * 1024);
    let document = Arc::new(ReaderDocument::parse(&source));
    drop(source);

    let target = document.accessibility_heading(None, false).unwrap();
    assert!(target.block > 10_000);
    let base = target.block - 1;
    let renderer = Renderer::default();
    let mut window =
        renderer.start_window_layout(document.clone(), None, 410.0, Theme::light(), base);
    let position =
        renderer.measure_window(&mut window, document.accessibility_anchor(target), 125.0);
    let layout = window.measured();
    assert!(layout.block_at(f32::INFINITY) <= 3);
    let nodes = layout.accessibility_window(&document, base, position..position + 100.0);
    assert!(nodes.len() <= ACCESSIBILITY_MAX_NODES);
    assert!(nodes
        .iter()
        .any(|node| node.id == target && node.label == "FINAL HEADING"));
}

#[test]
fn logical_read_and_utf16_selection_need_no_layout() {
    use jade_markdown::{AccessibilityRole, ReaderDocument, TextSelection};
    let doc = ReaderDocument::parse(
        "# First\n\nA🌱中文\n\n| Col | Other |\n| --- | --- |\n| emoji 🌱 | two |\n\n## Last",
    );
    let first = doc.accessibility_edge(true).unwrap();
    let heading = doc.accessibility_heading(Some(first), true).unwrap();
    let last = doc.accessibility_read(heading).unwrap();
    assert_eq!(last.label, "Last");
    assert!(last.bounds.is_none());
    assert!(matches!(last.role, AccessibilityRole::Heading { level: 2 }));
    let p = doc.accessibility_neighbor(first, true).unwrap();
    assert_eq!(doc.accessibility_read(p).unwrap().label, "A🌱中文");
    assert!(doc.accessibility_text_position(p, 2).is_none());
    let start = doc.accessibility_text_position(p, 1).unwrap();
    let end = doc.accessibility_text_position(p, 3).unwrap();
    assert_eq!(doc.selected_text(TextSelection::new(start, end)), "🌱");
    assert!(doc.accessibility_text_position(p, 999).is_none());
}

#[test]
fn code_toolbar_labels_follow_render_style_and_keep_ids_across_reflow() {
    const SOURCE: &str =
        "Start.\n\n```rs\n  let one = 1;\n\n    // 🌿\n```\n\n```\nlocal text\n```\n\nEnd.";
    let doc = ReaderDocument::parse(SOURCE);
    let mut theme = Theme::light();
    theme.code_toolbar_enabled = true;
    theme.code_title.enabled = true;
    theme.code_title.fallback = "Plain snippet".into();
    theme
        .code_title
        .aliases
        .push(("rust".into(), "Rust alternate".into()));
    theme
        .code_title
        .aliases
        .push(("RS".into(), "Rust custom".into()));
    theme.code_copy.enabled = true;
    theme.code_copy.label = "复制代码".into();
    let renderer = Renderer::default();
    let viewport = renderer.layout_reader(&doc, None, 470.0, &theme);
    let view = |layout: &jade_markdown::Layout| 0.0..layout.size()[1];
    let nodes = viewport.accessibility_window(&doc, 0, view(&viewport));
    let ids = nodes
        .iter()
        .filter_map(|n| match n.role {
            Role::CodeTitle | Role::CodeCopy | Role::CodeBlock => Some(n.id),
            _ => None,
        })
        .collect::<Vec<_>>();
    let first = &nodes[1..4];
    assert!(matches!(
        [first[0].role, first[1].role, first[2].role],
        [Role::CodeTitle, Role::CodeCopy, Role::CodeBlock]
    ));
    assert_eq!(first[0].label, "Rust custom");
    assert_eq!(first[1].label, "复制代码");
    assert_eq!(
        nodes
            .iter()
            .filter(|n| n.role == Role::CodeTitle)
            .nth(1)
            .unwrap()
            .label,
        "Plain snippet"
    );
    assert!(first[0].bounds.unwrap()[3] <= first[2].bounds.unwrap()[1]);
    assert!(first.iter().all(|item| item.parent.is_none()));
    assert!(first[0].action.is_none());
    assert!(first[2].action.is_none());
    assert!(doc
        .accessibility_action(first[2].id, Action::Copy)
        .is_none());
    assert!(doc.accessibility_text(first[0].id).is_none());
    let wide = renderer.layout_reader(&doc, None, 780.0, &theme);
    let after = wide.accessibility_window(&doc, 0, view(&wide));
    assert_eq!(
        ids,
        after
            .iter()
            .filter(|n| matches!(n.role, Role::CodeTitle | Role::CodeCopy | Role::CodeBlock))
            .map(|n| n.id)
            .collect::<Vec<_>>()
    );
    let runs = viewport.accessibility_text_geometry(
        &doc,
        0,
        &nodes,
        [0.0, 0.0, 480.0, viewport.size()[1]],
    );
    let lines = runs
        .iter()
        .filter(|run| run.owner == first[2].id)
        .map(|run| run.line)
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        lines.len() >= 2,
        "measured line ranges exist; they are not heading/button nodes"
    );
}

#[test]
fn copy_uses_exact_source_only_when_explicit_and_toolbar_navigation_has_no_ghosts() {
    let queue = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = queue.clone();
    let renderer = Renderer::default().with_event_handler(move |e| {
        if matches!(e, Event::CodeCopy { .. }) {
            sink.lock().unwrap().push(e.clone());
        }
    });
    let doc =
        ReaderDocument::parse("```rust\n    let emoji = \"🌱\";\n\n  // final\n```\n\nAfter.");
    let mut theme = Theme::light();
    theme.code_toolbar_enabled = true;
    theme.code_title.enabled = true;
    theme.code_copy.enabled = true;
    theme.code_copy.label.clear(); // icon still has a spoken action name
    theme.code_copy.show_icon = true;
    let layout = renderer.layout_reader(&doc, None, 390.0, &theme);
    let nodes = layout.accessibility_window(&doc, 0, 0.0..layout.size()[1]);
    let title = nodes[0].id;
    let copy = nodes[1].id;
    let body = nodes[2].id;
    let after = nodes[3].id;
    assert_eq!(nodes[1].role, Role::CodeCopy);
    assert_eq!(nodes[1].label, "Copy");
    assert_eq!(doc.accessibility_edge_with_theme(true, &theme), Some(title));
    assert_eq!(
        doc.accessibility_neighbor_with_theme(title, true, &theme),
        Some(copy)
    );
    assert_eq!(
        doc.accessibility_neighbor_with_theme(copy, true, &theme),
        Some(body)
    );
    assert_eq!(
        doc.accessibility_neighbor_with_theme(body, false, &theme),
        Some(copy)
    );
    assert_eq!(
        doc.accessibility_neighbor_with_theme(after, false, &theme),
        Some(body)
    );
    assert_eq!(doc.accessibility_edge(true), Some(body));
    assert_eq!(doc.accessibility_neighbor(body, true), Some(after));
    assert!(doc
        .accessibility_action_with_theme(title, Action::Copy, &theme)
        .is_none());
    assert!(doc
        .accessibility_action_with_theme(copy, Action::Activate, &theme)
        .is_none());
    assert!(
        queue.lock().unwrap().is_empty(),
        "focus, reads and navigation must not copy"
    );
    let event = doc
        .accessibility_action_with_theme(copy, Action::Copy, &theme)
        .unwrap();
    assert!(matches!(&event, Event::CodeCopy { language, text, .. }
        if language.as_deref() == Some("rust") && text == "    let emoji = \"🌱\";\n\n  // final\n"));
    layout.emit(event);
    assert_eq!(queue.lock().unwrap().len(), 1);

    theme.code_copy.enabled = false;
    assert_eq!(
        doc.accessibility_neighbor_with_theme(title, true, &theme),
        Some(body)
    );
    assert!(doc
        .accessibility_action_with_theme(copy, Action::Copy, &theme)
        .is_none());
    let no_copy = renderer.layout_reader(&doc, None, 390.0, &theme);
    let nc = no_copy.accessibility_window(&doc, 0, 0.0..no_copy.size()[1]);
    assert!(nc.iter().any(|n| n.role == Role::CodeTitle));
    assert!(nc
        .iter()
        .all(|n| n.role != Role::CodeCopy && n.action.is_none()));
    theme.code_toolbar_enabled = false;
    theme.code_copy.enabled = true;
    assert_eq!(doc.accessibility_edge_with_theme(true, &theme), Some(body));
    assert_eq!(
        doc.accessibility_neighbor_with_theme(body, true, &theme),
        Some(after)
    );
    assert!(doc
        .accessibility_action_with_theme(copy, Action::Copy, &theme)
        .is_none());
    let hidden = renderer.layout_reader(&doc, None, 390.0, &theme);
    assert!(hidden
        .accessibility_window(&doc, 0, 0.0..hidden.size()[1])
        .iter()
        .all(|n| !matches!(n.role, Role::CodeTitle | Role::CodeCopy) && n.action.is_none()));
}

#[test]
fn reading_link_joins_touching_runs_without_capturing_next_text_or_wrapped_lines() {
    let source = "[访问 **JadeView** 项目网站](https://example.org/)（接下来的文字不属于链接）。";
    let doc = ReaderDocument::parse(source);
    let renderer = Renderer::default();
    let theme = Theme::light();
    for (width, wraps) in [(600.0, false), (110.0, true)] {
        let layout = renderer.layout_reader(&doc, None, width, &theme);
        let visible = 0.0..layout.size()[1];
        let legacy = layout.accessibility_window(&doc, 0, visible.clone());
        let whole = legacy
            .iter()
            .find(|n| n.role == Role::Link)
            .unwrap()
            .bounds
            .unwrap();
        let reading = layout.accessibility_reading_window(&doc, 0, visible, None);
        let mut links = reading.iter().filter(|n| n.node.role == Role::Link);
        let link = links.next().unwrap();
        assert!(
            links.next().is_none(),
            "a wrapping link remains one reading stop"
        );
        assert_eq!(link.node.action, Some(Action::Activate));
        let rect = link.node.bounds.unwrap();
        if wraps {
            assert!(
                rect[3] - rect[1] < whole[3] - whole[1],
                "one physical line should determine the focus rectangle"
            );
        } else {
            assert!(
                (rect[0] - whole[0]).abs() < 0.05,
                "link must cover the first CJK run: {rect:?} vs {whole:?}"
            );
            assert!(
                (rect[2] - whole[2]).abs() < 0.05,
                "link must cover the last CJK run: {rect:?} vs {whole:?}"
            );
            let after = reading
                .iter()
                .find(|n| n.node.label.starts_with('（'))
                .unwrap();
            assert!(after.node.bounds.unwrap()[0] >= rect[2] - 0.05);
        }
    }
}

#[test]
fn reading_contract_keeps_tasks_quote_and_following_heading_in_source_order() {
    let document = ReaderDocument::parse(
        "- Parent\n  - Nested\n\n- [ ] First task\n- [x] Second task\n\n1. First step\n2. Second step\n\n> The quote must be read once.\n\n## After the quote\n",
    );
    let layout = Renderer::default().layout_reader(&document, None, 640.0, &Theme::light());
    let nodes = layout.accessibility_reading_window(&document, 0, 0.0..layout.size()[1], None);
    let expected = [
        "Nested",
        "First task",
        "Second task",
        "First step",
        "Second step",
        "The quote must be read once.",
        "After the quote",
    ];
    let matching: Vec<_> = nodes
        .iter()
        .map(|entry| &entry.node)
        .filter(|node| expected.contains(&node.label))
        .collect();
    assert_eq!(
        matching.iter().map(|node| node.label).collect::<Vec<_>>(),
        expected
    );
    assert!(matches!(
        matching[1].role,
        Role::Task { checked: false, .. }
    ));
    assert!(matches!(matching[2].role, Role::Task { checked: true, .. }));
    assert!(matches!(
        matching[4].role,
        Role::ListItem {
            ordinal: Some(2),
            ..
        }
    ));
    assert!(matches!(matching[5].role, Role::BlockQuote { depth: 1 }));
    assert!(matching[5].bounds.is_some());
    assert!(matches!(matching[6].role, Role::Heading { level: 2 }));
}
