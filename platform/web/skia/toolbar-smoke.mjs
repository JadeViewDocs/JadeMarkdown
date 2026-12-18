import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { chromium } from 'playwright-core';
import { staticServer } from '../serve.mjs';

const dir = resolve(process.argv[2] ?? fileURLToPath(new URL('./dist/', import.meta.url)));
const server = staticServer(dir);
await new Promise(done => server.listen(0, '127.0.0.1', done));
const browser = await chromium.launch(process.env.CHROMIUM_EXECUTABLE
  ? { executablePath: process.env.CHROMIUM_EXECUTABLE, headless: true }
  : { channel: process.platform === 'win32' ? 'msedge' : 'chrome', headless: true });
try {
  const page = await browser.newPage({viewport: {width: 1210, height: 840}});
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/play/`);
  const row = page.getByRole('toolbar', {name: 'Markdown 编辑工具'});
  const source = page.getByRole('textbox', {name: 'Markdown 源码'});
  const preview = page.locator('#preview');
  const button = (name) => row.getByRole('button', {name, exact: true});
  await page.waitForFunction(() => {
    const c = document.querySelector('canvas');
    return c.width > 300 && c.getContext('2d').getImageData(0, 0, c.width, c.height)
      .data.some((v,i) => i % 4 === 0 && v < 85);
  });
  const choices = row.getByRole('group',{name:'视图'});
  const chosen = () => choices.locator('[aria-pressed=true]').evaluateAll(nodes => nodes.map(e=>e.getAttribute('aria-label')));
  assert.deepEqual(await choices.getByRole('button').evaluateAll(nodes=>nodes.map(e=>e.getAttribute('aria-label'))),
    ['仅源码','可视化','双栏']);
  assert.equal(await button('预览').count(),0);
  assert.deepEqual(await chosen(),['双栏']);
  const active = await button('双栏').evaluate(e=>getComputedStyle(e).backgroundColor);
  await button('仅源码').hover();
  assert.notEqual(await button('仅源码').evaluate(e=>getComputedStyle(e).backgroundColor),active,
    'unselected hover must not use the same selection swatch');
  assert.deepEqual(await chosen(),['双栏']);
  for (const [command, expected] of [
    ['加粗','**正文**'], ['斜体','*正文*'], ['二级标题','## 正文'],
    ['引用','> 正文'], ['无序列表','- 正文'], ['有序列表','1. 正文'],
    ['行内代码','ˋ正文ˋ'.replaceAll('ˋ', String.fromCharCode(96))], ['插入链接','[正文](https://)'],
  ]) {
    await source.fill('正文');
    await source.evaluate(e => e.setSelectionRange(0, e.value.length));
    await button(command).click();
    assert.equal(await source.inputValue(), expected, command);
  }
  await button('撤销').click();
  assert.equal(await source.inputValue(), '正文');
  await button('重做').click();
  assert.equal(await source.inputValue(), '[正文](https://)');
  await button('只读').click();
  assert.equal(await button('只读').getAttribute('aria-pressed'), 'true');
  assert.equal(await button('双栏').getAttribute('aria-pressed'), 'true');
  assert.equal(await button('加粗').isDisabled(), true);
  await source.press('End');
  await source.press('x');
  assert.equal(await source.inputValue(), '[正文](https://)');
  await button('仅源码').click();
  assert.equal(await preview.isVisible(), false);
  assert.equal(await source.evaluate(e => e.readOnly), true, 'lock persists independent of view');
  assert.deepEqual(await chosen(),['仅源码']);
  await button('仅源码').focus();
  await button('仅源码').press('ArrowRight');
  assert.equal(await button('可视化').evaluate(e=>e === document.activeElement),true);
  await button('可视化').press('Enter');
  assert.deepEqual(await chosen(),['可视化']);
  assert.equal(await source.isVisible(), false);
  assert.equal(await preview.isVisible(), true);
  assert.equal(await button('只读').getAttribute('aria-pressed'),'true');
  assert.equal(await button('加粗').isDisabled(),true, 'read-only Visual keeps rendering');
  assert.equal(await page.locator('#rendered-label').textContent(), 'Skia 可视化 · 只读');
  await button('只读').click();
  assert.equal(await button('只读').getAttribute('aria-pressed'), 'false');
  assert.deepEqual(await chosen(),['可视化'], 'locking does not switch modes');
  await button('双栏').click();
  assert.deepEqual(await chosen(),['双栏']);
  assert.equal(await source.evaluate(e => e.readOnly), false);
  assert.equal(await button('加粗').isDisabled(), true, 'source caret without a selection has no bold range');
  await source.evaluate(e => e.setSelectionRange(1,3));
  await button('加粗').waitFor();
  await page.waitForFunction(() => !document.querySelector('[data-action=bold]').disabled);
  assert.equal(await preview.isVisible(), true);
  await page.setViewportSize({width: 390, height: 780});
  assert.equal(await button('只读').isVisible(), true);
  assert.equal(await button('加粗').isVisible(), true);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);

  // Alternate configuration uses the distributed editor component, not demo
  // branches. Pointer and keyboard both deliver the same typed host event.
  await page.evaluate(async () => {
    const { mountToolbar } = await import('./renderer/toolbar.mjs');
    const host = document.createElement('div');
    host.id = 'custom-test';
    host.style.position = 'absolute';
    host.style.top = '0';
    host.style.background = 'white';
    document.body.append(host);
    window.toolbarActions = [];
    window.customToolbar = mountToolbar(host, {
      items:['italic', {id:'host-command', label:'自定义按钮', text:'宿主', tooltip:'运行宿主命令'}, 'bold'],
      label:'自定义测试',
      onAction(action) { window.toolbarActions.push(action); },
    });
  });
  const custom = page.getByRole('toolbar', {name: '自定义测试'});
  const customButton = custom.getByRole('button', {name:'自定义按钮'});
  assert.deepEqual(await custom.getByRole('button').evaluateAll(nodes =>
    nodes.map(e => e.getAttribute('aria-label'))), ['斜体','自定义按钮','加粗']);
  assert.equal(await customButton.getAttribute('title'), '运行宿主命令');
  await customButton.click();
  const first = custom.getByRole('button', {name:'斜体'});
  await first.focus();
  await first.press('ArrowRight');
  assert.equal(await customButton.evaluate(e => document.activeElement === e), true);
  await customButton.press('Enter');
  assert.deepEqual(await page.evaluate(() => window.toolbarActions.map(({type,id}) => [type,id])),
    [['custom','host-command'], ['custom','host-command']]);
  await page.evaluate(() => window.customToolbar.setState({custom:new Map([['host-command',{enabled:false,pressed:true}]])}));
  assert.equal(await customButton.isDisabled(), true);
  assert.equal(await customButton.getAttribute('aria-pressed'), 'true');
  await page.evaluate(() => window.customToolbar.setItems([]));
  assert.equal(await custom.count(), 0, 'empty config removes accessible toolbar');
  assert.equal(await page.locator('#custom-test').evaluate(e => e.getBoundingClientRect().height), 0);
  assert.deepEqual(errors, []);
  console.log('PASS Skia tool actions, modes, independent lock, narrow layout, configurable order/keyboard/custom/empty.');
} finally {
  await browser.close();
  server.close();
}
