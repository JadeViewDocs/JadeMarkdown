use super::cache;
use jade_markdown::{file_cache::CacheMode, RenderMode};
use std::{ffi::OsString, path::PathBuf};

pub(super) const HELP: &str = "Usage: reader [OPTIONS] [MARKDOWN.md]\n\
    --no-render-thread                         use the synchronous renderer\n\
    --navigation-cache DIRECTORY               opt in to reading/writing coordinate hints\n\
    --navigation-cache-read-only DIRECTORY     opt in to reading hints only\n\
    --navigation-font-key KEY                  identify this font/layout environment\n\
    --at-y Y                                   start at a logical layout coordinate\n\
    --accessibility                            expose this document to AT-SPI (feature required)";

#[derive(Default)]
pub(super) struct Options {
    pub help: bool,
    pub file: Option<PathBuf>,
    pub renderer: RenderMode,
    pub cache: cache::Options,
    pub at_y: Option<f32>,
    #[cfg(feature = "linux-accessibility")]
    pub accessibility: bool,
}

impl Options {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut config = Self::default();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--help" | "-h") => {
                    config.help = true;
                    return Ok(config);
                }
                Some("--") => {
                    if config.file.is_none() {
                        config.file = args.next().map(PathBuf::from);
                    }
                    if args.next().is_some() {
                        return Err("Only one Markdown file can be opened at a time".into());
                    }
                    break;
                }
                Some("--no-render-thread") => config.renderer = RenderMode::Inline,
                Some("--accessibility") => {
                    #[cfg(feature = "linux-accessibility")]
                    { config.accessibility = true; }
                    #[cfg(not(feature = "linux-accessibility"))]
                    return Err("Build the Linux reader with --features linux-accessibility".into());
                }
                Some("--navigation-cache" | "--navigation-cache-read-only") => {
                    config.cache.mode = if arg == "--navigation-cache" {
                        CacheMode::ReadWrite
                    } else {
                        CacheMode::ReadOnly
                    };
                    let path =
                        PathBuf::from(args.next().ok_or("Missing navigation cache directory")?);
                    if !path.is_absolute() {
                        return Err("Navigation cache directory must be an absolute path".into());
                    }
                    config.cache.directory = Some(path);
                }
                Some("--navigation-font-key") => {
                    let key = args
                        .next()
                        .and_then(|key| key.into_string().ok())
                        .ok_or("Missing navigation font key")?;
                    if key.is_empty() || key.len() > 256 {
                        return Err("Invalid navigation font key".into());
                    }
                    config.cache.font_key = Some(key);
                }
                Some("--at-y") => {
                    let raw = args
                        .next()
                        .and_then(|n| n.into_string().ok())
                        .ok_or("Missing layout coordinate")?;
                    let y: f32 = raw.parse().map_err(|_| "Invalid layout coordinate")?;
                    if !(0.0..=1_000_000_000.0).contains(&y) {
                        return Err("Invalid layout coordinate".into());
                    }
                    config.at_y = Some(y);
                }
                Some(arg) if arg.starts_with('-') => {
                    return Err(format!("Unknown reader option {arg}"))
                }
                _ if config.file.is_none() => config.file = Some(PathBuf::from(arg)),
                _ => return Err("Only one Markdown file can be opened at a time".into()),
            }
        }
        if config.cache.mode != CacheMode::Disabled && config.cache.font_key.is_none() {
            return Err(
                "Navigation caching requires --navigation-font-key for the installed fonts".into(),
            );
        }
        Ok(config)
    }
}
