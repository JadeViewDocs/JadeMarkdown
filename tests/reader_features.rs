use jade_markdown::{ReaderDocument, Renderer, Theme};
use skia_safe::{surfaces, Color, EncodedImageFormat};

#[test]
fn wrap_links_selection_and_search_share_layout() {
    let document = ReaderDocument::parse("[链接 😀](https://example.com) ~~删除线~~\n\n中英 ABC 小字号，包含换行与字符定位。This is a long paragraph that must extend beyond a narrow reader window without wrapping.");
    let engine = Renderer::default();
    let mut theme = Theme::dark();
    let layout = engine.layout_reader(&document, None, 170.0, &theme);
    let hits = layout.find("链接 😀");
    assert_eq!(hits.len(), 1);
    let range = &hits[0];
    assert_eq!(layout.selected_text(range.from, range.to), "链接 😀");
    let boxes = layout.selection_rects(range.from, range.to);
    assert!(!boxes.is_empty());
    let r = boxes[0];
    assert_eq!(
        layout.link_at([r.center_x(), r.center_y()]),
        Some("https://example.com")
    );
    assert_eq!(layout.find("abc").len(), 1);
    theme.wrap = false;
    theme.selection.enabled = false;
    let wide = engine.layout_reader(&document, None, 170.0, &theme);
    assert!(wide.content_width() > 250.0);
    assert!(wide.size()[1] < layout.size()[1]);
    assert!(wide.selected_text(range.from, range.to).is_empty());
    assert!(!wide.match_rects(&wide.find("链接 😀")[0]).is_empty());
    assert!(wide.link_at([r.center_x(), r.center_y()]).is_some());
    theme.link.enabled = false;
    let no_links = engine.layout_reader(&document, None, 170.0, &theme);
    assert!(no_links.link_at([r.center_x(), r.center_y()]).is_none());
}

#[test]
fn link_hover_tip_reports_url_and_paints_bubble() {
    use skia_safe::Rect;
    let theme = Theme::dark();
    let document = ReaderDocument::parse(
        "[docs](https://github.com/JadeViewDocs/jadeview-rust/blob/HEAD/docs/publish.md)",
    );
    let layout = Renderer::default().layout_reader(&document, None, 420.0, &theme);
    let r = layout.match_rects(&layout.find("docs")[0])[0];
    let point = [r.center_x(), r.center_y()];
    let tip = layout.link_tip(point).expect("hovered link tip");
    assert_eq!(
        tip.url,
        "https://github.com/JadeViewDocs/jadeview-rust/blob/HEAD/docs/publish.md"
    );
    assert!(layout.link_tip([r.center_x(), r.bottom + 40.0]).is_none());
    let mut surface =
        surfaces::raster_n32_premul((420, (layout.size()[1] + 80.0).ceil() as i32)).unwrap();
    surface.canvas().clear(layout.background());
    let viewport = Rect::from_xywh(0.0, 0.0, 420.0, layout.size()[1] + 120.0);
    layout.paint_link_tip(surface.canvas(), point, viewport, &theme);
    let sample = (
        (tip.bounds.left + 2.0).round() as i32,
        (tip.bounds.bottom + theme.link_tip.offset + 2.0).round() as i32,
    );
    let painted = surface.peek_pixels().unwrap().get_color(sample);
    assert!(painted.r() < layout.background().r());
    assert_eq!(painted.a(), 255);
    let far = (415, sample.1);
    assert_eq!(
        surface.peek_pixels().unwrap().get_color(far),
        layout.background()
    );
    let mut off = theme;
    off.link_tip.enabled = false;
    surface.canvas().clear(layout.background());
    layout.paint_link_tip(surface.canvas(), point, viewport, &off);
    assert_eq!(
        surface.peek_pixels().unwrap().get_color(sample),
        layout.background()
    );
}

#[test]
fn word_at_uses_visible_glyph_and_keeps_emoji_together() {
    let source = "Welcome 中国人民 👩🏽‍💻 world";
    let doc = ReaderDocument::parse(source);
    let theme = Theme::dark();
    let layout = Renderer::default().layout_reader(&doc, None, 400.0, &theme);
    let pick = |part: &str| {
        let r = layout.match_rects(&layout.find(part)[0])[0];
        layout.word_at([r.center_x(), r.center_y()]).unwrap()
    };
    for (part, expected) in [("e", "Welcome"), ("👩🏽‍💻", "👩🏽‍💻"), ("ld", "world")]
    {
        let (a, b) = pick(part);
        assert_eq!(layout.selected_text(a, b), expected);
    }
    let (a, b) = pick("国");
    assert_eq!(layout.selected_text(a, b), "中国");
    assert!(layout.word_at([380.0, 24.0]).is_none());
}

#[test]
fn custom_image_loader_supplies_remote_pictures() {
    struct Loader(skia_safe::Image);
    impl jade_markdown::ImageLoader for Loader {
        fn load(&self, dest: &str) -> Option<skia_safe::Image> {
            (dest == "https://example.com/custom.png").then(|| self.0.clone())
        }
    }
    let mut surface = surfaces::raster_n32_premul((12, 9)).unwrap();
    surface.canvas().clear(Color::from_rgb(10, 20, 30));
    let loader = Loader(surface.image_snapshot());
    let renderer = Renderer::default().with_image_loader(std::sync::Arc::new(loader));
    let doc = ReaderDocument::parse("![remote](https://example.com/custom.png)");
    let layout = renderer.layout_reader(&doc, None, 300.0, &Theme::dark());
    let picture = layout.picture(0).expect("custom loader image");
    assert_eq!(picture.image.dimensions(), (12, 9).into());
}

#[test]
fn copy_button_style_controls_visibility_geometry_and_hover_paint() {
    use jade_markdown::{CodeCopyStyle, CopyButtonState};
    use skia_safe::{Font, FontMgr, FontStyle, Rect};

    let family = FontMgr::new();
    let Some(face) = family
        .match_family_style("Segoe UI", FontStyle::normal())
        .or_else(|| family.match_family_style("sans-serif", FontStyle::normal()))
    else {
        return;
    };
    let font = Font::new(face, 12.0);
    let code = Rect::from_xywh(0.0, 0.0, 240.0, 70.0);
    let mut style = CodeCopyStyle::default();
    assert!(style.bounds(code, &font).is_none());
    style.enabled = true;
    style.show_icon = false;
    style.label = "Copy source".into();
    style.height = 30.0;
    style.inset = 9.0;
    style.radius = 0.0;
    style.border_width = 0.0;
    style.hovered.fill = Color::from_rgb(14, 125, 217);
    let button = style.bounds(code, &font).unwrap();
    assert_eq!(button.height(), 30.0);
    assert_eq!(button.right, 231.0);
    assert_eq!(style.header_height(), 39.0);
    let mut surface = surfaces::raster_n32_premul((240, 70)).unwrap();
    style.paint(surface.canvas(), button, &font, CopyButtonState::Hovered);
    assert_eq!(
        surface
            .peek_pixels()
            .unwrap()
            .get_color((button.left.ceil() as i32 + 2, 12)),
        style.hovered.fill
    );
}

#[test]
fn code_title_is_painted_and_selectable() {
    let mut theme = Theme::dark();
    theme.code_title.enabled = true;
    let doc = ReaderDocument::parse("```rust\nlet x = 1;\n```");
    let layout = Renderer::default().layout_reader(&doc, None, 360.0, &theme);
    let hits = layout.find("Rust");
    assert_eq!(hits.len(), 1);
    assert_eq!(layout.selected_text(hits[0].from, hits[0].to), "Rust");
    let block = layout
        .code_blocks(0.0..layout.size()[1])
        .next()
        .expect("code block");
    assert_eq!(block.text, "let x = 1;");
}

#[test]
fn code_block_actions_expose_text_without_fences() {
    let doc = ReaderDocument::parse("\x60\x60\x60 rust\n    indented();\nlet emoji = \"🚀\";\n\x60\x60\x60\n\n> not a code block");
    let theme = Theme {
        code_header_height: 26.0,
        ..Theme::dark()
    };
    let layout = Renderer::default().layout_reader(&doc, None, 350.0, &theme);
    let blocks = layout.code_blocks(0.0..1000.0).collect::<Vec<_>>();
    assert_eq!(blocks.len(), 1);
    let block = blocks[0];
    assert_eq!(block.language, Some("rust"));
    let mut title = jade_markdown::CodeTitleStyle::default();
    assert_eq!(title.label(block.language), "Rust");
    assert_eq!(title.label(None), "纯文本");
    title.aliases.push(("RUST".into(), "示例代码".into()));
    assert_eq!(title.label(block.language), "示例代码");
    assert_eq!(block.text, "    indented();\nlet emoji = \"🚀\";");
    let glyph = layout.match_rects(&layout.find("indented")[0])[0];
    assert!(glyph.top >= block.bounds.top + theme.code_header_height);
    assert_eq!(layout.code_blocks(block.bounds.bottom..1000.0).count(), 0);
    let hidden = Theme {
        code_toolbar_enabled: false,
        ..theme
    };
    let without = Renderer::default().layout_reader(&doc, None, 350.0, &hidden);
    let glyph_without = without.match_rects(&without.find("indented")[0])[0];
    assert!((glyph.top - glyph_without.top - 26.0).abs() < 0.01);
}

#[test]
fn mixed_selection_paints_the_whole_picture_in_both_directions() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let doc = ReaderDocument::parse("Before image\n\n![PNG](media/alpha.png)\n\nAfter image");
    let theme = Theme::dark();
    let layout = Renderer::default().layout_reader(&doc, Some(&root), 360.0, &theme);
    let picture = layout.picture(1).unwrap();
    let rect = picture.bounds;
    let visible = 0.0..layout.size()[1];
    let mut surface = surfaces::raster_n32_premul((360, layout.size()[1].ceil() as i32)).unwrap();
    surface.canvas().clear(layout.background());
    layout.paint(surface.canvas(), visible.clone(), &theme);
    let sample = (rect.center_x() as i32, rect.center_y() as i32);
    let unselected = surface.peek_pixels().unwrap().get_color(sample);
    let start = layout.find("Before")[0].from;
    let end = layout.find("After")[0].to;
    for (a, b) in [(start, end), (end, start)] {
        surface.canvas().clear(layout.background());
        layout.paint(surface.canvas(), visible.clone(), &theme);
        layout.paint_selection(surface.canvas(), a, b, visible.clone(), theme.selection);
        assert_ne!(surface.peek_pixels().unwrap().get_color(sample), unselected);
    }
    surface.canvas().clear(layout.background());
    layout.paint(surface.canvas(), visible.clone(), &theme);
    layout.paint_picture_selection(
        surface.canvas(),
        picture.index,
        visible.clone(),
        theme.selection,
    );
    assert_ne!(surface.peek_pixels().unwrap().get_color(sample), unselected);
    let bottom = layout.hit([rect.center_x(), rect.bottom - 1.0]).unwrap();
    let top = layout.hit([rect.center_x(), rect.top + 1.0]).unwrap();
    assert!(top < bottom);
}

#[test]
fn table_local_picture_and_rule_are_visible() {
    let dir = std::env::temp_dir().join(format!("jade-reader-paint-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut picture = surfaces::raster_n32_premul((28, 22)).unwrap();
    let image_color = Color::from_rgb(217, 21, 154);
    picture.canvas().clear(image_color);
    let png = picture
        .image_snapshot()
        .encode(None, EncodedImageFormat::PNG, None)
        .unwrap();
    std::fs::write(dir.join("sample.png"), png.as_bytes()).unwrap();
    let jpeg = picture
        .image_snapshot()
        .encode(None, EncodedImageFormat::JPEG, Some(90))
        .unwrap();
    std::fs::write(dir.join("sample.jpg"), jpeg.as_bytes()).unwrap();
    let doc = ReaderDocument::parse("| Heading | 右列 |\n| --- | ---: |\n| 😀 | 正文 |\n\n---\n\n![sample](sample.png)\n\n![sample JPEG](sample.jpg)\n\n![blocked](https://example.com/no.png)");
    let mut theme = Theme::dark();
    theme.table.header = Color::from_rgb(35, 73, 92);
    let l = Renderer::default().layout_reader(&doc, Some(&dir), 310.0, &theme);
    let images = (0..5).filter_map(|i| l.picture(i)).collect::<Vec<_>>();
    assert_eq!(images.len(), 2);
    for image in images {
        assert_eq!(image.image.dimensions(), (28, 22).into());
        assert_eq!(
            l.picture_at([image.bounds.center_x(), image.bounds.center_y()])
                .unwrap()
                .index,
            image.index
        );
        assert!(l
            .picture_at([image.bounds.right + 4.0, image.bounds.center_y()])
            .is_none());
    }
    let mut target = surfaces::raster_n32_premul((310, l.size()[1].ceil() as i32)).unwrap();
    target.canvas().clear(l.background());
    l.paint(target.canvas(), 0.0..l.size()[1], &theme);
    let px = target.peek_pixels().unwrap();
    assert_eq!(px.get_color((30, 30)), theme.table.header);
    assert!((0..px.height()).any(|y| px.get_color((40, y)) == image_color));
    assert!(l.find("blocked").len() == 1);
    assert!(
        l.find("sample JPEG").is_empty(),
        "JPEG must not fall back to alt text"
    );
    assert!(
        (0..px.height()).any(|y| {
            let c = px.get_color((40, y));
            c != image_color
                && c.r().abs_diff(image_color.r()) <= 4
                && c.g().abs_diff(image_color.g()) <= 4
                && c.b().abs_diff(image_color.b()) <= 4
        }),
        "decoded JPEG pixels should match within compression tolerance"
    );
    std::fs::remove_file(dir.join("sample.png")).unwrap();
    std::fs::remove_file(dir.join("sample.jpg")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn live_layout_uses_document_blocks_without_parsing_markdown_again() {
    let renderer = jade_markdown::Renderer::default();
    let theme = jade_markdown::Theme::dark();
    let doc = jade_markdown::ReaderDocument::parse(
        "# Before\n\nA paragraph before the test.\n\n## Visible heading\n\nAnother paragraph.\n\n## After"
    );
    let full = renderer.layout_reader(&doc, None, 420.0, &theme);
    let part = renderer.layout_reader_window(&doc, None, 420.0, &theme, 2..4);
    assert_eq!(part.find("Visible heading").len(), 1);
    assert!(part.find("Before").is_empty() && part.find("After").is_empty());
    let delta = (part.block_top(1).unwrap() - part.block_top(0).unwrap())
        - (full.block_top(3).unwrap() - full.block_top(2).unwrap());
    assert!(delta.abs() < 0.01);
}

#[test]
fn incremental_layout_has_identical_coordinates_and_can_be_cancelled() {
    use std::{sync::Arc, time::Duration};
    let source = "## Heading\n\n- First\n- Second\n\n| left | right |\n| --- | ---: |\n| text | more text |\n\n```rust\nlet x = 1;\n```\n\n".repeat(120);
    let doc = Arc::new(jade_markdown::ReaderDocument::parse(&source));
    let theme = jade_markdown::Theme::dark();
    let renderer = jade_markdown::Renderer::default();
    let mut obsolete = renderer.start_layout_job(Arc::clone(&doc), None, 999.0, theme.clone());
    assert!(renderer
        .advance_layout_job(&mut obsolete, Duration::ZERO)
        .is_none());
    drop(obsolete);
    let want = renderer.layout_reader(&doc, None, 360.0, &theme);
    let mut job = renderer.start_layout_job(Arc::clone(&doc), None, 360.0, theme);
    let mut steps = 0;
    let actual = loop {
        steps += 1;
        assert!(steps < 2000);
        if let Some(finished) = renderer.advance_layout_job(&mut job, Duration::ZERO) {
            break finished;
        }
    };
    assert!(steps > 120);
    assert_eq!(actual.size(), want.size());
    assert_eq!(actual.content_width(), want.content_width());
    let count = actual.block_at(actual.size()[1]);
    for i in 0..count {
        assert_eq!(actual.block_top(i), want.block_top(i), "block {i}");
    }
    assert!(renderer
        .advance_layout_job(&mut job, Duration::ZERO)
        .is_none());
}

#[test]
fn repeated_utf16_search_ranges_survive_case_folding_and_table_order() {
    let renderer = Renderer::default();
    let doc = ReaderDocument::parse("😄中文 AbC 😃 ABC abc.\n\n| Text |\n| --- |\n| 😄 aBc |");
    let layout = renderer.layout_reader(&doc, None, 420.0, &Theme::dark());
    let values: Vec<_> = layout
        .find("aBc")
        .into_iter()
        .map(|item| layout.selected_text(item.from, item.to))
        .collect();
    assert_eq!(values, ["AbC", "ABC", "abc", "aBc"]);
    assert_eq!(layout.find("😄").len(), 2);
}
