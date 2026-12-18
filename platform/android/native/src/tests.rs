use crate::{
    reader::{Action, Reader},
    style::Style,
};
use jade_markdown::skia::{surfaces, AlphaType, ColorType, ImageInfo};
use std::path::Path;

fn style() -> Style {
    Style {
        text_scale: 1.0,
        dark: false,
        toolbar: true,
    }
}

#[test]
fn body_copy_uses_real_pixels_and_preserves_utf8_and_lf() {
    let mut page = Reader::new("# Test\n\n```rust\nlet x = \"文🙂\";\n  x;\n\n```", None).unwrap();
    for density in [1.0, 2.0, 3.0] {
        let size = [(375. * density) as u32, (600. * density) as u32];
        page.fit(size, density, style(), 0.).unwrap();
        let (x, y) = page.button().expect("button");
        assert_eq!(
            page.hit(x, y, false),
            Some(Action::Code("let x = \"文🙂\";\n  x;\n\n".into()))
        );
        let mut hidden = style();
        hidden.toolbar = false;
        page.fit(size, density, hidden, 0.).unwrap();
        assert!(page.button().is_none());
        assert!(page.hit(x, y, false).is_none());
        assert!(page.hit(f32::NAN, y, false).is_none());
    }
}

#[test]
fn incremental_scroll_rebases_in_both_directions_and_keeps_anchor_on_resize() {
    let text: String = (0..2000)
        .map(|i| {
            format!(
                "Line {i} 这是混合排版 with some longer words to wrap on the narrow screen.\n\n"
            )
        })
        .collect();
    let mut reader = Reader::new(&text, None).unwrap();
    for _ in 0..40 {
        assert!((reader.fit([720, 980], 2., style(), 332.).unwrap() - 332.).abs() < 0.5);
    }
    let (first, top, _) = reader.position();
    assert!(first > 0 && top > 32 && top - first < 48);
    reader.fit([1320, 680], 2., style(), 0.).unwrap();
    assert_eq!(reader.position().1, top);
    let mut large = style();
    large.text_scale = 1.25;
    large.dark = true;
    reader.fit([1320, 700], 2., large, 0.).unwrap();
    assert_eq!(reader.position().1, top);
    for _ in 0..120 {
        reader.fit([720, 980], 2., style(), -332.).unwrap();
    }
    assert_eq!(reader.position(), (0, 0, 0.));
}

#[test]
fn scroll_reports_applied_physical_delta_at_document_edges() {
    let text: String = (0..80).map(|i| format!("Readable paragraph {i}.\n\n")).collect();
    let mut reader = Reader::new(&text, None).unwrap();
    let size = [720, 420];
    assert_eq!(reader.fit(size, 2., style(), -300.).unwrap(), 0.);
    assert_eq!(reader.fit(size, 2., style(), 80.).unwrap(), 80.);
    assert_eq!(reader.fit(size, 2., style(), -300.).unwrap(), -80.);
    for _ in 0..100 {
        let applied = reader.fit(size, 2., style(), 300.).unwrap();
        assert!((-0.5..=300.5).contains(&applied));
        if reader.directions() & 2 == 0 {
            assert_eq!(reader.fit(size, 2., style(), 300.).unwrap(), 0.);
            return;
        }
    }
    panic!("Never reached the final viewport");
}

#[test]
fn paint_real_cpu_frame_with_stride_padding_and_local_image() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/media");
    let mut page = Reader::new(
        "# Android\n\nEnglish 中文 🌱\n\n![sample](alpha.png)\n\n|A|B|\n|-|-|\n|one|2|",
        Some(root),
    )
    .unwrap();
    page.fit([720, 1180], 2., style(), 0.).unwrap();
    let stride = 720 * 4 + 64;
    let mut bytes = vec![0x55u8; stride * 1180];
    let info = ImageInfo::new((720, 1180), ColorType::RGBA8888, AlphaType::Premul, None);
    {
        let mut surface = surfaces::wrap_pixels(&info, &mut bytes, stride, None).unwrap();
        page.paint(surface.canvas()).unwrap();
    }
    assert!(bytes
        .chunks_exact(stride)
        .all(|line| line[720 * 4..].iter().all(|b| *b == 0x55)));
    assert!(
        bytes
            .chunks_exact(stride)
            .flat_map(|line| line[..720 * 4].chunks_exact(4))
            .filter(|p| p[0] < 120)
            .count()
            > 300
    );
    assert!((0..1180)
        .step_by(8)
        .any(|y| page.hit(55., y as f32, false) == Some(Action::Image("alpha.png".into()))));
}

#[test]
fn empty_and_invalid_viewports_are_safe() {
    let mut page = Reader::new("", None).unwrap();
    assert!(page.fit([320, 0], 1., style(), 0.).is_err());
    assert!(page.fit([320, 640], f32::INFINITY, style(), 0.).is_err());
    assert!(page.fit([320, 640], 1., style(), f32::NAN).is_err());
    page.fit([320, 640], 1., style(), 99999.).unwrap();
    assert_eq!(page.position(), (0, 0, 0.));
    assert!(page.hit(80., 80., true).is_none());
}

#[test]
fn suspension_discards_view_but_preserves_the_source_anchor() {
    let mut p = Reader::new(&"A line with a few more words.\n\n".repeat(500), None).unwrap();
    p.fit([720, 1080], 2., style(), 0.).unwrap();
    assert_eq!(p.directions(), 2);
    for _ in 0..20 {
        p.fit([720, 1080], 2., style(), 271.).unwrap();
    }
    let before = p.position().1;
    assert!(before > 10);
    assert_eq!(p.directions(), 3);
    p.suspend();
    p.suspend();
    assert_eq!(p.directions(), 0);
    assert!(p.hit(50., 50., true).is_none());
    p.fit([720, 1080], 2., style(), 0.).unwrap();
    assert_eq!(p.position().1, before);
    for _ in 0..50 {
        p.fit([720, 1080], 2., style(), 1080.).unwrap();
    }
    assert_eq!(p.directions(), 1);
}

#[test]
fn rebased_viewport_hits_only_displayed_absolute_blocks() {
    let mut text = "Paragraph.\n\n".repeat(100);
    text.push_str("[Docs](https://example.org/reader)\n\n- [x] Ready\n\n");
    text.push_str("```rust\nlet example = 42;\n```\n");
    let mut reader = Reader::new(&text, None).unwrap();
    for _ in 0..40 {
        reader.fit([720, 940], 2., style(), 570.).unwrap();
    }
    assert_eq!(reader.directions(), 1);
    assert!(reader.position().0 > 0);
    let (x, y) = reader.button().expect("final block is visible");
    assert_eq!(
        reader.hit(x, y, false),
        Some(Action::Code("let example = 42;\n".into()))
    );
    let actions: Vec<_> = (0..940)
        .step_by(3)
        .filter_map(|y| reader.hit(36., y as f32, false))
        .collect();
    assert!(actions.contains(&Action::Task(101, true)));
    assert!(actions.contains(&Action::Link("https://example.org/reader".into())));
}

#[test]
fn image_access_requires_explicit_root() {
    let doc = "![Sample](alpha.png)\n\n![Blocked](../media/alpha.png)";
    for allow in [false, true] {
        let root =
            allow.then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples/media"));
        let mut page = Reader::new(doc, root).unwrap();
        page.fit([720, 1180], 2., style(), 0.).unwrap();
        let images: Vec<_> = (0..1180)
            .step_by(4)
            .filter_map(|y| page.hit(50., y as f32, false))
            .collect();
        assert_eq!(!images.is_empty(), allow);
        assert!(images
            .iter()
            .all(|hit| *hit == Action::Image("alpha.png".into())));
    }
}

#[test]
fn whole_selection_copies_without_layout_and_remains_across_reflow() {
    let content = format!(
        "{}\n# 最末标记 🌱\n",
        "Mixed **Markdown** and `fn 中文()`.\n\n".repeat(160)
    );
    let mut page = Reader::new(&content, None).unwrap();
    assert!(page.selected_text().is_empty());
    assert!(page.select_all());
    assert!(!page.select_all());
    let selected = page.selected_text();
    assert!(selected.starts_with("Mixed Markdown and fn 中文()."));
    assert!(selected.ends_with("最末标记 🌱"));
    assert!(!selected.contains('`'));
    page.fit([360, 600], 1., style(), 0.).unwrap();
    page.suspend();
    page.fit([1280, 720], 2., style(), 0.).unwrap();
    assert_eq!(page.selected_text(), selected);
    assert!(page.clear_selection());
    assert!(!page.clear_selection());
    assert!(page.selected_text().is_empty());
}

#[test]
fn long_press_updates_visible_selection_without_changing_original_text() {
    let mut page = Reader::new("# JadeMarkdown\n\nMixed text 🌱", None).unwrap();
    page.fit([360, 530], 1., style(), 0.).unwrap();
    let info = ImageInfo::new((360, 530), ColorType::RGBA8888, AlphaType::Premul, None);
    let mut before = vec![0; 360 * 530 * 4];
    let mut after = vec![0; 360 * 530 * 4];
    page.paint(
        surfaces::wrap_pixels(&info, &mut before, 360 * 4, None)
            .unwrap()
            .canvas(),
    )
    .unwrap();
    let mut found = false;
    for y in (15..60).step_by(2) {
        if let Some(Action::Word(word)) = page.hit(55., y as f32, true) {
            if word == "JadeMarkdown" {
                found = true;
                break;
            }
        }
    }
    assert!(found, "The visible heading has a real long-press hit");
    assert_eq!(page.selected_text(), "JadeMarkdown");
    page.paint(
        surfaces::wrap_pixels(&info, &mut after, 360 * 4, None)
            .unwrap()
            .canvas(),
    )
    .unwrap();
    assert_ne!(before, after, "The native surface paints the selected word");
}

fn press_word(reader: &mut Reader, word: &str) {
    let [a, y] = reader.text_point(word, false).expect("word start");
    let [b, _] = reader.text_point(word, true).expect("word end");
    assert_eq!(
        reader.hit((a + b) * 0.5, y, true),
        Some(Action::Word(word.into()))
    );
}

#[test]
fn drag_both_handles_and_cross_the_fixed_endpoint() {
    let mut page = Reader::new(
        "# Alpha before\n\nCenter select more\n\nLater tail 中文\n\n[Docs](https://example.org)\n\n    code\n",
        None,
    )
    .unwrap();
    page.fit([720, 1000], 2., style(), 0.).unwrap();
    press_word(&mut page, "select");
    let [sx, sy, ex, ey] = page.selection_carets().expect("two presented carets");
    assert!(sx < ex && sy.is_finite() && (sy - ey).abs() < 0.1);

    let [x, y] = page.text_point("Later", true).unwrap();
    page.drag_selection(1, true, x, y);
    assert_eq!(page.selected_text(), " more\nLater");
    let [a, _b, c, _d] = page.selection_carets().unwrap();
    assert!(
        a.is_finite() && c.is_finite(),
        "crossed handles remain visible"
    );

    let [x, y] = page.text_point("Alpha", false).unwrap();
    // Same gesture: drag back across the fixed end, which must remain "select"'s end.
    page.drag_selection(1, true, x, y);
    assert_eq!(page.selected_text(), "Alpha before\nCenter select");

    let [x, y] = page.text_point("tail", true).unwrap();
    page.drag_selection(2, false, x, y);
    let selected = "Alpha before\nCenter select more\nLater tail";
    assert_eq!(page.selected_text(), selected);

    let [a, y] = page.text_point("Docs", false).unwrap();
    let [b, _] = page.text_point("Docs", true).unwrap();
    assert_eq!(
        page.hit((a + b) * 0.5, y, false),
        Some(Action::Link("https://example.org".into()))
    );
    assert_eq!(page.selected_text(), selected);
    let (x, y) = page.button().unwrap();
    assert_eq!(page.hit(x, y, false), Some(Action::Code("code\n".into())));
    assert_eq!(page.selected_text(), selected);

    assert_eq!(page.hit(710., 950., false), Some(Action::SelectionCleared));
    assert_eq!(page.hit(710., 950., false), None);
    assert!(page.selected_text().is_empty() && page.selection_carets().is_none());
}

#[test]
fn dragging_pins_the_global_anchor_after_the_visible_window_rebases() {
    let mut markdown = String::from("Alpha before\n\n");
    for i in 0..300 {
        markdown.push_str(&format!("record {i:04} has more data\n\n"));
    }
    let mut page = Reader::new(&markdown, None).unwrap();
    page.fit([720, 940], 2., style(), 0.).unwrap();
    press_word(&mut page, "Alpha");
    page.drag_selection(7, false, 300., 450.);
    for _ in 0..28 {
        page.fit([720, 940], 2., style(), 290.).unwrap();
        page.drag_selection(7, false, 300., 700.);
    }
    assert!(
        page.position().0 > 0,
        "the first source block left the retained window"
    );
    let [sx, sy, ex, ey] = page.selection_carets().expect("one visible endpoint");
    assert!(sx.is_nan() && sy.is_nan() && ex.is_finite() && ey.is_finite());
    let selected = page.selected_text();
    assert!(selected.starts_with("Alpha before\nrecord 0000"));
    assert!(selected.contains("record 0040"));
}

#[test]
fn sentence_end_punctuation_has_two_visible_carets_and_exact_copy_text() {
    for (source, mark) in [
        ("# Selection\n\nAn ordinary sentence.", "."),
        ("# Selection\n\n打开这份示例。", "。"),
        ("# Selection\n\n渲染正文 `hi`。", "。"),
    ] {
        for density in [1.0, 2.0, 3.0] {
            let mut page = Reader::new(source, None).unwrap();
            page.fit(
                [(360. * density) as u32, (510. * density) as u32],
                density,
                style(),
                0.,
            )
            .unwrap();
            press_word(&mut page, mark);
            assert_eq!(page.selected_text(), mark);
            let [ax, ay, bx, by] = page
                .selection_carets()
                .expect("punctuation has a selection");
            assert!(ax.is_finite() && ay.is_finite() && bx.is_finite() && by.is_finite());
            assert!(
                ax < bx && (ay - by).abs() < 0.1,
                "two distinct handles for {source:?}"
            );
        }
    }
}

#[test]
fn font_profile_failure_preserves_view_and_success_reflows_at_same_source() {
    use jade_markdown::{FontConfig, FontSource};
    let document = (0..400)
        .map(|i| format!("Text {i} 中文 🌱\n\n"))
        .collect::<String>();
    let mut page = Reader::new(&document, None).unwrap();
    page.fit([720, 1080], 2., style(), 0.).unwrap();
    for _ in 0..11 {
        page.fit([720, 1080], 2., style(), 218.).unwrap();
    }
    page.select_all();
    let before = page.position();
    assert!(before.1 > 0);
    let invalid = FontConfig {
        chinese: vec![FontSource::bytes(vec![0, 1, 2])],
        ..FontConfig::default()
    };
    assert!(page.replace_fonts(&invalid).is_err());
    assert_eq!(page.position(), before);
    assert!(page.selected_text().ends_with("Text 399 中文 🌱"));
    let valid = FontConfig {
        chinese: vec![FontSource::system_default()],
        latin: vec![FontSource::family("sans-serif")],
        emoji: vec![FontSource::system_default()],
        code: vec![FontSource::family("monospace")],
        ..FontConfig::default()
    };
    page.replace_fonts(&valid).unwrap();
    page.fit([720, 1080], 2., style(), 0.).unwrap();
    assert_eq!(page.position().1, before.1);
    assert!(page.selected_text().ends_with("Text 399 中文 🌱"));
}

#[test]
fn accessibility_snapshot_is_bounded_and_routes_real_code_and_link() {
    use jade_markdown::{AccessibilityAction, AccessibilityId};
    let mut text = String::from(
        "# 安卓\n\n[reference](https://example.invalid)\n\n```rs\nlet x = \"文🙂\";\n```\n\n",
    );
    for i in 0..4000 {
        use std::fmt::Write;
        writeln!(text, "Body paragraph {i}\n").unwrap();
    }
    let mut reader = Reader::new(&text, None).unwrap();
    reader.fit([750, 1050], 2., style(), 0.).unwrap();
    let snapshot = reader.accessibility_snapshot();
    assert!(snapshot.lines().count() <= jade_markdown::ACCESSIBILITY_MAX_NODES);
    assert!(snapshot
        .lines()
        .any(|line| line.contains("\tHEADING\t") && line.ends_with("安卓")));
    assert!(!snapshot.contains("paragraph 3999"));
    assert_eq!(snapshot.lines().filter(|row| row.ends_with("\treference")).count(), 1);
    let id = |role: &str| {
        let row: Vec<&str> = snapshot
            .lines()
            .map(|line| line.splitn(12, '\t').collect::<Vec<_>>())
            .find(|c| c[4] == role)
            .unwrap();
        AccessibilityId {
            block: row[0].parse().unwrap(),
            part: row[1].parse().unwrap(),
        }
    };
    let copy = id("COPY");
    for role in ["CODE_TITLE", "COPY"] {
        let record = snapshot.lines().map(|line| line.splitn(18, '\t').collect::<Vec<_>>())
            .find(|row| row[4] == role).unwrap();
        assert_eq!(record[5].parse::<u8>().unwrap() & 4, 0, "movement advertised on {role}");
        assert_eq!(reader.accessibility_set_selection(id(role).into(), 0, 1), None);
    }
    assert_eq!(
        reader.accessibility_action(copy, AccessibilityAction::Copy),
        Some(('C', "let x = \"文🙂\";\n".to_string()))
    );
    assert_eq!(
        reader.accessibility_action(id("LINK"), AccessibilityAction::Activate),
        Some(('L', "https://example.invalid".to_string()))
    );
    assert!(reader
        .accessibility_action(copy, AccessibilityAction::Activate)
        .is_none());
    let mut hidden = style();
    hidden.toolbar = false;
    reader.fit([750, 1050], 2., hidden, 0.).unwrap();
    assert!(!reader.accessibility_snapshot().contains("\tCOPY\t"));
    assert!(reader
        .accessibility_action(copy, AccessibilityAction::Copy)
        .is_none());
}

#[test]
fn accessibility_reveal_rebases_visible_layout_and_keeps_source_selection() {
    let text = (0..1024)
        .map(|i| format!("Section {i} 🌱中文.\n\n"))
        .collect::<String>();
    let mut reader = Reader::new(&text, None).unwrap();
    reader.fit([640, 840], 2., style(), 0.).unwrap();
    let mut id = jade_markdown::AccessibilityId { block: 0, part: 0 }.into();
    for _ in 0..40 {
        id = reader.accessibility_reveal(id, true).unwrap();
        reader.fit([640, 840], 2., style(), 0.).unwrap();
    }
    assert_eq!(id.owner.block, 40);
    assert_eq!(reader.accessibility_set_selection(id, 11, 13), Some(true));
    assert_eq!(reader.selected_text(), "🌱");
    reader.fit([640, 840], 2., style(), 0.).unwrap();
    assert!(reader.accessibility_snapshot().contains("Section 40"));
    assert!(!reader.accessibility_snapshot().contains("Section 1023"));
    assert_eq!(reader.selected_text(), "🌱");
}

#[test]
fn accessibility_preserves_inline_fragments_and_table_coordinates() {
    use jade_markdown::{accessibility::AccessibilityReadingId, AccessibilityId};
    let mut reader = Reader::new(
        "A \u{1f603} [reference](https://example.invalid) tail\n\n| First | Second |\n|---|---|\n|-left-| Right |",
        None,
    ).unwrap();
    reader.fit([800, 1200], 2., style(), 0.).unwrap();
    let snapshot = reader.accessibility_snapshot();
    let rows: Vec<Vec<_>> = snapshot.lines().map(|line| line.splitn(18, '\t').collect()).collect();
    let get = |label: &str| rows.iter().find(|r| r[17] == label).unwrap();
    assert_eq!(rows.iter().filter(|r| r[17].contains("reference")).count(), 1);
    assert_eq!(get("reference")[4], "LINK");
    let table = rows.iter().find(|r| r[4] == "TABLE").unwrap();
    assert_eq!(&table[12..15], &["2", "2", "0"]);
    for cell in rows.iter().filter(|r| r[4] == "TABLE_CELL") {
        assert_eq!(&cell[2..4], &table[..2], "table cell lost its collection parent");
    }
    assert_eq!(&get("Second")[12..15], &["0", "1", "1"]);
    assert_eq!(&get("Right")[12..15], &["1", "1", "0"]);
    let tail = get(" tail");
    let key = AccessibilityReadingId {
        owner: AccessibilityId { block: tail[0].parse().unwrap(), part: tail[1].parse().unwrap() },
        fragment: tail[16].parse().unwrap(),
    };
    assert_ne!(key.fragment, 0);
    assert_eq!(reader.accessibility_set_selection(key, 1, 5), Some(true));
    assert_eq!(reader.selected_text(), "tail");
    assert_eq!(reader.accessibility_set_selection(key, 1, 6), None);
    let neighbor = reader.accessibility_reveal(key, false).unwrap();
    assert_eq!(neighbor.fragment, 0);
    assert_ne!(neighbor.owner, key.owner);
}

#[test]
fn accessibility_keeps_real_cell_ancestry_for_link_only_and_split_cells() {
    let mut reader = Reader::new(
        "| [Heading link](https://example.invalid/h) | Second |\n|---|---|\n| [Only link](https://example.invalid/a) | before [Middle link](https://example.invalid/b) after |",
        None,
    ).unwrap();
    reader.fit([1100, 900], 2., style(), 0.).unwrap();
    let snapshot = reader.accessibility_snapshot();
    let rows: Vec<Vec<_>> = snapshot.lines().map(|line| line.splitn(18, '\t').collect()).collect();
    let by_label = |label: &str| rows.iter().find(|row| row[17] == label).unwrap();
    let table = rows.iter().find(|row| row[4] == "TABLE").unwrap();
    for (label, position) in [("Heading link", ["0", "0", "1"]),
                              ("Only link", ["1", "0", "0"]),
                              ("Middle link", ["1", "1", "0"])] {
        let link = by_label(label);
        assert_eq!(link[4], "LINK");
        assert_eq!(rows.iter().filter(|row| row[17].contains(label)).count(), 1);
        let cell = rows.iter().find(|row| row[..2] == link[2..4] && row[16] == "0")
            .unwrap_or_else(|| panic!("Missing true cell parent for {label}: {snapshot}"));
        assert_eq!(cell[4], "TABLE_CELL_GROUP");
        assert_eq!(&cell[12..15], &position);
        assert_eq!(&cell[2..4], &table[..2]);
        assert!(cell[17].is_empty()); // No extra spoken copy of the link or text.
    }
    let middle = by_label("Middle link");
    for text in ["before ", " after"] {
        let fragment = by_label(text);
        assert_eq!(fragment[4], "TEXT");
        assert_eq!(&fragment[2..4], &middle[2..4]);
    }
    assert_eq!(by_label("Second")[4], "TABLE_CELL"); // Ordinary cells unchanged.
}

#[test]
fn copy_targets_share_visible_geometry_and_pressed_pixels() {
    let mut reader = Reader::new("# Title\n\n```rust\nlet 文 = \"🌱\";\n```", None).unwrap();
    reader.fit([750, 1050], 2., style(), 0.).unwrap();
    let (x, y) = reader.button().expect("visible Code Copy");
    let mut targets = [0.; 10];
    assert_eq!(reader.code_copy_targets(&mut targets), 5);
    let [index, left, top, right, bottom] = targets[..5].try_into().unwrap();
    assert!(left <= x && x < right && top <= y && y < bottom);
    assert!((bottom - top) >= 96.0);
    assert_eq!(
        reader.copy_original_code(index as usize).as_deref(),
        Some("let 文 = \"🌱\";\n")
    );
    assert!(reader.copy_original_code(0).is_none());
    let raster = |pressed| {
        let mut surface = surfaces::raster_n32_premul((750, 1050)).unwrap();
        reader.paint_with_copy(surface.canvas(), pressed).unwrap();
        surface.peek_pixels().unwrap().bytes().unwrap().to_vec()
    };
    let normal = raster(None);
    let pressed = raster(Some(index as usize));
    assert_ne!(normal, pressed, "pressed Copy is visibly different");
    let mut disabled = style();
    disabled.toolbar = false;
    reader.fit([750, 1050], 2., disabled, 0.).unwrap();
    assert_eq!(reader.code_copy_targets(&mut targets), 0);
}
