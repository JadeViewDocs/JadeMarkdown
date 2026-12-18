# 在 Windows 上编译 JadeMarkdown for HarmonyOS

HarmonyOS 目前只提供源码和编译教程，不在 Releases 分发预编译 SDK。以下以 ARM64 真机使用的原生库为例。先从仓库克隆并检出你要集成的版本，在仓库根目录运行命令。

## 1. 准备工具

安装华为官方 [DevEco Studio](https://developer.huawei.com/consumer/cn/deveco-studio/) 和 HarmonyOS SDK。本项目使用 SDK 26.0.1 Release 验证过 ARM64 和 x86_64 构建。还需要 PowerShell 7.4 或更高版本、Git、Python 3 和 Rustup。

```powershell
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
# 替换为你的 DevEco SDK 路径。
$env:JADE_DEVECO_SDK = 'D:\DevEco Studio\sdk\default'
$env:RUSTUP_TOOLCHAIN = '1.100.1'
rustup toolchain install $env:RUSTUP_TOOLCHAIN --profile minimal
rustup target add aarch64-unknown-linux-ohos
cargo fetch --locked --manifest-path platform/harmony/native/Cargo.toml --target aarch64-unknown-linux-ohos
```

## 2. 使用项目里的 Skia

在当前 PowerShell 会话运行[项目准备脚本](../tools/prepare-harmony-skia.ps1)，使用 JadeMarkdown 的精简版 Skia 构建配置。

```powershell
./tools/prepare-harmony-skia.ps1 -CacheDirectory 'D:\jm-ohos'
```

## 3. 预检并编译

```powershell
$sdkNative = Join-Path $env:JADE_DEVECO_SDK 'openharmony/native'
./examples/harmony/tools/preflight-skia.ps1 -SdkNative $sdkNative -SkiaSource $env:SKIA_SOURCE_DIR -Gn $env:SKIA_GN_COMMAND -Arch aarch64
if ($LASTEXITCODE -ne 0) { throw "HarmonyOS preflight failed" }
'commit=be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000' |
    Set-Content -Encoding ascii (Join-Path $env:SKIA_SOURCE_DIR '.jade-skia-source')
./tools/release/harmony.ps1 -Label local -Architectures arm64-v8a
```

生成的本地文件是 `dist/JadeMarkdown-HarmonyOS-local.zip`，包含 ARM64 原生库、ArkTS 类型声明和许可证。要编译 x86_64 官方模拟器版，先安装及预下载 `x86_64-unknown-linux-ohos` 目标和依赖，用 `-Arch x86_64` 预检，再把构建参数换成 `-Architectures x86_64`。构建过程中 Cargo 以离线模式运行；缺依赖时先检查第 1 步的 `cargo fetch`。

接入时将同 ABI 的 `libjademarkdown.so` 和 `types/libjademarkdown/` 放入宿主 DevEco 模块的对应目录。Native XComponent 使用 `libraryname: 'jademarkdown'`，ArkTS 导入 `libjademarkdown.so`。这是 Node-API 原生库，不是 HAP 或 HAR。可打开 [HarmonyOS 示例](../examples/harmony/README.md) 查看接入方式。
