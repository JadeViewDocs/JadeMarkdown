use jade_markdown::{Layout, ParseOptions, Picture, ReaderDocument, Renderer, Theme};
use skia_safe::{surfaces, Color};

fn preview_layout() -> (Layout, Theme) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let markdown = include_str!("../examples/html-preview.md");
    let doc = ReaderDocument::parse(markdown);
    let theme = Theme::dark();
    let layout = Renderer::default().layout_reader(&doc, Some(&root), 600.0, &theme);
    (layout, theme)
}

fn pictures(layout: &Layout) -> Vec<Picture<'_>> {
    (0..400).filter_map(|index| layout.picture(index)).collect()
}

fn center_of(layout: &Layout, text: &str) -> [f32; 2] {
    let hits = layout.find(text);
    assert!(!hits.is_empty(), "missing text: {text}");
    let rect = layout.match_rects(&hits[0])[0];
    [rect.center_x(), rect.center_y()]
}

#[test]
fn html_preview_translates_whitelist_and_drops_unsafe_content() {
    let (layout, _theme) = preview_layout();
    for text in [
        "粗体 b",
        "强调 strong",
        "斜体 i",
        "强调 em",
        "下划线 u",
        "删除线 s",
        "删除 del",
        "inline code",
        "Ctrl",
        "高亮 mark",
        "H2O",
        "x2",
        "居中容器",
        "居中的说明文字，包含一个 链接",
        "右对齐段落",
        "这是 HTML 的引用块。",
        "无序项一",
        "无序项二，带 粗体",
        "有序项一",
        "有序项二",
        "点击展开：details / summary",
        "这里可以放 Markdown 段落",
        "折叠区域内的居中段落",
        "inline style 应被忽略，文字保持主题样式",
    ] {
        assert!(!layout.find(text).is_empty(), "missing text: {text}");
    }
    for dropped in [
        "HTML 注释不显示",
        "script should be dropped",
        ".ignored",
        "color: red",
    ] {
        assert!(
            layout.find(dropped).is_empty(),
            "should be dropped: {dropped}"
        );
    }

    let link_point = center_of(&layout, "HTML 链接");
    assert_eq!(layout.link_at(link_point), Some("https://example.com"));
    let first_line = center_of(&layout, "第一行");
    let second_line = center_of(&layout, "第二行用");
    assert!(second_line[1] > first_line[1], "<br> should break the line");

    let centered = center_of(&layout, "居中容器");
    assert!(
        (centered[0] - 300.0).abs() < 12.0,
        "center alignment: {centered:?}"
    );
    let right = center_of(&layout, "右对齐段落");
    let right_hits = layout.find("右对齐段落");
    let right_rect = layout.match_rects(&right_hits[0])[0];
    assert!(
        (right_rect.right - 572.0).abs() < 8.0,
        "right alignment: {right_rect:?}{right:?}"
    );
    let details_centered = center_of(&layout, "折叠区域内的居中段落");
    assert!((details_centered[0] - 300.0).abs() < 12.0);
}

#[test]
fn html_preview_code_and_picture_render() {
    let (layout, _theme) = preview_layout();
    let code = layout
        .code_blocks(0.0..layout.size()[1])
        .collect::<Vec<_>>();
    let rust = code
        .iter()
        .find(|block| block.language == Some("rust"))
        .expect("missing HTML pre code block");
    assert_eq!(rust.text, "fn main() {\n    println!(\"hello html\");\n}");

    let images = pictures(&layout);
    assert_eq!(images.len(), 1, "HTML img should be the only picture");
    let bounds = images[0].bounds;
    assert!(
        (bounds.width() - 120.0).abs() < 0.5,
        "width attribute: {bounds:?}"
    );
    assert!(
        (bounds.center_x() - 300.0).abs() < 1.0,
        "centered picture: {bounds:?}"
    );
}

#[test]
fn html_switch_shows_raw_source_when_disabled() {
    let source = "正文 <b>粗体</b> 与 <a href=\"https://example.com\">链接</a>\n\n<div align=\"center\">块内容</div>\n\n| 列 |\n| --- |\n| <mark>高亮</mark> |";
    let disabled = ReaderDocument::parse_with_options(source, ParseOptions { html: false });
    let layout = Renderer::default().layout_reader(&disabled, None, 420.0, &Theme::dark());
    for text in [
        "<b>粗体</b>",
        "<a href=\"https://example.com\">链接</a>",
        "<div align=\"center\">块内容</div>",
        "<mark>高亮</mark>",
    ] {
        assert!(
            !layout.find(text).is_empty(),
            "raw html should be visible: {text}"
        );
    }
    let link_point = center_of(&layout, "链接");
    assert!(layout.link_at(link_point).is_none());

    let enabled = ReaderDocument::parse(source);
    let layout = Renderer::default().layout_reader(&enabled, None, 420.0, &Theme::dark());
    assert!(layout.find("<b>粗体</b>").is_empty());
    assert_eq!(layout.find("块内容").len(), 1);
    let link_point = center_of(&layout, "链接");
    assert_eq!(layout.link_at(link_point), Some("https://example.com"));
}

#[test]
fn inline_html_image_uses_custom_loader() {
    struct Loader(skia_safe::Image);
    impl jade_markdown::ImageLoader for Loader {
        fn load(&self, dest: &str) -> Option<skia_safe::Image> {
            (dest == "https://example.com/inline.png").then(|| self.0.clone())
        }
    }
    let mut surface = surfaces::raster_n32_premul((10, 8)).unwrap();
    surface.canvas().clear(Color::from_rgb(20, 40, 60));
    let loader = Loader(surface.image_snapshot());
    let renderer = Renderer::default().with_image_loader(std::sync::Arc::new(loader));
    let doc = ReaderDocument::parse(
        "前文 <img src=\"https://example.com/inline.png\" alt=\"内联图片\"> 后文",
    );
    let layout = renderer.layout_reader(&doc, None, 300.0, &Theme::dark());
    assert!(!layout.find("前文").is_empty());
    assert!(!layout.find("后文").is_empty());
    let images = pictures(&layout);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].image.dimensions(), (10, 8).into());
}

#[test]
fn embedded_html_projects_to_native_reader_semantics() {
    use jade_markdown::AccessibilityRole as Role;

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let document = ReaderDocument::parse(
        r#"<h2>HTML heading</h2>

<p>Read <a href="https://example.com/">HTML link</a>.</p>

<blockquote><p>HTML quote.</p></blockquote>

<ol><li>HTML step one</li><li>HTML step two</li></ol>

<pre><code class="language-rust">fn html_body() {}</code></pre>

<img src="media/alpha.png" alt="HTML image">

<script>ignoredSecret()</script>"#,
    );
    let mut theme = Theme::light();
    theme.code_toolbar_enabled = true;
    theme.code_title.enabled = true;
    theme.code_copy.enabled = true;
    let layout = Renderer::default().layout_reader(&document, Some(&root), 620.0, &theme);
    let reading = layout.accessibility_reading_window(&document, 0, 0.0..layout.size()[1], None);
    let entries: Vec<_> = reading.iter().map(|entry| &entry.node).collect();
    let marks = [
        ("HTML heading", Role::Heading { level: 2 }),
        ("HTML link", Role::Link),
        ("HTML quote.", Role::BlockQuote { depth: 1 }),
        (
            "HTML step two",
            Role::ListItem {
                depth: 1,
                ordinal: Some(2),
            },
        ),
        ("HTML image", Role::Image),
    ];
    let positions: Vec<_> = marks
        .into_iter()
        .map(|(text, role)| {
            entries
                .iter()
                .position(|node| node.label.trim() == text && node.role == role)
                .unwrap_or_else(|| {
                    panic!("missing native semantic node for {text}: {role:?}; roles={entries:?}")
                })
        })
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(entries
        .iter()
        .any(|n| n.role == Role::CodeTitle && n.label == "Rust"));
    assert!(entries.iter().any(|n| n.role == Role::CodeCopy));
    assert!(entries
        .iter()
        .any(|n| n.role == Role::CodeBlock && n.label.contains("fn html_body()")));
    assert!(entries.iter().all(|n| !n.label.contains("ignoredSecret")));
}
