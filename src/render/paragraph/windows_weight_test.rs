//! Local raster evidence from the actual Windows fonts. Never opens a window.
use crate::{
    Layout, ParseOptions, ReaderDocument, Renderer, Theme,
    editor::{Editor, EditorPresentation, SourceDocument},
    skia::{Color, EncodedImageFormat, Font, FontMgr, FontStyle, Image, Paint, surfaces},
};

const LATIN: &str = "Windows body text at 15 px, regular reading.";
const CJK: &str = "正文清晰度测试：同样的字号、字体和布局。";
const PANEL: [i32; 2] = [526, 200];

fn font_faces(layout: &Layout, text: &str) -> Vec<(String, i32)> {
    let content = layout
        .blocks
        .iter()
        .filter_map(|block| block.content.as_ref())
        .find(|content| content.plain.as_ref() == text)
        .expect("the sample is a real laid-out paragraph");
    content.with_text(|paragraph| {
        paragraph
            .get_fonts()
            .iter()
            .map(|info| {
                assert!(
                    !info.font.is_embolden(),
                    "prose must not be artificially thickened"
                );
                let face = info.font.typeface();
                (face.family_name(), *face.font_style().weight())
            })
            .collect()
    })
}

fn capture(layout: &Layout, theme: &Theme, scale: f32) -> (Image, Vec<u8>) {
    let (w, h) = (
        (PANEL[0] as f32 * scale) as i32,
        (PANEL[1] as f32 * scale) as i32,
    );
    let mut surface = surfaces::raster_n32_premul((w, h)).unwrap();
    surface.canvas().clear(theme.background);
    surface.canvas().scale((scale, scale));
    layout.paint(surface.canvas(), 0. ..PANEL[1] as f32, theme);
    let pixels = surface.peek_pixels().unwrap().bytes().unwrap().to_vec();
    (surface.image_snapshot(), pixels)
}

#[test]
fn compare_windows_400_and_500_with_real_shaped_fonts() {
    let Some(path) = std::env::var_os("JADE_EDITOR_WEIGHT_EVIDENCE_PNG") else {
        return;
    };
    // Diagnostic only: compare a locally installed alternative without changing production fallback.
    let cjk_family = std::env::var("JADE_EDITOR_WEIGHT_CJK_FAMILY").ok();
    let input = format!("# Heading 标题\n\n{LATIN}\n\n{CJK}\n\n**Bold 保留粗体**，`code font`\n");
    let document = Editor::new(input.clone());
    let parsed = ReaderDocument::parse(&input);
    let source = SourceDocument::new(&document);
    let renderer = Renderer::default();
    let mut frames = Vec::new();
    let mut rendered_width = 0;
    for literal in [false, true] {
        let mut previous: [Vec<u8>; 3] = Default::default();
        for weight in [400, 500] {
            let mut theme = Theme::light();
            theme.body_weight = weight;
            if let Some(family) = &cjk_family {
                theme.fonts.body[1] = family.clone();
                theme.fonts.code[1] = family.clone();
            }
            let presentation = EditorPresentation::new(theme, ParseOptions::default());
            let rich = presentation.visual_document(&document);
            let (doc, theme) = if literal {
                (source.reader().as_ref(), presentation.source_theme())
            } else {
                (rich.reader().as_ref(), presentation.rendered_theme)
            };
            assert_eq!(theme.body.size, 15.);
            let layout = renderer.layout_reader(doc, None, PANEL[0] as f32, &theme);
            let latin = font_faces(&layout, LATIN);
            let cjk = font_faces(&layout, CJK);
            assert!(!latin.is_empty() && !cjk.is_empty());
            eprintln!("weight={weight} source={literal} Latin={latin:?} CJK={cjk:?}");
            for (i, scale) in [1., 1.25, 1.5].into_iter().enumerate() {
                let (image, pixels) = capture(&layout, &theme, scale);
                if !literal {
                    let reader = renderer.layout_reader(&parsed, None, PANEL[0] as f32, &theme);
                    assert_eq!(
                        capture(&reader, &theme, scale).1,
                        pixels,
                        "identical Reader/preview pixels at {scale}x",
                    );
                }
                if weight == 400 {
                    previous[i] = pixels;
                } else {
                    let pixels_changed = pixels
                        .chunks_exact(4)
                        .zip(previous[i].chunks_exact(4))
                        .filter(|(a, b)| a != b)
                        .count();
                    eprintln!("source={literal} scale={scale:.2} changed_pixels={pixels_changed}");
                }
                if i == 0 {
                    rendered_width = image.width();
                    frames.push(image);
                }
            }
        }
    }

    let gutter = 10;
    let mut combined = surfaces::raster_n32_premul((2 * rendered_width + gutter, 478)).unwrap();
    let font = FontMgr::default()
        .match_family_style("Segoe UI", FontStyle::normal())
        .map_or_else(Font::default, |face| Font::new(face, 14.));
    let c = combined.canvas();
    c.clear(Color::from_rgb(234, 240, 246));
    let mut label = Paint::default();
    label.set_color(Color::from_rgb(41, 59, 77));
    label.set_anti_alias(true);
    for (i, image) in frames.into_iter().enumerate() {
        let x = (i % 2) as f32 * (rendered_width + gutter) as f32;
        let y = (i / 2) as f32 * 237.;
        let mode = if i < 2 {
            "Reader + rendered preview"
        } else {
            "Literal source"
        };
        let weight = if i.is_multiple_of(2) { "400" } else { "500" };
        let note = cjk_family.as_deref().unwrap_or("default families");
        c.draw_str(
            format!("{mode}  /  {note}  /  requested {weight}"),
            (x + 16., y + 22.),
            &font,
            &label,
        );
        c.draw_image(image, (x, y + 32.), None);
    }
    let png = combined
        .image_snapshot()
        .encode(None, EncodedImageFormat::PNG, None)
        .unwrap();
    std::fs::write(path, png.as_bytes()).unwrap();
}
