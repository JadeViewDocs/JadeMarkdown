use jade_markdown::{Document, Renderer, Theme};
use skia_safe::surfaces;

#[test]
fn readme_wraps_at_narrow_width_and_paints_ink() {
    let source = include_str!("../README.md");
    let doc = Document::parse(source);
    let theme = Theme::dark();
    let engine = Renderer::default();
    let wide = engine.layout(&doc, 605.0, &theme);
    let narrow = engine.layout(&doc, 340.0, &theme);
    let [w, h] = wide.size();
    assert_eq!(w, 605.0);
    assert!(narrow.size()[1] > h + 60.0, "changing width must reflow");
    let mut surface = surfaces::raster_n32_premul((605, 100)).unwrap();
    surface.canvas().clear(wide.background());
    wide.paint(surface.canvas(), 0.0..100.0, &theme);
    let pixels = surface.peek_pixels().unwrap();
    let ink = (28..85)
        .flat_map(|y| (28..520).map(move |x| (x, y)))
        .filter(|&p| pixels.get_color(p) != wide.background())
        .count();
    assert!(ink > 100, "shaping must produce visible heading glyphs");
}

#[test]
fn code_and_mixed_scripts_paint_on_opaque_surface() {
    let doc = Document::parse("# 标题\n\n一段 **中文** 和 `inline code with spaces`。\n\n- [x] 完成\n\n```rs\nfn main() {}\n```");
    let theme = Theme::dark();
    let layout = Renderer::default().layout(&doc, 240.0, &theme);
    assert!(layout.size()[1] > 130.0);
    let mut surface = surfaces::raster_n32_premul((240, 400)).unwrap();
    surface.canvas().clear(layout.background());
    layout.paint(surface.canvas(), 0.0..400.0, &theme);
    let px = surface.peek_pixels().unwrap();
    assert!((28..layout.size()[1] as i32).any(|y| px.get_color((200, y)) == theme.panel));
}
