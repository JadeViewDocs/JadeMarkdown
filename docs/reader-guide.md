# JadeMarkdown 使用与集成指南

这里保留桌面示例、Rust API、构建开关和渲染线程的具体用法。了解项目和各平台进度，请回到[项目介绍](../README.md)。

## 示例阅读器（Windows）

`examples/reader` 是渲染器的 Windows 示例宿主，不是完整阅读器。

Windows x64 精简发布默认使用 [Skia 精简构建](skia-build.md)：先准备一次缓存，
再执行 `./tools/build-windows-reader.ps1 -SkiaSource $skia`。
普通 Cargo 开发版仍可直接运行：

```powershell
cargo run --release --example reader -- README.md
```

阅读器默认使用 CPU。Windows x64 如需用硬件显卡绘制，可另行构建并明确开启：

```powershell
cargo run --release --features reader-d3d12 --example reader -- --backend=d3d12 README.md
```

同一构建不加参数或指定 `--backend=cpu` 仍使用 CPU。选用 D3D12 时先显示可操作的 CPU 首屏，显卡准备好后再切换。显卡不可用时保留或回到 CPU，并提示原因。
这个开关只改变绘制和显示，Markdown 解析、排版、搜索和命中规则不变。

右侧 **Debug tools** 默认显示，可用 `F12` 隐藏。支持输入缩放百分比、切换主题、自动换行、文字选择、代码工具栏、HTML 渲染和链接下划线，并可调整正文字号或恢复默认。窄窗口优先保留文档空间。


- `Ctrl+O` 打开 Markdown，也支持拖入文件；`Ctrl+F` 搜索，`Enter` / `F3` 跳到下一项。
- 鼠标拖选或双击选词，双击后在同一个词上快速单击选中整段（代码块只选源代码行；右上角 Copy 复制整块），`Ctrl+C` 复制。点击 HTTP(S) 链接时，才交给系统浏览器打开。
- `Ctrl++` / `Ctrl+-` 缩放，`Ctrl+0` 恢复，`Alt+Z` 切换自动换行，`Alt+H` 切换 HTML 渲染。关掉换行后用 `Shift+滚轮` 横向滚动。
- 支持标题、列表、引用、只读任务标记、代码块、表格、分割线、同目录图片和系统字体的彩色 emoji。默认不加载远程图片。

## 示例阅读器（Linux x86_64 / X11）

Linux 示例沿用同一个 Skia 渲染器，以 CPU 绘制，用 winit 和 softbuffer 显示，
不需要 WebView 或显卡。支持 X11 会话（Wayland 桌面需有 XWayland），不包含原生 Wayland 或 D3D12。

准备 Rust（版本见 Cargo.toml）、C/C++ 工具链、FreeType 与 fontconfig 的开发包，
以及 X11、XCB 和 xkbcommon 的运行库。建议安装 Noto CJK 与 Noto Color Emoji 字体。
使用发行版的软件包即可，不需要为示例单独编译 GPU 驱动。

```bash
cargo run --locked --release --example reader -- examples/markdown-preview.md
cargo run --locked --release --bin jade-render -- examples/markdown-preview.md 880 preview.png
```

命令行指定 Markdown 文件，或把文件拖入窗口。可用鼠标滚轮、方向键、Page Up / Page Down
滚动，拖动选择文字，Ctrl++ / Ctrl+- 缩放，Ctrl+0 恢复。窗口改宽按当前阅读位置重排，
可显示本地图片、表格、代码与文档链接；点击 HTTP(S) 链接时由 `xdg-open` 打开。
代码块默认显示语言，未标语言的显示「纯文本」。有可用的 X11 剪贴板时，点 Copy 可复制当前代码块正文，
不含 Markdown 围栏。导出的 PNG 不包含交互按钮。Linux 示例暂不提供 Windows 的工具面板、原生打开对话框或搜索。

默认在后台线程渲染，首屏只排版当前视区，正文出现后可以操作，其余文档分片继续排版。
改变窗口宽度时立即重排当前视区，阅读位置不变；窗口稳定后再补足离屏坐标。
使用 `--no-render-thread` 可以切换到同步模式。

坐标热缓存默认关闭。需要加快大文档在指定位置重新打开时，可传
`--navigation-cache <绝对目录> --navigation-font-key <字体版本> --at-y <文档坐标>`；
用 `--navigation-cache-read-only` 只读。只保存坐标，而且在后台读写，不会缓存文本或图片；
图片文档不参与。字体或回退配置变化时请更新字体版本。`--at-y` 是排版坐标，不是行号，
并且不会自动保存阅读位置。详见 [坐标缓存](navigation-cache.md)。

## 嵌入 Rust 宿主

```rust
use jade_markdown::{ReaderDocument, Renderer, Theme};

let document = ReaderDocument::parse("# Title\n\nNative **Markdown**");
let renderer = Renderer::default();
let mut theme = Theme::dark();
theme.wrap = true;
theme.selection.enabled = false;

let layout = renderer.layout_reader(&document, None, 605.0, &theme);
// layout.paint(canvas, scroll_y..scroll_y + viewport_height, &theme);
let scroll_width = layout.content_width();
```

模块负责排版、测量、绘制、选区和链接命中。宿主决定窗口、滚动条、DPI 和怎么处理链接。宽度或布局配置改变时重新排版；滚动时复用布局。

## 文档大纲与跳转

`ReaderDocument::parse` 返回后即可通过 `outline()` 枚举标题，无须等首屏、后台排版或开启无障碍。每项包含原始 1–6 级标题、用于展示的文字和文档内的 `HeadingId`。重复标题不会合并，HTML 标题遵守 `ParseOptions::html`；只有能确认来源时才提供 UTF-8 半开字节范围。基本 `Document` 提供相同查询。

```rust
use jade_markdown::{ReaderDocument, Renderer, Theme};

let document = ReaderDocument::parse("# 开始\n\n### 配置");
let headings: Vec<_> = document.outline().collect();
// 点击「配置」后：宿主取得目标，排版引擎不操作窗口或滚动条。
let target = document.heading_anchor(headings[1].id).unwrap();
let layout = Renderer::default().layout_reader(&document, None, 480., &Theme::light());
let target_y = layout.viewport_offset(target, 0).unwrap();
// 宿主把自身的 scroll_y 滚到 target_y，并裁到可滚动范围。
```

同一份已解析文档的 ID 可在宽度变化后继续用；重新加载或编辑解析后，宿主应带上文档代数并丢弃旧目录。渐进排版用 `measured_viewport_offset` 判断当前是否已有目标几何，没有时保留跳转意图，让普通布局任务继续推进。使用后台解析时，在解析任务完成后发布新目录，不把 `Rendered` 当作解析完成事件。

## 事件与通知

用 `Renderer::with_event_handler` 注册回调后，`Layout` 的点击命中、布局通知和宿主主动通知都会走同一个回调：

```rust
use jade_markdown::{Event, NoticeStatus, ReaderDocument, Renderer, Theme};

let renderer = Renderer::default().with_event_handler(|event| match event {
    Event::LinkClick { url, .. } => { /* 打开链接 */ }
    Event::ImageClick { index, .. } => { /* 选中或复制图片 */ }
    Event::CodeCopy { text, .. } => { /* 写剪贴板 */ }
    Event::TaskClick { checked, .. } => { /* 处理任务项 */ }
    Event::Notice { status, message } => { /* 显示成功、失败或错误信息 */ }
});
let layout = renderer.layout_reader(&ReaderDocument::parse("# Hi"), None, 605.0, &Theme::dark());
if let Some(event) = layout.click([40.0, 40.0]) {
    // 事件已同时派发给回调；这里也可直接处理返回值。
}
layout.notify(NoticeStatus::Success, "Copied text");
```

- 操作事件：`LinkClick`（Markdown 与 HTML 超链接）、`ImageClick`、`CodeCopy`、`TaskClick`。
- 渲染通知：`RenderStarted`、`Rendered`、`RenderFailed`、`RenderError`、`ImageLoaded`、`ImageLoadFailed`、`HighlightUpdated`（可视区代码块后台高亮完成，可重绘），以及宿主主动发送的 `Notice`。
- 可视区渐进渲染：`layout_reader` 先按纯色完成排版；`Layout::paint_overlays` 只同步绘制可视区，并把可见代码块的语法高亮交给后台线程，完成后通过 `HighlightUpdated` 通知宿主重绘。滑出可视区的高亮结果留在有界缓存（最近 48 块）中不参与绘制；高亮片段全局缓存最多 128 项，原文和颜色区间共用 2 MiB 预算，改宽后仍可复用。后台排队和待接收的结果也分别限额，旧布局释放时取消其请求；`Layout::paint` 仍保证同步完整着色。
- 点击命中按图片、链接、任务标记的顺序判断；`Layout::click` 返回事件并回调一次。
- 宿主点击代码块复制按钮时，用 `CodeBlock::copy_event()` 构造 `CodeCopy` 并通过 `layout.emit(...)` 派发。
- 示例阅读器完全通过事件处理链接点击、图片选择、代码复制和状态栏通知。

- [架构与依赖](architecture.md)
- [Windows 精简版 Skia 构建](skia-build.md)
- [字体、选区、链接和表格配置](style.md)
- [语法范围](markdown-profile.md)
- [开发与验收](../tests/README.md)
- [Rust crate 发行](publishing.md)

尚未发布到 crates.io。

## Optional syntax highlighting

Code block syntax highlighting is enabled by default through the `syntax`
Cargo feature, so `cargo run --example reader -- README.md` highlights fenced
code. Developers who do not need it can disable the feature with
`cargo build --no-default-features --features upstream-cache` (or
`--no-default-features` when using a custom Skia cache). In that build syntect
is not compiled and adds no dependency or artifact size. To enable it again in
a build that starts from `--no-default-features`, add `--features syntax`.

Highlighting uses syntect with grammars and optional themes from Two Face. By
default code tokens use a built-in semantic palette modeled on desktop IDEs
(keywords violet, variables warm gold, types cyan, functions orange, strings
green; a separate palette is used on light backgrounds). The fence language
(`rust`, `ts`, `python`, `bash`, `json`, `html`, `toml`, etc.) selects the
grammar; unknown languages stay in the normal code color. `Theme::syntax_theme`
can also set a Two Face theme name (for example `Monokai Extended`).

## Optional SVG export

SVG export is off by default. Developers can enable it with
cargo build --features svg-export, then use the CLI:
cargo run --features svg-export --bin jade-render -- input.md 720 output.svg.

Rust callers use Layout::export_svg(&theme, SvgExportOptions::default()),
which returns skia_safe::Data; use as_bytes() to save or send it. The
default turns text into vector outlines. Set text_as_paths to false to
request SVG text elements instead. Local images are embedded, and host
toolbars, selection paint, and input are not exported. This uses Skia's
SVG writer, not the separate SVG image/DOM decoder.

Use the stock cache or the Windows cache that still has the SVG writer
when svg-export is enabled. The reader-only archive produced by
tools/trim-svg-export.ps1 deliberately omits that native code and is
only for builds without svg-export.

In SVG export, a paragraph or table cell that uses color emoji is embedded
as a transparent raster tile so its colors survive in SVG readers.
Ordinary text stays vector (or editable text when text_as_paths is false).

### 渲染线程

需要保持界面响应时，用 `RenderExecutor` 提交布局和绘制任务。
`RenderMode::default()` 使用后台线程；用 `RenderExecutor::with_mode(RenderMode::Inline)` 可切回同步模式。
现有 `Renderer::layout_reader` 保持同步，适合原来的调用方式。
Skia 布局留在创建它的线程；宿主可以接收尺寸、像素或其他可跨线程传递的结果。

```rust
use jade_markdown::{ReaderDocument, RenderExecutor, Theme};

let mut worker = RenderExecutor::new()?;
let result = worker.request(|renderer, _| {
    let document = ReaderDocument::parse("# Hello");
    renderer.layout_reader(&document, None, 600.0, &Theme::dark()).size()
})?;
// GUI 在后续事件中用 result.try_recv()，不要在窗口线程调用 recv()。
# Ok::<(), std::io::Error>(())
```

需要跨任务复用 `Layout` 时，用 `RenderExecutor::with_state` 在渲染线程上初始化并保留状态。
Windows 示例默认启用后台线程；传 `--no-render-thread` 可对照同步模式。
