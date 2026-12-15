# 架构

| 目录 | 职责 |
| --- | --- |
| src/core/ | 将 UTF-8 Markdown 解析为块和行内节点，保留诊断与来源位置。独立于 ImGui。 |
| src/renderer/imgui/ | 将文档节点绘制到调用方当前 ImGui 区域；负责文字样式、测量、折行、列表缩进和只读任务标记。 |
| examples/ | 独立 Markdown 渲染所用的输入样例。 |
| tests/ | 解析、排版和渲染验收。 |

数据流：Markdown → 文档节点 → ImGui 排版与绘制。内容未变时复用解析结果；宽度、字体或 DPI 等变化时重新排版。不在每帧重复解析同一文档。

调用方提供 ImGui 上下文、帧循环、字体、配色和后端。JadeMarkdown 不创建窗口、WebView 或新的 ImGui 上下文，不接管焦点、模态、按钮或表单状态。

优先按 Rust 库规划。具体解析器、ImGui 绑定及版本待核对后再定，本阶段不加入依赖。
