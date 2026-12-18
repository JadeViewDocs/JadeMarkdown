fn main() {
    println!("cargo:rerun-if-changed=emoji-library.js");
    if std::env::var_os("CARGO_FEATURE_WEB_SYSTEM_EMOJI").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("emscripten")
    {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("emoji-library.js");
        println!("cargo:rustc-link-arg=--js-library");
        println!("cargo:rustc-link-arg={}", source.display());
    }
}
