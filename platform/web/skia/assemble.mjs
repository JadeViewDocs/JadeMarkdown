import { access, copyFile, mkdir, readdir } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const own = dirname(fileURLToPath(import.meta.url));
const skiaBuild = resolve(process.argv[2] ?? join(own, 'target/wasm32-unknown-emscripten/release'));
const fontRoot = process.argv[3];
if (!fontRoot) throw new Error('Pass directory containing font files and licenses (see README.md).');
const dist = resolve(process.argv[4] ?? join(own, 'dist'));
const copy = async (from, to) => {
  const target = join(dist, to);
  await mkdir(dirname(target), { recursive: true });
  await copyFile(from, target);
};

for (const name of ['index.html', 'main.mjs', 'canvas.css', 'scroll-sync.mjs']) {
  await copy(join(own, '../../../examples/web/skia', name), name);
}
await copy(join(own, '../../../examples/web/style.css'), 'style.css');
await copy(join(own, 'browser.mjs'), 'renderer/browser.mjs');
await copy(join(own, 'editor.mjs'), 'renderer/editor.mjs');
await copy(join(own, 'object-properties.mjs'), 'renderer/object-properties.mjs');
for (const name of ['toolbar.mjs', 'toolbar.css', 'toolbar.d.mts']) {
  await copy(join(own, name), 'renderer/' + name);
}
await copy(join(skiaBuild, 'jade-skia-web.js'), 'renderer/pkg/jade_skia_web.mjs');
await copy(join(skiaBuild, 'jade_skia_web.wasm'), 'renderer/pkg/jade_skia_web.wasm');
await copy(join(own, '../browser.mjs'), 'sdk/browser.mjs');
await copy(join(own, '../pkg/jade_markdown_web.js'), 'sdk/pkg/jade_markdown_web.js');
await copy(join(own, '../pkg/jade_markdown_web_bg.wasm'), 'sdk/pkg/jade_markdown_web_bg.wasm');
for (const name of ['DejaVuSans.ttf', 'DroidSansFallbackFull.ttf', 'NotoEmojiDemoSubset.ttf',
  'DejaVuSans.LICENSE', 'DroidSansFallbackFull.LICENSE', 'NotoEmojiDemoSubset.LICENSE']) {
  await copy(join(resolve(fontRoot), name), `fonts/${name}`);
}
await copy(join(own, '../../../LICENSE'), 'licenses/JadeMarkdown-MIT');
await copy(join(own, '../../../LICENSE.marknative'), 'licenses/MarkNative');
for (const dir of await readdir(join(skiaBuild, 'build'))) {
  if (!dir.startsWith('skia-bindings-')) continue;
  const notice = join(skiaBuild, 'build', dir, 'out/skia/LICENSE_SKIA');
  try { await access(notice); } catch { continue; }
  await copy(notice, 'licenses/Skia');
  break;
}
