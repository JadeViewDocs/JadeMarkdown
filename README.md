<p align="center">
  <img src="docs/assets/jademarkdown-banner.svg" alt="JadeMarkdown 横幅：Windows、Linux、Android、HarmonyOS 和 Apple（macOS、iOS、iPadOS）的平台标识围绕 JadeMarkdown" width="100%">
</p>

<h1 align="center">JadeMarkdown</h1>

<p align="center"><strong>同一份 Markdown，一套渲染核心，各平台一致呈现。</strong></p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-395aec" alt="MIT 许可证"></a>
  <a href="docs/developer-sdk.md"><img src="https://img.shields.io/badge/SDK-开发者指南-b93663" alt="开发者 SDK 指南"></a>
</p>

<p align="center"><strong>简体中文</strong> · <a href="README.en.md" lang="en">English</a></p>

<p align="center">
  <a href="#快速上手">快速上手</a> ·
  <a href="#平台验证">平台验证</a> ·
  <a href="docs/reader-guide.md">使用与集成</a> ·
  <a href="docs/developer-sdk.md">开发者 SDK</a>
</p>

JadeMarkdown 是面向应用开发者的**原生 Markdown 渲染库**。它以 Rust 和 Skia 共用一套排版与绘制逻辑，让同一份 Markdown 在各平台保持一致的布局与样式，不依赖浏览器或 WebView。可嵌入笔记、文档阅读器、开发工具或知识库，提供可读、可查找、可选取和复制的 Markdown 正文。

## 核心特性

- **一套核心，多平台复用。** 标题、表格、列表、引用、代码和图片使用同一套解析与排版规则。使用相同主题、字体和视口宽度时，目标是保持布局和样式一致；系统字体、Emoji 和抗锯齿仍可能有差异。
- **大文档先读眼前。** 优先布局当前视口，后续排版和语法高亮可在后台完成；窗口改宽时按原文位置保留阅读锚点。
- **正文直接接入系统无障碍。** 标题、段落、链接、图片替代文字和表格共享同一份文档语义；系统读屏按需读取正文和坐标，无须宿主另建一份正文。适配和实测范围见下表。
- **渲染器处理文档，宿主掌控界面。** 可配置字体、主题、间距、选区与代码工具栏；渲染器负责命中、选区和文档事件，宿主负责窗口、链接打开和图片预览。

## 快速上手

在 Windows 或 Linux 上，安装 Rust（最低 1.89）和对应的[平台构建依赖](docs/reader-guide.md)，再从源码运行桌面示例：

```sh
git clone https://github.com/JadeViewDocs/JadeMarkdown.git
cd JadeMarkdown
cargo run --locked --release --example reader -- examples/markdown-preview.md
```

[预览文档](examples/markdown-preview.md)包含中英文、Emoji、表格、图片和代码块。Linux 示例需要 X11 或 XWayland；构建选项和平台限制见[使用与集成指南](docs/reader-guide.md)。

如需嵌入 Rust 应用，在宿主的 `Cargo.toml` 中引用本地源码：

```toml
[dependencies]
jade-markdown = { path = "../JadeMarkdown" }
```

```rust
use jade_markdown::{ReaderDocument, Renderer, Theme};

let document = ReaderDocument::parse("# Hello\n\n这是应用里的 Markdown 正文。");
let renderer = Renderer::default();
let theme = Theme::light();
let layout = renderer.layout_reader(&document, None, 680.0, &theme);
// 把 layout 绘制到宿主画布，并将输入交给渲染器处理。
```

目前从源码集成，尚未发布到 crates.io。Windows C/C++、Android、HarmonyOS 和 Apple 的接入方法见[开发者 SDK 指南](docs/developer-sdk.md)。HarmonyOS 示例可在 DevEco Studio 中打开 [examples/harmony](examples/harmony/README.md)。

## 平台验证

| 平台 | 完整验证 | 系统无障碍 |
| --- | :---: | :---: |
| Windows | ✅ | ✅ |
| Linux | ◐ | ✅ |
| Android | ◐ | ✅ |
| HarmonyOS 手机与折叠屏 | ✅ | ✅ |
| HarmonyOS 平板 | ✅ | ✅ |
| HarmonyOS PC | ✅ | ✅* |
| macOS | ○ | ○ |
| iOS / iPadOS | ○ | ○ |

✅ 已验证　◐ 部分验证　○ 未验证。

- **Android：** TalkBack 已验证，但不等于整个平台都已完成验证。
- **macOS、iOS / iPadOS：** 已有 Swift 接入与 SDK 构建配置，完整平台验证及 VoiceOver 实测尚未确认。
- **HarmonyOS PC：** 已验证系统支持的无障碍功能；鸿蒙电脑目前不支持屏幕朗读，见[华为说明](https://consumer.huawei.com/cn/support/content/zh-cn16049585/)。

## 项目结构

JadeMarkdown 是**可独立嵌入的渲染库**。共享核心实现解析与排版，平台适配层接入系统接口；桌面和移动端 Reader 仅用于演示，不是 SDK 的运行依赖。

```text
JadeMarkdown/
├── src/                   # Rust 渲染器与公开接口
│   ├── core/              # Markdown、受支持的 HTML 与文档模型
│   ├── render/            # 排版、Skia 绘制、视口与命中测试
│   ├── style/             # 主题、字体与元素样式
│   └── accessibility/     # 文档语义、阅读顺序与逻辑文本位置
├── platform/              # 可集成的系统适配，不依赖示例
│   ├── windows/           # UI Automation 无障碍适配
│   ├── linux/             # AT-SPI 无障碍适配
│   ├── android/           # Android View、JNI 与库模块
│   ├── harmony/           # HarmonyOS 原生桥接与系统交互
│   └── apple/             # Rust 静态库桥接与 Swift 封装
├── examples/              # 桌面 Reader、Android / 鸿蒙 / Apple 示例和样例文档
├── tests/                 # 共享行为、排版与无障碍回归
├── docs/                  # 构建、集成、架构与 API 使用说明
└── .github/workflows/     # 自动构建与验证
```

## 更多文档

- [开发者 SDK](docs/developer-sdk.md) · [Rust 公开接口](src/lib.rs) · [平台适配](platform/) · [桌面 Reader 示例](examples/reader/)
- [架构](docs/architecture.md) · [样式配置](docs/style.md) · [Markdown 支持范围](docs/markdown-profile.md)
- [项目路线](docs/roadmap.md) · [开发与验收](tests/README.md)

## 许可证

JadeMarkdown 自有代码采用 [MIT 许可证](LICENSE)。第三方代码沿用各自的许可，包括 [MarkNative](LICENSE.marknative)。
