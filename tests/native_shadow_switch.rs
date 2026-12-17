#![cfg(all(target_os = "windows", target_arch = "x86_64"))]

use skia_safe::{surfaces, Color, EncodedImageFormat, Path, Rect};

#[test]
#[ignore = "requires matching JADE_EXPECT_SHADOWS=on/off and Windows Skia cache"]
fn cpu_shadow_matches_build_variant() {
    let expected = match std::env::var("JADE_EXPECT_SHADOWS").as_deref() {
        Ok("on") => true,
        Ok("off") => false,
        _ => panic!("set JADE_EXPECT_SHADOWS to on or off"),
    };
    let mut surface = surfaces::raster_n32_premul((128, 128)).unwrap();
    surface.canvas().clear(Color::WHITE);
    let capture = |surface: &mut skia_safe::Surface| {
        surface
            .image_snapshot()
            .encode(None, EncodedImageFormat::PNG, None)
            .unwrap()
    };
    let before = capture(&mut surface);
    surface.canvas().draw_shadow(
        &Path::rect(Rect::new(32.0, 32.0, 92.0, 92.0), None),
        (0.0, 0.0, 12.0),
        (24.0, 32.0, 128.0),
        20.0,
        Color::BLACK,
        Color::BLACK,
        None,
    );
    assert_eq!(
        before.as_bytes() != capture(&mut surface).as_bytes(),
        expected
    );
}
