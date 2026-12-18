import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { chromium } from 'playwright-core';
import { staticServer } from '../serve.mjs';

const server = staticServer(resolve(process.argv[2]));
await new Promise(done => server.listen(0,'127.0.0.1',done));
const url = `http://127.0.0.1:${server.address().port}/play/`;
async function check(dpr, width, bypass = false) {
  const browser = await chromium.launch({channel: 'msedge', headless:true,
    args:[`--force-device-scale-factor=${dpr}`]});
  try {
    const page = await browser.newPage({deviceScaleFactor:dpr, viewport:{width,height:820}});
    await page.addInitScript(() => {
      const get = OffscreenCanvasRenderingContext2D.prototype.getImageData;
      OffscreenCanvasRenderingContext2D.prototype.getImageData = function(...args) {
        return globalThis.jadeEmojiTestTile = get.apply(this,args);
      };
    });
    if (bypass) await page.addInitScript(() => { globalThis.OffscreenCanvas = undefined; });
    const errors=[];
    page.on('pageerror',e=>errors.push(e.message));
    await page.goto(url);
    await page.waitForFunction(() => !document.getElementById('source').disabled);
    for (const [glyph, kind] of [['🌍','heading'],['👨‍👩‍👧‍👦','body'],['🌍','fenced']]) {
      // Anchor an emoji to mixed text, also covering wrapped fields at narrow widths.
      const mixed = `第 15 段 example 宽度测试 `.repeat(width < 680 ? 3 : 1);
      const text = kind==='heading' ? `# ${mixed}${glyph} 结尾`
        : kind==='fenced' ? ['# 标题', '', '```text', mixed+glyph+' end', '```'].join('\n')
        : `# 标题\n\n${mixed}${glyph} 结尾`;
      await page.evaluate(() => { globalThis.jadeEmojiTestTile = null; });
      await page.locator('#source').fill(text);
      const counts = await page.evaluate(async ({glyph,dpr}) => {
        await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
        function colored(a) {
          let count=0;
          for(let i=0;i<a.length;i+=4) {
            const max=Math.max(a[i],a[i+1],a[i+2]), min=Math.min(a[i],a[i+1],a[i+2]);
            if (a[i+3] > 127 && max - min > 42) count++;
          }
          return count;
        }
        const canvas=document.querySelector('#preview'), ctx=canvas.getContext('2d');
        const output=ctx.getImageData(0,0,canvas.width,canvas.height).data;
        const preview=colored(output), tile=globalThis.jadeEmojiTestTile, opaque=[];
        const rgb=(data,i)=>[data[i],data[i+1],data[i+2]];
        if (tile) for(let i=0;i<tile.data.length;i+=4) {
          const color=rgb(tile.data,i);
          if (tile.data[i+3]===255 && Math.max(...color)-Math.min(...color)>42)
            opaque.push([(i>>2)%tile.width,Math.floor((i>>2)/tile.width),color]);
        }
        let copies=0;
        if (opaque.length) {
          const [a,b,target] = opaque[0];
          for(let i=0;i<output.length;i+=4) {
            if (target.some((value,ch)=>output[i+ch]!==value)) continue;
            const x=(i>>2)%canvas.width-a, y=Math.floor((i>>2)/canvas.width)-b;
            const same=opaque.filter(([ox,oy,color])=>{
              const u=ox+x,v=oy+y;
              if(u<0||u>=canvas.width||v<0||v>=canvas.height) return false;
              const j=4*(v*canvas.width+u);
              return color.every((value,ch) => Math.abs(value-output[j+ch])<=2);
            });
            if(same.length>=opaque.length*.98) copies++;
          }
        }
        const reference=document.createElement('canvas');
        reference.width=160; reference.height=100;
        const native=reference.getContext('2d');
        native.font=`${(glyph==='🌍' ? 18 : 16)*dpr}px "Segoe UI Emoji", "Apple Color Emoji", "Noto Color Emoji", emoji, sans-serif`;
        native.fillText(glyph, 8, 70);
        const host=colored(native.getImageData(0,0,160,100).data);
        return {preview,host,copies,opaquePixels:opaque.length};
      }, {glyph,dpr});
      console.log({dpr,width,glyph,kind,bypass,...counts});
      assert.ok(counts.host>10, 'browser system candidate must contain color');
      if (!bypass) {
        assert.ok(counts.preview>10 && counts.opaquePixels>10);
        assert.equal(counts.copies, 1, 'exactly one translated native scratch glyph mask');
      } else assert.equal(counts.preview,0);
    }
    assert.deepEqual(errors,[]);
  } finally { await browser.close(); }
}
try {
  await check(1,1200);
  await check(1.25,655);
  await check(2,1200);
  await check(1,1200,true);
} finally { server.close(); }
