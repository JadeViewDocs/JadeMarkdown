import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { pathToFileURL } from 'node:url';

const mime = { '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.mjs': 'text/javascript', '.js': 'text/javascript', '.wasm': 'application/wasm' };
export function staticServer(root = fileURLToPath(new URL('./dist/', import.meta.url)).replace(/[\\/]$/, '')) {
  return createServer(async (req, res) => {
    try {
      const path = decodeURIComponent(new URL(req.url, 'http://localhost').pathname);
      if (!(path === '/play' || path.startsWith('/play/'))) { res.writeHead(404).end(); return; }
      const filename = resolve(root, '.' + (path.replace(/^\/play/, '') || '/') + (path.endsWith('/') || path === '/play' ? 'index.html' : ''));
      if (!filename.startsWith(root + sep)) { res.writeHead(404).end(); return; }
      const bytes = await readFile(filename);
      res.writeHead(200, { 'Content-Type': mime[extname(filename)] ?? 'application/octet-stream', 'X-Content-Type-Options': 'nosniff' }).end(bytes);
    } catch { res.writeHead(404).end(); }
  });
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const port = Number(process.env.PORT || 4173);
  staticServer().listen(port, '127.0.0.1', () => console.log(`http://127.0.0.1:${port}/play/`));
}