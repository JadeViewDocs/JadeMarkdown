import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {staticServer} from '../serve.mjs';

const server = staticServer(resolve(process.argv[2] ?? 'target/visual-first-dist'));
await new Promise(done => server.listen(0,'127.0.0.1',done));
const browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? {executablePath:process.env.CHROMIUM_EXECUTABLE,headless:true}
  : {channel:process.platform === 'win32' ? 'msedge' : 'chrome',headless:true});
const expectSource = async (page,text) => { try { await page.waitForFunction(expected => document.querySelector('#source').value === expected,text,{timeout:2500}); } catch (error) { console.error(await page.evaluate(() => ({source:document.querySelector('#source').value,status:document.querySelector('#status').textContent, focus:document.activeElement.id || document.activeElement.className,mode:document.querySelector('#panes').dataset.mode}))); throw error; } };
const frames = (page) => page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
const clickBody = async (page,{row=0, firstColumn=false}={}) => {
  const point = await page.locator('#preview').evaluate((canvas,{row,firstColumn}) => {
    const rect = canvas.getBoundingClientRect(), scale = canvas.width / rect.width;
    const rowWidth = canvas.width, pixels = canvas.getContext('2d').getImageData(0, 0, rowWidth,canvas.height).data;
    let from = null, to = null, right = 0, band = 0;
    for (let y=0; y < Math.min(canvas.height,170*scale); y++) {
      let count=0, rowRight=0;
      for (let x=4; x<(firstColumn ? rowWidth * .40 : rowWidth - 16); x++) {
        const i=4*(y*rowWidth+x);
        if (pixels[i] < 120 && pixels[i+1] < 120 && pixels[i+2] < 120) {
          count++; rowRight=x;
        }
      }
      if (count > 3) { from ??= y; to = y; right=Math.max(right,rowRight); }
      else if (from !== null && y - to > 5*scale) {
        if (band === row) break;
        band++; from=to=null; right=0;
      }
    }
    if (to === null || band !== row) throw new Error('No requested Skia ink row found');
    return {x:rect.left + right/scale + (firstColumn ? 7 : 32),y:rect.top+(from+to)/(2*scale)};
  },{row,firstColumn});
  const target = await page.evaluate(point => document.elementFromPoint(point.x,point.y)?.id,point);
  assert.equal(target,'preview',`real canvas coordinates ${JSON.stringify(point)}`);
  await page.mouse.click(point.x,point.y);
};
try {
  for (const dpr of [1, 1.5]) {
    const page = await browser.newPage({viewport:{width:1100,height:840},deviceScaleFactor:dpr});
    const errors = [];
    const fetched = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', request => { if(request.url().endsWith('.wasm')) fetched.push(request.url()); });
    await page.goto('http://127.0.0.1:'+server.address().port+'/play/');
    await page.getByRole('status').filter({hasText:'Skia 预览就绪'}).waitFor();
    const source = page.locator('#source'), proxy = page.getByRole('textbox',{name:'可视化编辑输入'});
    const visual = page.getByRole('button',{name:'可视化',exact:true});
    const split = page.getByRole('button',{name:'双栏',exact:true});
    const lock = page.getByRole('button',{name:'只读',exact:true});
    await source.fill('Alpha plain');
    await page.getByRole('status').filter({hasText:'0 个标题'}).waitFor();
    // A click in the right pane never activates a write surface.
    await clickBody(page);
    assert.equal(await proxy.count(),0);
    assert.equal(await page.evaluate(() => document.activeElement.id),'viewport','preview gets focus, never the source field');
    await page.keyboard.type('must not change');
    await expectSource(page,'Alpha plain');
    await visual.click();
    await frames(page);
    await clickBody(page);
    await proxy.waitFor();
    assert.equal(await proxy.evaluate(e => e === document.activeElement),true);
    await page.keyboard.insertText('甲😀');
    await expectSource(page,'Alpha plain甲😀');
    await frames(page);
    await page.keyboard.press('Enter');
    await expectSource(page,'Alpha plain甲😀\n\n');
    await frames(page);
    await page.keyboard.insertText('新段');
    await expectSource(page,'Alpha plain甲😀\n\n新段');
    await page.keyboard.press('Control+z');
    await expectSource(page,'Alpha plain甲😀\n\n');
    await page.keyboard.press('Control+z');
    await expectSource(page,'Alpha plain甲😀');
    await frames(page);
    // Drive the browser's actual composition route; during preedit no shared
    // transaction exists, and the committed text plus its undo occur once.
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Input.imeSetComposition',{text:'pinyin',selectionStart:6,selectionEnd:6});
    await expectSource(page,'Alpha plain甲😀');
    await cdp.send('Input.insertText',{text:'汉字'});
    await expectSource(page,'Alpha plain甲😀汉字');
    await page.keyboard.press('Control+z');
    await expectSource(page,'Alpha plain甲😀');
    await lock.click();
    assert.equal(await visual.getAttribute('aria-pressed'),'true');
    assert.equal(await lock.getAttribute('aria-pressed'),'true');
    await clickBody(page);
    assert.equal(await proxy.count(),0);
    await page.keyboard.type('cannot edit');
    await expectSource(page,'Alpha plain甲😀');
    await lock.click();
    await frames(page);
    await page.keyboard.press('Control+z');
    await expectSource(page,'Alpha plain');
    await split.click();
    await frames(page);
    await page.keyboard.press('Control+z');
    assert.notEqual(await source.inputValue(),'Alpha plain','the earlier Source transaction belongs to the same undo history');
    assert.equal(await page.locator('canvas').count(),1);
    assert.equal(await page.locator('[contenteditable]').count(),0);
    assert.equal(fetched.filter(url=>url.includes('renderer/pkg')).length,1);
    assert.ok(!fetched.some(url=>url.includes('sdk/pkg')),'The Skia example loads a single Wasm editor');
    const heading = '## 中英混排';
    const tail = '中文 English 😀、**加粗**、*斜体*、' + String.fromCharCode(96) + '行内代码' + String.fromCharCode(96) + '。';
    const fixture = heading + '\n\n' + tail;
    await source.fill(fixture);
    await expectSource(page,fixture);
    await visual.click();
    await frames(page);
    await clickBody(page);
    await proxy.waitFor({timeout:2500});
    await page.keyboard.insertText('加');
    await expectSource(page,heading+'加\n\n'+tail);
    await frames(page);
    await page.keyboard.press('Enter');
    await expectSource(page,heading+'加\n\n\n\n'+tail);
    await frames(page);
    await page.keyboard.insertText('新段甲');
    await expectSource(page,heading+'加\n\n新段甲\n\n'+tail);
    await page.keyboard.press('Control+z');
    await expectSource(page,heading+'加\n\n\n\n'+tail);
    await page.keyboard.press('Control+z');
    await expectSource(page,heading+'加\n\n'+tail);
    await page.keyboard.press('Control+z');
    await expectSource(page,fixture);
    await split.click();
    const table = '| Left | Right |\n| :--- | ---: |\n| 甲😀 | Beta |\n|  | Tail |\n\nAfter';
    await source.fill(table);
    await expectSource(page,table);
    await visual.click();
    await frames(page);
    await clickBody(page,{row:1,firstColumn:true});
    await proxy.waitFor({timeout:2500});
    await page.keyboard.insertText('丁');
    const left = table.replace('甲😀','甲😀丁');
    await expectSource(page,left);
    await page.keyboard.press('Tab');
    await page.keyboard.insertText('乙');
    const right = left.replace('Beta','乙');
    await expectSource(page,right);
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.insertText('回列');
    await expectSource(page,right.replace('甲😀丁','回列'));
    await page.keyboard.press('Control+z');
    await expectSource(page,right);
    await page.keyboard.press('Control+z');
    await expectSource(page,left);
    await page.keyboard.press('Control+z');
    await expectSource(page,table);
    // Tab visits the explicitly empty cell, then the last body cell and
    // leaves for the adjacent plain text. It does not create a new row.
    await page.keyboard.press('Tab');
    await page.keyboard.press('Tab');
    await page.keyboard.insertText('空格');
    const empty = table.replace('|  | Tail','|  空格| Tail');
    await expectSource(page,empty);
    await page.keyboard.press('Tab');
    await page.keyboard.press('Tab');
    await page.keyboard.insertText('出');
    const withExit = empty.replace('After','出After');
    await expectSource(page,withExit);
    await lock.click();
    await frames(page);
    await clickBody(page,{row:1,firstColumn:true});
    assert.equal(await proxy.count(),0);
    await page.keyboard.type('readonly');
    await expectSource(page,withExit);
    await lock.click();
    if (dpr === 1) {
      // Browser transport also exercises raw BOM/CRLF and proves that the
      // shared Rust planner refuses an alternate Markdown interpretation.
      const core = await page.evaluate(async () => {
        const init = (await import('./renderer/pkg/jade_skia_web.mjs')).default;
        const wasm = await init(), utf8 = new TextEncoder(), decode = new TextDecoder();
        const send = (bytes) => {
          const at = wasm._jade_input(bytes.length); wasm.HEAPU8.set(bytes,at); return bytes.length;
        };
        const open = raw => wasm._jade_set_document(send(utf8.encode(raw)),1);
        let epoch;
        const call = (op,pane,extra={}) => {
          const ptr = wasm._jade_editor(send(utf8.encode(JSON.stringify({op,pane,epoch,...extra}))));
          const value = JSON.parse(decode.decode(wasm.HEAPU8.subarray(ptr,ptr + wasm._jade_editor_len())));
          epoch = value.epoch;
          return value;
        };
        const before = '\uFEFF前👩‍💻 右側\r\n\r\nAfter\n';
        open(before);
        call('state','source');
        call('select-source','source',{anchor:'前👩‍💻 '.length,focus:'前👩‍💻'.length});
        call('open-visual','visual');
        const split = call('enter','visual');
        const undo = call('undo','visual');
        open('Hello - new list');
        call('state','source');
        call('select-source','source',{anchor:6,focus:6});
        call('open-visual','visual');
        const rejected = call('enter','visual');
        const untouched = call('state','visual');
        const headingText = '\uFEFF## 中英混排 ##\r\n中文 English 😀\n';
        open(headingText);
        call('state','source');
        const headingEnd = '## 中英混排'.length;
        call('select-source','source',{anchor:headingEnd,focus:headingEnd});
        call('open-visual','visual');
        const headingBreak = call('enter','visual');
        const headingInsert = call('insert','visual',{text:'新👩‍💻'});
        call('undo','visual');
        const headingRestored = call('undo','visual');
        const huge = 'x'.repeat(4 * 1024 * 1024 + 1);
        open(huge);
        call('state','source');
        const overBudget = call('source','source',{anchor:0,focus:0,text:''});
        const afterHuge = call('state','source');
        return {split:split.raw, undo:undo.raw, selection:undo.selection,
          rejected:!!rejected.error, untouched:untouched.raw, budget:!!overBudget.error,
          headingBreak:headingBreak.raw, headingInsert:headingInsert.raw, headingRestored:headingRestored.raw,
          hugeLength:afterHuge.raw.length, hasUndo:afterHuge.canUndo};
      });
      assert.deepEqual(core,{
        split:'\uFEFF前👩‍💻\r\n\r\n右側\r\n\r\nAfter\n',
        undo:'\uFEFF前👩‍💻 右側\r\n\r\nAfter\n', selection:['前👩‍💻 '.length,'前👩‍💻'.length],
        rejected:true,untouched:'Hello - new list',budget:true,hugeLength:4*1024*1024+1,hasUndo:false,
        headingBreak:'\uFEFF## 中英混排 ##\r\n\r\n\r\n\r\n中文 English 😀\n',
        headingInsert:'\uFEFF## 中英混排 ##\r\n\r\n新👩‍💻\r\n\r\n中文 English 😀\n',
        headingRestored:'\uFEFF## 中英混排 ##\r\n中文 English 😀\n',
      });
    }
    assert.deepEqual(errors,[]);
    await page.close();
    console.log('PASS canvas hit, heading and plain Enter, table edit and Tab, shared undo, lock and Chromium IME at DPR '+dpr);
  }
} finally { await browser.close(); server.close(); }
