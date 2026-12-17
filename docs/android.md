# Android 原生适配方案

目标是让任意 Android 宿主嵌入一块可读、可操作的 Markdown 视图，而不是移植桌面窗口。通过 AAR 交付，附一个可直接安装的最小示例。首版目标 Android 8.0（API 26）以上的 x86_64 和 arm64-v8a。

## 为什么保留同一个排版引擎

现有 `ReaderDocument` 已能处理块、表格、局部 HTML 和原始代码；`Renderer` 的段落同时负责测量、换行、命中和绘制。Android 继续使用 Skia CPU / Paragraph，由 Android 字体管理器查找系统 sans-serif、monospace 和回退字体。不打包桌面字体，不移植 Windows 特殊的校色、D3D12、窗口或剪贴板代码。这里使用**系统字体**，并非另起一套 Java StaticLayout 测量；不能一边用后者断行，另一边按 Skia 坐标命中。

上游提供两个 ABI 的 CPU 预编译包。优先复用已验证的核心和依赖锁，保留 ICU 与语法高亮，先按 ABI 量实际体积。若需要更小的包，先测裁剪语法词库/自编静态库的收益；只有确定整段测量、命中、绘制、选择与系统无障碍能一起迁移，才考虑替换文字后端。

## 分层与生命周期

- `android/native`：独立 Rust cdylib，单向依赖根 crate。复用解析、窗口排版、原文锚点、代码标题、复制按钮、文字命中与本地图片限制。Android 入口和像素缓冲边界与纯 Rust 阅读状态分开。核心不依赖 JNI、Android 或编辑器。
- `android/library`：Java 视图管理 Surface、密度与字号、触控、剪贴板和宿主事件。每个挂载的视图拥有一个串行渲染线程；JNI 环境、Java 局部引用和锁定的像素都不跨调用保存。关闭或重新挂载不能持有旧视图的回调或在新文档上执行旧点击。
- `android/demo`：使用公开视图接口，读取内置 UTF-8 文档和本地图片。没有网络权限，不执行网页脚本，不隐式打开链接或请求文件权限。
- 生产路径只绘制一个视口。原生层直接写入工作线程独占、按尺寸复用的 RGBA 位图，Java 只在短暂的 Surface 锁内送显，按实际行跨度处理像素。文档和样式代次变化会丢弃过期帧。释放 Surface 时停止提交；视图卸载后在原线程销毁排版状态和位图。

## 交互与大文档

解析在工作线程进行，滚动不会重新解析。先排到当前画面下方一小段，向下滚时续排，到达上限后以文档锚点重建附近窗口，避免长期保留已经看过的所有段落。改宽、缩放或换主题先锁定视口顶部原文位置再重排；只改高不重排已布局的正文。触摸与绘制共享同一组比例、滚动位置和块编号。只在点击复制按钮时获取 `code_source`，保留缩进、末尾换行，不含围栏。

这里不建立持久导航索引，不把源码、字形、图片或剪贴板写入热缓存。需要精确跳转到远处时，再按后台分片增加紧凑坐标索引；字体、密度和缩放都必须进失效键。单个超长段落或跨屏的大表仍是特殊压力边界，不把有界视口等同于任意输入恒定内存。

## 验收顺序

1. 桌面：原有库、Linux 阅读器和 Android 纯 Rust 状态回归，重点测滑动、反向滚动、宽度与字号变化、复制原文、无效输入。
2. 架构：NDK 分别交叉编译 `x86_64-linux-android` 和 `aarch64-linux-android`，验证 AAR、APK 中的动态库 ABI、对齐与导出，不依赖运行桌面版。
3. 运行：GitHub 标准 Linux 执行器启动 x86_64 Android 模拟器，安装示例 APK，检查首屏真实像素、中文和英文、彩色 emoji、本地图片、代码块、表格与操作。保留截图和日志，运行失败不能由成功编译覆盖。
4. 真机：后续在 ARM64 设备检查字体差异、系统缩放、后台恢复、不同刷新率、内存压力与 16 KiB 页设备。比较首屏可操作时间、连续输入帧间隔的 p50/p95、峰值 PSS 和多次切文档后的常驻增量。模拟器耗时不能代替真机结果。
5. 发布前补足跨段选择手柄、TalkBack 语义节点、主流设备兼容矩阵，完成上游许可核查。可视化编辑、IME 与撤销栈仍属独立编辑器，不加到阅读器核心。

## 依据

- [rust-skia Android 构建](https://github.com/rust-skia/rust-skia#for-android) · [0.159.0 预编译矩阵](https://github.com/rust-skia/skia-binaries/releases/tag/0.159.0)
- [Android ABI](https://developer.android.com/ndk/guides/abis) · [NDK 跨编译](https://developer.android.com/ndk/guides/other_build_systems) · [16 KiB 页](https://developer.android.com/guide/practices/page-sizes)
- [JNI 线程与编组](https://developer.android.com/ndk/guides/jni-tips) · [Bitmap API](https://developer.android.com/ndk/reference/group/bitmap) · [SurfaceHolder 锁与生命周期](https://developer.android.com/reference/android/view/SurfaceHolder)
- [GitHub 执行器](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) · [模拟器加速](https://developer.android.com/studio/run/emulator-acceleration) · [命令行测试](https://developer.android.com/studio/test/command-line)
