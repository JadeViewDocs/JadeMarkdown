import { mountEditor } from './sdk/browser.mjs';
import { createSkiaView, installDemoEmojiFont } from './renderer/browser.mjs';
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
  await installDemoEmojiFont(emoji);
  let scrollSync;
  const renderer = await createSkiaView({ viewport, canvas, spacer: document.querySelector('#spacer'),
    fonts: { latin, chinese, emoji }, onError: report,
    onLayout(info) { scrollSync?.onLayout(info); },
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
  // No DOM preview is passed to this adapter: actual parsed layout happens
  // once, in the Skia module. The other Wasm module supplies only transactions.
  let toolbar;
  const editor = await mountEditor({source, markdown, onError:report,
    onUpdate({state}) {
      scrollSync.setDocument(state.source, renderer.setMarkdown(state.source));
      toolbar?.setState({canUndo: state.canUndo, canRedo: state.canRedo});
    },
  });
  let mode = 'split', locked = false;
  toolbar = mountToolbar(document.querySelector('#editor-toolbar'), {
    onAction({type, id, value}) {
      if (type === 'format') editor.format(id);
      if (type === 'history') editor[id]();
      if (type === 'view') mode = id;
      if (type === 'lock') locked = value;
      if (type === 'view' || type === 'lock') {
        panes.dataset.mode = mode;
        source.readOnly = locked || mode === 'preview';
        toolbar.setState({mode, readOnly: locked});
      }
    },
  });
  const {canUndo, canRedo} = editor.getState();
  toolbar.setState({canUndo, canRedo});
  source.disabled = false;
} catch (error) { report(`无法载入 Skia：${String(error)}`); }
