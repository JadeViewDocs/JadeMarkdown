use jade_markdown::{Layout, LayoutJob, ReaderDocument, Renderer, Theme};
use std::{ops::Range, sync::Arc, time::Duration};

fn finish(renderer: &Renderer, mut job: LayoutJob) -> Layout {
    loop {
        if let Some(layout) = renderer.advance_layout_job(&mut job, Duration::from_millis(2)) {
            return layout;
        }
    }
}

fn pixels(layout: &Layout, theme: &Theme, width: i32, y: f32) -> Vec<u8> {
    let mut surface = jade_markdown::skia::surfaces::raster_n32_premul((width, 200)).unwrap();
    let canvas = surface.canvas();
    canvas.clear(layout.background());
    canvas.translate((0.0, -y));
    layout.paint_overlays_sync(canvas, y..y + 200., theme, &[]);
    surface.peek_pixels().unwrap().bytes().unwrap().to_owned()
}

#[test]
fn compact_reflow_matches_fresh_layout_across_widths() {
    let renderer = Renderer::default();
    let theme = Theme::dark();
    let body = "# Heading 标题 😄\n\n短句 Short.\n\n[linked](https://example.org) **strong** and `code`.\n\n> A quote with a line that is deliberately wide.\n\n- [x] Done\n\n| A | B |\n| - | -: |\n| 中 | Text |\n\nمرحبا بالعالم, mixed text for real.\n\n```rust\nlet phrase = \"世界\";\nprintln!(\"{phrase}\");\n```\n\n";
    let doc = Arc::new(ReaderDocument::parse(&body.repeat(78)));
    let mut layout = finish(
        &renderer,
        renderer.start_layout_job(doc.clone(), None, 574.75, theme.clone()),
    );
    assert!(Renderer::default()
        .start_reflow_job(&layout, 300.0)
        .is_none());
    for width in [280.25, 930.5, 144.25, 650.5] {
        layout = finish(
            &renderer,
            renderer.start_reflow_job(&layout, width).unwrap(),
        );
        let fresh = renderer.layout_reader(&doc, None, width, &theme);
        assert_eq!(layout.size(), fresh.size());
        assert_eq!(layout.content_width(), fresh.content_width());
        let range = 0..;
        assert!(range
            .map_while(|i| layout.block_top(i).zip(fresh.block_top(i)))
            .all(|(a, b)| a == b));
        let height = layout.size()[1];
        for y in [0.0, height * 0.5, height - 200.0] {
            assert!(
                pixels(&layout, &theme, width.ceil() as i32, y)
                    == pixels(&fresh, &theme, width.ceil() as i32, y)
            );
        }
    }
}

#[test]
fn anchor_keeps_the_source_line_when_a_long_block_rewraps() {
    let renderer = Renderer::default();
    let theme = Theme::dark();
    let doc = ReaderDocument::parse(&format!(
        "Start.\n\n{} UNIQUE_LINE_TARGET {}\n\nEnd.",
        "中文 abc 😄 wrap here. ".repeat(24),
        "more words. ".repeat(24),
    ));
    let paint = |width| renderer.layout_reader(&doc, None, width, &theme);
    let old = paint(320.0);
    let new = paint(640.0);
    let rect = |layout: &Layout, area: Range<f32>| {
        layout.visible_match_rects(&layout.find("UNIQUE_LINE_TARGET")[0], area)[0]
    };
    let old_rect = rect(&old, 0.0..old.size()[1]);
    let old_y = old_rect.center_y();
    assert!(
        (old.viewport_offset(old.viewport_anchor(old_y).unwrap(), 0)
            .unwrap()
            - old_y)
            .abs()
            < 0.1
    );
    let anchor = old.viewport_anchor(old_y).unwrap();
    let restored = new.viewport_offset(anchor, 0).unwrap();
    assert!(old_y - restored > 60.0);
    // 'UNIQUE' may cross the next line after shrinking. The restored view still
    // follows the same nearby source text, rather than the old pixel offset.
    let new_rect = rect(&new, 0.0..new.size()[1]);
    assert!((new_rect.center_y() - restored).abs() < 40.0);
    let slice = renderer.layout_reader_window(&doc, None, 640.0, &theme, 1..2);
    let slice_y = slice.viewport_offset(anchor, 1).unwrap();
    assert!(
        (restored - new.block_top(1).unwrap() - (slice_y - slice.block_top(0).unwrap())).abs()
            < 0.1
    );
}

#[test]
fn anchor_keeps_a_row_inside_a_tall_table() {
    let renderer = Renderer::default();
    let theme = Theme::dark();
    let mut source = String::from("| A | B |\n| --- | --- |\n");
    for i in 0..36 {
        let label = if i == 24 { "ROWANCHOR" } else { "ordinary" };
        source.push_str(&format!("| {label} | {} |\n", "long text 内容 ".repeat(8)));
    }
    let doc = ReaderDocument::parse(&source);
    let narrow = renderer.layout_reader(&doc, None, 270., &theme);
    let wide = renderer.layout_reader(&doc, None, 760., &theme);
    let first_glyph_y =
        |l: &Layout| l.visible_match_rects(&l.find("ROWANCHOR")[0], 0. ..l.size()[1])[0].center_y();
    let source = first_glyph_y(&narrow);
    let target = first_glyph_y(&wide);
    let anchor = narrow.viewport_anchor(source).unwrap();
    let restored = wide.viewport_offset(anchor, 0).unwrap();
    assert!(source - target > 500.);
    assert!((restored - target).abs() < 2., "{restored} != {target}");
}

#[test]
fn first_view_and_continuation_measure_the_same_image_once() {
    use jade_markdown::{skia::Image, ImageLoader};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountImages(AtomicUsize);
    impl ImageLoader for CountImages {
        fn load(&self, _: &str) -> Option<Image> {
            self.0.fetch_add(1, Ordering::Relaxed);
            let mut surface = jade_markdown::skia::surfaces::raster_n32_premul((80, 32))?;
            Some(surface.image_snapshot())
        }
    }

    let count = Arc::new(CountImages(AtomicUsize::new(0)));
    let renderer = Renderer::default().with_image_loader(count.clone());
    let theme = Theme::dark();
    let source = "# Viewport starts here\n\n![visible image](local.png)\n\n".to_owned()
        + &"Another paragraph with words.\n\n".repeat(700);
    let document = Arc::new(ReaderDocument::parse(&source));
    let mut job = renderer.start_layout_job(document, None, 500., theme.clone());
    assert!(renderer.layout_job_through(&mut job, 260.).is_none());
    let first = job.measured().unwrap();
    assert!(first.size()[1] >= 260.);
    let prefix = pixels(first, &theme, 500, 0.);
    let blocks = first.block_at(f32::INFINITY);
    assert!((2..48).contains(&blocks));
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    let full = finish(&renderer, job);
    assert!(full.block_at(f32::INFINITY) > blocks);
    assert_eq!(count.0.load(Ordering::Relaxed), 1);
    assert!(prefix == pixels(&full, &theme, 500, 0.));
}

#[test]
fn tall_table_publishes_visible_rows_before_finishing_the_same_block() {
    let renderer = Renderer::default();
    let theme = Theme::dark();
    let mut source = String::from("| FirstCell | B |\n| --- | --- |\n");
    for i in 0..700 {
        source.push_str(&format!("| row_{i:03} | 多行 x |\n"));
    }
    source.push_str("\nAFTER TABLE\n");
    let doc = Arc::new(ReaderDocument::parse(&source));
    let mut job = renderer.start_layout_job(doc.clone(), None, 450., theme.clone());
    assert!(renderer.layout_job_through(&mut job, 245.).is_none());
    let prefix = job.measured().unwrap();
    assert_eq!(prefix.block_at(f32::INFINITY), 1);
    assert!(!prefix.find("row_000").is_empty());
    assert!(prefix.find("row_699").is_empty());
    let height = prefix.size()[1];
    let rendered = pixels(prefix, &theme, 450, 0.);
    assert!(renderer
        .advance_layout_job(&mut job, Duration::ZERO)
        .is_none());
    assert!(job.measured().unwrap().size()[1] > height);
    let full = finish(&renderer, job);
    let synchronous = renderer.layout_reader(&doc, None, 450., &theme);
    assert_eq!(full.size(), synchronous.size());
    assert_eq!(full.block_top(1), synchronous.block_top(1));
    assert_eq!(
        full.find("row_699")[0].from,
        synchronous.find("row_699")[0].from
    );
    assert!(rendered == pixels(&full, &theme, 450, 0.));
}

#[test]
fn local_resize_hits_match_document_positions_and_selection() {
    let renderer = Renderer::default();
    let theme = Theme::dark();
    let doc = ReaderDocument::parse("Starts\n\n[Visible link](https://example.invalid)\n\n| A | B |\n|---|---|\n|Visible row|data|\n\nEnd");
    let full = renderer.layout_reader(&doc, None, 500., &theme);
    let local = renderer.layout_reader_window(&doc, None, 320., &theme, 1..3);
    let found = local.find("Visible link").remove(0);
    let rect = local.match_rects(&found)[0];
    assert_eq!(
        local.link_at([rect.center_x(), rect.center_y()]),
        Some("https://example.invalid")
    );
    assert_eq!(
        found.from.with_block_base(1),
        Some(full.find("Visible link")[0].from)
    );
    let a = full.find("Starts")[0].from;
    let b = full.find("End")[0].to;
    let (a_local, b_local) = local.local_selection(a, b, 1).unwrap();
    let clipped = local.selected_text(a_local, b_local);
    assert!(clipped.contains("Visible link") && clipped.contains("Visible row"));
    assert!(!clipped.contains("Starts") && !clipped.contains("End"));
}

#[test]
fn local_resize_extends_measured_table_rows_from_the_source_anchor() {
    let renderer = Renderer::default();
    let theme = Theme::dark();
    let mut text = String::from("Before table.\n\n| A | B |\n|---|---|\n");
    for i in 0..220 {
        text.push_str(&format!("| row_{i:03} | {} |\n", "wrapping text ".repeat(12)));
    }
    text.push_str("\nAfter table.\n\n");
    text.push_str(&"Offscreen paragraph.\n\n".repeat(240));
    let doc = Arc::new(ReaderDocument::parse(&text));
    let old = renderer.layout_reader(&doc, None, 360., &theme);
    let marker = old.find("row_075").remove(0);
    let anchor = old.viewport_anchor(old.match_rects(&marker)[0].center_y()).unwrap();
    assert_eq!(anchor.block(), 1);

    for width in [680., 410., 680.] {
        let full = renderer.layout_reader_window(&doc, None, width, &theme, 1..usize::MAX);
        let expected = full.viewport_offset(anchor, 1).unwrap();
        let mut window = renderer.start_window_layout(doc.clone(), None, width, theme.clone(), 1);
        let y = renderer.measure_window(&mut window, Some(anchor), 296.);
        let short = window.measured().content_bottom();
        assert_eq!(y, expected);
        assert!(short >= y + 296.);
        assert!(window.measured().find("row_219").is_empty());
        assert!(pixels(window.measured(), &theme, width as i32, y)
            == pixels(&full, &theme, width as i32, y));

        // A height-only change extends the same table, rather than measuring it again.
        assert_eq!(renderer.measure_window(&mut window, Some(anchor), 100.), y);
        assert_eq!(window.measured().content_bottom(), short);
        assert_eq!(renderer.measure_window(&mut window, Some(anchor), 696.), y);
        let larger = window.measured();
        assert!(larger.content_bottom() >= y + 696. && larger.find("row_219").is_empty());
        assert!(pixels(larger, &theme, width as i32, y + 420.)
            == pixels(&full, &theme, width as i32, y + 420.));
        let visible = larger.find("row_075").remove(0);
        assert_eq!(visible.from.with_block_base(1), Some(marker.from));
        assert_eq!(larger.selected_text(visible.from, visible.to), "row_075");
        assert!(larger.navigation_index().is_none());
    }
}

#[test]
fn local_resize_keeps_long_code_intact_without_measuring_the_whole_document() {
    let renderer = Renderer::default();
    let theme = Theme::dark();
    let mut text = String::from("Before.\n\n```rust\n");
    for i in 0..108 {
        text.push_str(&format!("let line_{i:03} = \"{}\";\n", "long code text ".repeat(10)));
    }
    text.push_str("```\n\n");
    text.push_str(&"Offscreen words after the code.\n\n".repeat(100));
    let doc = Arc::new(ReaderDocument::parse(&text));
    let old = renderer.layout_reader(&doc, None, 480., &theme);
    let marker = old.find("line_056").remove(0);
    let anchor = old.viewport_anchor(old.match_rects(&marker)[0].center_y()).unwrap();
    assert_eq!(anchor.block(), 1);
    let full = renderer.layout_reader_window(&doc, None, 630., &theme, 1..usize::MAX);
    let mut window = renderer.start_window_layout(doc, None, 630., theme.clone(), 1);
    let y = renderer.measure_window(&mut window, Some(anchor), 296.);
    let local = window.measured();
    assert_eq!(y, full.viewport_offset(anchor, 1).unwrap());
    assert!(pixels(local, &theme, 630, y) == pixels(&full, &theme, 630, y));
    assert_eq!(local.block_at(f32::INFINITY), 1);
    let hit = local.find("line_056").remove(0);
    assert_eq!(hit.from.with_block_base(1), Some(marker.from));
    assert_eq!(local.selected_text(hit.from, hit.to), "line_056");
    let code = local.code_blocks(y..y + 200.).next().unwrap();
    assert!(code.text.contains("line_000") && code.text.contains("line_107"));
}
