# JadeMarkdown 发布

当前工作区整理的是 **Windows x64 发布构建**，不是上传发布。项目仍未发到
crates.io，`Cargo.toml` 继续保留 `publish = false`，没有为 crates.io 创建凭据。

## Windows 构建

- 默认交付 Skia CPU 精简版。入口和依赖版本见 [Windows x64 精简构建](skia-build.md)。
- 普通 Cargo 使用兼容缓存，供跨平台开发或 Windows 系统 ICU 不兼容时使用。
- 发版前检查格式、两种构建的测试、默认阅读器原生启动、以及混排/图片像素对照。
  未经实机验证的 Windows 版本或架构不标为已支持。

## Rust crate

- crate：`jade-markdown`，Rust 导入名：`jade_markdown`。公开接口是原生 Markdown
  解析、排版、渲染和选区；演示窗口不是渲染器依赖。
- 首次上架前确认 crate 名称、项目许可、MSRV 和第三方许可随包分发；
  `LICENSE.marknative` 是第三方归属，不是 JadeMarkdown 的项目许可证。
- 普通提交与 PR 只验证，不发布。正式发布用与 Cargo 版本一致的 `vX.Y.Z` 标签，
  先通过测试及 `cargo publish --dry-run`，再由 crates.io Trusted Publishing
  的 GitHub Actions 工作流使用 OIDC 发布，不存长期发布令牌。
- 尚未配置发布工作流或首次发布授权。这里的 Windows 构建入口不会上传产物。

参考：[Cargo 发布指南](https://doc.rust-lang.org/cargo/reference/publishing.html) ·
[crates.io Trusted Publishing](https://blog.rust-lang.org/2025/07/11/crates-io-development-update-2025-07/)。
