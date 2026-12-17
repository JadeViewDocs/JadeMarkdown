# HTML 白名单示例

这个文件用来验收 Markdown 内嵌 HTML 的白名单转译效果。样式属性会被忽略，脚本、样式表等危险内容会被丢弃。

<!-- HTML 注释不显示 -->

## 行内标签

行内标签：<b>粗体 b</b>、<strong>强调 strong</strong>、<i>斜体 i</i>、<em>强调 em</em>、<u>下划线 u</u>、<s>删除线 s</s>、<del>删除 del</del>、<code>inline code</code>、<kbd>Ctrl</kbd> + <kbd>C</kbd>、<mark>高亮 mark</mark>、H<sub>2</sub>O、x<sup>2</sup>，以及 <a href="https://example.com">HTML 链接</a>。

第一行<br>第二行用 `<br>` 换行。

## 块级容器

<div align="center">
  <strong>居中容器</strong><br>
  居中的说明文字，包含一个 <a href="https://example.com">链接</a>。
</div>

<p align="right">右对齐段落</p>

> Markdown 引用里也可以混用 <u>HTML 下划线</u> 和 <sup>上标</sup>。

<blockquote>
  <p>这是 HTML 的引用块。</p>
</blockquote>

### 列表

<ul>
  <li>无序项一</li>
  <li>无序项二，带 <strong>粗体</strong></li>
</ul>

<ol>
  <li>有序项一</li>
  <li>有序项二</li>
</ol>

### 代码与分割线

<pre><code class="language-rust">fn main() {
    println!("hello html");
}</code></pre>

<hr>

### 折叠块

<details>
<summary>点击展开：details / summary</summary>

这里可以放 Markdown 段落，也可以放 HTML。

<p align="center">折叠区域内的居中段落</p>

</details>

## 图片

<p align="center">
  <img src="media/alpha.png" alt="本地图片示例" width="120">
</p>

## 应被忽略的内容

<div style="color: red; background: yellow">inline style 应被忽略，文字保持主题样式</div>

<style>
.ignored { color: red; }
</style>

<script>alert("script should be dropped")</script>
