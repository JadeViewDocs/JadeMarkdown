//! Select decoded images by their painted bounds and copy full-size, sRGB pixels on Windows.
use super::Reader;
use jade_markdown::NoticeStatus;
use skia_safe::{image::CachingHint, AlphaType, ColorSpace, ColorType, Image, ImageInfo};
use std::io;

const HEADER: usize = 124; // BITMAPV5HEADER
const CF_DIBV5: u32 = 17;

impl Reader {
    pub(super) fn copy_selected_picture(&mut self) -> bool {
        let Some(index) = self.picture_selection else {
            return false;
        };
        let result = (|| {
            let picture = self.presented_layout()
                .and_then(|(layout, view)| layout.picture(index.checked_sub(view.first)?))
                .or_else(|| self.index_layout()?.picture(index))?;
            Some(copy_bitmap(self.clipboard_owner()?, picture.image))
        })();
        match result {
            Some(Ok(())) => self.notify(NoticeStatus::Success, "Copied image"),
            Some(Err(error)) => self.notify(
                NoticeStatus::Failure,
                format!("Could not copy image: {error}"),
            ),
            None => self.notify(NoticeStatus::Failure, "Image no longer available"),
        }
        true
    }
}

fn image_shape(image: &Image) -> Option<(usize, usize)> {
    let row = usize::try_from(image.width()).ok()?.checked_mul(4)?;
    let size = row.checked_mul(usize::try_from(image.height()).ok()?)?;
    (size > 0 && size <= 16_000_000 * 4).then_some((row, size))
}

fn copy_bitmap(owner: isize, image: &Image) -> io::Result<()> {
    let (row, size) = image_shape(image).ok_or_else(|| io::Error::other("invalid dimensions"))?;
    super::clipboard::write(owner, CF_DIBV5, HEADER + size, |bytes| {
        if write_dib(image, row, size, bytes) {
            Ok(())
        } else {
            Err(io::Error::other("pixel decoding failed"))
        }
    })
}

fn write_dib(image: &Image, row: usize, size: usize, bytes: &mut [u8]) -> bool {
    let (header, pixels) = bytes.split_at_mut(HEADER);
    header.fill(0);
    for (offset, value) in [
        (0, HEADER as u32),
        (4, image.width() as u32),
        (8, (-image.height()) as u32),
        (16, 3),
        (20, size as u32), // BI_BITFIELDS
        (40, 0x00ff0000),
        (44, 0x0000ff00),
        (48, 0x000000ff),
        (52, 0xff000000),
        (56, 0x73524742),
        (108, 4), // sRGB, LCS_GM_IMAGES
    ] {
        header[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    header[12..14].copy_from_slice(&1u16.to_le_bytes());
    header[14..16].copy_from_slice(&32u16.to_le_bytes());
    let info = ImageInfo::new(
        image.dimensions(),
        ColorType::BGRA8888,
        AlphaType::Unpremul,
        ColorSpace::new_srgb(),
    );
    image.read_pixels(&info, pixels, row, (0, 0), CachingHint::Disallow)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dib_is_top_down_and_retains_transparency() {
        let mut surface = skia_safe::surfaces::raster_n32_premul((2, 3)).unwrap();
        surface
            .canvas()
            .clear(skia_safe::Color::from_argb(71, 180, 80, 20));
        let image = surface.image_snapshot();
        let (row, size) = image_shape(&image).unwrap();
        let mut dib = vec![0; HEADER + size];
        assert!(write_dib(&image, row, size, &mut dib));
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), -3);
        assert_eq!(dib[HEADER + 3], 71);
        assert!(dib[HEADER + 2].abs_diff(180) <= 3);
    }
}
