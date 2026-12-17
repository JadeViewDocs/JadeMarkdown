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
        reader.fit([720, 980], 2., style(), 332.).unwrap();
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
fn paint_real_cpu_frame_with_stride_padding_and_local_image() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/media");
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
            allow.then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/media"));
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
