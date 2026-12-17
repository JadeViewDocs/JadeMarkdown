# 渲染配置

`Theme::dark()` / `Theme::light()` 提供默认样式，配色和留白参考 Typora / GitHub 主题。字体按照顺序回退；单位为宿主传入的逻辑像素。修改字体、字号、间距、表格内边距或换行后，应重新生成布局。

```rust
use jade_markdown::{skia::Color, Theme};

let mut theme = Theme::dark();
theme.fonts.body = ["Segoe UI", "Microsoft YaHei UI", "Segoe UI Emoji"].map(str::to_owned).to_vec();
theme.body.size = 15.0;
theme.body.line = 22.0;
theme.heading[0].size = 25.0;
theme.selection.enabled = true;
theme.selection.background = Color::from_argb(110, 57, 126, 231);
theme.selection.foreground = Some(Color::WHITE);
theme.link.underline = true;
theme.link.color = Color::from_rgb(126, 180, 255);
theme.table.cell_padding = 8.0;
theme.table.border_width = 1.0;
theme.table.stripe = Some(Color::from_rgb(29, 31, 34));
theme.wrap = true;
```

- 关掉 `selection.enabled` 不影响搜索和链接。可独立关掉 `link.enabled` 的点击命中。
- `link_tip` 控制链接悬停提示框（类似浏览器状态栏的深色 URL 气泡）：`enabled` 开关，`background`/`foreground`/`border` 配色，`font_size`、`padding_x`/`padding_y`、`radius`、`blur`（背景高斯模糊，配合半透明底色形成毛玻璃效果，`0` 关闭）、`max_width`、`offset`。布局通过 `Layout::link_tip(point)` 返回 `LinkTip { url, bounds }`，宿主调用 `Layout::paint_link_tip(canvas, point, viewport, theme)` 绘制；超出 `max_width` 时展示会去掉协议前缀并省略 URL 中间部分。
- 关闭 `wrap` 保留手动换行；使用 `Layout::content_width()` 计算横向滚动范围。
- 另有代码底色、圆角、引用线和分割线宽度，以及各级标题、段落、缩进和搜索高亮配置。
- `Theme::mark_background` 控制 HTML `<mark>` 的高亮底色。
- Cargo feature `syntax`（默认开启，可用 `--no-default-features --features upstream-cache` 关闭）启用后，代码块语法高亮使用 syntect 与开源 Two Face（bat 同源）的语法定义；默认使用参考桌面 IDE 的内置语义配色（深色/浅色各一套：关键字紫、变量浅金、类型青、函数橙、字符串绿），`Theme::syntax_theme` 可改为指定的 Two Face 主题名（如 `Monokai Extended`）。`Layout::paint_overlays` 只对可视区代码块按需后台高亮（完成后派发 `Event::HighlightUpdated`），不可视块留在最近 48 块的有界缓存里不绘制，高亮片段另有 128 项 / 2 MiB 的全局 LRU 缓存供重建布局复用；`Layout::paint` 与 SVG 导出仍同步补齐全部颜色。
- `Theme::muted` 控制引用块、列表标记和六级标题的次要文字颜色；引用块使用左侧竖线，不再填充背景。
- `Theme::heading_rule` / `heading_rule_gap` 控制一级、二级标题的下方分隔线及其间距，设为 `None` 可关闭。
- 代码块带圆角、细描边，工具栏场景下有标题分隔线；表格带表头底色、隔行底色和完整外框。
- 行内代码和 `<mark>` 使用带内边距的圆角胶囊背景；浅色主题加深行内代码底色，避免在白色背景上看不清。

## Code block toolbar

For the reference reader, Alt+C hides or restores the complete toolbar,
including the reserved header space. Hosts can use Theme.code_toolbar_enabled
for the same switch, separately from the code text and manual selection.

CodeCopyStyle controls the label, icon, dimensions, radius, border, and
normal/hover/pressed colors. Set its label to an empty string for an
icon-only button, or disable the icon for a text-only button. The font
typeface is supplied by the host. CodeTitleStyle controls visibility, fallback
title, per-language aliases, text size, color and inset; when enabled the
layout paints the title itself and includes it in text selection. The
rendering module exposes CodeBlock bounds, code text and the fenced language
token; the host owns Copy button hit testing and clipboard access.

Click a rendered local PNG or JPEG to select it and draw its outline. On
Windows, Ctrl+C copies the bitmap at the source dimensions, not the scaled
viewport size. PNG transparency is retained in the DIBv5 clipboard format.

Dragging a text selection across a picture highlights the entire picture in
both directions. The highlighter uses the same theme selection color for a
single picture or a picture within a drag selection. Ctrl+C from a mixed
range currently copies the text portion; selecting only the image copies
the bitmap. The picture-selection-demo.md fixture exercises both paths.
