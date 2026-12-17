# JadeMarkdown

中文排版清晰，英文流畅。🌱

**Native Android** · Markdown 原生渲染

```rust
let text = "你好，Android 🌱";
    println!("{text}");
```

![Local alpha image](alpha.png)

| 内容 | 示例 |
| :--- | :--- |
| 混合文字 | Hello，世界 |
| 行内代码 | `fn main()` |
| 状态 | Ready |

> 向上滑动继续阅读。双指缩放，点击代码右上角复制，长按文字查看选词。

- [x] 本地图片
- [x] 代码与表格
- [ ] 你的下一篇文档

## 原生阅读体验

打开一份 Markdown，不需要先启动浏览器。正文、标题和代码共享同一份文档，字号变化时也能找到原来的段落。

[查看链接目标](https://github.com/JadeViewDocs/JadeMarkdown)

### 一个简单的例子

```javascript
function greet(name) {
    return `Hi, ${name}!`;
}
```

---

## 从这里继续

这一段用来观察屏幕旋转前后的阅读位置。手机横过来时，每一行能装下更多文字。

- 段落自动换行
- 表格适应视口
- 图片从本地目录读取

> 只有实际发生变化，才需要再画一帧。
