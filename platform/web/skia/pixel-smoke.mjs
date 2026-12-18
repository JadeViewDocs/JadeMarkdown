import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { staticServer } from '../serve.mjs';

const root = resolve(process.argv[2] ?? fileURLToPath(new URL('./dist/', import.meta.url)));
const server = staticServer(root);
await new Promise(done => server.listen(0, '127.0.0.1', done));

try {
  for (const dpr of [1, 1.25, 1.5, 2]) {
    // A Playwright deviceScaleFactor override can leave Blink's actual
    // device-pixel-content-box at DPR 1. Use a real compositor scale.
    const browser = await chromium.launch({
      ...(process.env.CHROMIUM_EXECUTABLE ? {executablePath:process.env.CHROMIUM_EXECUTABLE}
        : {channel:process.platform === 'win32' ? 'msedge' : 'chrome'}),
      args:[`--force-device-scale-factor=${dpr}`], headless:true,
    });
    try {
      const page = await browser.newPage({ viewport:{ width:1263, height:829 }, deviceScaleFactor:dpr });
      let emojiRequests = 0;
      page.on('request', request => { if (request.url().endsWith('/NotoEmojiDemoSubset.ttf')) emojiRequests++; });
      await page.goto(`http://127.0.0.1:${server.address().port}/play/`);
      await page.waitForFunction(() => document.querySelector('#preview').width > 400);
      for (const cssWidth of [1263, 972, 520]) {
        await page.setViewportSize({ width:cssWidth, height:829 });
        if (cssWidth === 520) await page.locator('#viewport').scrollIntoViewIfNeeded();
        // Check the composed output, not just an exact readback of putImageData.
        await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
        const snapshot = await page.screenshot({ scale:'device' });
        const metrics = await page.evaluate(async png => {
          const canvas = document.querySelector('#preview'), rect = canvas.getBoundingClientRect();
          const actual = await new Promise(done => {
            const observer = new ResizeObserver(([entry]) => { observer.disconnect(); done(entry.devicePixelContentBoxSize.map(s=>[s.inlineSize,s.blockSize])); });
            observer.observe(canvas,{box:'device-pixel-content-box'});
          });
          const raster = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
          const image = await createImageBitmap(new Blob([Uint8Array.from(atob(png), c => c.charCodeAt(0))], {type:'image/png'}));
          const full = new OffscreenCanvas(image.width, image.height).getContext('2d');
          full.drawImage(image, 0, 0);
          const dpr = devicePixelRatio;
          const originX = Math.round(rect.left * dpr), originY = Math.round(rect.top * dpr);
          // Omit pixel-safe canvas edges, and analyze only the meaningful ink.
          const {width, height} = canvas;
          const region = full.getImageData(originX, originY, width, height).data;
          let ink = 0, diff = 0, large = 0, worst = 0;
          for (let y = 4; y < height - 4; y++) for (let x = 4; x < width - 4; x++) {
            const p = (y * width + x) * 4;
            if (raster[p] === 255 && raster[p + 1] === 255 && raster[p + 2] === 255) continue;
            ink++;
            const delta = Math.max(...[0,1,2].map(i => Math.abs(raster[p+i] - region[p+i])));
            worst = Math.max(worst, delta);
            if (delta) diff++;
            if (delta > 4) large++;
          }
          return { dpr, width, height, actual, dx:rect.left * dpr - originX, dy:rect.top * dpr - originY,
            dw:rect.width * dpr - width, dh:rect.height * dpr - height, ink, diff, large, worst };
        }, snapshot.toString('base64'));
        console.log(JSON.stringify({cssWidth, ...metrics}));
        if (process.env.PIXEL_SCREENSHOT && cssWidth === 1263)
          await page.screenshot({ path:`${process.env.PIXEL_SCREENSHOT}-${dpr}.png`, scale:'device' });
        if (process.env.MEASURE_BASELINE) continue;
        for (const name of ['dx','dy','dw','dh']) assert.ok(Math.abs(metrics[name]) < .05, `${name} not device-aligned`);
        assert.deepEqual(metrics.actual, [[metrics.width, metrics.height]], 'Canvas backing store matches the physical box');
        assert.ok(metrics.ink > 120);
        assert.equal(metrics.diff, 0, 'Browser-composited ink must not be resampled');
      }
      if (dpr === 1 && !process.env.MEASURE_BASELINE) {
        // Inspect Chromium's real system font selection, not its CSS list.
        // The one demo font download is only for the Skia renderer.
        await page.evaluate(() => {
          for (const [id, text] of Object.entries({plain:'😀', variation:'👍️', joined:'🧑‍💻', latin:'Hello', globe:'🌍'})) {
            const span = document.createElement('span');
            span.id = id;
            span.style.fontFamily = getComputedStyle(document.querySelector('#source')).fontFamily;
            span.textContent = text;
            document.body.append(span);
          }
        });
        const session = await page.context().newCDPSession(page);
        await session.send('DOM.enable'); await session.send('CSS.enable');
        const {root: {nodeId}} = await session.send('DOM.getDocument');
        const result = {};
        for (const id of ['plain','variation','joined','latin','globe']) {
          const {nodeId: item} = await session.send('DOM.querySelector', {nodeId, selector:`#${id}`});
          result[id] = (await session.send('CSS.getPlatformFontsForNode', {nodeId:item})).fonts;
        }
        for (const id of ['plain','variation','joined','globe','latin']) {
          assert.ok(result[id].length > 0 && result[id].every(font => !font.isCustomFont), id);
        }
        for (const id of ['plain','joined','globe']) {
          assert.equal(result[id].reduce((n,font) => n + font.glyphCount, 0), 1, `${id} should be one glyph`);
        }
        assert.equal(emojiRequests, 1);
        const color = await page.evaluate(() => {
          const canvas = new OffscreenCanvas(90,75), ctx = canvas.getContext('2d');
          ctx.font = '36px ui-monospace,Consolas,monospace';
          return ['🌍','🧑‍💻'].map(text => {
            ctx.clearRect(0,0,canvas.width,canvas.height);
            ctx.fillText(text,0,55);
            const pixels = ctx.getImageData(0,0,canvas.width,canvas.height).data;
            let count=0;
            for(let i=0;i<pixels.length;i+=4) {
              if (pixels[i+3]>100 && Math.max(pixels[i],pixels[i+1],pixels[i+2])-Math.min(pixels[i],pixels[i+1],pixels[i+2])>50) count++;
            }
            return count;
          });
        });
        assert.ok(color.every(count => count > 20), 'system Canvas renders globe and ZWJ with color');
        console.log(`PASS source uses browser system fonts; native Canvas colored globe/ZWJ: ${color.join('/')}; Skia separately loads its demo subset`);
      }
      await page.close();
    } finally {
      await browser.close();
    }
  }
} finally {
  server.close();
}
