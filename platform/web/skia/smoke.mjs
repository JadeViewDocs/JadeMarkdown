import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { brotliCompressSync } from 'node:zlib';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { staticServer } from '../serve.mjs';

const dir = resolve(process.argv[2] ?? fileURLToPath(new URL('./dist/', import.meta.url)));
const server = staticServer(dir);
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? { executablePath: process.env.CHROMIUM_EXECUTABLE, headless: true }
  : { channel: process.platform === 'win32' ? 'msedge' : 'chrome', headless: true });
const base = `http://127.0.0.1:${server.address().port}/play/`;
const raster = () => {
  const c = document.querySelector('canvas');
  const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
  let hash = 2166136261, dark = 0, colored = 0;
  for (let i = 0; i < d.length; i += 4) {
    for (let ch = 0; ch < 3; ch++) hash = Math.imul(hash ^ d[i + ch], 16777619);
    if (d[i] < 100 && d[i + 1] < 100 && d[i + 2] < 100) dark++;
    if (Math.max(d[i], d[i + 1], d[i + 2]) - Math.min(d[i], d[i + 1], d[i + 2]) > 80) colored++;
  }
  return { w:c.width, h:c.height, hash, dark, colored };
};

try {
  for (const [width, dpr] of [[1248, 1], [520, 2]]) {
    const page = await browser.newPage({viewport:{width,height:900}, deviceScaleFactor:dpr});
    const errors = [], wasm = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('response', r => {
      if (r.url().endsWith('.wasm')) wasm.push([new URL(r.url()).pathname, r.status(), r.headers()['content-type']]);
    });
    await page.goto(base);
    await page.getByRole('status').filter({ hasText:'Skia 预览就绪' }).waitFor();
    assert.ok(wasm.some(([n, s, mime]) => n.includes('renderer/pkg/') && s === 200 && mime === 'application/wasm'));
    if (process.env.SCREENSHOT && width > 1000) await page.screenshot({path:process.env.SCREENSHOT});
    const source = page.getByRole('textbox', {name:'Markdown 源码'});
    const before = await page.evaluate(raster);
    assert.ok(before.dark > 120);
    assert.ok(Math.abs(before.w - dpr * await page.locator('canvas').evaluate(e => e.getBoundingClientRect().width)) < .05);
    const extra = Array.from({length:30}, (_,i) => `## 窗口测试 ${i}\n\n中文 English 视口切片。\n`).join('\n');
    await source.fill('# 改变后甲乙丙 🚀\n\n表格与中文 English。\n\n' + extra);
    await page.getByRole('status').filter({hasText:'31 个标题'}).waitFor();
    // Browser fill leaves the caret at the end of the document. In split mode
    // the preview now follows it, so explicitly return to the emoji fixture.
    await page.locator('#viewport').evaluate(viewport => { viewport.scrollTop = 0; });
    await page.waitForFunction(() => document.querySelector('#viewport').scrollTop === 0);
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    const after = await page.evaluate(raster);
    assert.ok(after.dark > 120);
    assert.ok(after.colored > 32, 'Color Emoji is visible in the otherwise greyscale updated preview');
    assert.notEqual(after.hash, before.hash);
    assert.ok(Math.abs(after.w - before.w) <= 2);
    assert.equal(await page.locator('canvas').count(), 1);
    assert.equal(await page.getByRole('heading', {name:'改变后甲乙丙 🚀'}).count(), 0, 'Not an HTML preview');
    const direct = await page.evaluate(async () => {
      // Separate runtime, no DOM renderer: call the real exported raster with
      // the same viewport/input, then compare its RGBA hash with canvas readback.
      const init = (await import('./renderer/pkg/jade_skia_web.mjs')).default;
      const module = await init();
      const assets = ['DejaVuSans.ttf', 'DroidSansFallbackFull.ttf', 'NotoEmojiDemoSubset.ttf'];
      for (const [role, file] of assets.entries()) {
        const bytes = new Uint8Array(await (await fetch(`./fonts/${file}`)).arrayBuffer());
        module.HEAPU8.set(bytes, module._jade_input(bytes.length));
        if (!module._jade_font(role)) throw new Error('Unable to set reference font');
      }
      const bytes = new TextEncoder().encode(document.querySelector('textarea').value);
      module.HEAPU8.set(bytes, module._jade_input(bytes.length));
      if (!module._jade_set_document(bytes.length, 1)) throw new Error('Unable to set reference Markdown');
      const v = document.getElementById('viewport'), c = document.querySelector('canvas');
      module._jade_layout(v.clientWidth);
      const ptr = module._jade_paint(c.width, c.height, Math.round(v.scrollTop * devicePixelRatio) / devicePixelRatio, devicePixelRatio);
      if (!ptr) throw new Error('Reference raster returned no frame');
      const data = module.HEAPU8.subarray(ptr, ptr + c.width * c.height * 4);
      let hash = 2166136261;
      for (let i = 0; i < data.length; i += 4) for (let ch = 0; ch < 3; ch++) {
        hash = Math.imul(hash ^ data[i + ch], 16777619);
      }
      return hash;
    });
    assert.equal(direct, after.hash, 'Canvas shows the bytes from the actual Skia export');
    await page.getByText('文档大纲', {exact:true}).click();
    await page.getByRole('button', {name:'窗口测试 28',exact:true}).click();
    await page.waitForFunction(() => document.getElementById('viewport').scrollTop > 500);
    await page.evaluate(() => new Promise(requestAnimationFrame));
    const scrolled = await page.evaluate(raster);
    assert.notEqual(scrolled.hash, after.hash);
    const hashBefore = after.hash;
    await page.getByRole('button', {name:'撤销',exact:true}).click();
    await page.getByRole('status').filter({hasText:'3 个标题'}).waitFor();
    assert.notEqual((await page.evaluate(raster)).hash, hashBefore);
    assert.deepEqual(errors, []);
    console.log(`PASS Skia canvas width=${width} DPR=${dpr}; ink ${before.dark} → ${after.dark}, colored ${before.colored} → ${after.colored}, RGBA hashes ${before.hash} → ${after.hash} (native export identical), scroll ${scrolled.hash}.`);
    await page.close();
  }
  const page = await browser.newPage();
  await page.route('**/renderer/pkg/*.wasm', r => r.abort());
  await page.goto(base);
  await page.getByRole('status').filter({hasText:'无法载入 Skia'}).waitFor();
  assert.equal((await page.evaluate(raster)).dark, 300*150, 'Unpainted canvas stays clear (reads as black from an opaque context)');
  assert.equal(await page.getByRole('textbox').isDisabled(),true);
  console.log('PASS renderer Wasm failure stops preview entirely and reports the error');
  for (const name of ['renderer/pkg/jade_skia_web.wasm', 'renderer/pkg/jade_skia_web.mjs', 'sdk/pkg/jade_markdown_web_bg.wasm',
    'fonts/DejaVuSans.ttf', 'fonts/DroidSansFallbackFull.ttf', 'fonts/NotoEmojiDemoSubset.ttf']) {
    const bytes = await readFile(resolve(dir, name));
    console.log(`${name}: ${bytes.length} B raw / ${brotliCompressSync(bytes).length} B Brotli`);
  }
} finally {
  await browser.close();
  server.close();
}
