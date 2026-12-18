//! Temporary build seam until the native crate has a renderer-free feature.
use std::{env, fs, path::PathBuf};

fn main() {
    let native = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../src");
    let editor = native.join("editor");
    let entry = editor.join("mod.rs");
    println!("cargo:rerun-if-changed={}", editor.display());
    println!("cargo:rerun-if-changed={}", native.join("core").display());

    let source = fs::read_to_string(&entry)
        .expect("Read JadeMarkdown editor entry point")
        .replace("\r\n", "\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    // Absolute paths compile the canonical domain files, not a second copy.
    let canonical = editor.canonicalize().unwrap();
    let local = [
        "commands",
        "events",
        "offsets",
        "projection",
        "scroll",
        "source",
        "views",
    ];
    let shared = source
        .strip_prefix(
            "//! Optional Markdown authoring. Original UTF-8 remains the only saved document.\n",
        )
        .expect("JadeMarkdown editor entry changed; review the browser portability boundary");
    let (declarations, body) = shared
        .split_once("\npub use commands::")
        .expect("Editor module boundary changed");
    let body = format!("pub use commands::{body}");
    let expected = concat!(
        "mod commands;\nmod events;\nmod offsets;\nmod presentation;\n",
        "mod projection;\nmod scroll;\nmod source;\nmod views;\n",
        "#[cfg(feature = \"editor-toolbar\")]\npub mod toolbar;\n"
    );
    assert_eq!(
        declarations, expected,
        "New editor dependencies need Web review"
    );
    let body = body.replace("pub use presentation::EditorPresentation;\n", "");
    assert!(
        !body.contains("presentation::"),
        "Review presentation dependency"
    );
    let mut linked = String::new();
    for name in local {
        let path = canonical.join(format!("{name}.rs"));
        linked.push_str(&format!("#[path = {:?}] mod {name};\n", path));
    }
    linked.push_str(&body);
    fs::write(out.join("shared_editor.rs"), linked).unwrap();
}
