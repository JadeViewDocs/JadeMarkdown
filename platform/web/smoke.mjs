import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { brotliCompressSync } from 'node:zlib';
import { chromium } from 'playwright-core';
import { staticServer } from './serve.mjs';

const server = staticServer();
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const port = server.address().port;
const browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? { executablePath: process.env.CHROMIUM_EXECUTABLE, headless: true }
  : { channel: process.platform === 'win32' ? 'msedge' : 'chrome', headless: true });
try {
  const page = await browser.newPage({ viewport: { width: 1248, height: 940 } });
  const errors = [];
  let wasm;
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('response', (r) => { if (r.url().endsWith('.wasm')) wasm = [r.status(), r.headers()['content-type']]; });
  await page.goto(`http://127.0.0.1:${port}/play/`);
  const source = page.getByRole('textbox', { name: 'Markdown 源码' });
  const preview = page.getByRole('article', { name: '解析后的 Markdown' });
  await source.waitFor();
  await preview.getByRole('heading', { name: 'JadeMarkdown' }).waitFor();
  assert.deepEqual(wasm, [200, 'application/wasm']);
  if (process.env.SCREENSHOT) await page.screenshot({ path: process.env.SCREENSHOT });
  // Actual browser input enters the same editor transaction and repaints.
  const input = '# 实时预览 😀\n\n中文 English 与 **粗体**\n\n' + [
    '- [x] 已完成', '', '| 字段 | 内容 |', '| --- | --- |', '| 一 | 二 |', '',
    '<mark>安全标签</mark> <script>window.__unsafe = true</script>', '',
    '[不要执行](javascript:alert%281%29)', '',
    ...Array.from({ length: 12 }, (_, i) => `## 第 ${i} 节\n\n${'长内容 mixed English 中文 😀 '.repeat(7)}\n`),
    '## 同名', '', '正文甲', '', '## 同名', '', '正文乙',
  ].join('\n');
  await source.fill(input);
  await preview.getByRole('heading', { name: '实时预览 😀' }).waitFor();
  assert.equal(await preview.getByText('粗体', { exact: true }).evaluate(n => n.tagName), 'STRONG');
  assert.equal(await preview.getByRole('table').count(), 1);
  assert.equal(await preview.locator('input[type="checkbox"]:checked').count(), 1);
  assert.equal(await preview.locator('mark').textContent(), '安全标签');
  assert.equal(await preview.locator('script, a[href^="javascript:"]').count(), 0);
  assert.equal(await page.evaluate(() => window.__unsafe), undefined);
  assert.equal(await preview.getByRole('heading', { name: '同名', exact: true }).count(), 2);
  // Both outline occurrences exist and a far jump moves the actual preview host.
  await page.getByText('文档大纲', { exact: true }).click();
  await page.getByRole('navigation', { name:'文档大纲' }).getByRole('button', { name: '同名', exact: true }).last().click();
  const stats = () => page.evaluate(() => ({ source:document.querySelector('textarea').scrollTop, preview:document.querySelector('article').scrollTop }));
  assert.ok((await stats()).preview > 500);
  await page.getByRole('button', { name: '源码', exact:true }).click();
  await source.evaluate(e=>{e.setSelectionRange(3, 3);e.scrollTop=0;});
  await page.getByRole('navigation', { name:'文档大纲' }).getByRole('button', { name: '第 8 节', exact: true }).click();
  assert.ok((await stats()).source > 300);
  assert.equal(await source.evaluate(e=>e.selectionStart), 3);
  await page.getByRole('button', { name: '双栏', exact:true }).click();
  const at = input.indexOf('中文 English');
  await source.evaluate((el, at) => { el.focus(); el.setSelectionRange(at, at + '中文 English'.length); }, at);
  await page.getByRole('button', { name: '加粗', exact:true }).click();
  assert.ok((await source.inputValue()).includes('**中文 English**'));
  await page.getByRole('button', { name: '撤销', exact:true }).click();
  assert.equal(await source.inputValue(), input);
  await page.getByRole('button', { name: '重做', exact:true }).click();
  assert.ok((await source.inputValue()).includes('**中文 English**'));
  const height = () => preview.getByText(/^长内容 mixed English/).first().evaluate(n=>n.getBoundingClientRect().height);
  const wide = await height();
  await page.setViewportSize({width: 390, height: 844});
  const narrow = await height();
  assert.ok(narrow > wide, 'Browser wraps mixed-script paragraphs more at narrow width');
  const bridge = await page.evaluate(async () => {
    const { createEditor } = await import('./sdk/browser.mjs');
    const raw = '\uFEFF# 标题\r\n\r\n中😀a\r\n\r\n## 同名\r\n\r\n## 同名\r\n';
    const editor = await createEditor(raw);
    const initial = JSON.parse(editor.state());
    const next = initial.source.replace('中😀a', '中😀英国');
    const cursor = next.indexOf('英国') + 2;
    editor.applyInput(initial.revision,next,cursor,cursor,false);
    const edited = editor.sourceText();
    let stale = false;
    try { editor.applyInput(initial.revision,next,cursor,cursor,false); } catch { stale = true; }
    const projection = JSON.parse(editor.preview());
    editor.undo();
    const undone = editor.sourceText();
    editor.free();
    const disabled = await createEditor('<h2>仅源码</h2>', {allowHtml:false});
    const htmlDisabled = JSON.parse(disabled.preview()).outline.length === 0;
    disabled.free();
    return { raw, edited, undone, stale, next, headings:projection.outline, htmlDisabled };
  });
  assert.equal(bridge.undone, bridge.raw);
  assert.ok(bridge.edited.startsWith('\uFEFF# 标题\r\n') && bridge.edited.includes('中😀英国\r\n'));
  assert.equal(bridge.headings[1].sourceStart, bridge.next.indexOf('## 同名'));
  assert.notEqual(bridge.headings[1].block, bridge.headings[2].block);
  assert.ok(bridge.stale && bridge.htmlDisabled);
  assert.deepEqual(errors, []);
  const names = ['index.html','style.css','main.mjs','sdk/browser.mjs','sdk/pkg/jade_markdown_web.js','sdk/pkg/jade_markdown_web_bg.wasm'];
  let raw = 0, br = 0;
  for (const name of names) {
    const bytes = await readFile(new URL(`dist/${name}`, import.meta.url));
    const compressed = brotliCompressSync(bytes).length;
    raw += bytes.length; br += compressed;
    console.log(`${name}: ${bytes.length} B raw / ${compressed} B brotli`);
  }
  console.log(`PASS: Browser input/preview, markup policies, CJK/emoji wrap, outline navigation, history and UTF-16 bridge. width test ${wide}→${narrow}px; total ${raw} B raw /${br} B brotli.`);
} finally {
  await browser.close();
  server.close();
}
