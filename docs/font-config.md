# 配置渲染器字体

不配置时继续使用主题字体和系统回退。需要定制时，直接把系统字体名、
字体文件或内存字节交给渲染器，不用先注册 ID，也不会改动系统字体。

~~~rust
use jade_markdown::{FontConfig, FontRule, FontSource, Renderer};

let config = FontConfig {
    locale: Some("zh-Hans".into()),
    chinese: vec![
        FontSource::file("assets/NotoSansCJKsc-Regular.otf"),
        FontSource::system_default(),
    ],
    latin: vec![FontSource::family("Inter")],
    emoji: vec![FontSource::system_default()],
    code: vec![FontSource::family("JetBrains Mono")],
    rules: vec![
        FontRule::language("ja", vec![FontSource::family("Noto Sans CJK JP")]),
        FontRule::script("Arab", vec![FontSource::family("Noto Sans Arabic")]),
    ],
    ..FontConfig::default()
};

let renderer = Renderer::default().with_font_config(&config)?;
~~~

- `file` 和 `bytes` 默认选第 0 个 face。字体集合用 `file_face(path, index)` 或
  `bytes_face(data, index)`；索引从 0 开始。内存数据可用 `Arc<[u8]>`。
  路径由 Rust 宿主选择，相对于进程工作目录；Markdown 不能指定字体文件。
- 列表按先后尝试。未安装的系统字体和未覆盖的字形继续回退。`SystemDefault`
  放在前面时先尝试平台默认字体，未覆盖的字形仍可用后面的候选。
- Emoji 序列用 `emoji`。代码里的拉丁字母和 ASCII 符号用 `code`，中文和
  Emoji 仍能用各自的字体。正文优先匹配语言、书写系统，再到中文/拉丁设置和主题。
  语言按文档标签选最长匹配；汉字本身不能分辨简繁、日语或韩语。日语/韩语文档
  不会只因含汉字就套用中文设置。仅替换一种文字时可用 `Arab`、`Deva` 等脚本规则。
- 不修改原文、选字和复制位置，也不改变现有双向文字规则。Emoji 是否合字或彩色
  取决于实际字体和平台。主题继续负责字号、粗体、行距和颜色；单个字库只提供
  它包含的字形和字重。

`Renderer::set_font_config(&config)` 成功后，用同一份 `ReaderDocument` 新建排版。
已有排版和在途任务保留原字体；新字体不会复用旧字体的宽度排版结果。
读文件或解析失败时保留原配置。`clear_font_config()` 恢复原模式。
后台渲染可用 `RenderExecutor::configure_fonts(Some(config))` 在渲染线程配置，
通过返回的接收器读取结果；传 `None` 清除。

使用磁盘坐标缓存时，提供可信的 `system_font_revision`（系统字体和回退规则版本），
将 `Renderer::font_cache_fingerprint()` 与主题、渲染器版本、缩放等合并为宿主环境指纹。
设置了字体但没有可靠指纹时，不读写该配置的磁盘坐标缓存。这个指纹不是安全校验。
