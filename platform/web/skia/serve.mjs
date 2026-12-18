import { fileURLToPath } from 'node:url';
import { staticServer } from '../serve.mjs';
const port = Number(process.env.PORT || 41740);
staticServer(fileURLToPath(new URL('./dist/', import.meta.url)).replace(/[\\/]$/, ''))
  .listen(port, '127.0.0.1', () => console.log(`http://127.0.0.1:${port}/play/`));