import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {staticServer} from '../serve.mjs';

const argument = process.argv[2];
if (!argument) throw new Error('Usage: node parity-smoke.mjs <dist directory or /play/ URL>');
let server;
let browser;
const marker = '添🙂';
const html = 'https://example.com/';
const cases = [
  {name:'inline link label', raw:'['+'链接文字'+']('+html+')\n\nGuard', value:'链接文字', colored:true},
  {name:'inline code', raw:'`行内代码`\n\nGuard', value:'行内代码'},
  {name:'quote', raw:'> Quote body\n\nGuard', value:'Quote body'},
  {name:'list', raw:'- List item\n\nGuard', value:'List item'},
  {name:'fenced code', raw:'```text\nCode body\n```\n\nGuard', value:'Code body'},
  {name:'table', raw:'| First | Other |\n| --- | --- |\n| Cell body | Tail |\n\nGuard', value:'Cell body', band:1},
];

const settle = (page) => page.evaluate(() => new Promise(done =>
  requestAnimationFrame(() => requestAnimationFrame(done))));

async function hit(page, {band = 0, colored = false, tail = false} = {}) {
  const point = await page.locator('#preview').evaluate((canvas,{band,colored,tail}) => {
    const r = canvas.getBoundingClientRect(), scale = canvas.width / r.width;
    const width = Math.min(canvas.width, Math.round(150 * scale));
    const height = Math.min(canvas.height, Math.round(220 * scale));
    const start = Math.round(20 * scale);
    const data = canvas.getContext('2d').getImageData(0,0,width,height).data;
    const bands = [];
    for (let y = 0; y < height; y++) {
      let left = width, right = -1, count = 0;
      for (let x = start; x < width; x++) {
        const [red,green,blue] = data.subarray(4*(y*width+x),4*(y*width+x)+3);
        if (colored ? red < 100 && green < 165 && blue > red+30
                    : red < 110 && green < 125 && blue < 145) {
          left = Math.min(left,x); right = x; count++;
        }
      }
      if (count < 3) continue;
      if (!bands.length || y - bands.at(-1).bottom > 5 * scale) {
        bands.push({top:y,bottom:y,left,right});
      } else {
        const b = bands.at(-1);
        b.bottom = y; b.left = Math.min(b.left,left); b.right = Math.max(b.right,right);
      }
    }
    if (!bands[band]) throw new Error('Missing ink band ' + band + ': '+JSON.stringify(bands));
    const b = bands[band];
    return {x:r.left+(tail ? (b.right / scale + 3) : ((b.left+b.right)/(2*scale))),
      y:r.top+(b.top+b.bottom)/(2*scale)};
  },{band,colored,tail});
  assert.equal(await page.evaluate(p => document.elementFromPoint(p.x,p.y)?.id,point),'preview');
  await page.mouse.click(point.x,point.y);
}

try {
  let url = argument;
  if (!/^https?:\/\//.test(url)) {
    server = staticServer(resolve(argument));
    await new Promise(done => server.listen(0,'127.0.0.1',done));
    url = 'http://127.0.0.1:'+server.address().port+'/play/';
  }
  browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
    ? {executablePath:process.env.CHROMIUM_EXECUTABLE,headless:true}
    : {channel:process.platform === 'win32' ? 'msedge' : 'chrome',headless:true});
  const failures = [];
  for (const dpr of [1,1.5]) {
    const page = await browser.newPage({viewport:{width:1100,height:840},deviceScaleFactor:dpr});
    const source = page.locator('#source');
    const button = name => page.getByRole('button',{name,exact:true});
    const errors = [], wasmRequests = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', request => {if (request.url().includes('/renderer/pkg/') && request.url().endsWith('.wasm')) wasmRequests.push(request.url());});
    await page.goto(url);
    await page.getByRole('status').filter({hasText:'Skia 预览就绪'}).waitFor();
    const load = async raw => {
      await button('双栏').click();
      await source.fill(raw);
      await settle(page);
      await button('可视化').click();
      await settle(page);
    };
    const exact = async expected => {
      await page.waitForFunction(v => document.querySelector('#source').value === v,expected,{timeout:2000});
    };
    const attempt = async (name, test) => {
      try {
        await test();
        console.log('PASS '+name+' at DPR '+dpr);
      } catch (e) {
        const diagnostic = {name,dpr,raw:await source.inputValue(),status:await page.locator('#status').textContent(),error:e.message};
        failures.push(diagnostic);
        console.error(diagnostic);
      }
    };
    for (const c of cases) await attempt(c.name, async () => {
      await load(c.raw);
      await hit(page,c);
      await page.keyboard.insertText(marker);
      const from = c.raw.indexOf(c.value), actual = await source.inputValue();
      const allowed = Array.from({length:c.value.length-1},(_,i) =>
        c.raw.slice(0,from+i+1)+marker+c.raw.slice(from+i+1));
      assert.ok(allowed.includes(actual),'source must change only inside the actual text run');
      assert.equal(await button('可视化').getAttribute('aria-pressed'),'true');
      await page.keyboard.press('Control+z');
      await exact(c.raw);
    });
    await attempt('Enter at list tail', async () => {
      const raw = '- List item\n\nGuard';
      await load(raw);
      await hit(page,{tail:true});
      await page.keyboard.press('Enter');
      // A continuation must use the original marker and not splice `Guard`.
      const split = await source.inputValue();
      assert.ok(['- List item\n-\n\nGuard','- List item\n- \n\nGuard'].includes(split),'must insert one list item');
      await page.keyboard.press('Control+z');
      await exact(raw);
    });
    assert.ok(wasmRequests.length>0,'real Skia WASM issued an asset request');
    assert.deepEqual(errors,[]);
    await page.close();
  }
  assert.equal(failures.length,0,'failed cases: '+failures.map(f=>f.name+' @'+f.dpr).join(', '));
} finally {
  await browser?.close();
  if (server) await new Promise(done => server.close(done));
}
