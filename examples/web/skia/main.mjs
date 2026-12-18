import { bindSkiaEditor } from './renderer/editor.mjs';
import { createSkiaView } from './renderer/browser.mjs';
import { mountToolbar } from './renderer/toolbar.mjs';
import { createSplitScrollSync } from './scroll-sync.mjs';

const source = document.querySelector('#source');
const viewport = document.querySelector('#viewport');
const canvas = document.querySelector('#preview');
const status = document.querySelector('#status');
const outline = document.querySelector('#outline');
const panes = document.querySelector('#panes');
const report = (value) => { if (status.textContent !== String(value)) status.textContent = String(value); };

const markdown = [
  '# JadeMarkdown · Skia', '',
  '这次右侧不走 HTML 预览。真正的 JadeMarkdown 渲染器在浏览器绘制像素。', '',
  '## 中英混排', '', '中文 English 😀、**加粗**、*斜体*、`行内代码`。', '',
  '- [x] 原生渲染器输出 Canvas 像素', '- [ ] 编辑左边文字，观察右边实时变化', '',
  '## 表格和引用', '', '| 特性 | 对照 |', '| --- | --- |', '| 排版 | Skia |', '| 编辑 | 浏览器输入法 |', '',
  '> 主机负责输入、选区、浏览器滚动和工具栏。', '', '```rust', 'fn main() {', '    println!("Hello Skia!");', '}', '```',
].join('\n');

async function font(name) {
  const response = await fetch(new URL(`./fonts/${name}`, import.meta.url));
  if (!response.ok) throw new Error(`Could not load ${name}`);
  return new Uint8Array(await response.arrayBuffer());
}
try {
  const [latin, chinese, emoji] = await Promise.all([
    font('DejaVuSans.ttf'), font('DroidSansFallbackFull.ttf'), font('NotoEmojiDemoSubset.ttf'),
  ]);
  let scrollSync, editor;
  const renderer = await createSkiaView({ viewport, canvas, spacer: document.querySelector('#spacer'),
    fonts: { latin, chinese, emoji }, onError: report,
    onLayout(info) { scrollSync?.onLayout(info); },
    onPaint() { editor?.redraw(); },
    onOutline({headings, serial}) {
      const list = document.createElement('ul');
      for (const item of headings) {
        const li = document.createElement('li'), button = document.createElement('button');
        button.textContent = item.text || '未命名标题';
        button.style.paddingInlineStart = `${10 + (item.level - 1) * 12}px`;
        button.onclick = () => {
          const y = renderer.getHeadingOffset(item.block, serial);
          if (y !== null) viewport.scrollTop = Math.max(0, y - 12);
        };
        li.append(button); list.append(li);
      }
      outline.replaceChildren(list);
      report(`Skia 预览就绪 · ${headings.length} 个标题`);
    },
  });
  scrollSync = createSplitScrollSync({source, viewport, renderer});
  // Explicit open is the only call that creates the Rust editor. Both modes
  // transact against this exact instance and render its current projection.
  renderer.setMarkdown(markdown);
  let toolbar, serial;
  const toolbarState = ({mode,readOnly,canUndo,canRedo,formats}) => {
    toolbar?.setState({mode,readOnly,canUndo,canRedo,formats});
    const visual = mode === 'visual';
    const label = document.querySelector('#rendered-label');
    const labelText = visual ? (readOnly ? 'Skia 可视化 · 只读' : 'Skia 可视化编辑') : 'Skia 实时预览';
    const description = visual ? (readOnly ? '可视化文档，只读' : '可视化文档，点击文字开始编辑') : '滚动预览';
    if (label.textContent !== labelText) label.textContent = labelText;
    if (viewport.getAttribute('aria-label') !== description) viewport.setAttribute('aria-label', description);
  };
  editor = bindSkiaEditor({renderer,source,viewport,canvas,onError:report,
    onUpdate(state) {
      if (state.serial !== serial) {
        serial = state.serial;
        scrollSync.setDocument(state.text, serial, state.raw);
      }
      toolbarState(state);
    },
  });
  toolbar = mountToolbar(document.querySelector('#editor-toolbar'), {
    onAction({type, id, value}) {
      if (type === 'format') editor.format(id);
      if (type === 'history') editor[id]();
      if (type === 'view' && ['source', 'visual', 'split'].includes(id)) {
        panes.dataset.mode = id;
        editor.setMode(id);
      }
      if (type === 'lock') editor.setReadOnly(value);
    },
  });
  toolbarState(editor.getState());
} catch (error) { report(`无法载入 Skia：${String(error)}`); }
