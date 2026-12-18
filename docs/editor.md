# JadeMarkdown 编辑器：Windows 接入示例

编辑器是可选的 Rust 模块，默认构建不会编进来。它保存原始 UTF-8、选区、事务和有限撤销历史；不持有文件、窗口或 Skia 布局。宿主可以继续只声明一个 `jade-markdown` 依赖，然后按需开启：

| Cargo feature | 行为 |
| --- | --- |
| 默认 | 只保留现有阅读能力 |
| `editor` | 编辑会话、共享格式命令、源码变更及可编辑的布局位置映射 |
| `editor-toolbar` | 构建共享编辑工具栏并自动开启 `editor` |

编辑工具栏与阅读器已有的代码块复制按钮互不影响。预览和可视化用 `EditorPresentation` 直接接收宿主阅读器的 `Theme` 与 `ParseOptions`，字体配置继续交给同一个 `Renderer`。换字体或主题后须重建布局；源码默认继承阅读器配色、换行和代码字体，也可以单独覆盖。可视化输入法预编辑沿用当前段落或标题的字号与粗斜体。现有字重仍是渲染器的常规／粗体，不另承诺任意数值字重。

## 运行

```powershell
cargo run --example windows-editor --features editor,prebuilt-only -- .\examples\markdown-preview.md
cargo run --example windows-editor --features editor-toolbar,prebuilt-only
```

Windows 示例的「视图」提供四种模式，均使用同一个渲染器和文档来源：

- **仅源码**：占满文档区的源码编辑，不排版预览。
- **只读**：占满文档区的 Markdown 预览，可选择、复制，不接受编辑或撤销。
- **双栏**：左侧按字面显示 Markdown 源码，右侧实时预览。同一个布局引擎绘制左右两栏，源码不经过 Markdown 转译。拖动中间分隔线可调整宽度。两侧的滚轮和滚动条按共同的 Markdown 位置双向对齐，不按总高度比例换算；右侧可选中、复制，不可编辑。普通视图切换保留正在浏览的段落，不会跳回上次的插入光标。
- **可视化**：在实际排版后的正文选择文字、输入、粘贴或修改支持的标题、粗体和斜体。语法标记不随焦点出现。表格、引用链接、HTML 等暂不支持直接改写的块继续渲染；点该块后用「编辑源码」定位到对应原文。

`Alt+V` 或 `F6` 打开视图菜单，`Ctrl+1` 到 `Ctrl+4` 直接选择模式，`Ctrl+Tab` 在双栏换焦点；`Ctrl+O` 打开、`Ctrl+S` 保存、`Ctrl+Z/Y` 撤销／重做。源码区与可安全编辑的可视化文字都支持 `Ctrl+B/I`；只读预览不可编辑。工具栏直接提供一级标题、粗体、斜体、链接、引用、无序／有序列表和行内代码。右侧视图按钮显示当前选择；窄窗口中未显示的动作以及二／三级标题收进「更多命令」（`Alt+M`）。可视化仅启用能无损改写的命令。源码区 `Ctrl+K` 插入链接语法并选中地址，不访问网址。只读预览可用方向键、PageUp/PageDown、Home/End 浏览；可视化支持 Ctrl+A 复制整篇排版文字，以及 Home/End 定位。`F10` 进入工具栏，方向键选按钮，回车执行，`Esc` 返回正文。源文变更只写入实际修改的字节范围，不全篇重写。保存由宿主完成，不把工具栏、布局或输入法候选词写入文件。

Windows 示例复用系统输入法、剪贴板和 UI Automation 桥接，不使用原生文本框。插入光标由 Windows 绘制和闪烁，位置及行高来自渲染器。编辑走同一份源码事务；Emoji 和组合字符可按完整字素簇删除。Windows 测试使用真实的隐藏 HWND 和 Skia 帧检查四种视图、字形、分栏拖动、系统光标和 IME 事件；真实的外部 UIA 客户端还验证了双栏语义、源码值的读取和写入、文本选区、可视化光标行及只读预览。可视化公开已布局的文本范围和结构，但不会开放可能丢掉 Markdown 格式的整篇赋值。未验证系统 Emoji 面板、真实输入法候选窗或讲述人朗读。大文档编辑仍需更新源码投影和重新解析，不沿用只读阅读器的性能结论。

## Rust 宿主接口和编辑事件

只需要编辑会话时开启 `editor`；`editor-toolbar` 会额外启用可复用工具栏的命令和状态。两者都不是默认功能。渲染器继续走自己的 API，编辑事件不依赖在 Windows 或其他平台创建窗口。

工具栏宿主用 `editor::toolbar::layout_toolbar` 生成绘制和命中所用的同一套布局，用 `paint_toolbar` 绘制，并把按钮的 `action()` 接到编辑器或宿主的文件对话框。布局公开快捷键、启用状态和视图选中状态；Windows 宿主可复用 `platform::windows::editor_toolbar` 的原生菜单与 UIA 适配。不开工具栏时，仍可用四视图的快捷键和编辑命令。

- `Editor::state()` 提供源码修订号、选区、未保存状态和可撤销／重做状态。宿主先读取这个快照，再通过 `set_event_observer` 安装监听器；传 `None` 移除。首次安装不发事件。
- 每个成功且可观察的变更只发一次通知。替换、格式化、撤销或重做可同时改变源码、选区和历史状态；事件给出变更前后状态和被替换范围。范围是原始 UTF-8 的半开字节区间，包含原有 BOM、换行所占的字节位置，不是显示列或 UTF-16 偏移。监听器也可借用提交后的源码，不必复制整份文档。
- 移动选区或改变保存状态也会通知，但不会更改源码修订号。被拒绝、过期或完全无变化的操作不会通知。回调同步执行，耗时工作由宿主自行排队。
- 打开、落盘、IO 错误、视图切换、焦点和输入法组合状态归宿主，不是核心事件。保存时可先记录当前修订号，写入成功后调用 `mark_saved_at(revision)`；若保存期间已有新编辑，这次确认会返回 `EditError::Stale`，不会把新编辑误标为已保存。

```rust
use jade_markdown::editor::Editor;

let mut editor = Editor::new(String::new());
editor.set_event_observer(Some(Box::new(|event, source| {
    if let Some(edit) = &event.edit {
        println!("新内容：{}", &source[edit.after_range.clone()]);
    }
})));
editor.insert_source("第一行").unwrap();
```
