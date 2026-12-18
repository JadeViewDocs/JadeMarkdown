import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { staticServer } from '../serve.mjs';

const dist = resolve(process.argv[2] ?? fileURLToPath(new URL('./dist/', import.meta.url)));
const server = process.env.GLYPH_TEST_URL ? null : staticServer(dist);
if (server) await new Promise(done => server.listen(0, '127.0.0.1', done));
const url = process.env.GLYPH_TEST_URL ?? `http://127.0.0.1:${server.address().port}/play/`;
const browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? { executablePath: process.env.CHROMIUM_EXECUTABLE, headless:true }
  : { channel: process.platform === 'win32' ? 'msedge' : 'chrome', headless:true });

try {
  const page = await browser.newPage({ viewport:{width:1263,height:829}, deviceScaleFactor:1 });
  const modules = new Set(), errors = [];
  page.on('response', response => {
    if (response.ok() && response.url().endsWith('/jade_skia_web.wasm')) modules.add(response.url());
  });
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(url);
  await page.waitForFunction(() => !document.getElementById('source').disabled);
  const source = page.locator('#source');
  async function raster(text) {
    await source.fill(text);
    return page.evaluate(async () => {
      await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(done))));
      const canvas = document.getElementById('preview');
      const { width, height } = canvas;
      const pixels = canvas.getContext('2d').getImageData(0, 0, width, height).data;
      let hash = 2166136261, ink = 0;
      for (let i = 0; i < pixels.length; i += 4) {
        for (let ch = 0; ch < 3; ch++) hash = Math.imul(hash ^ pixels[i + ch], 16777619);
        if (pixels[i] < 128 && pixels[i+1] < 128 && pixels[i+2] < 128) ink++;
      }
      return {width,height,hash,ink};
    });
  }
  for (const [label, fixture] of [
    ['heading', (han, n) => `# ${han} ${n} 段`],
    ['body', (han, n) => `# 预览\n\n${han} ${n} 段，正文。`],
  ]) {
    const a = await raster(fixture('第', 15));
    const b = await raster(fixture('第', 11));
    const otherHan = await raster(fixture('前', 15));
    assert.ok(a.ink > 30);
    assert.deepEqual([a.width,a.height], [b.width,b.height]);
    assert.notEqual(a.hash, otherHan.hash, `${label}: real Han glyphs still vary`);
    console.log(`${label} Hans+15=${a.hash}, Hans+11=${b.hash}, Han control=${otherHan.hash}`);
    assert.notEqual(a.hash, b.hash, `${label}: actual rendered pixels distinguish digits after Han`);
  }
  assert.equal(modules.size,1);
  assert.equal(await page.getByRole('heading', {name:'第 15 段',exact:true}).count(),0, 'not a DOM document');
  assert.deepEqual(errors,[]);
} finally {
  await browser.close();
  server?.close();
}
