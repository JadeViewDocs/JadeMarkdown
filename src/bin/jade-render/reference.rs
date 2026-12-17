//! Local Chromium fixture used only for visual A/B comparisons.
use pulldown_cmark::{html, Options, Parser};

pub fn write(
    markdown: &str,
    width: f32,
    output: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    let mut body = String::new();
    html::push_html(
        &mut body,
        Parser::new_ext(markdown, Options::ENABLE_TASKLISTS),
    );
    let css = r#"
body{background:#191a1c;color:#cdd2da;margin:28px;font:14px/22px "Segoe UI","Microsoft YaHei UI","Segoe UI Emoji",sans-serif}
h1,h2,h3,h4,h5,h6{margin:20px 0 6px} h1:first-child{margin-top:0}
h1{font-size:26px;line-height:36px} h2{font-size:19px;line-height:27px}
h3{font-size:15px;line-height:22px} h4,h5,h6{font-size:13px;line-height:19px}
p,ul,ol,pre{margin:0 0 12px} p:has(+ul),p:has(+ol){margin-bottom:4px}
ul,ol{padding-left:18px} li+li{margin-top:4px}
code{font:12px/18px Consolas,"Microsoft YaHei UI",monospace;background:#222427;padding:0 4px;border-radius:3px}
pre{background:#222427;padding:12px;white-space:pre-wrap;overflow-wrap:anywhere;border-radius:5px} pre code{padding:0}
a{color:inherit} html{scrollbar-width:none}
"#;
    std::fs::write(
        output,
        format!(
            "<!doctype html><meta charset=utf-8><style>{css} body{{width:{}px}}</style>{body}",
            (width - 56.0).max(1.0)
        ),
    )
}
