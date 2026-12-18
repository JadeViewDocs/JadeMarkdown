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

## 2. 准备锁定版本的 Skia

在一个新的短路径目录准备 [rust-skia/skia](https://github.com/rust-skia/skia) 的固定提交。以下只下载当前 CPU 后端用到的九个依赖，不同步 GPU 工具链。指定的 Skia 目录如已准备好，可直接用下一步预检，不需要重复下载。

```powershell
$cache = 'D:\jm-ohos'
$env:SKIA_SOURCE_DIR = Join-Path $cache 'skia'
$rev = 'be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000'
if (Test-Path $env:SKIA_SOURCE_DIR) { throw '请使用新的 Skia 目录，或直接预检现有缓存。' }
New-Item -ItemType Directory -Path $env:SKIA_SOURCE_DIR -Force | Out-Null
git -C $env:SKIA_SOURCE_DIR init -q
git -C $env:SKIA_SOURCE_DIR -c core.longpaths=true fetch --depth 1 https://github.com/rust-skia/skia.git $rev
git -C $env:SKIA_SOURCE_DIR -c core.longpaths=true checkout --detach FETCH_HEAD
if ((git -C $env:SKIA_SOURCE_DIR rev-parse HEAD) -ne $rev) { throw 'Skia revision mismatch' }

$deps = Get-Content (Join-Path $env:SKIA_SOURCE_DIR 'DEPS') -Raw
$cpu = 'harfbuzz','icu','freetype','libjpeg-turbo','libpng','zlib','wuffs','brotli','expat'
foreach ($name in $cpu) {
    $pattern = '"third_party/externals/' + [regex]::Escape($name) + '"\s*:\s*"(https://[^"@]+)@([0-9a-f]{40})"'
    $match = [regex]::Match($deps, $pattern)
    if (!$match.Success) { throw "Missing DEPS entry: $name" }
    $uri = $match.Groups[1].Value.TrimEnd('/') + '/+archive/' + $match.Groups[2].Value + '.tar.gz'
    $tar = Join-Path $cache "$name.tar.gz"
    $dst = Join-Path $env:SKIA_SOURCE_DIR "third_party/externals/$name"
    New-Item -ItemType Directory -Path $dst -Force | Out-Null
    curl.exe --fail --location --proto '=https' --output $tar $uri
    tar.exe -xzf $tar -C $dst
}

$gnZip = Join-Path $cache 'gn.zip'
$gnDir = Join-Path $cache 'gn'
curl.exe --fail --location --proto '=https' --output $gnZip 'https://chrome-infra-packages.appspot.com/dl/gn/gn/windows-amd64/+/git_revision:b2afae122eeb6ce09c52d63f67dc53fc517dbdc8'
if ((Get-FileHash $gnZip -Algorithm SHA256).Hash -ne '7249f55d6f22b55affa68aaf19d2f597c39946299216e12d78eac6cc1469f8a1') {
    throw 'GN SHA-256 mismatch'
}
Expand-Archive -LiteralPath $gnZip -DestinationPath $gnDir
$env:SKIA_GN_COMMAND = Join-Path $gnDir 'gn.exe'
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
