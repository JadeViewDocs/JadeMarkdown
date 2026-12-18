import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {staticServer} from '../serve.mjs';

const server = staticServer(resolve(process.argv[2] ?? 'target/cursor-dist'));
await new Promise(done=>server.listen(0,'127.0.0.1',done));
const browser = await chromium.launch({
  ...(process.env.CHROMIUM_EXECUTABLE ? {executablePath:process.env.CHROMIUM_EXECUTABLE}
    : {channel:process.platform === 'win32' ? 'msedge' : 'chrome'}),
  headless:true, ignoreDefaultArgs:['--hide-scrollbars'],
});
const frames = (page) => page.evaluate(() => new Promise(done =>
  requestAnimationFrame(()=>requestAnimationFrame(()=>requestAnimationFrame(done)))));
const cursor = async (page,wanted,label) => {
  try {
    await page.waitForFunction(text => {
      const current=getComputedStyle(document.querySelector('#preview')).cursor;
      return text ? current === 'text' : current === 'auto' || current === 'default';
    },wanted,{timeout:2300});
  } catch (error) {
    const actual = await page.locator('#preview').evaluate(e=>getComputedStyle(e).cursor);
    throw new Error(label + ': wanted ' + (wanted ? 'text' : 'default') + ', got ' + actual,{cause:error});
  }
};
const rect = page => page.locator('#viewport').evaluate(e=>{
  const b=e.getBoundingClientRect();
  return {x:b.left+e.clientLeft,y:b.top+e.clientTop,w:e.clientWidth,h:e.clientHeight};
});
const firstInk = (page,{from=0,to=155,band=0,maxX=1}={}) =>
  page.locator('#preview').evaluate((c,{from,to,band,maxX})=>{
    const r=c.getBoundingClientRect(), ratio=c.width/r.width, data=c.getContext('2d').getImageData(0,0,c.width,c.height).data;
    let rows=[], groups=[], start=-1, last=-1, best=null;
    for(let y=Math.ceil(from*ratio); y<Math.min(c.height,to*ratio); y++) {
      const hits=[];
      for(let x=6;x<Math.min(c.width-8,c.width*maxX);x++) {
        const at=4*(y*c.width+x);
        if(Math.min(data[at],data[at+1],data[at+2])<126) hits.push(x);
      }
      if(hits.length>3) {
        if(start>=0 && y-last>5*ratio) {groups.push(best); start=-1; best=null;}
        if(start<0) start=y;
        last=y;
        if(!best || hits.length>best.count) best={x:hits[Math.floor(hits.length/2)],y,count:hits.length};
        rows.push(y);
      }
    }
    if(best) groups.push(best);
    if(!groups[band]) throw new Error('No requested painted text row: '+JSON.stringify(groups));
    const hit=groups[band];
    return {x:r.left+hit.x/ratio,y:r.top+hit.y/ratio};
  },{from,to,band,maxX});
const hoverInk = async (page,options,label) => {
  const p=await firstInk(page,options);
  await page.mouse.move(p.x,p.y);
  await cursor(page,true,label);
  return p;
};

try {
  for(const dpr of [1,1.5]) {
    const page=await browser.newPage({viewport:{width:1210,height:920},deviceScaleFactor:dpr});
    const errors=[];
    page.on('pageerror',e=>errors.push(e.message));
    await page.goto('http://127.0.0.1:'+server.address().port+'/play/');
    await page.getByRole('status').filter({hasText:'Skia 预览就绪'}).waitFor();
    const source=page.locator('#source'), viewport=page.locator('#viewport');
    const button=name=>page.getByRole('button',{name,exact:true});
    await page.addStyleTag({content:'#viewport::-webkit-scrollbar {width:20px} #viewport::-webkit-scrollbar-thumb {background:gray}'});
    async function fill(value) {
      await source.fill(value);
      await source.press('Control+Home');
      await frames(page);
      await viewport.evaluate(e=>e.scrollTop=0);
      await viewport.scrollIntoViewIfNeeded();
      await frames(page);
    }
    await fill('Plain text hover');
    const plain=await hoverInk(page,{},'measured ordinary text in Split right');
    let box=await rect(page);
    await page.mouse.move(box.x+box.w-15,plain.y);
    await cursor(page,false,'white space after the same line');
    await hoverInk(page,{},'glyph after crossing line whitespace');
    await page.locator('#rendered-label').hover();
    await cursor(page,false,'pointer leave restores default');
    await fill('[Label without browser navigation](https://example.invalid/unused)');
    const link=await hoverInk(page,{},'rendered link text without a click action uses I-beam');
    await page.mouse.click(link.x,link.y);
    assert.match(page.url(),/\/play\/$/);
    await fill('~~~rust\nfn word() {}\n~~~');
    await hoverInk(page,{from:42},'selectable code body in Split right');
    box=await rect(page);
    await page.mouse.move(box.x+box.w-17,box.y+53);
    await cursor(page,false,'code panel background is not code text');
    await button('可视化').click();
    await frames(page);
    const fenced=await firstInk(page,{from:42});
    await page.mouse.move(fenced.x,fenced.y);
    await cursor(page,true,'parser-proved closed code body is editable in Visual');
    box=await rect(page);
    await page.mouse.move(box.x+box.w-17,box.y+53);
    await cursor(page,true,'code panel whitespace belongs to the editable Visual canvas');
    for (const [x,y] of [[box.x+3,box.y+3],[box.x+box.w-3,box.y+3],
      [box.x+3,box.y+box.h/2],[box.x+box.w-3,box.y+box.h-4]]) {
      assert.equal(await page.evaluate(([x,y])=>document.elementFromPoint(x,y)?.id,[x,y]),'preview');
      await page.mouse.move(x,y);
      await cursor(page,true,'editable Visual canvas margin is an I-beam');
    }
    await page.mouse.click(box.x+box.w-48,fenced.y);
    await page.keyboard.insertText('Z');
    assert.equal(await source.inputValue(),'~~~rust\nfn word() {}Z\n~~~');
    await page.keyboard.press('Control+z');
    assert.equal(await source.inputValue(),'~~~rust\nfn word() {}\n~~~');
    await frames(page);
    await page.mouse.move(fenced.x,fenced.y);
    await button('只读').focus();
    await page.keyboard.press('Enter');
    await cursor(page,true,'same code body is selectable in locked Visual');
    await page.mouse.move(box.x+box.w-28,box.y+box.h-4);
    await cursor(page,false,'locked Visual blank margin does not promise editability');
    await button('只读').click();
    await button('双栏').click();

    const rows='| Alpha | Beta |\n| :--- | ---: |\n| Left | Right |';
    await fill(rows);
    await hoverInk(page,{band:1,maxX:.4},'ordinary table text in Split');
    // Press the control with keyboard focus, so the pointer stays over the old
    // canvas coordinates while the renderer changes to a wider layout.
    await button('可视化').focus();
    await page.keyboard.press('Enter');
    await frames(page);
    await cursor(page,true,'stationary pointer over editable canvas remains an I-beam after reflow');
    await hoverInk(page,{band:1,maxX:.4},'editable table text in Visual');
    await button('只读').focus();
    await page.keyboard.press('Enter');
    await cursor(page,true,'same stationary table glyph remains selectable after Visual lock');
    assert.equal(await button('可视化').getAttribute('aria-pressed'),'true');
    assert.equal(await source.inputValue(),rows);
    await button('只读').click();
    await button('双栏').click();

    await fill('| Alpha | Beta |\n| :--- | ---: |\n|  | Right |');
    await button('可视化').click();
    await frames(page);
    const rightCell=await firstInk(page,{band:1});
    box=await rect(page);
    await page.mouse.move(box.x+38,rightCell.y);
    await cursor(page,true,'a proved editable empty cell is a legitimate insertion target');
    await button('只读').focus();
    await page.keyboard.press('Enter');
    await cursor(page,false,'the same empty cell in read-only offers no insertion');
    await button('只读').click();
    await button('双栏').click();

    const tall='TOP hover text\n\n'+Array.from({length:65},()=> '---').join('\n\n');
    await fill(tall);
    const top=await hoverInk(page,{},'stationary pointer at start of tall preview');
    await page.mouse.wheel(0,550);
    await page.waitForFunction(()=>document.querySelector('#viewport').scrollTop>100);
    await cursor(page,false,'wheel under stationary pointer moves the glyph away');
    await page.mouse.wheel(0,-1400);
    await page.waitForFunction(()=>document.querySelector('#viewport').scrollTop<2);
    await cursor(page,true,'wheel back under same point restores I-beam');
    box=await rect(page);
    assert.equal(await viewport.evaluate(e=>e.style.cursor),'','native scroll container never gets a CSS cursor override');
    await page.mouse.move(box.x+box.w+6,top.y);
    await cursor(page,false,'native scrollbar is outside the rendered input rectangle');
    await hoverInk(page,{},'restore glyph cursor before resize');
    await page.setViewportSize({width:938,height:920});
    await frames(page);
    await cursor(page,false,'physical resize moves text away from the stationary pointer');
    await page.setViewportSize({width:1210,height:920});
    await frames(page);
    await cursor(page,true,'resize back restores the stationary pointer hit');
    assert.deepEqual(errors,[]);
    await page.close();
    console.log('PASS actual Edge cursor: glyph, same-line blank, non-clickable link, code/table/empty cell, mode/lock, stationary wheel/resize, leave and scrollbar at DPR '+dpr);
  }
} finally {await browser.close();await new Promise(done=>server.close(done));}
