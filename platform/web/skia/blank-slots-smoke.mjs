import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {staticServer} from '../serve.mjs';

const server = staticServer(resolve(process.argv[2] ?? 'target/blank-slots-dist'));
await new Promise(done => server.listen(0, '127.0.0.1', done));
const browser = await chromium.launch({
  ...(process.env.CHROMIUM_EXECUTABLE
    ? {executablePath: process.env.CHROMIUM_EXECUTABLE}
    : {channel: process.platform === 'win32' ? 'msedge' : 'chrome'}),
  headless: true,
});
try {
  for (const dpr of [1, 1.5]) {
    const page = await browser.newPage({viewport: {width: 1100, height: 800}, deviceScaleFactor: dpr});
    const preview = page.locator('#preview');
    const source = page.locator('#source');
    const frames = () => page.evaluate(() => new Promise(done =>
      requestAnimationFrame(() => requestAnimationFrame(done))));
    const expectSource = async expected => {
      try {
        await page.waitForFunction(expected => document.querySelector('#source').value === expected, expected, {timeout: 2500});
      } catch (e) {
        console.error({expected, actual: await source.inputValue(), status: await page.locator('#status').textContent()});
        throw e;
      }
    };
    const button = name => page.getByRole('button', {name, exact: true});
    const place = async zone => {
      const point = await preview.evaluate((canvas, zone) => {
        const r = canvas.getBoundingClientRect();
        if (zone === 'top') return {x: r.left + 40, y: r.top + 5};
        if (zone === 'bottom') return {x: r.left + 40, y: r.top + 196};
        const scale = canvas.width / r.width;
        const pixels = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
        const bands = [];
        for (let y = 0; y < Math.min(canvas.height, 140 * scale); y++) {
          let ink = 0;
          for (let x = 22 * scale | 0; x < 165 * scale; x++) {
            const i = (y * canvas.width + x) * 4;
            if (pixels[i] < 120 && pixels[i + 1] < 120 && pixels[i + 2] < 120) ink++;
          }
          if (ink > 2) {
            if (!bands.length || y - bands.at(-1)[1] > 5 * scale) bands.push([y, y]);
            else bands.at(-1)[1] = y;
          }
        }
        if (bands.length !== 2) throw new Error('Expected two rendered blocks, found ' + JSON.stringify(bands));
        return {x: r.left + 40, y: r.top + (bands[0][1] + bands[1][0]) / (2 * scale)};
      }, zone);
      assert.equal(await page.evaluate(p => document.elementFromPoint(p.x, p.y)?.id, point), 'preview');
      await page.mouse.click(point.x, point.y);
    };
    await page.goto('http://127.0.0.1:' + server.address().port + '/play/');
    await page.getByRole('status').filter({hasText: 'Skia 预览就绪'}).waitFor();
    const original = 'Alpha plain\n\nBeta plain';
    await source.fill(original);
    await expectSource(original);
    await button('可视化').click();
    await frames();
    for (const [zone, text, expected] of [
      ['top', 'Start ', 'Start Alpha plain\n\nBeta plain'],
      ['gap', 'Middle', 'Alpha plain\n\nMiddle\n\nBeta plain'],
      ['bottom', 'Tail', 'Alpha plain\n\nBeta plain\n\nTail'],
    ]) {
      await place(zone);
      await page.keyboard.insertText(text);
      await expectSource(expected);
      await page.keyboard.press('Control+z');
      await expectSource(original);
      await frames();
    }
    await button('只读').click();
    await frames();
    await place('bottom');
    await page.keyboard.type('NO');
    await expectSource(original);
    await button('只读').click();
    await button('双栏').click();
    await frames();
    await place('bottom');
    await page.keyboard.type('NO');
    await expectSource(original);
    console.log('PASS actual Edge top/gap/no-final-newline tail, undo, read-only and split preview at DPR ' + dpr);
    await page.close();
  }
} finally {
  await browser.close();
  await new Promise(done => server.close(done));
}
