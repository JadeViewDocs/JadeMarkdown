import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {staticServer} from '../serve.mjs';

const server = staticServer(resolve(process.argv[2] ?? 'target/native-parity-stage2'));
await new Promise(done=>server.listen(0,'127.0.0.1',done));
const url='http://127.0.0.1:'+server.address().port+'/play/';
const browser=await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? {executablePath:process.env.CHROMIUM_EXECUTABLE,headless:true}
  : {channel:process.platform==='win32'?'msedge':'chrome',headless:true});
const button=(page,name)=>page.getByRole('button',{name,exact:true});
const settle=page=>page.evaluate(()=>new Promise(done=>
  requestAnimationFrame(()=>requestAnimationFrame(done))));

async function open(raw,dpr=1) {
  const page=await browser.newPage({viewport:{width:1100,height:840},deviceScaleFactor:dpr});
  await page.route('**/play/main.mjs',async route=>{
    const response=await route.fetch(), main=await response.text();
    assert.ok(main.includes('renderer.setMarkdown(markdown);')&&main.includes('onUpdate(state) {'));
    await route.fulfill({response,body:main
      .replace('renderer.setMarkdown(markdown);','renderer.setMarkdown('+JSON.stringify(raw)+');')
      .replace('onUpdate(state) {','onUpdate(state) { globalThis.__objectSmoke = {raw:state.raw,selection:state.selection};')});
  });
  await page.goto(url);
  await page.getByRole('status').filter({hasText:'Skia 预览就绪'}).waitFor();
  await button(page,'可视化').click();
  await settle(page);
  return page;
}
const snapshot=page=>page.evaluate(()=>globalThis.__objectSmoke);
const selected=page=>page.evaluate(()=>{
  const data=new DataTransfer();
  document.activeElement.dispatchEvent(new ClipboardEvent('copy',{clipboardData:data,bubbles:true,cancelable:true}));
  return data.getData('text/plain');
});
const highlight=page=>page.locator('.jade-visual-paint > span').evaluateAll(items=>items.map(item=>item.getAttribute('style')));
const expectRaw=async (page,raw)=>{
  try { await page.waitForFunction(raw=>globalThis.__objectSmoke?.raw===raw,raw,{timeout:2000}); }
  catch(e) { console.error({expected:raw,actual:await snapshot(page)}); throw e; }
};

async function clickInk(page,{mouse='right',color=false}={}) {
  const p=await page.locator('#preview').evaluate((canvas,color)=>{
    const r=canvas.getBoundingClientRect(), scale=canvas.width/r.width;
    const w=Math.round(175*scale), h=Math.round(140*scale);
    const data=canvas.getContext('2d').getImageData(0,0,w,h).data;
    let top, bottom, left=w, right=0;
    for(let y=0;y<h;y++) {
      const xs=[];
      for(let x=Math.round(20*scale);x<w;x++) {
        const i=4*(y*w+x), a=data[i], b=data[i+1], c=data[i+2];
        if(color ? a<100 && b<165 && c>a+30 : a<110 && b<125 && c<145) xs.push(x);
      }
      if(xs.length>2) {
        top ??= y; bottom=y; left=Math.min(left,xs[0]); right=Math.max(right,xs.at(-1));
      } else if (top!==undefined && y-bottom>5*scale) break;
    }
    if(top===undefined) throw new Error('No Skia object ink found');
    return {x:r.left+(left+right)/(2*scale),y:r.top+(top+bottom)/(2*scale)};
  },color);
  assert.equal(await page.evaluate(p=>document.elementFromPoint(p.x,p.y)?.id,p),'preview');
  await page.mouse.click(p.x,p.y,{button:mouse});
  return p;
}
const apply=dialog=>button(dialog,'应用').click();
const field=(dialog,name)=>dialog.locator('[name="'+name+'"]');
const undo=async (page,raw)=>{
  await page.keyboard.press('Control+z');
  await expectRaw(page,raw);
};

try {
  const link='\uFEFF[链接文字](https://example.com/ "原题")\r\n\r\nGuard';
  const page=await open(link);
  await clickInk(page,{mouse:'left',color:true});
  await page.keyboard.press('Shift+ArrowRight');
  await settle(page);
  const before=await selected(page), beforePaint=await highlight(page);
  assert.ok(before && beforePaint.length,'non-collapsed pre-existing caret selection');
  const point=await clickInk(page,{color:true});
  const dialog=page.getByRole('dialog',{name:'编辑链接属性'});
  await dialog.waitFor({timeout:2000});
  await expectRaw(page,link);
  assert.deepEqual(await highlight(page),beforePaint,'right-click does not relocate the rendered selection');
  assert.equal(await field(dialog,'label').inputValue(),'链接文字');
  assert.equal(await field(dialog,'destination').inputValue(),'https://example.com/');
  assert.equal(await field(dialog,'title').inputValue(),'原题');
  await field(dialog,'destination').fill('https://example.org/cancel');
  await page.keyboard.press('Escape');
  await dialog.waitFor({state:'detached'});
  await expectRaw(page,link);
  assert.equal(await selected(page),before,'Escape discards edits and restores original selection focus');
  await page.mouse.click(point.x,point.y,{button:'right'});
  await dialog.waitFor({timeout:2000});
  await field(dialog,'label').fill('新链接');
  await field(dialog,'destination').fill('https://example.org/path');
  await field(dialog,'title').fill('');
  await apply(dialog);
  await dialog.waitFor({state:'detached',timeout:2000});
  await expectRaw(page,'\uFEFF[新链接](https://example.org/path )\r\n\r\nGuard');
  await undo(page,link);
  await button(page,'只读').click();
  await settle(page);
  await clickInk(page,{color:true});
  await settle(page);
  assert.equal(await page.getByRole('dialog').count(),0);
  await expectRaw(page,link);
  await page.close();
  console.log('PASS real link properties, actual Escape, untouched selection/source on open/cancel, one undo and lock');

  const html='\uFEFF<div>HTML body</div>\r\n\r\nGuard';
  const h=await open(html,1.5);
  await clickInk(h);
  const hd=h.getByRole('dialog',{name:'编辑 HTML 对象'});
  await hd.waitFor({timeout:2000});
  await expectRaw(h,html);
  assert.equal(await field(hd,'html').inputValue(),'<div>HTML body</div>');
  const payload='<div><script>window.__unsafePropertyExecuted = true</script>HTML body</div>';
  await field(hd,'html').fill(payload);
  await apply(hd);
  await hd.getByRole('alert').filter({hasText:/\S/}).waitFor({timeout:2000});
  assert.equal(await hd.locator('script').count(),0);
  assert.equal(await h.evaluate(()=>globalThis.__unsafePropertyExecuted),undefined);
  await expectRaw(h,html);
  await field(hd,'html').fill('<div>HTML 新</div>');
  await apply(hd);
  await hd.waitFor({state:'detached',timeout:2000});
  await expectRaw(h,html.replace('HTML body','HTML 新'));
  await undo(h,html);
  await h.close();
  console.log('PASS real HTML properties, script refusal stays inert and leaves exact source unchanged, safe apply + undo');

  const ticks=String.fromCharCode(96).repeat(3);
  const fence='\uFEFF'+ticks+'text\r\nCode body\r\n'+ticks+'\r\n\r\nGuard';
  const c=await open(fence);
  await clickInk(c);
  const cd=c.getByRole('dialog',{name:'编辑代码块语言'});
  await cd.waitFor({timeout:2000});
  assert.equal(await field(cd,'language').inputValue(),'text');
  await field(cd,'language').fill('rust');
  await apply(cd);
  await cd.waitFor({state:'detached',timeout:2000});
  await expectRaw(c,fence.replace(ticks+'text',ticks+'rust'));
  await undo(c,fence);
  await c.close();
  console.log('PASS real fence language properties and exact undo');
} finally {
  await browser.close();
  await new Promise(done=>server.close(done));
}
