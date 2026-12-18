//! The reader owns cache configuration, stable-width scheduling and acceptance.
use super::{
    cache_worker::{Reply, Work, Worker},
    document::Revision,
    perf, Reader,
};
use jade_markdown::{
    file_cache::{CacheKey, CacheMode, FileCache},
    navigation::NavigationIndex,
};
use std::{io, path::PathBuf};

#[derive(Default)]
pub(super) struct Options {
    pub directory: Option<PathBuf>,
    pub mode: CacheMode,
    pub font_key: Option<String>,
}

pub(super) struct Session {
    store: FileCache,
    worker: Worker,
    font_key: String,
    request: Option<Request>,
}

struct Request {
    revision: Revision,
    width: f32,
    factor: f32,
    serial: u64,
    blocks: usize,
    state: State,
}

enum State {
    Reading,
    Ready(CacheKey),
    Writing,
    Done,
}

impl Session {
    pub(super) fn new(
        options: Options,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Option<Self>> {
        if options.mode == CacheMode::Disabled || options.directory.is_none() {
            return Ok(None);
        }
        let Some(font_key) = options.font_key.filter(|key| !key.is_empty()) else {
            perf::record(
                "navigation_cache",
                format_args!("skip=unknown_font_environment"),
            );
            return Ok(None);
        };
        let store = FileCache::default();
        let configured = store.set_directory(options.directory).and_then(|()| {
            store.set_mode(options.mode);
            Worker::new(wake)
        });
        match configured {
            Ok(worker) => Ok(Some(Self {
                store,
                worker,
                font_key,
                request: None,
            })),
            Err(err) => {
                perf::record(
                    "navigation_cache",
                    format_args!("skip=configuration_error kind={:?}", err.kind()),
                );
                Ok(None)
            }
        }
    }

    pub(super) fn cancel(&mut self) {
        self.worker.cancel();
        self.request = None;
    }

    pub(super) fn idle(&self) -> bool {
        self.request
            .as_ref()
            .is_none_or(|request| matches!(request.state, State::Done))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.store.set_mode(CacheMode::Disabled);
    }
}

impl Reader {
    pub(super) fn start_navigation_cache(&mut self, width: f32) {
        if self.cache.is_none() || self.file.is_none() {
            return;
        }
        let factor = self.factor();
        let revision = self.revision;
        if self.cache.as_ref().is_some_and(|cache| {
            cache
                .request
                .as_ref()
                .is_some_and(|r| r.revision == revision && r.width == width && r.factor == factor)
        }) {
            return;
        }
        let blocks = self.document().navigation_block_count();
        let cache = self.cache.as_mut().unwrap();
        let mut request = Request {
            revision,
            width,
            factor,
            serial: 0,
            blocks: blocks.unwrap_or(0),
            state: State::Done,
        };
        if let (Some(_), Some(ticket)) = (blocks, cache.store.ticket()) {
            // Bump this epoch whenever the reader's geometry contract changes.
            let dpi = self
                .native
                .as_ref()
                .map_or(1.0, |n| n.window.scale_factor());
            let settings =
                environment_key(dpi, self.zoom, &cache.font_key, self.options, &self.theme);
            request.serial = cache.worker.submit(
                ticket,
                Work::Read {
                    source: self.source.clone(),
                    environment: settings,
                    width: width.clamp(96.0, 8192.0),
                },
            );
            request.state = State::Reading;
        } else {
            cache.worker.cancel();
            perf::record(
                "navigation_cache",
                format_args!("skip=external_geometry_or_size"),
            );
        }
        cache.request = Some(request);
        self.write_navigation_cache();
    }

    pub(super) fn poll_navigation_cache(&mut self) -> Option<NavigationIndex> {
        let (serial, reply) = self.cache.as_ref()?.worker.take()?;
        let width = self.viewport()[0];
        let factor = self.factor();
        let cache = self.cache.as_mut()?;
        let request = cache.request.as_mut().filter(|r| r.serial == serial)?;
        if request.revision != self.revision || request.width != width || request.factor != factor {
            request.state = State::Done;
            return None;
        }
        match reply {
            Reply::Read(key, data) => {
                let data = match data {
                    Ok(Some(index)) if request.blocks == index.len() => {
                        perf::record(
                            "navigation_cache",
                            format_args!("read=hit blocks={}", index.len()),
                        );
                        Some(index)
                    }
                    Ok(Some(_)) => {
                        perf::record(
                            "navigation_cache",
                            format_args!("read=mismatch block_count"),
                        );
                        None
                    }
                    Ok(None) => {
                        perf::record(
                            "navigation_cache",
                            format_args!(
                                "read={}",
                                if key.is_some() {
                                    "miss"
                                } else {
                                    "no_fingerprint"
                                }
                            ),
                        );
                        None
                    }
                    Err(err) => {
                        perf::record(
                            "navigation_cache",
                            format_args!("read=miss kind={:?}", err.kind()),
                        );
                        None
                    }
                };
                request.state = match (key, cache.store.ticket()) {
                    (Some(key), Some(ticket)) if ticket.mode() == CacheMode::ReadWrite => {
                        State::Ready(key)
                    }
                    _ => State::Done,
                };
                self.write_navigation_cache();
                data
            }
            Reply::Write(result) => {
                request.state = State::Done;
                match result {
                    Ok(written) => {
                        perf::record("navigation_cache", format_args!("written={written}"))
                    }
                    Err(err) => perf::record(
                        "navigation_cache",
                        format_args!("write=skipped kind={:?}", err.kind()),
                    ),
                }
                None
            }
        }
    }

    pub(super) fn write_navigation_cache(&mut self) {
        if !self.layout_final {
            return;
        }
        let Some(cache) = self.cache.as_mut() else {
            return;
        };
        let Some(request) = cache.request.as_mut() else {
            return;
        };
        let State::Ready(key) = request.state else {
            return;
        };
        if request.revision != self.revision || request.width != self.layout_width {
            return;
        }
        let coords = self
            .layout
            .as_ref()
            .and_then(|layout| layout.navigation_index());
        match (cache.store.ticket(), coords) {
            (Some(ticket), Some(index)) if ticket.mode() == CacheMode::ReadWrite => {
                request.serial = cache.worker.submit(ticket, Work::Write { key, index });
                request.state = State::Writing;
            }
            _ => request.state = State::Done,
        }
    }
}

fn environment_key(
    dpi: f64,
    zoom: f32,
    fonts: &str,
    options: jade_markdown::ParseOptions,
    theme: &jade_markdown::Theme,
) -> String {
    format!(
        "win-reader-nav-v1/jade:{}/skia:0.159/arch:{}/html:{}/dpi:{:016x}/zoom:{:08x}/font:{fonts:?}/theme:{theme:?}",
        env!("CARGO_PKG_VERSION"), std::env::consts::ARCH, options.html, dpi.to_bits(), zoom.to_bits(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use jade_markdown::{ParseOptions, Theme};

    #[test]
    fn environment_key_changes_for_dpi_font_versions_and_layout_settings() {
        let theme = Theme::dark();
        let options = ParseOptions::default();
        let original = environment_key(1.0, 1.0, "font-set-v1", options, &theme);
        assert_ne!(
            original,
            environment_key(1.25, 1.0, "font-set-v1", options, &theme)
        );
        assert_ne!(
            original,
            environment_key(1.0, 1.25, "font-set-v1", options, &theme)
        );
        assert_ne!(
            original,
            environment_key(1.0, 1.0, "font-set-v2", options, &theme)
        );
        assert_ne!(
            original,
            environment_key(
                1.0,
                1.0,
                "font-set-v1",
                ParseOptions { html: false },
                &theme
            )
        );
        let mut bigger = theme.clone();
        bigger.body.size += 1.0;
        assert_ne!(
            original,
            environment_key(1.0, 1.0, "font-set-v1", options, &bigger)
        );
        let mut heavier = theme.clone();
        heavier.body_weight += 100;
        assert_ne!(
            original,
            environment_key(1.0, 1.0, "font-set-v1", options, &heavier)
        );
    }
}
