# 当前语法范围

- 段落、六级标题、有序/无序列表、引用、分割线、粗体、斜体、删除线、行内代码、围栏代码。
- GFM 任务列表（只读）、表格，以及脚注的文本标记。
- 超链接、可选文本、同目录 PNG/JPEG 图片、系统字体回退与彩色 emoji。
- 代码块默认通过 Cargo feature `syntax` 使用开源 syntect + Two Face 语法定义，并采用内置 IDE 风格深浅配色（`Theme::syntax_theme` 可指定 Two Face 主题名）按围栏语言做语法高亮（未识别语言回退为普通文字）；可用 `--no-default-features --features upstream-cache` 关闭该 feature，关闭时不会编译 syntect/two-face，也不增加产物体积。没有 Markdown 编辑、脚注回跳、SVG、MathJax 或 Mermaid。远程图片不主动请求。

## 内嵌 HTML

Markdown 中的 HTML 按白名单直译，不执行脚本、不解析 CSS，行为对齐 GitHub 的默认过滤（示例见 `examples/html-preview.md`）：

- 行内：`b/strong`、`i/em`、`u`、`s/del/strike`、`code/kbd/samp/tt`、`mark`、`sub/sup`、`a[href]`、`br`、`img[src,alt,width,height]`。
- 块级：`p/div[align]`、`center`、`h1`-`h6`、`blockquote`、`ul/ol/li`、`pre>code[class=language-*]`、`hr`、`details/summary`。
- `style` 属性和 `<style>` 内容被忽略；`script/style/iframe/object/embed/noscript/template/svg` 整段丢弃；未知标签去标签保留文字；HTML 注释不显示。
- 保留 `align`、`width`、`height`、`href`、`src`、`start` 以及 `class="language-*"`；解码常见命名实体与数字实体（含省略分号的数字实体、CRLF 归一和非法码点回退）。
- 空白按 HTML 规则折叠（仅 ASCII 空白，保留 `&nbsp;` 与全角空格）；`pre` 内保留空白并统一换行。
- HTML 链接过滤 `javascript:`、`vbscript:`、`data:` 协议；本地图片仍限制在文档同目录，远程图片需要宿主注入 `ImageLoader`。
- 开关：`Document::parse_with_options` / `ReaderDocument::parse_with_options` 传入 `ParseOptions { html: false }` 可关闭 HTML 转译，此时 HTML 按原始文本显示；默认 `html: true`。
