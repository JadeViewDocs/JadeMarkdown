# JadeMarkdown 开发者 SDK

JadeMarkdown 的产品是渲染库，示例 Reader 不属于 SDK。各平台共用 Rust 渲染核心，系统交互和无障碍桥接留在各自的适配层。

| 使用环境 | 工作流产物 | 接入 |
| --- | --- | --- |
| Rust（Windows、Linux 等） | 版本固定的源码 ZIP | 解压后以 Cargo `path` 依赖引用 `jade-markdown`。使用仓库时也可锁定 Git 提交。不要用交付目录里的私有 Rust 符号做跨语言 ABI。 |
| Windows C/C++ 等 | x86、x64、ARM64 独立 ZIP | 每个 ZIP 包含同架构的 DLL、MSVC 导入库和 C 头文件。C++ 可直接包含头文件，其他语言可按 C ABI 绑定。 |
| Android | `library-release.aar` | 作为 Gradle 本地 AAR 依赖；包含 Java API 和 x86_64 / arm64-v8a 的 JNI 库。最低 Android API 26。 |
| HarmonyOS | 不提供预编译包 | 使用官方 DevEco SDK 按[鸿蒙源码编译教程](harmony-build.md)构建和接入。 |
| macOS、iOS / iPadOS | Swift Package ZIP（内含 XCFramework） | 解压，在 Xcode 中添加本地 Package，引用 `JadeAppleReader`。分别包含 macOS Intel/Apple Silicon、iOS ARM64 和 Intel/ARM64 模拟器切片。 |

最小 Cargo 接入：

```sh
cargo add jade-markdown
```

### Rust 平台模块

通过同一个 `jade-markdown` 依赖使用跨平台渲染核心和当前目标的系统适配；不需要按平台引入多个 Rust crate。

- Windows：`jade_markdown::platform::windows::clipboard` 提供系统剪贴板；`jade_markdown::platform::windows::accessibility` 提供原生 UI Automation。旧的 `jade_markdown::windows::clipboard` 和 `jade_markdown::accessibility::windows` 保持可用。
- Linux：启用 `linux-accessibility` Cargo feature 后，用 `jade_markdown::platform::linux::accessibility` 接入 AT-SPI，原 `jade_markdown::accessibility::linux` 仍然可用。不开启 feature 不会链接该适配。
- Android 的 Java/JNI 桥在 `platform/android/native`，HarmonyOS 的 ArkTS/Node-API 桥在 `platform/harmony`，macOS/iOS 的 Swift/C 桥在 `platform/apple`。这些桥复用 Rust 核心，但不是当前公开的 Rust 宿主 API，接入应使用对应的 AAR、Node-API 原生库或 Swift Package。

Windows C/C++ 使用与宿主同架构的 `jade_markdown.dll`，链接 `jade_markdown.lib`，包含 `jade_markdown.h`。它提供嵌入宿主窗口的原生子 HWND，以及 UTF-8 文档、选择与复制、链接/图片事件；宿主仍负责窗口布局、消息循环和打开预览。Rust 开发者无需经过这层 DLL。分发宿主时应准备同架构的 [Microsoft Visual C++ v14 运行库](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/)，SDK ZIP 不包含微软运行库。

最小 Android 接入（Kotlin DSL），将下载的 AAR 放到模块的 `libs/`：

```kotlin
dependencies {
    implementation(files("libs/library-release.aar"))
}
```

Apple 的 `JadeReaderView` 接入见 [Swift 集成说明](../platform/apple/README.md)。其中手动链接 Rust 静态库的步骤适用于源码版；Swift Package ZIP 已内置静态库。编译通过不代表 VoiceOver、TalkBack 或读屏测试通过。

## 工作流与更新日志

GitHub Actions → **Developer SDKs** 可手动打预览包；推送 `vMAJOR.MINOR.PATCH`（可带预发布后缀）自动构建指定版本。预览产物和 `CHANGELOG.md` 可从 Actions Artifacts 下载。版本标签构建通过后，SDK 会进入 GitHub Release 草稿；Rust crate 由独立的 Trusted Publishing 工作流发行。鸿蒙只提供源码编译教程。

更新日志比较当前提交和第一父链上的上一个版本。稳定版以之前的稳定版为基线。公开变更使用 `feat:`、`fix:`、`perf:`、`docs:` 提交标题，或在提交正文写 `Changelog: 用户能感知的变化`；用 `Changelog: skip` 跳过某条。不要把 CI 日志、未测性能数字或内部调试信息写进公开说明。

本项目不发布 Linux C ABI SDK。Windows ARM64 使用原生托管构建机，其它 Windows SDK 也会编译并验证最小 C 调用示例。Apple 的构建结果不作为 VoiceOver 验证。JadeMarkdown 使用根目录的 [MIT 许可](../LICENSE)，第三方许可和声明保持独立。

## crates.io 发布（维护者）

使用 [Rust crates](../.github/workflows/crates-io.yml) 验证实际 `.crate`。手动从分支运行只验证，不发包。首次创建包后，开发者仍只需要依赖 `jade-markdown`；Cargo 会按平台解析两份保留 JadeMarkdown 补丁的 AccessKit 依赖。

首次发布不得使用 GitHub 仓库级长期密钥。确认要公开发布这些源码后，在对应系统的本地短期会话中设置有新建发布权限的短期 `CARGO_REGISTRY_TOKEN`，使用没有替换 crates.io 源的 Cargo 配置（例如独立的临时 `CARGO_HOME`），按依赖顺序执行：

1. Windows：`cargo publish --locked --registry crates-io -p jade-markdown-accesskit-windows`。
2. Linux：`cargo publish --locked --registry crates-io -p jade-markdown-accesskit-unix`，确认两个适配包都已经可从索引解析，再执行 `cargo publish --locked --registry crates-io -p jade-markdown --features prebuilt-only,linux-accessibility`。首次发布完成后清除会话中的 token 并撤销它。

在三个已发布的包上分别配置 [Trusted Publishing](https://crates.io/docs/trusted-publishing)，仓库为 `JadeViewDocs/JadeMarkdown`，工作流文件为 `crates-io.yml`，GitHub Environment 填 `crates-io`（仅允许版本标签，不使用环境密钥）。全部配置完成后，才设置 GitHub Actions 仓库变量 `JADE_CRATES_TRUSTED_PUBLISHING=true`。此后只有上游仓库推送与主包版本一致的 `vMAJOR.MINOR.PATCH`（或预发布）标签（且提交在 `main` 历史中）才会使用短期 OIDC 凭据；适配包先发布并等待索引，随后发主包。未改版本的适配包会跳过；如果修改了适配包，应同时更新其版本、主包精确依赖与锁文件。没有隐式回退到官方 AccessKit，也没有使用长期 token 的 CI 后门。
