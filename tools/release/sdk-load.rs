use jade_markdown::{ReaderDocument, Renderer, Theme};
use skia_safe::{surfaces, EncodedImageFormat};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let input = PathBuf::from(args.next().ok_or("missing fixture path")?).canonicalize()?;
    let screenshot = PathBuf::from(args.next().ok_or("missing screenshot path")?);
    let source = fs::read_to_string(&input)?;
    let document = ReaderDocument::parse(&source);
    let theme = Theme::light();
    let layout = Renderer::default().layout_reader(&document, input.parent(), 760.0, &theme);
    for expected in [
        "SDK-LOAD-HEADING", "测试正文", "🧩", "SDK-LIST-ITEM", "SDK-TASK-OPEN",
        "SDK-TASK-DONE", "SDK-QUOTE", "SDK-TABLE-BODY", "SDK_CODE_VALUE",
        "SDK-HTML-INLINE", "SDK-HTML-BLOCK",
    ] {
        assert!(!layout.find(expected).is_empty(), "document text not laid out: {expected}");
    }
    assert!(layout.find("<mark>").is_empty(), "HTML was displayed as source");
    assert!(layout.find("<strong>").is_empty(), "HTML block was displayed as source");
    let link = layout.find("SDK-LINK-LABEL");
    let bounds = layout.match_rects(link.first().expect("missing link label"))[0];
    assert_eq!(layout.link_at([bounds.center_x(), bounds.center_y()]), Some("https://example.com/jademarkdown"));
    let picture = (0..64).find_map(|index| layout.picture(index)).expect("local PNG was not decoded");
    assert_eq!((picture.image.width(), picture.image.height()), (48, 24));

    let [width, height] = layout.size();
    assert!((100.0..2_000.0).contains(&height), "unexpected layout height: {height}");
    let mut surface = surfaces::raster_n32_premul((width.ceil() as i32, height.ceil() as i32))
        .ok_or("could not create SDK evidence surface")?;
    let canvas = surface.canvas();
    canvas.clear(layout.background());
    layout.paint(canvas, 0.0..height, &theme);
    let png = surface.image_snapshot().encode(None, EncodedImageFormat::PNG, None)
        .ok_or("could not encode rendered screenshot")?;
    fs::write(screenshot, png.as_bytes())?;

    #[cfg(target_os = "windows")]
    {
        use jade_markdown::{accessibility, platform, windows};
        let _: accessibility::windows::Mailbox = platform::windows::accessibility::Mailbox::default();
        assert!(std::ptr::fn_addr_eq(
            windows::clipboard::copy_text as fn(isize, &str) -> std::io::Result<()>,
            platform::windows::clipboard::copy_text as fn(isize, &str) -> std::io::Result<()>,
        ));
    }
    #[cfg(target_os = "linux")]
    {
        use jade_markdown::{accessibility, platform};
        let _: Option<accessibility::linux::Bridge> = None::<accessibility::linux::Bridge>;
        let _: Option<accessibility::linux::Bridge> = None::<platform::linux::accessibility::Bridge>;
    }
    Ok(())
}
