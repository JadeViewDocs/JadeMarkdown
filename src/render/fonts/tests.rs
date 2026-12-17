//! Renderer integration with real fonts when the test host has them.
use crate::{FontConfig, FontRule, FontSource, ReaderDocument, Renderer, Theme};
use skia_safe::{textlayout::Paragraph, FontMgr, FontStyle};
use std::{sync::Arc, time::Duration};

const SANS: &str = "DejaVu Sans";
const MONO: &str = "DejaVu Sans Mono";
const SC: &str = "Noto Sans CJK SC";
const JP: &str = "Noto Sans CJK JP";
const EMOJI: &str = "Noto Color Emoji";

fn from_family(name: &str) -> Vec<FontSource> {
    vec![FontSource::family(name)]
}

fn has_families(names: &[&str]) -> bool {
    let installed = FontMgr::new();
    names.iter().all(|name| {
        let found = installed
            .match_family_style(name, FontStyle::normal())
            .is_some_and(|f| f.family_name() == *name);
        if !found {
            eprintln!("Font test requires {name} on this host");
        }
        found
    })
}

fn family_at(paragraph: &Paragraph, source: &str, piece: &str) -> String {
    paragraph
        .get_font_at(source.find(piece).unwrap())
        .typeface()
        .family_name()
}

fn mixed(locale: &str) -> FontConfig {
    FontConfig {
        chinese: from_family(SC),
        latin: from_family(SANS),
        emoji: from_family(EMOJI),
        code: from_family(MONO),
        locale: Some(locale.into()),
        rules: vec![
            FontRule::language("ja", from_family(JP)),
            FontRule::script("Deva", from_family("Noto Sans Devanagari")),
        ],
        ..FontConfig::default()
    }
}

#[test]
fn actual_mixed_paragraph_uses_script_and_locale_in_one_layout() {
    if !has_families(&[SANS, SC, JP, EMOJI, "Noto Sans Devanagari"]) {
        return;
    }
    let source = "ABC café 日本 汉字 हिन्दी 👩🏽‍💻";
    let doc = ReaderDocument::parse(source);
    for (locale, han) in [("zh-Hans", SC), ("ja-JP", JP)] {
        let renderer = Renderer::default()
            .with_font_config(&mixed(locale))
            .unwrap();
        let theme = Theme::dark();
        let layout = renderer.layout_reader(&doc, None, 760.0, &theme);
        let content = layout.blocks[0].content.as_ref().unwrap();
        assert_eq!(content.plain.as_ref(), source);
        content.with_text(|p| {
            assert_eq!(family_at(p, source, "café"), SANS);
            assert_eq!(family_at(p, source, "日本"), han);
            assert_eq!(family_at(p, source, "हिन्दी"), "Noto Sans Devanagari");
            assert_eq!(family_at(p, source, "👩🏽‍💻"), EMOJI);
        });
        let hit = &layout.find("👩🏽‍💻")[0];
        let [bounds] = layout.match_rects(hit).try_into().unwrap();
        assert!(bounds.width() > 0.0);
        assert_eq!(layout.selected_text(hit.from, hit.to), "👩🏽‍💻");
    }
}

#[test]
fn color_emoji_fonts_shape_complete_clusters_and_text_vs_stays_text() {
    if !has_families(&[SANS, EMOJI]) {
        return;
    }
    let renderer = Renderer::default().with_font_config(&mixed("en")).unwrap();
    let theme = Theme::dark();
    for sample in ["✈️", "🇨🇳", "👩🏽‍💻", "❤️", "1️⃣"] {
        let layout = renderer.layout_reader(&ReaderDocument::parse(sample), None, 500.0, &theme);
        let content = layout.blocks[0].content.as_ref().unwrap();
        content.with_text(|p| {
            assert_eq!(family_at(p, sample, sample), EMOJI, "{sample}");
            let cluster = p.get_glyph_cluster_at(0).unwrap();
            assert_eq!(cluster.text_range.start, 0, "{sample}");
            assert_eq!(cluster.text_range.end, sample.len(), "{sample}");
            assert!(cluster.bounds.width() > 0.0);
        });
    }
    let source = "A ✈︎ 1 # *";
    let layout = renderer.layout_reader(&ReaderDocument::parse(source), None, 500.0, &theme);
    layout.blocks[0].content.as_ref().unwrap().with_text(|p| {
        assert_eq!(family_at(p, source, "✈︎"), SANS);
        assert_eq!(family_at(p, source, "1"), SANS);
        assert_eq!(family_at(p, source, "#"), SANS);
    });
}

#[cfg(feature = "syntax")]
#[test]
fn code_color_completion_preserves_font_geometry_and_copy() {
    if !has_families(&[SANS, MONO, SC, EMOJI]) {
        return;
    }
    let script = "print(\"你好 café 👩🏽‍💻\")";
    let doc = ReaderDocument::parse(&format!("```python\n{script}\n```"));
    let renderer = Renderer::default()
        .with_font_config(&mixed("zh-Hans"))
        .unwrap();
    let mut theme = Theme::dark();
    theme.code_title.enabled = true;
    let layout = renderer.layout_reader(&doc, None, 235.0, &theme);
    let blk = &layout.blocks[0];
    let before = blk.content.as_ref().unwrap();
    let sample = |c: &super::super::paragraph::Content| {
        c.with_text(|p| {
            let families = ["print", "你好", "café", "👩🏽‍💻"].map(|part| family_at(p, script, part));
            (p.height(), p.max_intrinsic_width(), families)
        })
    };
    let uncolored = sample(before);
    assert_eq!(uncolored.2, [MONO, SC, MONO, EMOJI]);
    let hit = &layout.find(script)[0];
    let rects: Vec<_> = before.rects(0..script.encode_utf16().count()).collect();
    assert_eq!(layout.selected_text(hit.from, hit.to), script);
    assert_eq!(doc.code_source(0).unwrap(), format!("{script}\n"));
    layout.prepare_visible_sync(0.0..layout.content_bottom(), &theme);
    let viewport = layout.viewport.borrow();
    let after = viewport.cache.get(&0).expect("real syntax spans applied");
    assert_eq!(sample(after), uncolored);
    assert_eq!(
        after
            .rects(0..script.encode_utf16().count())
            .collect::<Vec<_>>(),
        rects
    );
    assert_eq!(after.plain.as_ref(), script);
    let (title, _) = blk.title.as_deref().unwrap();
    title.with_text(|p| assert_eq!(family_at(p, &title.plain, &title.plain), MONO));
}

#[test]
fn changing_fonts_does_not_reuse_geometry_or_change_inflight_passes() {
    if !has_families(&[SANS, MONO]) {
        return;
    }
    let theme = Theme::dark();
    let source = "iiiiiiiii";
    let doc = Arc::new(ReaderDocument::parse(source));
    let mut renderer = Renderer::default()
        .with_font_config(&FontConfig {
            latin: from_family(SANS),
            ..FontConfig::default()
        })
        .unwrap();
    let mut old_job = renderer.start_layout_job(Arc::clone(&doc), None, 300.0, theme.clone());
    let old = renderer
        .advance_layout_job(&mut old_job, Duration::from_secs(1))
        .unwrap();
    assert!(renderer.start_reflow_job(&old, 230.0).is_some());
    let mut pending = renderer.start_window_layout(Arc::clone(&doc), None, 300.0, theme.clone(), 0);
    let mut pending_all = renderer.start_layout_job(Arc::clone(&doc), None, 300.0, theme.clone());

    renderer
        .set_font_config(&FontConfig {
            latin: from_family(MONO),
            ..FontConfig::default()
        })
        .unwrap();
    assert!(renderer.start_reflow_job(&old, 230.0).is_none());
    assert!(renderer.advance_window(&mut pending, Duration::from_secs(1), |_| false));
    let old_late = renderer
        .advance_layout_job(&mut pending_all, Duration::from_secs(1))
        .unwrap();
    let new_layout = renderer.layout_reader(&doc, None, 300.0, &theme);
    let family = |l: &crate::Layout| {
        l.blocks[0]
            .content
            .as_ref()
            .unwrap()
            .with_text(|p| family_at(p, source, source))
    };
    for old in [&old, &old_late, pending.measured()] {
        assert_eq!(family(old), SANS);
    }
    assert_eq!(family(&new_layout), MONO);
    assert_ne!(
        old.blocks[0].content.as_ref().unwrap().intrinsic_width(),
        new_layout.blocks[0]
            .content
            .as_ref()
            .unwrap()
            .intrinsic_width(),
    );
}

#[test]
fn explicit_collection_indices_select_the_correct_han_face() {
    if !has_families(&[SC, JP]) {
        return;
    }
    let manager = FontMgr::new();
    let (sc, i) = manager
        .match_family_style(SC, FontStyle::normal())
        .and_then(|face| face.to_existing_font_data())
        .unwrap();
    let (jp, j) = manager
        .match_family_style(JP, FontStyle::normal())
        .and_then(|face| face.to_existing_font_data())
        .unwrap();
    if !sc.as_bytes().starts_with(b"ttcf") || sc.as_bytes() != jp.as_bytes() || i == j {
        eprintln!("Font test requires SC and JP to be different faces in the same collection");
        return;
    }
    let bytes: Arc<[u8]> = Arc::from(sc.as_bytes());
    let make = |index| FontConfig {
        chinese: vec![FontSource::bytes_face(Arc::clone(&bytes), index)],
        ..FontConfig::default()
    };
    let theme = Theme::dark();
    for (index, family) in [(i, SC), (j, JP)] {
        let renderer = Renderer::default().with_font_config(&make(index)).unwrap();
        let layout = renderer.layout_reader(&ReaderDocument::parse("漢"), None, 450.0, &theme);
        layout.blocks[0].content.as_ref().unwrap().with_text(|p| {
            assert_eq!(family_at(p, "漢", "漢"), family);
        });
    }
}
