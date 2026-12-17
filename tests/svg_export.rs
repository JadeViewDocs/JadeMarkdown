#![cfg(feature = "svg-export")]

use jade_markdown::{ReaderDocument, Renderer, SvgExportOptions, Theme};

#[test]
fn svg_exports_vector_text_and_embeds_local_images() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let doc = ReaderDocument::parse(
        "# Vector text 中文\n\n![PNG](media/alpha.png)\n\nEmoji: 👩🏽‍💻 🚀 ❤️\n\n---",
    );
    let theme = Theme::dark();
    let layout = Renderer::default().layout_reader(&doc, Some(&root), 380.0, &theme);
    let data = layout
        .export_svg(&theme, SvgExportOptions::default())
        .unwrap();
    let svg = std::str::from_utf8(data.as_bytes()).unwrap();
    assert!(svg.contains("<svg"));
    assert!(
        svg.contains("<path"),
        "the vector text should be emitted as paths"
    );
    assert!(
        svg.contains("data:image/png;base64,"),
        "the local PNG should be embedded"
    );
    assert_eq!(
        svg.matches("<image ").count(),
        2,
        "local PNG plus a color-glyph tile"
    );
    assert!(svg.contains("</svg>"));
    let data = layout
        .export_svg(
            &theme,
            SvgExportOptions {
                text_as_paths: false,
            },
        )
        .unwrap();
    assert!(std::str::from_utf8(data.as_bytes())
        .unwrap()
        .contains("<text"));
}
