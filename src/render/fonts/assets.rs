//! Decode app fonts privately, using the same byte path for files and buffers.
use super::{
    Candidate, FontSet, Resolved,
    routing::{Selector, script},
};
use crate::{FontConfig, FontConfigError as Error, FontSelector, FontSource};
use skia_safe::{Data, FontMgr, textlayout::TypefaceFontProvider};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
    rc::Rc,
    sync::Arc,
};

const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;
const MAX_CANDIDATES: usize = 256;
const NS: &str = "__jade_private_face_";

struct Asset {
    bytes: Arc<[u8]>,
    digest: [u8; 16],
    face_index: u32,
    alias: String,
}

struct Build {
    provider: TypefaceFontProvider,
    decoder: FontMgr,
    faces: Vec<Asset>,
    loaded: usize,
    fingerprint: md5::Context,
}

pub(super) fn resolve(config: &FontConfig) -> Result<FontSet, Error> {
    let count = [&config.chinese, &config.latin, &config.emoji, &config.code]
        .into_iter()
        .map(Vec::len)
        .fold(0usize, usize::saturating_add);
    let count = config
        .rules
        .iter()
        .fold(count, |total, r| total.saturating_add(r.candidates.len()));
    if count > MAX_CANDIDATES || config.rules.len() > MAX_CANDIDATES {
        return Err(Error::TooManyCandidates);
    }
    let mut work = Build {
        provider: TypefaceFontProvider::new(),
        decoder: FontMgr::new(),
        faces: Vec::new(),
        loaded: 0,
        fingerprint: md5::Context::new(),
    };
    work.fingerprint.consume(b"jade-fonts:v1");
    let locale = config.locale.as_deref().map(language).transpose()?;
    work.field(locale.as_deref().unwrap_or("").as_bytes());
    let chinese = work.chain(0, &config.chinese)?;
    let latin = work.chain(1, &config.latin)?;
    let emoji = work.chain(2, &config.emoji)?;
    let code = work.chain(3, &config.code)?;
    let mut rules = Vec::new();
    for rule in &config.rules {
        let selector = match &rule.selector {
            FontSelector::Language(name) => {
                let value = language(name)?;
                work.field(b"language");
                work.field(value.as_bytes());
                Selector::Language(value)
            }
            FontSelector::Script(tag) => {
                if tag.len() != 4 || !tag.bytes().all(|c| c.is_ascii_alphabetic()) {
                    return Err(Error::InvalidScript(tag.clone()));
                }
                let value = tag.to_ascii_lowercase();
                work.field(b"script");
                work.field(value.as_bytes());
                Selector::Script(script(&value).ok_or_else(|| Error::InvalidScript(tag.clone()))?)
            }
        };
        rules.push((selector, work.chain(4, &rule.candidates)?));
    }
    let persistent_key = config
        .system_font_revision
        .as_deref()
        .filter(|revision| !revision.trim().is_empty())
        .map(|revision| {
            work.field(revision.as_bytes());
            work.fingerprint.clone().finalize().0
        });
    let mut set = FontSet::default();
    if !work.faces.is_empty() {
        set.collection
            .set_asset_font_manager(Some(FontMgr::from(work.provider)));
    }
    set.resolved = Some(Rc::new(Resolved {
        chinese,
        latin,
        emoji,
        code,
        locale,
        rules,
        persistent_key,
    }));
    Ok(set)
}

impl Build {
    fn field(&mut self, value: &[u8]) {
        self.fingerprint.consume((value.len() as u64).to_le_bytes());
        self.fingerprint.consume(value);
    }

    fn chain(&mut self, role: u8, sources: &[FontSource]) -> Result<Vec<Candidate>, Error> {
        self.fingerprint.consume([role]);
        self.fingerprint
            .consume((sources.len() as u64).to_le_bytes());
        sources.iter().map(|source| self.source(source)).collect()
    }

    fn source(&mut self, source: &FontSource) -> Result<Candidate, Error> {
        use FontSource::*;
        match source {
            SystemDefault => {
                self.field(b"system");
                Ok(Candidate::System)
            }
            Family(name) => {
                let name = name.trim();
                if name.is_empty() || name.contains('\0') || name.starts_with(NS) {
                    return Err(Error::InvalidFamily);
                }
                self.field(b"family");
                self.field(name.as_bytes());
                Ok(Candidate::Family(name.to_owned()))
            }
            File { path, face_index } => self.asset(read_font(path)?, *face_index),
            Bytes { data, face_index } => self.asset(Arc::clone(data), *face_index),
        }
    }

    fn asset(&mut self, bytes: Arc<[u8]>, face_index: u32) -> Result<Candidate, Error> {
        let face_count = if bytes.starts_with(b"ttcf") {
            bytes
                .get(8..12)
                .and_then(|v| v.try_into().ok())
                .map(u32::from_be_bytes)
                .ok_or(Error::InvalidFont { face_index })?
        } else {
            1
        };
        if face_index > i32::MAX as u32 || face_index >= face_count {
            return Err(Error::InvalidFaceIndex(face_index));
        }
        if bytes.len() > MAX_SOURCE_BYTES {
            return Err(Error::SourceTooLarge);
        }
        let digest = md5::compute(&bytes);
        self.field(b"asset");
        self.field(&digest.0);
        self.field(&face_index.to_le_bytes());
        self.field(&(bytes.len() as u64).to_le_bytes());
        self.field(&crc32fast::hash(&bytes).to_le_bytes());
        if let Some(face) = self.faces.iter().find(|face| {
            face.digest == digest.0 && face.face_index == face_index && face.bytes == bytes
        }) {
            return Ok(Candidate::Family(face.alias.clone()));
        }
        self.loaded = self.loaded.saturating_add(bytes.len());
        if self.loaded > MAX_TOTAL_BYTES {
            return Err(Error::SourceTooLarge);
        }
        let face = self
            .decoder
            .new_from_data(Data::new_copy(&bytes), Some(face_index))
            .ok_or(Error::InvalidFont { face_index })?;
        // The suffix prevents two different local inputs from sharing a family
        // even if their content digests collide. It never leaves the renderer.
        let alias = format!("{NS}{digest:x}_{face_index}_{}", self.faces.len());
        self.provider.register_typeface(face, Some(alias.as_str()));
        self.faces.push(Asset {
            bytes,
            digest: digest.0,
            face_index,
            alias: alias.clone(),
        });
        Ok(Candidate::Family(alias))
    }
}

fn language(tag: &str) -> Result<String, Error> {
    let tag = tag.trim();
    let valid = tag.len() <= 63
        && tag.split('-').enumerate().all(|(index, part)| {
            !part.is_empty()
                && part.len() <= 8
                && part.bytes().all(|b| {
                    if index == 0 {
                        b.is_ascii_alphabetic()
                    } else {
                        b.is_ascii_alphanumeric()
                    }
                })
        });
    valid
        .then(|| tag.to_ascii_lowercase())
        .ok_or_else(|| Error::InvalidLocale(tag.to_owned()))
}

fn read_font(path: &Path) -> Result<Arc<[u8]>, Error> {
    let fail = |error| Error::ReadFont {
        path: path.into(),
        error,
    };
    let meta = fs::metadata(path).map_err(fail)?;
    if !meta.is_file() {
        return Err(fail(io::Error::new(
            io::ErrorKind::InvalidInput,
            "font source must be a regular file",
        )));
    }
    if meta.len() > MAX_SOURCE_BYTES as u64 {
        return Err(Error::SourceTooLarge);
    }
    let file = File::open(path).map_err(fail)?;
    if !file.metadata().map_err(fail)?.is_file() {
        return Err(fail(io::Error::new(
            io::ErrorKind::InvalidInput,
            "font source must be a regular file",
        )));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_SOURCE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(fail)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(Error::SourceTooLarge);
    }
    Ok(bytes.into())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use skia_safe::FontStyle;

    fn existing_family(style: FontStyle) -> (Arc<[u8]>, u32, String) {
        let face = FontMgr::new()
            .match_family_style("DejaVu Sans", style)
            .expect("Linux font fixture");
        let (data, index) = face
            .to_existing_font_data()
            .expect("fixture must have font bytes");
        (Arc::from(data.as_bytes()), index, face.family_name())
    }

    #[test]
    fn path_and_bytes_decode_the_same_private_face_and_fingerprint() {
        let (data, index, _) = existing_family(FontStyle::normal());
        let path = std::env::temp_dir().join(format!(
            "jade-font-asset-{}-{index}.ttf",
            std::process::id()
        ));
        fs::write(&path, &data).unwrap();
        let mut config = FontConfig {
            locale: Some("zh-Hans".into()),
            latin: vec![FontSource::file_face(&path, index)],
            system_font_revision: Some("test fonts".into()),
            ..FontConfig::default()
        };
        let mut from_path = resolve(&config).unwrap();
        fs::remove_file(&path).unwrap();
        config.latin = vec![FontSource::bytes_face(data, index)];
        let from_bytes = resolve(&config).unwrap();
        let a = from_path.resolved.as_ref().unwrap();
        let b = from_bytes.resolved.as_ref().unwrap();
        assert_eq!(a.latin, b.latin);
        assert_eq!(a.persistent_key, b.persistent_key);
        assert!(a.persistent_key.is_some());
        let Candidate::Family(private) = &a.latin[0] else {
            panic!("missing private face");
        };
        let faces = from_path
            .collection
            .find_typefaces(&[private], FontStyle::normal());
        assert!(faces.iter().any(|f| f.family_name() == "DejaVu Sans"));
        config.locale = Some("zh-Hant".into());
        assert_ne!(
            a.persistent_key,
            resolve(&config).unwrap().resolved.unwrap().persistent_key
        );
    }

    #[test]
    fn different_bytes_from_the_same_nominal_family_have_distinct_faces() {
        let (regular, a, name_a) = existing_family(FontStyle::normal());
        let (bold, b, name_b) = existing_family(FontStyle::bold());
        assert_eq!(name_a, name_b);
        assert_ne!(regular, bold);
        let mut set = resolve(&FontConfig {
            latin: vec![FontSource::bytes_face(regular, a)],
            code: vec![FontSource::bytes_face(bold, b)],
            ..FontConfig::default()
        })
        .unwrap();
        let resolved = set.resolved.as_ref().unwrap();
        let Candidate::Family(a) = &resolved.latin[0] else {
            panic!()
        };
        let Candidate::Family(b) = &resolved.code[0] else {
            panic!()
        };
        assert_ne!(a, b);
        let a = set.collection.find_typefaces(&[a], FontStyle::normal());
        let b = set.collection.find_typefaces(&[b], FontStyle::normal());
        assert_ne!(a[0].unique_id(), b[0].unique_id());
        assert_eq!(a[0].family_name(), b[0].family_name());
        assert!(resolved.persistent_key.is_none());
    }

    #[test]
    fn invalid_font_setup_preserves_the_renderer_snapshot() {
        let (data, index, _) = existing_family(FontStyle::normal());
        let mut config = FontConfig {
            latin: vec![FontSource::bytes_face(data.clone(), index)],
            system_font_revision: Some("revision-one".into()),
            ..FontConfig::default()
        };
        let mut renderer = crate::Renderer::default()
            .with_font_config(&config)
            .unwrap();
        let previous = renderer.font_cache_fingerprint().unwrap();
        config.latin = vec![FontSource::bytes_face(data, u32::MAX)];
        assert!(matches!(
            renderer.set_font_config(&config),
            Err(Error::InvalidFaceIndex(_))
        ));
        config.latin = vec![FontSource::bytes(&b"not a font"[..])];
        assert!(matches!(
            renderer.set_font_config(&config),
            Err(Error::InvalidFont { .. })
        ));
        config.latin = vec![FontSource::file(
            "/nonexistent/jade-font-test/not-installed.ttf",
        )];
        assert!(matches!(
            renderer.set_font_config(&config),
            Err(Error::ReadFont { .. })
        ));
        assert_eq!(renderer.font_cache_fingerprint(), Some(previous));
        assert!(renderer.has_font_config());
        renderer.clear_font_config();
        assert!(!renderer.has_font_config());
        assert_eq!(renderer.font_cache_fingerprint(), None);
    }
}
