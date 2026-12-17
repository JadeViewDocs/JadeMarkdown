use jade_markdown::{Event, ReaderDocument, Renderer, Theme};
use skia_safe::surfaces;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn has_keyword_purple(surface: &mut skia_safe::Surface, height: f32) -> bool {
    let pixels = surface.peek_pixels().expect("pixels");
    let width = pixels.width();
    for y in 0..pixels.height().min(height.ceil() as i32) {
        for x in 0..width {
            let color = pixels.get_color((x, y));
            let (r, g, b) = (color.r() as i32, color.g() as i32, color.b() as i32);
            if r > 110 && b > 170 && b - g > 35 {
                return true;
            }
        }
    }
    false
}

fn render_once(layout: &jade_markdown::Layout, theme: &Theme, height: f32) -> skia_safe::Surface {
    let mut surface = surfaces::raster_n32_premul((400, height.ceil() as i32)).expect("surface");
    let canvas = surface.canvas();
    canvas.clear(layout.background());
    layout.paint_overlays(canvas, 0.0..height, theme, &[]);
    surface
}

#[test]
fn viewport_paint_colors_visible_block_after_background_highlight() {
    let document = ReaderDocument::parse("```rust\nfn demo() { let answer = 42; }\n```\n");
    let theme = Theme::dark();
    let (sender, updates) = mpsc::channel::<()>();
    let sender = Arc::new(Mutex::new(sender));
    let handler = move |event: &Event| {
        if matches!(event, Event::HighlightUpdated { .. }) {
            let sender = match sender.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if sender.send(()).is_err() {
                // 测试接收端已关闭时无需继续通知。
            }
        }
    };
    let engine = Renderer::default().with_event_handler(handler);
    let layout = engine.layout_reader(&document, None, 400.0, &theme);
    let height = layout.size()[1];

    let mut first = render_once(&layout, &theme, height);
    assert!(
        !has_keyword_purple(&mut first, height),
        "first viewport frame should render immediately without waiting for syntax colors"
    );

    updates
        .recv_timeout(Duration::from_secs(10))
        .expect("background highlight should complete");
    let mut second = render_once(&layout, &theme, height);
    assert!(
        has_keyword_purple(&mut second, height),
        "after HighlightUpdated the visible code block should be colored"
    );
}

#[test]
fn synchronous_paint_still_renders_colored_code() {
    let document = ReaderDocument::parse("```rust\nfn demo() { let answer = 42; }\n```\n");
    let theme = Theme::dark();
    let layout = Renderer::default().layout_reader(&document, None, 400.0, &theme);
    let height = layout.size()[1];
    let mut surface = surfaces::raster_n32_premul((400, height.ceil() as i32)).expect("surface");
    surface.canvas().clear(layout.background());
    layout.paint(surface.canvas(), 0.0..height, &theme);
    assert!(has_keyword_purple(&mut surface, height));
}

#[test]
fn resize_preview_and_commit_color_the_first_frame_at_every_width() {
    let document = ReaderDocument::parse(
        "## Resize test\n\n```rust\nfn no_white_flash() { let value = 37; println!(\"{value}\"); }\n```\n",
    );
    let theme = Theme::dark();
    let renderer = Renderer::default();
    for width in [410.0, 240.0, 320.0, 275.0, 520.0] {
        let preview = renderer.layout_reader_window(&document, None, width, &theme, 0..16);
        let final_layout = renderer.layout_reader(&document, None, width, &theme);
        let h = final_layout.size()[1].ceil() as i32;
        let mut previous = None;
        for layout in [&preview, &final_layout] {
            let mut surface = surfaces::raster_n32_premul((width as i32, h)).unwrap();
            let canvas = surface.canvas();
            canvas.clear(layout.background());
            layout.paint_overlays_sync(canvas, 0.0..h as f32, &theme, &[]);
            assert!(has_keyword_purple(&mut surface, h as f32), "width {width}");
            let pixels = surface.peek_pixels().unwrap().bytes().unwrap().to_vec();
            if let Some(old) = previous.replace(pixels) {
                assert!(
                    previous.as_ref() == Some(&old),
                    "preview changed colors when replaced"
                );
            }
        }
    }
}
