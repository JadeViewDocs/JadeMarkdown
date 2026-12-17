//! Draw into the X11 software framebuffer, with no full-document bitmap.
use jade_markdown::skia::{surfaces, AlphaType, Canvas, ColorType, ImageInfo};
use std::{num::NonZeroU32, sync::Arc};
use winit::{dpi::PhysicalSize, window::Window};

pub struct Presenter {
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    size: PhysicalSize<u32>,
}

impl Presenter {
    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let context =
            softbuffer::Context::new(window.clone()).map_err(|error| error.to_string())?;
        let surface =
            softbuffer::Surface::new(&context, window).map_err(|error| error.to_string())?;
        Ok(Self {
            surface,
            size: PhysicalSize::new(0, 0),
        })
    }

    pub fn paint(
        &mut self,
        size: PhysicalSize<u32>,
        draw: impl FnOnce(&Canvas),
    ) -> Result<(), String> {
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        if size.width > 8192 || size.height > 8192 {
            return Err("window framebuffer exceeds 8192 pixels per side".into());
        }
        if self.size != size {
            self.surface
                .resize(width, height)
                .map_err(|error| error.to_string())?;
            self.size = size;
        }
        let mut buffer = self
            .surface
            .buffer_mut()
            .map_err(|error| error.to_string())?;
        paint_pixels(size, &mut buffer, draw)?;
        buffer.present().map_err(|error| error.to_string())
    }
}

fn paint_pixels(
    size: PhysicalSize<u32>,
    pixels: &mut [u32],
    draw: impl FnOnce(&Canvas),
) -> Result<(), String> {
    let info = ImageInfo::new(
        (size.width as i32, size.height as i32),
        ColorType::BGRA8888,
        AlphaType::Opaque,
        None,
    );
    {
        let mut surface = surfaces::wrap_pixels(
            &info,
            bytemuck::cast_slice_mut(pixels),
            size.width as usize * 4,
            None,
        )
        .ok_or_else(|| "could not wrap the window framebuffer".to_owned())?;
        draw(surface.canvas());
    }
    // Softbuffer presents numerical 0x00RRGGBB, while Skia wrote opaque BGRA bytes.
    for pixel in pixels {
        *pixel = u32::from_le(*pixel) & 0x00ff_ffff;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jade_markdown::{
        skia::{Color, Paint, Rect},
        ReaderDocument, Renderer, Theme,
    };

    #[test]
    fn software_framebuffer_keeps_rgb_order_and_renders_markdown() {
        let size = PhysicalSize::new(380, 220);
        let mut frame = vec![0u32; (size.width * size.height) as usize];
        let renderer = Renderer::default();
        let theme = Theme::dark();
        let page = renderer.layout_reader(
            &ReaderDocument::parse("# Linux viewer\n\nText in a native buffer."),
            None,
            size.width as f32,
            &theme,
        );
        paint_pixels(size, &mut frame, |canvas| {
            canvas.clear(theme.background);
            page.paint(canvas, 0.0..220.0, &theme);
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
                &Paint::new(
                    jade_markdown::skia::Color4f::from(Color::from_rgb(231, 31, 65)),
                    None,
                ),
            );
        })
        .unwrap();
        assert_eq!(frame[0], 0x00e7_1f41);
        assert!(frame.iter().skip(1).filter(|&&p| p != frame[1]).count() > 200);
    }
}
