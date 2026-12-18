# JadeMarkdown · HarmonyOS 26.0.1

这里是 Windows/Linux 同一套 JadeMarkdown 渲染器的原生鸿蒙宿主。Stage + ArkUI 仅负责窗口、文件选择、剪贴板和 XComponent；Markdown 解析、排版、语法颜色、表格、图片、命中、选择和复制工具条继续通过原有 Rust Renderer / LayoutJob / Layout / Theme。没有 WebView，也没有另一套 ArkTS Markdown 排版。

**保留同一套构图；差异限于系统字体。** 不带额外字体，不加锐化、gamma、像素修正或平台专用的字形增强。底层仍需要 FreeType 读取系统字体，以及 Skia Paragraph 的 ICU/HarfBuzz 维持跨平台换行语义。

## 目录与接入

- 在 DevEco Studio 打开 `examples/harmony/`。它仍是完整 Stage/HAP 示例，保留入口、工具栏、资源，以及 DevEco 的 CMake 入口和 `libjademarkdown.so` 类型包声明。
- `platform/harmony/native/` 是可复用的 Rust 桥，`platform/harmony/cpp/` 是 HarmonyOS Node-API、无障碍和 NativeWindow 适配。算法和脚手架不移入其它平台，跨平台渲染仍由仓库根的 `src/` 负责。
- 新宿主的 CMake 可包含 `platform/harmony/cpp/JadeMarkdownHarmony.cmake` 构建同名 `jademarkdown` 目标；示例才传 `JM_HARMONY_PREVIEW_PNG` 来编入预览图。平台桥默认无需示例资源。
- 现有 `entry/src/main/ets/reader/` 是待提取的 ArkTS 桥。后续可用单独的 HAR 暴露 Reader、Surface、输入和无障碍组件，示例通过 ohpm 本地依赖接入；先核实 HAR 的原生库/声明包归属和 DevEco 打包，再移动，避免让组件靠跨模块相对导入试错。

## 小范围技术预检

- 用华为官方 DevEco Studio 26.0.1（HarmonyOS SDK 26.0.1 Release）。Rust 的 x86_64-unknown-linux-ohos 和 aarch64-unknown-linux-ohos 只是 ABI 工具链名字，应用 runtimeOS 为 HarmonyOS。
- rust-skia 固定 0.159.0 / Skia m159.1（be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000）。该发行包没有 OHOS 官方二进制，不能借 Windows、Linux GNU、Android 的库。只从已验证的独立本地源码构建；CMake 未指定可用 SKIA_SOURCE_DIR 时主动停止，不允许隐式下载。Cargo 使用 --locked --offline。
- 先调用 `tools/preflight-skia.ps1 -SdkNative <官方 native> -SkiaSource <独立 m159.1 目录> -Gn <已核实的 gn.exe>`。这是只读检查，不安装也不编译。首次只用 x86_64，ARM64 独立验证，不因模拟器通过而算已测。
- CPU 配置保留现用 textlayout / ICU / JPEG / PNG / Syntax，明确覆盖 OHOS 平台默认的 GL/EGL；不启 Ganesh / Graphite。第一次完整尝试前检查 GN/Ninja/clang/SDK/DEPS 的实名路径、版本和磁盘，限定 Ninja 并行，不下载全套 GPU 依赖，也不使用系统私有 Skia ABI。

### 系统字体与缓存

固定版本的 Bindings 在 Fontconfig 关闭时只认 GN 编进的默认字体管理器；默认 Linux 目录不是鸿蒙的字体目录，不可放任空的 FontMgr。首次 CPU 编译使用 skia_enable_fontmgr_custom_directory 和 FreeType，对绑定 C++ 的 SK_FONT_FILE_PREFIX 使用经过官方 SDK 证实的系统字体目录。没有字体管理器或系统路径不可读，先做字形覆盖闸门，不把空字体视作成功。
官方 `OH_Drawing_FontDescriptor.path` / 系统字体配置信息是设备能力支持时的路径与回退依据。不得把 `OH_Drawing_Typeface*` 强转成 SkTypeface。后续需要宿主可更换字体目录再增加可选 FontMgr 注入，不复制另一套正文排版。主题只选择系统家族名。
可区分构建缓存与应用缓存：官方 SDK/Skia 缓存只保留在隔离目录；本方案没有新增逐文档磁盘缓存，不将字体、截图或正文落入持久缓存。

## 架构和输入

- XComponentController 在 Surface 创建/改变/销毁时发送真实物理范围和设备密度；不主动设置显示比例。使用同一个 Ability 阅读状态，折叠或宽窄变化不依赖 multiton。
- 每次 OS 回调只存最新宽高，渲染 Worker 拥有文档、Layout 和 NativeWindow；宽屏阅读区居中，改宽即时只重排视区，稳定后低预算推进坐标，改高不强制重排。拖拽过程中用已有源行/表格锚点。
- NativeWindow 标为 CPU Producer，取缓冲时等待对应 fence，有界；映射后验证 RGBA、实际宽高和 byte stride。Skia CPU 直写这一块内存，取消或提交前解除映射，不把全帧交给 ArkTS 或复制中间大位图。生命周期、位图提交与输入校验使用同一代次。
- 代码工具条沿用默认主题和 code_copy.bounds / paint；复制正文由原 ReaderDocument.code_source 返回。链接及选区沿用 Layout 命中，只有明确点击才交给系统；应用隐藏或无可见 Surface 时停车，无永久定时器。

## 验收矩阵

1. 使用同一 fixture 和相同逻辑宽度在现有桌面 reader 和 HarmonyOS 比较表格边线、代码框、默认语法色、标题/留白、图片、文字选择和复制结果。允许系统字体不同造成字形和换行的小差异；不要求像素相同。应确认中文/拉丁/阿拉伯/多码点 Emoji 在系统字体中有实际字形、不缺色。
2. 同一官方折叠模拟器实例内验证外屏窄与打开后宽，以及实际折叠转换，确认同一文档/阅读锚点；不为这项另开平板镜像。另验最小/最大/恢复、测试中间宽/高中有实际提交、连续反向。PC 人工拉边属于单独一项，不以静态宽屏或手机横屏替代。
3. 真实事件驱动验证打开、滚动、横向区域、链接、复制原始代码、跨行选择；不以直接调用处理函数当作鼠标/手势通过。
4. DevEco Profiler 分开记进程开始、首份真实文档帧、第一次真实交互、Skia layout/raster、NativeWindow acquire/submit 和系统实际帧。空闲/后台 30 秒不应自刷新。模拟器结论不代替 ARM64 或真机功耗。
5. 分 ABI 记录 HAP/ELF、依赖和实测指标；用户主要在意渲染一致性，不以包体牺牲功能。不把应用侧 submit 时刻当屏幕呈现。

官方文档：[NativeWindow](https://developer.huawei.com/consumer/cn/doc/HarmonyOS-Guides/native-window-guidelines/) · [XComponent](https://developer.huawei.com/consumer/cn/doc/HarmonyOS-Guides/napi-xcomponent-guidelines/) · [系统字体](https://developer.huawei.com/consumer/cn/doc/HarmonyOS-guides/system-font-c/) · [窗口尺寸事件](https://developer.huawei.com/consumer/cn/doc/harmonyOS-faqs/arkui-windmana-faq-0007/) · [DevEco Profiler](https://developer.huawei.com/consumer/cn/doc/harmonyOS-guides-V13/ide-insight-description-V13/) · [真机功耗](https://developer.huawei.com/consumer/cn/doc/best-practices/bpta-application-power-test/)。

## 选区、剪贴板与图片接入

- 放入 JadeMarkdownReader 即可选取、拖动两端和复制，无需注册选区回调或接管剪贴板。JadeMarkdownController 负责送入文档，App 负责文件选择；App 不拥有选择范围，也不参与手柄定位或复制。
- 默认在鸿蒙用 Skia 布局产出的实际字符边界，加上平台适配层的 ArkUI 手柄和「复制」控件。官方 SelectionMenu/SelectionContainer 仅供 ArkUI 文本节点，XComponent 无系统 Text 选区公开入口，因此目前不是系统 Text 自带手柄。剪贴板用鸿蒙 Pasteboard；提示仅在系统写入结果后出现。
- 可选 onSelectionChange 接收 SelectionRange 或 undefined（选区已清除）。每个边界由文档块、块内文本区、该区的 UTF-16 偏移组成；不是 Markdown 源码字节偏移，也不是复用到新文档的 ID。回调仅观察，不改变默认行为，示例不监听它。
- 代码按钮按下、移出取消及同一按钮内抬起均由 renderer 平台层控制，复制原始代码内容（不含围栏，保留缩进、换行）。
- 图片点击与复制分开：通用 Event::ImageClick 由 onImageClick 转到 App，示例只让官方 Preview Kit 预览它自己的内置 PNG。外部文档里的任意路径、远程图片或未授权 URI 不被用作授权，也不自动下载。
- Android 后续可共享 Rust 的文档逻辑范围、字形端点转换、视口及折叠源锚点、按帧合并重绘、准确提取文本/代码等逻辑；NativeWindow/Android Surface、手势、平台控件和剪贴板必须留在各自平台适配层。当前没有改 Android。

参考：[HarmonyOS SelectionMenu](https://developer.huawei.com/consumer/cn/doc/harmonyos-references/ohos-arkui-advanced-selectionmenu/) · [Preview Kit](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides/preview-filepreview/)
## 文档查找

- 示例工具栏的「查找」可展开输入、结果计数和上下导航；关闭会取消旧查询。库提供 JadeMarkdownController.find / stepFind 与可选 onFindResult，App 不扫描 Markdown，也不持有渲染命中数据。
- Rust 在后台按文档顺序扫描已经解析的正文、代码和每个表格单元格；ASCII 不区分大小写，其它 Unicode 按字面匹配，不查自动生成标题或图片信息。最多显示 2048 条并标记更多。查询本身不排版、不建独立全文索引，也不写持久缓存。
- 跳转使用同一 Renderer 的真实文字位置。普通远处结果只补当前视口；超长段落和巨表深处等待已有渐进布局，不强制全量同步重排。新查询或换文档取消旧任务；查找结果与选择、复制状态相互独立。
- 验收：搜索示例中的中文、多条结果循环、关闭清理高亮；打开 10 MB 示例，查找 DOCUMENT-END-SENTINEL 并切到第 2 项（第 1 项在文件开头提示），确认底部标题、高亮和位置；随后折叠再查找并回归选区复制。

- 搜索高亮由共享渲染器绘制，沿用核心主题的普通/当前结果颜色，只绘制视口中的命中。需要自定义时，可在 JadeMarkdownReader 传 searchHighlight 和 activeSearchHighlight，值为无符号 0xAARRGGBB（AA 为透明度）；省略或传 -1 使用对应主题颜色，AA=00 则透明。例如 activeSearchHighlight: 0xD9FFC400。改颜色只重绘，不重新查询或排版。

## 大屏鼠标和键盘

- 默认在阅读区域支持鼠标拖选、反向拖选、点空白清选、鼠标/触控板竖横轴，以及 Ctrl+A（整个文档，不等离屏排版）、Ctrl+C（系统剪贴板）。
- Ctrl+F 打开并聚焦同一搜索框；Enter/F3 查下一个，Shift+Enter/Shift+F3 查上一个，Esc 关闭搜索并取消选区。搜索框里的 Ctrl+A/C 留给系统输入框。触摸和笔仍使用长按与选区手柄。
- 宿主按钮可以调用 `JadeMarkdownController.openFind()`、`closeFind()` 或 `toggleFind()`；`onFindVisibilityChange` 只通知显示状态。原有 `find`、`stepFind`、`onFindResult` 和 `onSelectionChange` 仍可独立使用，示例无需实现选区、复制或搜索。
- 真机/官方 PC 模拟器回归：从段落向列表拖动并在按住时看高亮，再反向拖动；点空白；对含离屏文字的文档全选和复制；查找有两项的词，前后切换、Esc 清高亮；有溢出时测横轴。另测触摸长按/拖手柄，不能以鼠标截图代替。

## 系统读屏与跨屏接续

读屏使用正文已呈现的有界语义窗口；没有可检测的系统无障碍消费者时不生成正文语义。鸿蒙 ArkUI 虚拟节点保留原生正文渲染和输入，并不承诺由系统自动滚动自绘组件。窗口首尾有后续内容时，读屏的自定义操作会提供「继续向上阅读」或「继续向下阅读」。这是显式操作，不会在读到末段时抢焦点或代替系统发声。

被选中的操作请求相邻源锚点。仅当渲染帧带回该请求的回执、目标仍位于同一文档的可见虚拟窗口且 ArkUI 下一帧布局已结束，才向系统请求聚焦对应节点。文档更换、页面隐藏、查找打开或请求超时会取消待处理聚焦。极大未定位块等无法提供目标实际矩形时不伪造焦点。

鸿蒙使用共享平铺阅读窗口。正文按真实链接源范围分成前文、独立链接和后文，不在 ArkTS 重解析 Markdown。一个多行链接仍是一个系统焦点，其矩形取真实可见文字片段；平台不会制造覆盖相邻正文的多行大框。链接沿用原有按键激活动作，聚焦不打开链接。原有表格单元格正文读取上限与代码复制逻辑保持不变。


### Native accessibility scroll (debug QA only)

The normal demo still uses the ArkTS virtual tree. The debug-only native
provider uses the same rendered semantic viewport, but lets the system's
single-finger next action request a real cross-viewport scroll. Only one
tree is attached. To launch this path on a local test device:

```
hdc shell aa force-stop run.jade.markdown.harmony
hdc shell aa start -a EntryAbility -b run.jade.markdown.harmony --pb jadeNativeAccessibilityQa true
```

To return to the normal demo, stop the app and start it without the
parameter. Phone-emulator accessibility traversal is verified; the
experimental native surface has not been qualified for PC/fold lifecycle
and non-reader input parity. Do not use it as a production default.
