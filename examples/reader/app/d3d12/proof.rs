//! An explicitly requested, one-shot diagnostic. Never used for presentation or timing comparisons.
use skia_safe::{AlphaType, ColorType, ImageInfo, Surface};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

pub(crate) struct Proof {
    path: PathBuf,
    selected: bool,
}

impl Proof {
    pub(crate) fn from_env() -> Option<Self> {
        Some(Self {
            path: std::env::var_os("JADE_READER_FRAME_PROOF")?.into(),
            selected: std::env::var_os("JADE_READER_FRAME_PROOF_ON_SELECTION").is_some(),
        })
    }

    pub(crate) fn ready(&self, selected: bool) -> bool {
        !self.selected || selected
    }

    pub(crate) fn capture(self, surface: &mut Surface) {
        let outcome = save(&self.path, surface);
        super::super::perf::record("frame_proof", format_args!("{outcome:?}"));
    }
}

fn save(path: &Path, surface: &mut Surface) -> io::Result<()> {
    let (w, h) = (surface.width(), surface.height());
    let info = ImageInfo::new((w, h), ColorType::BGRA8888, AlphaType::Opaque, None);
    let row = info.min_row_bytes();
    let len = (h as usize)
        .checked_mul(row)
        .filter(|&n| n <= 64 * 1024 * 1024)
        .ok_or_else(|| io::Error::other("diagnostic surface exceeds 64 MiB"))?;
    let mut pixels = vec![0; len];
    if !surface.read_pixels(&info, &mut pixels, row, (0, 0)) {
        return Err(io::Error::other("unable to read the diagnostic frame"));
    }
    // Top-down, opaque BGRA. No optional image encoder is needed.
    let mut out = BufWriter::new(File::create_new(path)?);
    out.write_all(b"BM")?;
    for n in [
        (54 + len) as u32,
        0,
        54,
        40,
        w as u32,
        (-h) as u32,
        0x00200001,
        0,
        len as u32,
        0,
        0,
        0,
        0,
    ] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(&pixels)?;
    out.flush()
}
