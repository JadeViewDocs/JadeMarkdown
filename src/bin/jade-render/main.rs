//! Capture the rendered README at one physical pixel per logical pixel.
mod reference;
use jade_markdown::{ReaderDocument, Renderer, Theme};
use skia_safe::{surfaces, EncodedImageFormat};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = args
        .next()
        .ok_or("usage: jade-render INPUT.md WIDTH OUTPUT.png|OUTPUT.svg")?;
    let width: f32 = args
        .next()
        .ok_or("missing width")?
        .to_string_lossy()
        .parse()?;
    let output = args.next().ok_or("missing output")?;
    let output = std::path::PathBuf::from(output);
    let to_svg = output
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
    if to_svg && !cfg!(feature = "svg-export") {
        return Err("SVG export is disabled; rebuild with --features svg-export".into());
    }
    let start = std::time::Instant::now();
    let input = std::path::PathBuf::from(input).canonicalize()?;
    let markdown = std::fs::read_to_string(&input)?;
    if args.next().is_some_and(|arg| arg == "--html-reference") {
        return Ok(reference::write(&markdown, width, output)?);
    }
    let doc = ReaderDocument::parse(&markdown);
    let mut theme = Theme::dark();
    theme.code_title.enabled |= cfg!(target_os = "linux");
    let engine = Renderer::default();
    let layout = engine.layout_reader(&doc, input.parent(), width, &theme);
    #[cfg(feature = "svg-export")]
    if to_svg {
        let data = layout.export_svg(&theme, jade_markdown::SvgExportOptions::default())?;
        std::fs::write(output, data.as_bytes())?;
        return Ok(());
    }
    let layout_time = start.elapsed();
    let [w, h] = layout.size();
    if h > 12_000.0 {
        return Err("probe image exceeds 12,000 px; use the viewport paint API".into());
    }
    let mut surface = surfaces::raster_n32_premul((w.ceil() as i32, h.ceil() as i32))
        .ok_or("cannot create surface")?;
    let canvas = surface.canvas();
    canvas.clear(layout.background());
    let start = std::time::Instant::now();
    layout.paint(canvas, 0.0..h, &theme);
    let paint_time = start.elapsed();
    let png = surface
        .image_snapshot()
        .encode(None, EncodedImageFormat::PNG, None)
        .ok_or("PNG encoding failed")?;
    std::fs::write(output, png.as_bytes())?;
    println!("{w} × {h} px at 1×; startup + layout {layout_time:?}; paint {paint_time:?}");
    Ok(())
}
