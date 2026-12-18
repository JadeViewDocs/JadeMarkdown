<p align="center">
  <img src="docs/assets/jademarkdown-banner.svg" alt="JadeMarkdown surrounded by the Windows, Linux, Android, HarmonyOS, and Apple (macOS, iOS, iPadOS) platform logos" width="100%">
</p>

<h1 align="center">JadeMarkdown</h1>
<p align="center"><strong>One renderer. Consistent Markdown across platforms.</strong></p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-395aec" alt="MIT License"></a>
  <a href="docs/developer-sdk.md"><img src="https://img.shields.io/badge/SDK-Developer%20Guide-b93663" alt="Developer SDK Guide"></a>
</p>

<p align="center"><a href="README.md" lang="zh-CN">简体中文</a> · <strong>English</strong></p>

<p align="center">
  <a href="#quick-start">Quick Start</a> ·
  <a href="#platform-verification">Platform Verification</a> ·
  <a href="docs/reader-guide.md">Reader &amp; Integration Guide</a> ·
  <a href="docs/developer-sdk.md">Developer SDK</a>
</p>

JadeMarkdown is a **native Markdown rendering library** for application developers. A shared Rust and Skia engine keeps Markdown layout and styling consistent across platforms, without a browser or WebView. Embed it in a notes app, document reader, developer tool, or knowledge base to show Markdown that users can search, select, and copy.

## Features

- **One renderer core across platforms.** Headings, tables, lists, quotes, code, and images follow the same parsing and layout rules. With the same theme, fonts, and viewport width, the goal is consistent layout and styling. System fonts, emoji, and antialiasing can still vary.
- **Read large documents before layout finishes.** The renderer lays out the visible area first. Remaining layout and syntax highlighting can run in the background, and resizing retains your reading position in the source.
- **Document content exposed to native accessibility.** Headings, paragraphs, links, image alt text, and tables share one semantic model. Screen readers can query text and bounds on demand; the host does not need to maintain a separate copy of the content. See the table below for verification details.
- **The renderer handles the document; the host controls the UI.** Configure fonts, themes, spacing, selection, and the code toolbar. The renderer handles hit testing, selection, and document events; the host owns the window, opens links, and previews images.

## Quick Start

On Windows or Linux, install Rust 1.89 or later and the [platform build dependencies](docs/reader-guide.md), then run the desktop example from source:

```sh
git clone https://github.com/JadeViewDocs/JadeMarkdown.git
cd JadeMarkdown
cargo run --locked --release --example reader -- examples/markdown-preview.md
```

The [preview document](examples/markdown-preview.md) includes Chinese and English text, emoji, tables, images, and code blocks. The Linux example requires X11 or XWayland. See the [Reader & Integration Guide](docs/reader-guide.md) for build options and platform limitations.

To embed the library in a Rust app, add a local source dependency to the host's `Cargo.toml`:

```toml
[dependencies]
jade-markdown = { path = "../JadeMarkdown" }
```

```rust
use jade_markdown::{ReaderDocument, Renderer, Theme};

let document = ReaderDocument::parse("# Hello\n\nThis Markdown is rendered inside your app.");
let renderer = Renderer::default();
let theme = Theme::light();
let layout = renderer.layout_reader(&document, None, 680.0, &theme);
// Draw the layout on the host canvas and pass input to the renderer.
```

JadeMarkdown is currently integrated from source and is not published on crates.io. For Windows C/C++, Android, HarmonyOS, and Apple integration, see the [Developer SDK Guide](docs/developer-sdk.md). To try the HarmonyOS demo, open [examples/harmony](examples/harmony/README.md) in DevEco Studio.

## Platform Verification

| Platform | Full verification | System accessibility |
| --- | :---: | :---: |
| Windows | ✅ | ✅ |
| Linux | ◐ | ✅ |
| Android | ◐ | ✅ |
| HarmonyOS phones and foldables | ✅ | ✅ |
| HarmonyOS tablets | ✅ | ✅ |
| HarmonyOS PC | ✅ | ✅* |
| macOS | ○ | ○ |
| iOS / iPadOS | ○ | ○ |

✅ Verified · ◐ Partially verified · ○ Not verified.

- **Android:** TalkBack has been verified, but overall platform verification is still partial.
- **macOS and iOS / iPadOS:** Swift integration and SDK build configuration are in place. Full platform verification and VoiceOver testing have not been confirmed.
- **HarmonyOS PC:** The accessibility features supported by the system were verified. HarmonyOS PCs do not currently support a screen reader. See [Huawei's support note](https://consumer.huawei.com/cn/support/content/zh-cn16049585/).

## Repository Layout

JadeMarkdown is a **standalone, embeddable rendering library**. The shared core handles parsing and layout, and platform adapters connect it to native APIs. The desktop and mobile Reader apps are examples, not runtime dependencies of the SDK.

```text
JadeMarkdown/
├── src/                   # Rust renderer and public APIs
│   ├── core/              # Markdown, supported HTML, and the document model
│   ├── render/            # Layout, Skia drawing, viewport, and hit testing
│   ├── style/             # Themes, fonts, and element styling
│   └── accessibility/     # Document semantics, reading order, and logical text positions
├── platform/              # Native adapters, independent of the examples
│   ├── windows/           # UI Automation accessibility adapter
│   ├── linux/             # AT-SPI accessibility adapter
│   ├── android/           # Android View, JNI, and library module
│   ├── harmony/           # HarmonyOS native bridge and system integration
│   └── apple/             # Rust static-library bridge and Swift wrappers
├── examples/              # Desktop Reader, Android / HarmonyOS / Apple demos, sample documents
├── tests/                 # Shared behavior, layout, and accessibility regression tests
├── docs/                  # Build, integration, architecture, and API guides
└── .github/workflows/     # Automated builds and verification
```

## More Documentation

- [Developer SDK](docs/developer-sdk.md) · [Public Rust API](src/lib.rs) · [Platform adapters](platform/) · [Desktop Reader example](examples/reader/)
- [Architecture](docs/architecture.md) · [Style configuration](docs/style.md) · [Supported Markdown](docs/markdown-profile.md)
- [Roadmap](docs/roadmap.md) · [Development and testing](tests/README.md)

## License

JadeMarkdown's own code is released under the [MIT License](LICENSE). Third-party code, including [MarkNative](LICENSE.marknative), retains its own license.
