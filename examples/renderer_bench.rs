//! Headless CPU measurement. No windowing or PNG encoding in timed loops. Media layout includes local image loading.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::hint::black_box;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jade_markdown::{ReaderDocument, Renderer, Theme};
use skia_safe::surfaces;

fn main() {
    if let Some(file) = std::env::args_os().nth(1) {
        document_benchmark(
            Path::new(&file),
            std::env::args_os().any(|arg| arg == "--preview"),
        );
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let corpus = [
        (
            "unicode",
            include_str!("../tests/fixtures/unicode-mixed.md"),
        ),
        (
            "emoji",
            include_str!("../tests/fixtures/emoji-code-line.md"),
        ),
        ("media", include_str!("../tests/fixtures/reader-media.md")),
    ];
    let renderer = Renderer::default();
    let mut theme = Theme::dark();
    theme.body.size = 12.0;
    for (name, markdown) in corpus {
        let document = ReaderDocument::parse(markdown);
        for width in [320.0, 720.0] {
            let layout = renderer.layout_reader(&document, Some(&root), width, &theme);
            let [w, h] = layout.size();
            let mut surface = surfaces::raster_n32_premul((w.ceil() as i32, h.ceil() as i32))
                .expect("raster surface");
            let mut paint = || {
                let canvas = surface.canvas();
                canvas.clear(layout.background());
                layout.paint(canvas, 0.0..h, &theme);
            };
            for _ in 0..12 {
                paint();
            }
            let paint_ns = median_ns(120, paint);
            let layout_ns = median_ns(24, || {
                black_box(renderer.layout_reader(&document, Some(&root), width, &theme));
            });

            // Compare native pixels, not encoded output or a downsample.
            let mut hash = DefaultHasher::new();
            surface
                .peek_pixels()
                .unwrap()
                .bytes()
                .unwrap()
                .hash(&mut hash);
            println!(
                "{name},{width},{:016x},{layout_ns},{paint_ns}",
                hash.finish()
            );
        }
    }
}

fn median_ns(rounds: usize, mut callback: impl FnMut()) -> u128 {
    let mut runs = [0; 5];
    for run in &mut runs {
        let start = Instant::now();
        for _ in 0..rounds {
            callback();
        }
        *run = start.elapsed().as_nanos() / rounds as u128;
    }
    runs.sort_unstable();
    runs[2]
}

/// Compare identical viewports and full-document geometry without a window.
fn document_benchmark(file: &Path, preview: bool) {
    let theme = Theme::dark();
    let renderer = Renderer::default();
    let start = Instant::now();
    let source = std::fs::read_to_string(file).expect("read Markdown");
    let document = Arc::new(ReaderDocument::parse(&source));
    let parsed = start.elapsed();
    if preview {
        let mut surface = surfaces::raster_n32_premul((720, 560)).expect("viewport");
        let first = renderer.layout_reader_window(&document, file.parent(), 720.0, &theme, 0..32);
        let first_ms = start.elapsed().as_millis();
        first.paint(surface.canvas(), 0.0..560.0, &theme);
        println!(
            "first_layout_ms={first_ms} first_frame_ms={}",
            start.elapsed().as_millis()
        );
    }

    let root = file.parent().map(Path::to_path_buf);
    let mut job = renderer.start_layout_job(document.clone(), root.clone(), 720.0, theme.clone());
    let layout = loop {
        if let Some(layout) = renderer.advance_layout_job(&mut job, Duration::from_millis(5)) {
            break layout;
        }
    };
    let laid_out = start.elapsed();
    let height = layout.size()[1];
    let mut surface = surfaces::raster_n32_premul((720, 560)).expect("viewport");
    let mut out = Vec::new();
    for offset in [
        0.0,
        (height / 2.0 - 280.0).max(0.0),
        (height - 560.0).max(0.0),
    ] {
        let canvas = surface.canvas();
        canvas.clear(layout.background());
        canvas.save();
        canvas.translate((0.0, -offset));
        layout.paint(canvas, offset..offset + 560.0, &theme);
        canvas.restore();
        let mut hash = DefaultHasher::new();
        surface
            .peek_pixels()
            .unwrap()
            .bytes()
            .unwrap()
            .hash(&mut hash);
        out.push(format!("{:016x}", hash.finish()));
    }
    if preview {
        let mut surface = surfaces::raster_n32_premul((1050, 750)).expect("resized viewport");
        for offset in [0.0, height / 2.0, (height - 560.0).max(0.0)] {
            let lo = layout.block_at(offset);
            let hi = layout.block_at(offset + 750.0).max(lo) + 16;
            let t = Instant::now();
            let part =
                renderer.layout_reader_window(&document, file.parent(), 1050.0, &theme, lo..hi);
            part.paint(surface.canvas(), 0.0..750.0, &theme);
            println!(
                "live_viewport_block={lo} ms={:.2}",
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    if std::env::args_os().any(|arg| arg == "--scroll-bench") {
        let mut samples = [0.0; 3];
        let first = (height * 0.5 - 240.0).max(0.0);
        for ms in &mut samples {
            let began = Instant::now();
            for step in (0..36).chain((0..36).rev()) {
                let y = first + step as f32 * 67.0;
                let canvas = surface.canvas();
                canvas.clear(layout.background());
                canvas.save();
                canvas.translate((0.0, -y));
                layout.paint(canvas, y..y + 560.0, &theme);
                canvas.restore();
            }
            *ms = began.elapsed().as_secs_f64() * 1000.0;
        }
        samples.sort_by(f64::total_cmp);
        println!("scroll 72 frames = {:.2} ms", samples[1]);
    }
    if std::env::args_os().any(|arg| arg == "--find-bench") {
        for query in ["DOCUMENT-END-SENTINEL", "ROW_00", "NO_SUCH_TOKEN_abcdef"] {
            let matches = layout.find(query).len();
            let ns = median_ns(12, || {
                black_box(layout.find(black_box(query)));
            });
            println!(
                "find {query} = {:.3} ms; matches={matches}",
                ns as f64 / 1_000_000.0
            );
        }
    }
    let needle = "DOCUMENT-END-SENTINEL";
    let tail_matches = layout.find(needle);
    println!("bytes={} parse_ms={} layout_ms={} total_ms={} height={} width={} pixels={:?} tail_matches={}",
        source.len(), parsed.as_millis(), (laid_out-parsed).as_millis(), start.elapsed().as_millis(),
        height, layout.content_width(), out, tail_matches.len());
    if std::env::args_os().any(|arg| arg == "--two-widths") {
        let start = Instant::now();
        let mut job = if std::env::args_os().any(|arg| arg == "--reuse") {
            renderer
                .start_reflow_job(&layout, 1050.0)
                .expect("same renderer and input")
        } else {
            renderer.start_layout_job(document.clone(), root, 1050.0, theme.clone())
        };
        let resized = loop {
            if let Some(layout) = renderer.advance_layout_job(&mut job, Duration::from_millis(5)) {
                break layout;
            }
        };
        let measured_ms = start.elapsed().as_secs_f64() * 1000.0;
        let h = resized.size()[1];
        let mut frame = surfaces::raster_n32_premul((1050, 750)).expect("resized viewport");
        frame.canvas().translate((0.0, -(h - 750.).max(0.)));
        resized.paint(frame.canvas(), (h - 750.).max(0.)..h, &theme);
        let mut hash = DefaultHasher::new();
        frame
            .peek_pixels()
            .unwrap()
            .bytes()
            .unwrap()
            .hash(&mut hash);
        println!(
            "reflow_ms={measured_ms:.2} two_layouts_ms={} rebuilt_height={} search={} pixels={:016x}",
            start.elapsed().as_millis(),
            h,
            resized.find(needle).len(),
            hash.finish()
        );
        black_box((&layout, &resized));
    }
    black_box((document, layout));
}
