import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { staticServer } from '../serve.mjs';
const port = Number(process.env.PORT || 41740);
const dist = resolve(process.argv[2] ?? fileURLToPath(new URL('./dist/', import.meta.url)));
staticServer(dist)
  .listen(port, '127.0.0.1', () => console.log(`http://127.0.0.1:${port}/play/`));
