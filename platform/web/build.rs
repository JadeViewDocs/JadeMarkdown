//! Temporary build seam until the native crate has a renderer-free feature.
use std::{env, fs, path::PathBuf};

fn main() {
    let native = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../src");
    let editor = native.join("editor");
    let entry = editor.join("mod.rs");
    println!("cargo:rerun-if-changed={}", editor.display());
    println!("cargo:rerun-if-changed={}", native.join("core").display());
    println!(
        "cargo:rerun-if-changed={}",
        native.join("search.rs").display()
    );

    let source = fs::read_to_string(&entry)
        .expect("Read JadeMarkdown editor entry point")
        .replace("\r\n", "\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    // Absolute paths compile the canonical domain files, not a second copy.
    let canonical = editor.canonicalize().unwrap();
    let local = [
        "clipboard",
        "command_state",
        "commands",
        "events",
        "execute_command",
        "find",
        "history",
        "offsets",
        "projection",
        "scroll",
        "source",
        "task",
        "targets",
        "views",
    ];
    const TOOLBAR: &str = "#[cfg(feature = \"editor-toolbar\")]\npub mod toolbar;\n";
    let (declarations, body) = source
        .split_once("\npub use clipboard::")
        .expect("Editor module boundary changed");
    let body = format!("pub use clipboard::{body}");
    let declarations = declarations.replace(TOOLBAR, "");
    let mut declarations = declarations
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//!"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    declarations.sort_unstable();
    let mut expected = local
        .iter()
        .map(|name| format!("mod {name};"))
        .collect::<Vec<_>>();
    expected.extend([
        "pub mod context_menu;".into(),
        "mod presentation;".into(),
        "mod scrollbar;".into(),
    ]);
    expected.sort_unstable();
    assert_eq!(
        declarations, expected,
        "New editor dependencies need Web review"
    );
    let body = body
        .lines()
        .filter(|line| {
            !line.starts_with("pub use presentation::") && !line.starts_with("pub use scrollbar::")
        })
        .collect::<Vec<_>>()
        .join("\n");
    for renderer_module in [
        "context_menu::",
        "presentation::",
        "scrollbar::",
        "toolbar::",
    ] {
        assert!(
            !body.contains(renderer_module),
            "Review {renderer_module} dependency"
        );
    }
    let mut linked = String::new();
    for name in local {
        let path = canonical.join(format!("{name}.rs"));
        linked.push_str(&format!("#[path = {:?}] mod {name};\n", path));
    }
    linked.push_str(&body);
    fs::write(out.join("shared_editor.rs"), linked).unwrap();
}
