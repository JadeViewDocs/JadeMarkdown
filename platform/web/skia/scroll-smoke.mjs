import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { staticServer } from '../serve.mjs';

const dir = resolve(process.argv[2] ?? fileURLToPath(new URL('./dist/', import.meta.url)));
const server = staticServer(dir);
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const fixture = [
  '# Scroll fixture', '',
  ...Array.from({length:6}, (_, i) => `开头 ${i} 中文 😀\n`), '',
  '## A long paragraph', '',
  '中文 English 😀 and narrow wraps around width '.repeat(48), ...Array(42).fill(''),
  '## Row geometry', '', '| Name | Value |', '| --- | --- |',
  ...Array.from({length:28}, (_, i) => `| 表格行 ${i} | ${'不同的折行 mixed English 中文 😀 '.repeat(9)} |`),
  '', '## After the table', '',
  ...Array.from({length:27}, (_, i) => `段落 ${i}\n\n这是后面的内容。\n`),
].join('\n');

const data = () => {
  const s = document.querySelector('#source'), p = document.querySelector('#viewport');
  return {s:s.scrollTop, p:p.scrollTop, sMax:s.scrollHeight-s.clientHeight, pMax:p.scrollHeight-p.clientHeight,
    active:document.activeElement?.id, selection:[s.selectionStart,s.selectionEnd,s.selectionDirection]};
};

// Independent reference: call Wasm geometry directly, then locate that byte
// in a separate browser measurement of the actual textarea wrapping.
async function reference(page) {
  return page.evaluate(async () => {
    const s = document.querySelector('#source'), p = document.querySelector('#viewport');
    if (!window.__scrollReference) {
      const init = (await import('./renderer/pkg/jade_skia_web.mjs')).default;
      const module = await init();
      const fonts = ['DejaVuSans.ttf','DroidSansFallbackFull.ttf','NotoEmojiDemoSubset.ttf'];
      for (const [role, file] of fonts.entries()) {
        const bytes = new Uint8Array(await (await fetch(`./fonts/${file}`)).arrayBuffer());
        module.HEAPU8.set(bytes, module._jade_input(bytes.length));
        if (!module._jade_font(role)) throw new Error('Reference font rejected');
      }
      const encoded = new TextEncoder().encode(s.value);
      module.HEAPU8.set(encoded, module._jade_input(encoded.length));
      if (!module._jade_set_document(encoded.length, 1)) throw new Error('Reference source rejected');
      window.__scrollReference = {module, encoded, width:0};
    }
    const r = window.__scrollReference, module = r.module;
    if (r.width !== p.clientWidth) { r.width = p.clientWidth; module._jade_layout(r.width); }
    const ptr = module._jade_source_anchor(p.scrollTop + 12);
    if (!ptr) throw new Error('No anchor at the current preview scroll');
    const data = new DataView(module.HEAPU8.buffer, ptr, 8);
    const byte = data.getUint32(0, true), inset = Math.max(0, data.getFloat32(4, true));
    const from = new TextDecoder().decode(r.encoded.subarray(0, byte)).length;
    const css = getComputedStyle(s), mirror = document.createElement('div'), marker = document.createElement('span');
    Object.assign(mirror.style, {position:'fixed', top:'0',left:'0', visibility:'hidden',
      width:`${s.clientWidth}px`, boxSizing:'border-box', margin:'0',border:'0',
      fontFamily:css.fontFamily,fontSize:css.fontSize,fontWeight:css.fontWeight,fontStyle:css.fontStyle,
      fontStretch:css.fontStretch,fontVariant:css.fontVariant,lineHeight:css.lineHeight,
      padding:css.padding,whiteSpace:css.whiteSpace,overflowWrap:css.overflowWrap,
      wordBreak:css.wordBreak,letterSpacing:css.letterSpacing,wordSpacing:css.wordSpacing,
      tabSize:css.tabSize,direction:css.direction});
    marker.textContent = '\u200b';
    mirror.append(s.value.slice(0, from), marker, s.value.slice(from));
    document.body.append(mirror);
    const expectedSource = marker.getBoundingClientRect().top - mirror.getBoundingClientRect().top + inset - 12;
    mirror.remove();
    return { byte, inset, line: s.value.slice(0, from).split('\n').length,
      delta: s.scrollTop - expectedSource, x: s.scrollTop / (s.scrollHeight-s.clientHeight),
      y: p.scrollTop / (p.scrollHeight-p.clientHeight) };
  });
}

const frames = (page) => page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));

async function dragScrollbar(page, selector) {
  const track = await page.locator(selector).evaluate(el => {
    const box = el.getBoundingClientRect();
    return { x:box.left + el.clientWidth + 8, y:box.top + 8, height:el.clientHeight,
      gutter:box.width-el.clientWidth, top:box.top };
  });
  await page.mouse.move(track.x, track.y);
  await page.mouse.down();
  await page.mouse.move(track.x, track.y + track.height * 0.36, {steps:9});
  await page.mouse.up();
  return track;
}

try {
  for (const dpr of [1, 1.5]) {
    const browser = await chromium.launch({
      ...(process.env.CHROMIUM_EXECUTABLE ? {executablePath:process.env.CHROMIUM_EXECUTABLE}
        : {channel:process.platform === 'win32' ? 'msedge' : 'chrome'}),
      ignoreDefaultArgs:['--hide-scrollbars'],
      args:[`--force-device-scale-factor=${dpr}`], headless:true,
    });
    try {
      const page = await browser.newPage({viewport:{width:1263,height:890}, deviceScaleFactor:dpr});
      const errors = [];
      page.on('pageerror', e => errors.push(e.message));
      await page.goto(`http://127.0.0.1:${server.address().port}/play/`);
      await page.waitForFunction(() => document.getElementById('preview').width > 360);
      await page.addStyleTag({content:`#source::-webkit-scrollbar,#viewport::-webkit-scrollbar{width:20px}
        #source::-webkit-scrollbar-thumb,#viewport::-webkit-scrollbar-thumb{background:#778;border-radius:4px}
        #source::-webkit-scrollbar-track,#viewport::-webkit-scrollbar-track{background:#eef}`});
      const source = page.locator('#source');
      await source.fill(fixture);
      await page.getByRole('status').filter({hasText:'4 个标题'}).waitFor();
      const toTop = async (id) => {
        await page.evaluate(id => { document.getElementById(id).scrollTop = 0; }, id);
        await page.waitForFunction(() => !document.querySelector('#source').scrollTop && !document.querySelector('#viewport').scrollTop);
      };
      // fill() leaves the native caret at EOF; first move it to the beginning
      // so its deferred reveal cannot race the exact programmatic edge check.
      await source.press('Control+Home');
      await page.waitForFunction(() => {
        const source = document.querySelector('#source');
        return source.selectionStart === 0 && source.selectionEnd === 0;
      });
      await frames(page);
      await toTop('source');
      await source.evaluate(el => { el.focus({preventScroll:true}); el.setSelectionRange(2, 7, 'backward'); });
      const before = await page.evaluate(data);
      const box = await source.boundingBox();
      await page.mouse.move(box.x + 70, box.y + 100);
      await page.mouse.wheel(0, 680);
      await page.waitForFunction(() => document.querySelector('#source').scrollTop > 300 && document.querySelector('#viewport').scrollTop > 50);
      await frames(page);
      const forward = await reference(page);
      assert.ok(Math.abs(forward.delta) < 38, `source wheel not on corresponding wrapped text: ${JSON.stringify(forward)}`);
      assert.deepEqual((await page.evaluate(data)).selection, before.selection);
      assert.equal((await page.evaluate(data)).active, before.active);

      await toTop('source');
      await frames(page);
      const track = await dragScrollbar(page, '#viewport');
      try {
        await page.waitForFunction(() => document.querySelector('#viewport').scrollTop > 600 && document.querySelector('#source').scrollTop > 400, null, {timeout:5000});
      } catch (error) {
        throw new Error(`Scrollbar did not scroll both panes: ${JSON.stringify({track, state:await page.evaluate(data), errors})}`, {cause:error});
      }
      await frames(page);
      const backward = await reference(page);
      assert.ok(Math.abs(backward.delta) < 18, `preview scrollbar not on corresponding source row: ${JSON.stringify(backward)}`);
      assert.ok(Math.abs(backward.x - backward.y) > .025, 'different geometry should not produce the same scroll percentage');
      const hold = await page.evaluate(data);
      await frames(page);
      assert.deepEqual(await page.evaluate(data), hold, 'reflected scroll did not chase itself');
      await page.setViewportSize({width:994,height:820});
      await frames(page);
      await frames(page);
      const resized = await reference(page);
      assert.ok(Math.abs(resized.line - backward.line) <= 3, `resize lost the source anchor: ${JSON.stringify({backward,resized})}`);
      assert.deepEqual((await page.evaluate(data)).selection, before.selection);
      assert.equal((await page.evaluate(data)).active, hold.active);
      await page.evaluate(() => { const p = document.querySelector('#viewport'); p.scrollTop = p.scrollHeight; });
      await page.waitForFunction(() => {
        const s = document.querySelector('#source'), p = document.querySelector('#viewport');
        return [s,p].every(e => Math.abs(e.scrollHeight-e.clientHeight-e.scrollTop) <= 1);
      });
      await toTop('viewport');
      assert.deepEqual(errors, []);
      console.log(`PASS Chromium DPR ${dpr}: wheel text line ${forward.line} (${forward.delta.toFixed(1)} CSS px), preview scrollbar source ${backward.line} (${backward.delta.toFixed(1)} CSS px), resize ${resized.line}, selection/edges/no echo.`);
    } finally { await browser.close(); }
  }
} finally { await new Promise((done) => server.close(done)); }
