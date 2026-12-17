# Android 原生适配方案

目标是让任意 Android 宿主嵌入一块可读、可操作的 Markdown 视图，而不是移植桌面窗口。通过 AAR 交付，附一个可直接安装的最小示例。首版目标 Android 8.0（API 26）以上的 x86_64 和 arm64-v8a。

## 从源码运行

工具链：JDK 17、Gradle 8.13、Rust stable（项目最低版本见根清单，CI 版本见工作流）、Android SDK 命令行工具。设置 `ANDROID_HOME` 并将 sdkmanager、adb 和 Gradle 加到 PATH。首次构建需要下载依赖并按 SDK 提示接受许可。在仓库根目录执行：

```sh
sdkmanager --install 'platform-tools' 'platforms;android-35' 'build-tools;35.0.0' 'ndk;27.3.13750724'
rustup target add x86_64-linux-android aarch64-linux-android
gradle -p platform/android :library:assembleRelease :demo:assembleDebug
adb install -r -t examples/android/build/outputs/apk/debug/demo-debug.apk
adb shell am start -n run.jade.markdown.demo/.ReaderActivity
```

需要已有匹配 ABI 的设备或模拟器。命令以 Linux 为例。库位于 `platform/android/library/build/outputs/aar/library-release.aar`；
演示包为本地调试签名，不是发布包。需要节省下载体积时可让消费端按 ABI 拆包，不能用 x86_64 的库代替 ARM64。
Gradle 在 `preBuild` 下为两种 ABI 执行锁定依赖的 Cargo release 构建，产物不手工拷入源码。不要保留旧版同名的 JNI 库。

## 接入宿主

把 AAR 放在应用模块的 `libs` 下，在模块 Gradle 依赖里加 `implementation files('libs/library-release.aar')`。在 Activity 主线程创建视图：

```java
import run.jade.markdown.JadeMarkdownView;

// in Activity.onCreate
JadeMarkdownView reader = new JadeMarkdownView(this);
reader.setListener(new JadeMarkdownView.Listener() {
    @Override public void onLink(String url) {
        // 由宿主验证 scheme 和目标；未处理的链接不会自动打开。
    }
    @Override public void onWord(String text) {
        // 长按只回传命中的词，不主动改写剪贴板。
    }
});
reader.setCodeToolbarEnabled(true);
reader.setDarkTheme(false);
reader.setZoom(1.0f);
setContentView(reader);
reader.setMarkdown("# JadeMarkdown\n\nAndroid 原生阅读 🌱");
```

- 所有公开方法在主线程调用。文件读取由宿主放到后台；用 `setMarkdown(text, trustedRoot)` 显式开放只读的本地图片根目录，默认不从磁盘读图。生产应用应限制根目录内的图片尺寸、类型及来源。系统文件选择器返回的 URI 不是文件路径，应由宿主读取并授权。
- 示例通过窗口 Insets 排除系统栏，直接使用视图的实际尺寸。建议把阅读器作为独立的可滚动区域，不套另一层同方向的 ScrollView。分屏下仍可读时正常显示；隐藏或移出视图树时自动暂停或关闭。Activity 因配置变化被系统重建时，宿主负责重新提供数据。
- `onImage`、`onTask` 只通知，不修改文档。复制成功后回调 `onCodeCopied`，异常走 `onError`。点击只按已提交且有效的画面命中，切文档或重排期间不派发旧按钮结果。
- 缩放范围 0.65–2.5 倍。字号以 15sp 的系统换算比例为基准；不是针对每级文字分别拟合系统非线性曲线。Markdown 输入上限 16 MiB UTF-8，单次回传文本上限 256 KiB，工作位图每边最多 8192 像素、总计不超过 64 MiB。**这不是进程内存上限**：另有原始字符串、UTF-8 传输、文档、字体和系统 Surface 缓冲。超长文件建议宿主先限制长度，避免峰值分配。

## 为什么保留同一个排版引擎

现有 `ReaderDocument` 已能处理块、表格、局部 HTML 和原始代码；`Renderer` 的段落同时负责测量、换行、命中和绘制。Android 继续使用 Skia CPU / Paragraph，由 Android 字体管理器查找系统 sans-serif、monospace 和回退字体。不打包桌面字体，不移植 Windows 特殊的校色、D3D12、窗口或剪贴板代码。这里使用**系统字体**，并非另起一套 Java StaticLayout 测量；不能一边用后者断行，另一边按 Skia 坐标命中。

上游提供两个 ABI 的 CPU 预编译包。优先复用已验证的核心和依赖锁，保留 ICU 与语法高亮，先按 ABI 量实际体积。若需要更小的包，先测裁剪语法词库/自编静态库的收益；只有确定整段测量、命中、绘制、选择与系统无障碍能一起迁移，才考虑替换文字后端。

## 分层与生命周期

- `platform/android/native`：独立 Rust cdylib，单向依赖根 crate。复用解析、窗口排版、原文锚点、代码标题、复制按钮、文字命中与本地图片限制。Android 入口和像素缓冲边界与纯 Rust 阅读状态分开。核心不依赖 JNI、Android 或编辑器。
- `platform/android/library`：Java 视图管理 Surface、密度与字号、触控、剪贴板和宿主事件。每个挂载的视图拥有一个串行渲染线程；JNI 环境、Java 局部引用和锁定的像素都不跨调用保存。关闭或重新挂载不能持有旧视图的回调或在新文档上执行旧点击。
- `examples/android`：使用公开视图接口，读取内置 UTF-8 文档和本地图片。没有网络权限，不执行网页脚本，不隐式打开链接或请求文件权限。
- 生产路径只绘制一个视口。原生层直接写入工作线程独占、按尺寸复用的 RGBA 位图，Java 只在短暂的 Surface 锁内送显，按实际行跨度处理像素。文档、主题或 Surface 变化会丢弃旧帧。连续缩放期间，已开始的有效帧可以先显示，后续样本只排入一个最新值，避免手指滑动时画面一直等到松手。释放 Surface 时停止提交；视图卸载后在原线程销毁排版状态和位图。

## 交互与大文档

解析在工作线程进行，滚动不会重新解析。先排到当前画面下方一小段，向下滚时续排，到达上限后以文档锚点重建附近窗口，避免长期保留已经看过的所有段落。改宽、缩放或换主题先锁定视口顶部原文位置再重排；只改高不重排已布局的正文。触摸与绘制共享同一组比例、滚动位置和块编号。只在点击复制按钮时获取 `code_source`，保留缩进、末尾换行，不含围栏。

这里不建立持久导航索引，不把源码、字形、图片或剪贴板写入热缓存。需要精确跳转到远处时，再按后台分片增加紧凑坐标索引；字体、密度和缩放都必须进失效键。单个超长段落或跨屏的大表仍是特殊压力边界，不把有界视口等同于任意输入恒定内存。

## 能耗与响应的验收办法

事件驱动而不是循环刷帧。主线程只有一个 `Choreographer` 回调槽，渲染线程同时最多执行一帧；同一批输入只保留最终尺寸、主题、缩放和累计位移。惯性滚动到边界或触摸按下即停。无变化时不注册下一帧，没有轮询、定时预取、唤醒锁或全篇后台布局。Surface 不可用时撤销待执行的帧，丢弃过期结果，在渲染线程释放大位图和窗口排版。重现时按锚点补画。已经进入的文档解析、单次原生排版或绘制不能硬中断，生命周期切换会使其结果失效，不把“停提交”说成 CPU 立即变为零。

1. **自动回归**：调试时在 UI 线程读取 `frameStats()`。静止、视图隐藏、Activity 退到后台各 1.5 秒，帧回调、Native 绘制和成功提交增量均应为 0；隐藏时工作位图字节数为 0。一次 UI 调用内连续设置 120 个不同缩放值，只执行 1 次绘制和提交，最终缩放 1.2 倍。隐藏时更改主题，回到前台后检查真实画面并重新检查静止。轮询仅用于测试 APK。
2. **设备实测**：同一 ARM64 真机和系统，固定屏幕亮度、刷新率、分辨率、字号、网络、主题、内容及温度区间，测试时关闭自适应亮度、非必要后台程序，记录系统和机型。分别测空白宿主、上一版和当前版。每轮先预热并等温度恢复，再各做 60 秒静止阅读、60 秒相同路径的滑动和缩放、60 秒回桌面，至少交错重复 5 轮；冷启动另测，不并入持续滑动。
3. **记录与解释**：用 [系统跟踪 / Perfetto](https://developer.android.com/topic/performance/tracing) 核对 CPU 运行时间、唤醒次数、主线程阻塞、实际出帧间隔 p50/p95、掉帧；用 `adb shell dumpsys meminfo run.jade.markdown.demo` 记录 PSS。支持 ODPM 的设备用 [Power Profiler](https://developer.android.com/studio/profile/power-profiler) 记录各供电轨能量，报告每分钟和相对空白宿主的增量、中位数与离散范围；设备级读数含系统噪声。没有可靠电量传感器就只报告帧和 CPU，不从模拟器或短时间电池百分比外推省电比例。若节省 CPU 却增加首帧时延或滑动卡顿，不视为通过。

## 复现自动验证

```sh
# 纯 Rust 回归在具备系统字体和 Skia 依赖的 Linux 开发机上运行
cargo test --locked --release -p jade-markdown --all-targets
cargo test --locked --release -p jade-markdown-android
# 以下用于独占、可丢弃的 Linux/KVM 测试机，不要对日常设备运行
gradle -p platform/android :library:assembleRelease :demo:assembleDebug :demo:assembleDebugAndroidTest
python3 platform/android/ci/verify-artifacts.py
"$ANDROID_HOME/build-tools/35.0.0/zipalign" -c -P 16 -v 4 examples/android/build/outputs/apk/debug/demo-debug.apk
bash platform/android/ci/emulator.sh
```

[GitHub 工作流](../.github/workflows/android.yml) 有三个独立模式，默认分支上可手动调用。普通提交不编译，开发分支仅在提交信息包含 `[android-smoke]` 时执行一次 smoke。

- `smoke`：先在全新标准执行器上启动 x86_64 API 35 设备，确认开机及包管理器后才用 `-PjadeSmokeX86=true` 编译单架构。先保存可重用的演示和测试 APK，再检查真实 View、系统截图和剪贴板。失败即停止。
- `package`：双 ABI 包和对齐校验，无模拟器。单架构的调试产物不能代替它。
- `reuse`：指定本仓库可信的旧运行编号，从 `android-test-apks` 恢复同签名的一对 APK、核对校验和，跳过整个编译阶段。不能混用不同运行的调试签名。构件默认保留三天。

日志和 PNG 写入 `platform/android/build/evidence`。屏幕检查使用固定测试样本、密度与主题，不是对所有设备的字体一致性保证。ARM64 校验包括打包、机器类型、JNI 导出、ELF 的 LOAD 段和 APK 内偏移对齐，不代表已在真机或 16 KiB 页系统运行。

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
