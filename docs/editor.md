# JadeMarkdown 编辑器：Windows 接入示例

编辑器是可选的 Rust 模块，默认构建不会编进来。它保存原始 UTF-8、选区、事务和有限撤销历史；不持有文件、窗口或 Skia 布局。宿主可以继续只声明一个 `jade-markdown` 依赖，然后按需开启：

| Cargo feature | 行为 |
| --- | --- |
| 默认 | 只保留现有阅读能力 |
| `editor` | 编辑会话、源码变更及可编辑的布局位置映射 |
| `editor-toolbar` | 附带编辑工具栏的命令模型，也自动开启 `editor` |

编辑工具栏与阅读器已有的代码块复制按钮互不影响。

## 运行

```powershell
cargo run --example windows-editor --features editor,prebuilt-only -- .\examples\markdown-preview.md
cargo run --example windows-editor --features editor-toolbar,prebuilt-only
```

Windows 示例的「视图」提供四种模式，均使用同一个渲染器和文档来源：

- **仅源码**：占满文档区的源码编辑，不排版预览。
- **只读**：占满文档区的 Markdown 预览，可选择、复制，不接受编辑或撤销。
- **双栏**：左侧按字面显示 Markdown 源码，右侧实时预览。同一个布局引擎绘制左右两栏，源码不经过 Markdown 转译。拖动中间分隔线可调整宽度，两侧独立滚动；右侧可选中和复制，不可编辑。
- **可视化**：在实际排版后的正文选择文字、输入、粘贴或修改明确支持的粗体／斜体。语法标记不随焦点出现。表格、引用链接、HTML 等暂不支持直接改写的块继续渲染；点该块后用「编辑源码」定位到对应原文。

`Alt+V` 或 `F6` 打开视图菜单，`Ctrl+1` 到 `Ctrl+4` 直接选择模式，`Ctrl+Tab` 在双栏换焦点；`Ctrl+O` 打开、`Ctrl+S` 保存、`Ctrl+Z/Y` 撤销／重做。选择 Visual 里的适用文字后按 `Ctrl+B/I` 切换粗体／斜体。源文变更只写入实际修改的字节范围，不全篇重写。保存由宿主完成，不把工具栏、布局或输入法候选词写入文件。

Windows 示例复用系统输入法、剪贴板和 UI Automation 桥接，不使用原生文本框。插入光标由 Windows 绘制和闪烁，位置及行高来自渲染器。编辑走同一份源码事务；Emoji 和组合字符可按完整字素簇删除。Windows 测试使用真实的隐藏 HWND 和 Skia 帧，检查彩色字形、四种视图、分栏拖动、呈现期间系统光标的隐藏与恢复，以及注入 IME 事件后的提交、取消和撤销。未验证系统 Emoji 面板、真实输入法候选窗或讲述人朗读。Visual 中跨复杂块编辑及完整可写 UIA 仍未提供；大文档编辑目前仍需更新源码投影并重新解析 Markdown，不沿用阅读器的性能结论。
