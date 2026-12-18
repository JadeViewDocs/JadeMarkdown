import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {staticServer} from '../serve.mjs';

const server = staticServer(resolve(process.argv[2] ?? 'target/native-parity-stage1'));
await new Promise(done => server.listen(0,'127.0.0.1',done));
const url = 'http://127.0.0.1:'+server.address().port+'/play/';
const browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? {executablePath:process.env.CHROMIUM_EXECUTABLE,headless:true}
  : {channel:process.platform === 'win32' ? 'msedge' : 'chrome',headless:true});
const settle = page => page.evaluate(() => new Promise(done =>
  requestAnimationFrame(() => requestAnimationFrame(done))));
const button = (page,name) => page.getByRole('button',{name,exact:true});
const source = page => page.locator('#source');
const press = (page,key) => page.keyboard.press(key);
const type = (page,text) => page.keyboard.insertText(text);
const ready = async page => {
  await page.goto(url);
  await page.getByRole('status').filter({hasText:'Skia 预览就绪'}).waitFor();
};
const hit = async (page, twice = false) => {
  const point = await page.locator('#preview').evaluate(canvas => {
    const r = canvas.getBoundingClientRect(), scale = canvas.width/r.width;
    const w = Math.round(145*scale), h = Math.round(115*scale);
    const pixels = canvas.getContext('2d').getImageData(0,0,w,h).data;
    let top, bottom, left=w, right=0;
    for (let y=0;y<h;y++) {
      const xs=[];
      for (let x=Math.round(20*scale);x<w;x++) {
        const i=4*(y*w+x);
        if(pixels[i]<110 && pixels[i+1]<125 && pixels[i+2]<145) xs.push(x);
      }
      if(xs.length>2) {
        top ??= y; bottom = y;
        left=Math.min(left,xs[0]); right=Math.max(right,xs.at(-1));
      } else if(top!==undefined && y-bottom>5*scale) break;
    }
    if(top===undefined) throw new Error('No Skia ink found');
    return {x:r.left+(left+right)/(2*scale),y:r.top+(top+bottom)/(2*scale)};
  });
  assert.equal(await page.evaluate(p => document.elementFromPoint(p.x,p.y)?.id,point),'preview');
  if (twice) await page.mouse.dblclick(point.x, point.y);
  else await page.mouse.click(point.x, point.y);
};
const exact = async (page,expected) => {
  try {
    await page.waitForFunction(v=>document.querySelector('#source').value===v,expected,{timeout:2000});
  } catch(e) {
    console.error({expected,actual:await source(page).inputValue(),status:await page.locator('#status').textContent()});
    throw e;
  }
};
const load = async (page,raw) => {
  await button(page,'双栏').click();
  await source(page).fill(raw);
  await exact(page,raw);
  await button(page,'可视化').click();
  await settle(page);
  await hit(page);
};
const clipboard = (page,type) => page.evaluate(type => {
  const target=document.activeElement, data=new DataTransfer();
  const event=new ClipboardEvent(type,{bubbles:true,cancelable:true,clipboardData:data});
  target.dispatchEvent(event);
  return {data:data.getData('text/plain'), handled:event.defaultPrevented};
},type);

try {
  const page=await browser.newPage({viewport:{width:1100,height:840}});
  await ready(page);
  const plain='Alpha beta';
  await load(page,plain);
  await press(page,'Home');
  await press(page,'ArrowRight');
  await type(page,'·');
  await exact(page,'A·lpha beta');
  await press(page,'Control+z');
  await exact(page,plain);
  await press(page,'End');
  await press(page,'Control+Backspace');
  await exact(page,'Alpha ');
  await press(page,'Control+z');
  await exact(page,plain);
  await press(page,'End');
  await page.keyboard.type('xyz');
  await exact(page,'Alpha betaxyz');
  await press(page,'Control+z');
  await exact(page,plain);
  await press(page,'Control+a');
  assert.deepEqual(await clipboard(page,'copy'),{data:plain,handled:true});
  assert.deepEqual(await clipboard(page,'cut'),{data:plain,handled:true});
  await exact(page,'');
  await press(page,'Control+z');
  await exact(page,plain);
  await press(page,'Control+a');
  await type(page,'新🙂');
  await exact(page,'新🙂');
  await press(page,'Control+z');
  await exact(page,plain);
  console.log('PASS real Visual Home/End, ArrowRight, Ctrl+Backspace, grouped typing, select-all replacement, ClipboardEvent copy/cut and undo');

  const rows='Onlyword\n\nSecondline';
  await load(page,rows);
  await press(page,'Home');
  await press(page,'ArrowDown');
  await type(page,'·');
  await exact(page,'Onlyword\n\n·Secondline');
  await press(page,'Control+z');
  await press(page,'ArrowUp');
  await type(page,'·');
  await exact(page,'·Onlyword\n\nSecondline');
  await press(page,'Control+z');
  await settle(page);
  await hit(page,true);
  assert.deepEqual(await clipboard(page,'copy'),{data:'Onlyword',handled:true});
  await type(page,'Changed');
  await exact(page,'Changed\n\nSecondline');
  await press(page,'Control+z');
  await exact(page,rows);
  await button(page,'双栏').click();
  await source(page).press('Control+End');
  await page.keyboard.type('uvw');
  await exact(page,rows+'uvw');
  await press(page,'Control+z');
  await exact(page,rows);
  console.log('PASS measured ArrowUp/Down, double-click selection, and grouped Source typing on the same document');

  const rich='**Alpha** beta';
  await load(page,rich);
  await button(page,'只读').click();
  await settle(page);
  await hit(page);
  await press(page,'Control+a');
  assert.deepEqual(await clipboard(page,'copy'),{data:'Alpha beta',handled:true});
  assert.deepEqual(await clipboard(page,'cut'),{data:'',handled:false});
  await type(page,'do not edit');
  await press(page,'Delete');
  await press(page,'Control+z');
  await exact(page,rich);
  await page.close();
  console.log('PASS locked Visual copies rendered text, cannot cut, type, delete or undo');

  // Start demo from a raw CRLF fixture with no textarea edit. Wrap the
  // existing observer to inspect lossless source (textarea.value is LF-only).
  const fenced=String.fromCharCode(96).repeat(3);
  const crlf='\uFEFF'+fenced+'text\r\nCode body\r\nSecond body\r\n'+fenced+'\r\n\r\nGuard';
  const code=await browser.newPage({viewport:{width:1100,height:840},deviceScaleFactor:1.5});
  await code.route('**/play/main.mjs',async route=>{
    const response=await route.fetch();
    const main=await response.text();
    assert.ok(main.includes('renderer.setMarkdown(markdown);'));
    assert.ok(main.includes('onUpdate(state) {'));
    await route.fulfill({response,body:main
      .replace('renderer.setMarkdown(markdown);','renderer.setMarkdown('+JSON.stringify(crlf)+');')
      .replace('onUpdate(state) {','onUpdate(state) { globalThis.__parityRaw = state.raw;')});
  });
  const raw = async expected => {
    try {await code.waitForFunction(v=>globalThis.__parityRaw===v,expected,{timeout:2000});}
    catch(e){console.error({expected,actual:await code.evaluate(()=>globalThis.__parityRaw)});throw e;}
  };
  await ready(code);
  await button(code,'可视化').click();
  await settle(code);
  await hit(code);
  await press(code,'End');
  await type(code,'添');
  const typed=crlf.replace('Code body','Code body添');
  await raw(typed);
  await press(code,'Enter');
  const broken=typed.replace('Code body添','Code body添\r\n');
  await raw(broken);
  await type(code,'新🙂');
  await raw(broken.replace('Code body添\r\n','Code body添\r\n新🙂'));
  for(const expected of [broken,typed,crlf]) {
    await press(code,'Control+z');
    await raw(expected);
  }
  await code.close();
  console.log('PASS actual Visual fence typing/Enter/undo with byte-exact BOM, CRLF, delimiters and untouched adjacent body');
} finally {
  await browser.close();
  await new Promise(done=>server.close(done));
}
