use jade_markdown::{Event, ImageLoader, NoticeStatus, ReaderDocument, Renderer, Theme};
use skia_safe::{surfaces, Color};
use std::sync::{Arc, Mutex};

struct Loader(skia_safe::Image);

impl ImageLoader for Loader {
    fn load(&self, dest: &str) -> Option<skia_safe::Image> {
        (dest == "ok.png").then(|| self.0.clone())
    }
}

fn queue() -> (Arc<Mutex<Vec<Event>>>, Renderer) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let target = Arc::clone(&events);
    let renderer = Renderer::default().with_event_handler(move |event| {
        let mut list = match target.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        list.push(event.clone());
    });
    (events, renderer)
}

fn take(events: &Arc<Mutex<Vec<Event>>>) -> Vec<Event> {
    let mut list = match events.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    std::mem::take(&mut *list)
}

fn center_of(layout: &jade_markdown::Layout, text: &str) -> [f32; 2] {
    let hits = layout.find(text);
    assert!(!hits.is_empty(), "missing text: {text}");
    let rect = layout.match_rects(&hits[0])[0];
    [rect.center_x(), rect.center_y()]
}

fn image() -> skia_safe::Image {
    let mut surface = surfaces::raster_n32_premul((12, 10)).unwrap();
    surface.canvas().clear(Color::from_rgb(30, 60, 90));
    surface.image_snapshot()
}

fn has_notice(events: &[Event], status: NoticeStatus, fragment: &str) -> bool {
    events.iter().any(|event| {
        matches!(event, Event::Notice { status: s, message } if *s == status && message.contains(fragment))
    })
}

#[test]
fn layout_emits_render_notifications() {
    let (events, renderer) = queue();
    let renderer = renderer.with_image_loader(Arc::new(Loader(image())));
    let doc = ReaderDocument::parse("![ok](ok.png)\n\n![missing](missing.png)");
    let layout = renderer.layout_reader(&doc, None, 320.0, &Theme::dark());
    let seen = take(&events);
    assert!(seen.iter().any(|event| matches!(event, Event::RenderStarted { width } if *width == 320.0)));
    assert!(seen.iter().any(|event| matches!(event, Event::ImageLoaded { dest } if dest == "ok.png")));
    assert!(seen.iter().any(|event| matches!(event, Event::ImageLoadFailed { dest } if dest == "missing.png")));
    assert!(seen.iter().any(|event| matches!(event, Event::Rendered { width, .. } if *width == 320.0)));
    layout.notify(NoticeStatus::Error, "example error");
    let seen = take(&events);
    assert!(has_notice(&seen, NoticeStatus::Error, "example error"));

    let doc = ReaderDocument::parse("text");
    let layout = renderer.layout_reader(&doc, None, f32::NAN, &Theme::dark());
    let seen = take(&events);
    assert!(seen.iter().any(|event| matches!(event, Event::RenderFailed { message } if message.contains("Invalid width"))));
    assert_eq!(layout.size()[0], 600.0);
}

#[test]
fn click_dispatches_link_image_and_task_events() {
    let (events, renderer) = queue();
    let renderer = renderer.with_image_loader(Arc::new(Loader(image())));
    let theme = Theme::dark();
    let doc = ReaderDocument::parse(
        "[链接](https://example.com)\n\n<a href=\"https://html.example\">HTML 链接</a>\n\n![图](ok.png)\n\n- [x] 已完成",
    );
    let layout = renderer.layout_reader(&doc, None, 360.0, &theme);
    take(&events);

    let link_point = center_of(&layout, "链接");
    let event = layout.click(link_point).expect("link click");
    let Event::LinkClick { url, bounds } = event.clone() else {
        panic!("expected link event, got {event:?}");
    };
    assert_eq!(url, "https://example.com");
    assert!(bounds.width() > 0.0);
    let seen = take(&events);
    assert!(matches!(&seen[0], Event::LinkClick { url, .. } if url == "https://example.com"));

    let html_point = center_of(&layout, "HTML 链接");
    let event = layout.click(html_point).expect("html link click");
    assert!(matches!(event, Event::LinkClick { ref url, .. } if url == "https://html.example"));
    let seen = take(&events);
    assert!(matches!(&seen[0], Event::LinkClick { url, .. } if url == "https://html.example"));

    let picture = (0..10)
        .find_map(|index| layout.picture(index))
        .expect("picture");
    let picture_point = [picture.bounds.center_x(), picture.bounds.center_y()];
    assert!(layout.picture_at(picture_point).is_some());
    let event = layout.click(picture_point).expect("image click");
    assert!(matches!(
        event,
        Event::ImageClick { index, dest, alt, .. }
            if index == picture.index && dest == "ok.png" && alt == "图"
    ));
    let seen = take(&events);
    assert!(matches!(seen[0], Event::ImageClick { .. }));

    let task_point = center_of(&layout, "已完成");
    let event = layout
        .click([theme.margin + 2.0, task_point[1]])
        .expect("task click");
    assert!(matches!(event, Event::TaskClick { checked: true, .. }));
}

#[test]
fn code_copy_event_carries_block_content() {
    let (events, renderer) = queue();
    let doc = ReaderDocument::parse("```rust\nlet x = 1;\n```");
    let layout = renderer.layout_reader(&doc, None, 360.0, &Theme::dark());
    take(&events);
    let block = layout
        .code_blocks(0.0..layout.size()[1])
        .next()
        .expect("code block");
    let event = block.copy_event();
    layout.emit(event.clone());
    assert!(matches!(
        event,
        Event::CodeCopy { language: Some(ref lang), ref text, .. }
            if lang == "rust" && text.contains("let x = 1;")
    ));
    let seen = take(&events);
    assert!(matches!(seen[0], Event::CodeCopy { .. }));
}
