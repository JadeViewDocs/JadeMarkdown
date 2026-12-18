import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {staticServer} from '../serve.mjs';

const directory = resolve(process.argv[2] ?? 'target/reading-select-dist');
const server = staticServer(directory);
await new Promise(done => server.listen(0,'127.0.0.1',done));
const browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? {executablePath:process.env.CHROMIUM_EXECUTABLE,headless:true}
  : {channel:process.platform === 'win32' ? 'msedge' : 'chrome',headless:true});

const fixture = [
  '# **FIRST_RENDERED**', '',
  'A [readable label](https://example.invalid/hidden-path) and *displayed words*.', '',
  ...Array.from({length:86},(_,i) => 'ROW_'+String(i).padStart(3,'0')+'_RENDERED 中文 English. Some longer text for the actual layout.'),
  '| Plain | Cell |\n| --- | --- |\n| table text | plain value |',
  '~~~text\nfenced body\n~~~',
  '**LAST_RENDERED**',
].join('\n\n');
const frames = (page) => page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
const viewRect = (page) => page.locator('#viewport').evaluate(node => {
  const {x,y} = node.getBoundingClientRect();
  return {x:x+node.clientLeft,y:y+node.clientTop,w:node.clientWidth,h:node.clientHeight};
});
const canvasHash = (page) => page.locator('#preview').evaluate(canvas => {
  const bytes = canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
  let hash = 2166136261;
  for (let i=0;i<bytes.length;i+=12) {
    hash = Math.imul(hash ^ bytes[i],16777619);
    hash = Math.imul(hash ^ bytes[i+1],16777619);
    hash = Math.imul(hash ^ bytes[i+2],16777619);
  }
  return hash;
});
const copyPayload = (page) => page.evaluate(() => {
  // Exercise the exact browser copy handler with an event-local DataTransfer,
  // without reading, writing or requesting permission to the OS clipboard.
  const data = new DataTransfer();
  const event = new ClipboardEvent('copy',{clipboardData:data,bubbles:true,cancelable:true});
  document.activeElement.dispatchEvent(event);
  return {text:data.getData('text/plain'), handled:event.defaultPrevented,
    focus:document.activeElement.id, pageSelection:window.getSelection().toString()};
});

const sourceState = (page) => page.locator('#source').evaluate(node => ({
  anchor:node.selectionStart, focus:node.selectionEnd, direction:node.selectionDirection,
  raw:node.value,
}));

try {
  for (const dpr of [1,1.5]) {
    const page = await browser.newPage({viewport:{width:1210,height:950},deviceScaleFactor:dpr});
    const errors = [];
    page.on('pageerror',error=>errors.push(error.message));
    await page.goto('http://127.0.0.1:'+server.address().port+'/play/');
    await page.getByRole('status').filter({hasText:'Skia 预览就绪'}).waitFor();
    const source = page.locator('#source'), viewport = page.locator('#viewport');
    const right = page.locator('#preview');
    await source.fill(fixture);
    await page.getByRole('status').filter({hasText:'1 个标题'}).waitFor();
    await source.press('Control+Home');
    await frames(page);
    await source.evaluate(node=>node.setSelectionRange(4,11,'backward'));
    const heldSource = await sourceState(page);
    await viewport.scrollIntoViewIfNeeded();
    await frames(page);
    let box = await viewRect(page);
    // Start on the visible page's left/top whitespace, outside any glyph.
    await page.mouse.click(box.x+2,box.y+2);
    assert.equal(await viewport.evaluate(e=>e === document.activeElement),true);
    const unselected = await canvasHash(page);
    const browserSelection = await page.evaluate(() => window.getSelection().toString());
    await page.keyboard.press('Control+a');
    await frames(page);
    const all = await copyPayload(page);
    assert.equal(all.handled,true,'Ctrl+A in Split right must not select the outer HTML page');
    assert.equal(all.focus,'viewport');
    assert.equal(all.pageSelection,browserSelection,'read-only select-all must not alter native DOM text selection');
    assert.ok(all.text.startsWith('FIRST_RENDERED'),'full selection includes the first rendered heading');
    assert.ok(all.text.includes('ROW_040_RENDERED'),'full selection includes unshown middle text');
    assert.ok(all.text.endsWith('LAST_RENDERED'),'full selection includes unshown content at EOF');
    assert.ok(all.text.includes('readable label') && all.text.includes('displayed words') && all.text.includes('table text') && all.text.includes('fenced body'));
    assert.doesNotMatch(all.text,/\*\*|~~~|hidden-path|^#/);
    assert.deepEqual(await sourceState(page),heldSource,'Split left source range is independent');
    assert.notEqual(await canvasHash(page),unselected,'Skia paints the selected text on the first screen');
    for (const fraction of [.54,1]) {
      await viewport.evaluate((node,p)=>node.scrollTop=(node.scrollHeight-node.clientHeight)*p,fraction);
      await frames(page);
      const selected = await canvasHash(page);
      assert.equal((await copyPayload(page)).text,all.text,'scroll does not change the anchored selection');
      await page.keyboard.press('Escape');
      await frames(page);
      assert.notEqual(await canvasHash(page),selected,'Skia paints selected text at '+fraction);
      assert.equal((await copyPayload(page)).handled,false,'Escape clears the reading selection');
      await page.keyboard.press('Control+a');
      await frames(page);
    }
    await page.keyboard.press('Escape');
    await viewport.evaluate(node=>node.scrollTop=0);
    await frames(page);
    box = await viewRect(page);
    await page.mouse.move(box.x+2,box.y+2);
    await page.mouse.down();
    await page.mouse.move(box.x+box.w-16,box.y+box.h-3,{steps:5});
    await page.waitForFunction(() => {
      const node=document.querySelector('#viewport');
      return node.scrollTop>node.clientHeight;
    },null,{timeout:6000});
    await page.mouse.up();
    await frames(page);
    const drag = (await copyPayload(page)).text;
    assert.ok(drag.startsWith('FIRST_RENDERED') && drag.includes('ROW_010_RENDERED'));
    assert.ok(!drag.includes('LAST_RENDERED'),'drag selects to its actual position, not all');
    assert.deepEqual(await sourceState(page),heldSource,'cross-screen preview drag never moves source selection');
    await page.getByRole('button',{name:'可视化',exact:true}).click();
    await page.getByRole('button',{name:'只读',exact:true}).click();
    assert.equal(await viewport.evaluate(e=>e === document.activeElement),true);
    assert.equal((await copyPayload(page)).handled,false,'Visual read-only owns its own selection');
    await page.keyboard.press('Control+a');
    await frames(page);
    assert.equal((await copyPayload(page)).text,all.text,'Visual read-only selects the very same rendered document');
    await page.keyboard.type('dontwrite');
    await page.keyboard.press('Enter');
    await page.keyboard.press('Backspace');
    await page.keyboard.press('Control+z');
    assert.deepEqual(await sourceState(page),heldSource,'read-only typing/history cannot modify source or its selection');
    assert.equal(await page.getByRole('textbox',{name:'可视化编辑输入'}).count(),0);
    assert.equal(await right.count(),1);
    await page.getByRole('button',{name:'只读',exact:true}).click();
    await page.getByRole('button',{name:'双栏',exact:true}).click();
    await source.fill('TOP_SHORT\n\n**BOTTOM_SHORT**');
    await page.getByRole('status').filter({hasText:'0 个标题'}).waitFor();
    await page.getByRole('button',{name:'可视化',exact:true}).click();
    await page.getByRole('button',{name:'只读',exact:true}).click();
    await viewport.scrollIntoViewIfNeeded();
    await page.waitForFunction(() => {
      const viewport=document.querySelector('#viewport'), canvas=document.querySelector('#preview');
      return Math.abs(canvas.getBoundingClientRect().width - viewport.clientWidth) < 2;
    });
    await frames(page);
    box = await viewRect(page);
    // Both points are blank but inside the visible panel, not outside the
    // rounded clip at the pane's extreme bottom-left corner.
    const x = box.x+10, top = box.y+2, bottom = box.y+box.h-12;
    assert.equal(await viewport.evaluate((node,{x,bottom}) => node.contains(document.elementFromPoint(x,bottom)),{x,bottom}),true);
    await page.mouse.move(x,bottom);
    await page.mouse.down();
    await page.mouse.move(x,top,{steps:5});
    await page.mouse.up();
    await frames(page);
    assert.equal((await copyPayload(page)).text,'TOP_SHORT\nBOTTOM_SHORT',
      'dragging backwards between the two blank vertical margins selects both exact document edges');
    assert.deepEqual(errors,[]);
    await page.close();
    console.log('PASS full document reader selection, actual visible canvas pixels, read-only/pane isolation, rendered copy payload, and edge drag at DPR '+dpr);
  }
} finally { await browser.close(); await new Promise(done=>server.close(done)); }
