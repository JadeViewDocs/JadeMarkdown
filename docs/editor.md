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

Windows 示例只提供两个视图：

- **Source / Preview**：左边原生 Markdown 文本框，右边从同一份文档实时排版；右侧选择、复制均不写入文档。
- **Visual**：在实际排版后的正文选择文字、输入、粘贴或修改明确支持的粗体／斜体。语法标记不随焦点出现。表格、引用链接、HTML 等暂不支持直接改写的块继续渲染；点该块后用「Edit this block in Source」切到左侧对应原文。

`F6` 切换、`Ctrl+O` 打开、`Ctrl+S` 保存、`Ctrl+Z/Y` 撤销／重做；选择 Visual 里的适用文字后按 `Ctrl+B/I` 切换粗体／斜体。源文变更只写入实际修改的字节范围，不全篇重写。保存由宿主完成，不把工具栏、布局或输入法候选词写入文件。

Windows 首版未覆盖全套富文档编辑；跨复杂块剪切、全篇可写 UIA、长期增量语法分析以及其它系统编辑视图尚未提供。示例测试运行真实的隐藏 Win32 窗口、Rich Edit 和 Skia 帧，向窗口事件处理器注入 IME 事件验证提交、取消和撤销；这不替代在实际微软拼音等输入法中观察候选窗与选词。
