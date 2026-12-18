import { copyFile, mkdir } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
const own = dirname(fileURLToPath(import.meta.url));
const out = join(own, 'dist');
const copy = async (source, to) => {
  const target = join(out, to);
  await mkdir(dirname(target), { recursive: true });
  await copyFile(join(own, source), target);
};
for (const name of ['index.html', 'main.mjs', 'style.css']) {
  await copy(`../../examples/web/${name}`, name);
}
await copy('browser.mjs', 'sdk/browser.mjs');
await copy('index.d.ts', 'sdk/index.d.ts');
await copy('../../LICENSE', 'licenses/JadeMarkdown-MIT');
await copy('../../LICENSE.marknative', 'licenses/MarkNative');
for (const name of ['jade_markdown_web.js', 'jade_markdown_web.d.ts', 'jade_markdown_web_bg.wasm', 'jade_markdown_web_bg.wasm.d.ts']) {
  await copy(`pkg/${name}`, `sdk/pkg/${name}`);
}
