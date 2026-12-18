import { mountEditor } from './sdk/browser.mjs';

const source = document.querySelector('#source');
const preview = document.querySelector('#preview');
const outline = document.querySelector('#outline');
const status = document.querySelector('#status');
const panes = document.querySelector('#panes');
const buttons = document.querySelectorAll('button[data-format]');
const views = document.querySelectorAll('button[data-view]');
const undo = document.querySelector('#undo'), redo = document.querySelector('#redo');
let controller;
const markdown = [
  '# JadeMarkdown', '',
  '原生项目的 Markdown 解析和编辑命令，在浏览器运行。中文 English 😀 可以混排。', '',
  '## 写一点试试', '',
  '选中文字试试 **加粗**、*斜体*、`行内代码`。', '',
  '- [x] 双栏实时预览', '- [ ] 改改标题，看看大纲', '',
  '## 表格与引用', '',
  '| 支持 | 示例 |',
  '| --- | --- |',
  '| 混排 | 中文 + English + 🧑‍💻 |',
  '| HTML 白名单 | <mark>标记</mark> 与 H<sub>2</sub>O |', '',
  '> 网页排版、选择和输入法由浏览器负责。', '',
  '```rust',
  'fn main() {',
  '    println!("Hello, JadeMarkdown");',
  '}',
  '```',
  '',
].join('\n');

const applyView = (mode) => {
  panes.dataset.mode = mode;
  for (const b of views) b.setAttribute('aria-pressed', String(b.dataset.view === mode));
  for (const b of buttons) b.disabled = mode === 'preview';
  undo.disabled = mode === 'preview' || !controller?.getState().canUndo;
  redo.disabled = mode === 'preview' || !controller?.getState().canRedo;
};
const report = (message) => {
  if (status.textContent !== String(message)) status.textContent = String(message);
};
function sourceHeading(offset) {
  // Measure soft wrapping at the real textarea width with browser layout.
  // No caret movement, synthesized font metrics, dictionary or scroll ratio.
  const mirror = document.createElement('div');
  const css = getComputedStyle(source);
  for (const p of ['font', 'padding', 'letterSpacing', 'wordSpacing', 'tabSize', 'lineHeight', 'direction']) mirror.style[p] = css[p];
  Object.assign(mirror.style, { position: 'fixed', visibility: 'hidden', pointerEvents: 'none',
    top: '0', left: '0', boxSizing: 'border-box', width: `${source.clientWidth}px`,
    whiteSpace: 'pre-wrap', overflowWrap: 'break-word',
  });
  const marker = document.createElement('span');
  marker.textContent = '\u200b';
  mirror.append(source.value.slice(0, offset), marker, source.value.slice(offset));
  document.body.append(mirror);
  source.scrollTop = marker.getBoundingClientRect().top - mirror.getBoundingClientRect().top - 12;
  mirror.remove();
}
try {
  controller = await mountEditor({ source, preview, markdown, onError: report, onUpdate({ state, outline: entries }) {
    const list = document.createElement('ul');
    for (const item of entries) {
      const li = document.createElement('li'), button = document.createElement('button');
      button.type = 'button';
      button.textContent = item.text || '未命名标题';
      button.style.paddingInlineStart = `${10 + (item.level - 1) * 12}px`;
      button.onclick = () => {
        const target = controller.getPreviewTarget(item.block, state.revision);
        if (!target) return;
        if (panes.dataset.mode !== 'source') preview.scrollTop += target.getBoundingClientRect().top - preview.getBoundingClientRect().top - 12;
        if (panes.dataset.mode !== 'preview' && item.sourceStart !== null) sourceHeading(item.sourceStart);
      };
      li.append(button); list.append(li);
    }
    outline.replaceChildren(list);
    if (controller) applyView(panes.dataset.mode);
    report(entries.length ? `文档大纲：${entries.length} 个标题` : '文档没有标题');
  } });
  source.disabled = false;
  for (const b of buttons) {
    b.addEventListener('mousedown', (event) => event.preventDefault());
    b.onclick = () => { controller.format(b.dataset.format); source.focus(); };
  }
  undo.onclick = () => controller.undo(); redo.onclick = () => controller.redo();
  for (const b of views) b.onclick = () => applyView(b.dataset.view);
  applyView('split');
} catch (error) { report(`无法载入编辑器：${String(error)}`); }
