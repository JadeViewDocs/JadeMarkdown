# Windows x64 精简构建

JadeMarkdown 保留 **Skia CPU** 后端。Windows x64 正式的精简构建入口是
`tools/build-windows-reader.ps1`。普通 Cargo 构建仍使用 rust-skia 的兼容预编译包，
不依赖本机构建缓存；macOS 和 Linux 也不启用这些 Windows 专用裁剪。

## 首次准备

在 **x64 Visual Studio Developer PowerShell** 中准备以下输入：

- rust-skia **0.159.0** 的 Windows x64 CPU / Paragraph 上游缓存（带 PDF）。
  运行一次 `cargo build --release --locked` 后，取本次构建的
  `target/release/build/skia-bindings-*/out/skia`，目录内有 `skia.lib` 和 `bindings.rs`。
- [对应版本的 Skia 源码](https://github.com/rust-skia/skia/tree/be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000)
  和 [Skia 锁定的 HarfBuzz 源码](https://github.com/harfbuzz/harfbuzz/tree/316e8022228475d7cf35c2b08f6acd5ebf93da57)。
- Cargo 下载的 `skia-bindings-0.159.0/src/bindings.cpp`。
- 当前 Windows SDK 的 x64 `icu.lib`。准备脚本从开发者终端环境自动定位。

```powershell
./tools/prepare-windows-skia.ps1 -UpstreamSkia $upstream -SkiaSource $skia `
    -HarfBuzzSource $harfbuzz -BindingCpp $bindingCpp
./tools/build-windows-reader.ps1 -SkiaSource $skia
```

准备脚本生成可复用的 `target/skia/windows-x64/base.tar.gz`，后续无需重复处理
PDF、ICU、HarfBuzz 和 SVG。也可以用 `-BaseCache` 指定另一份同版本缓存。
默认产物位于 `target/windows-reader-shadow-off/x86_64-pc-windows-msvc/release/examples/reader.exe`。

## 默认保留什么

- 保留 CPU SIMD、字体塑形和系统字体加载、中文换行、emoji、PNG/JPEG/GIF 首帧。
- PDF 与 SVG 导出不进入精简阅读器。几何投影默认不绘制，**Windows 系统窗口阴影不受影响**。
  使用 `./tools/build-windows-reader.ps1 -EnableShadows` 可构建开启投影的版本。
- 通过 Windows 的 `icu.dll` 使用系统 ICU；尚未实机认证 Win10 和 ARM64。
  系统缺少所需导出时，用普通 Cargo 兼容构建。精简包没有独立 Skia DLL。
- 如需精简 ICU 版的 SVG 导出，准备时加 `-KeepSvg`，然后让
  `SKIA_BINARIES_URL` 指向生成的 `base-svg.tar.gz`（`file://` 加绝对路径），用
  `cargo build --release --locked --no-default-features --features svg-export --bin jade-render`。
  不要把去掉 SVG writer 的默认缓存用于 SVG 导出；普通 Cargo 构建可直接启用该功能。

## 验证

对默认投影关闭版和开启版运行原生窗口 `--smoke`。若要直接验证 Skia 投影，
将 `SKIA_BINARIES_URL` 指向构建时打印的缓存路径，设置 `JADE_EXPECT_SHADOWS` 为
`off` 或 `on`，再运行：

```powershell
cargo test --release --locked --no-default-features --test native_shadow_switch -- --ignored
```

`renderer_bench` 是独立的无窗口渲染对照，不把窗口、剪贴板或文件选择器算进渲染器。
编译选项、历史体积、未采用实验见[精简实验记录](skia-size-experiments.md)。


## 可选的 Windows D3D12 绘制

默认精简包仍为 CPU，不需要 GPU 版 Skia。测试硬件绘制请使用另一产物目录：

```powershell
cargo build --release --locked --features reader-d3d12 --example reader --target-dir target/reader-d3d12
./target/reader-d3d12/release/examples/reader.exe --backend=d3d12 README.md
```

该 Windows 选项使用 rust-skia 0.159.0 的 D3D12/Ganesh 上游二进制；不支持的目标会报错，
不自动启动完整 Skia 编译。不要给它指定精简版的 CPU Skia 归档。嵌入者可用
`jade_markdown::skia::gpu` 构建自己的宿主 Canvas，无需替换 `Layout::paint` 或同步 API。

即便构建了 D3D12 支持，不传后端参数仍是 CPU。选用 D3D12 时，CPU 先显示可操作的首屏，
设备创建和首次绘制在独立的 GPU 线程进行。只有与当前 CPU 画面一致的 GPU 帧提交成功才显示子窗，
并释放 CPU 画布。D3D12 使用硬件适配器，不使用 WARP；初始化或运行失败时移除子窗，
原窗口保留阅读位置并继续以 CPU 绘制。
D3D12 每帧直接画进交换链，不经 GDI 或整帧读回；文字继续使用灰阶。高分辨率滚动是否更快取决于设备和文档，
切勿把 GPU 模式当成解析／排版加速。CPU 在启动与内存占用上仍更轻。

`JADE_READER_TRACE_FILE` 可记录当前后端、硬件名和 LUID，以及进程私有提交和 DXGI GPU 内存，
两者分别看。窗口提交不代表物理屏幕出帧。开发验证使用 `--probe-window` 而不是同步 `--smoke`；
`JADE_READER_D3D12_FAULT=init` 或 `runtime` 可模拟失败。支持 D3D12 的构建可额外用
`JADE_READER_FRAME_PROOF=<新 BMP 路径>` 导出一帧纯渲染内容作对照，配合
`JADE_READER_FRAME_PROOF_ON_SELECTION=1` 可等到拖选后再写；该诊断读回只运行一次，跑分时不要打开。


### D3D12 Windows x64 优化构建

`tools/build-windows-d3d12.ps1` 只重编同版本库的两个 D3D12 目标文件：显存分配块使用 16 MiB，
已编译的着色器在同一个 GPU 工作线程内复用。只有着色器源码、阶段和编译选项完全匹配才复用，
最多保留 32 项、合计 512 KiB 的源码及字节码（主机内存），不写入磁盘；退出 GPU 工作线程即释放。
未见过的着色器仍需现场编译。CPU 默认行为、普通 Cargo 构建和官方原始归档不变。
需要在 x64 Visual Studio Developer PowerShell 下运行，准备这些输入：

- 已解包的 rust-skia 0.159.0 Windows x64 D3D12/Paragraph/PDF 归档（含 `key.txt` 和 `skia.lib`）。
- [同批 Skia 源码](https://github.com/rust-skia/skia/tree/be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000)。
- [Skia 锁定的 D3D12MemoryAllocator 头文件](https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/D3D12MemoryAllocator/169895d529dfce00390a20e69c2f516066fe7a3b/src/D3D12MemAlloc.h)。

```powershell
./tools/build-windows-d3d12.ps1 -UpstreamSkia $d3dCache -SkiaSource $skia -D3D12MemoryAllocatorHeader $header
./target/reader-d3d12-dxbc/x86_64-pc-windows-msvc/release/examples/reader.exe --backend=d3d12 README.md
```

脚本校验版本与输入摘要，并运行缓存键、容量和淘汰的原生自测，不会下载或完整重编 Skia。
如使用稀疏检出，需包含 `include`、`src` 和 `modules`。默认仍走 CPU，显式启用才会创建 GPU 资源。
