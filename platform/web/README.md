# JadeMarkdown Web proof

The native workspace is unchanged. This separate crate builds shared Markdown parsing,
outline extraction, formatting, and editor history into a static browser Wasm bundle.
It does not publish anything. The HTML under `examples/web/` is an example host.

## Build and run it

Requirements: Rust stable with `wasm32-unknown-unknown`, Node 22 or newer, and npm.

```sh
rustup target add wasm32-unknown-unknown
cd platform/web
npm ci
npm run build
npm run serve
```

Open <http://127.0.0.1:4173/play/>. To use an existing Chromium when running
`npm test`, set `CHROMIUM_EXECUTABLE`; otherwise the test selects an installed
Edge on Windows or Chrome elsewhere. It runs in a headless private profile.

For a website, deploy the **contents** of `dist/` under `/play/`, preserving the
relative paths. Serve `.wasm` as `application/wasm` over HTTP(S), not `file://`.
The website home page can link to this path without loading Wasm until the user
goes to the editor. No backend, worker service, login, fonts, or ICU data required.
The smoke test serves under this same path and checks the MIME type.

## Browser integration

```js
import { mountEditor } from './sdk/browser.mjs';

let editor;
editor = await mountEditor({
  source: document.querySelector('textarea'),
  preview: document.querySelector('article'),
  markdown: '# Hello\n\nEdit here.',
  allowHtml: true,
  onUpdate({ state, outline }) {
    // Render your own outline and toolbar; keep this revision with its entries.
    // On click, the host can scroll editor.getPreviewTarget(entry.block, state.revision).
  },
  onError(error) { console.warn(error); },
});
editor.format('bold');
editor.dispose();
```

- `createEditor(markdown, {allowHtml})` is a lower-level Wasm API. Its `state()`
  and `preview()` return JSON strings; the latter reuses the native rich parser.
  `mountEditor` mounts browser UI, tracks transactions, parses and redraws at
  most once per animation frame during input, and exposes typed entries and
  events. Neither API owns application saving, URL routing, toolbar design, or
  scrolling. The example decides when to scroll to a title.
- Textarea offsets are UTF-16 code units in the browser's LF-normalized text.
  Native history keeps the original UTF-8 source, BOM, and line-ending style.
  Outline DOM targets are per-document revision; old revisions are rejected.
  HTML headings without authoritative source offsets have preview targets only.
- The native parser's safe subset is used even when embedded HTML is enabled.
  The DOM renderer creates safe nodes, not raw HTML. External images are not
  fetched by default; an application may supply an explicit `imageUrl` resolver.
  The demo intentionally stays local without third-party resources.

## Portability boundary and limits

Browser layout, line breaking, bidi, fonts, selection, and input composition use
browser APIs; the expected result is semantic parity, not Skia pixel parity.
The native editor's Unicode grapheme validation remains, but no extra word
dictionary, font, ICU payload, Skia, native graphics or OS interaction code is linked.
The Web proof is **source editing and read-only live preview**, not a browser WYSIWYG
editor. It does not yet offer general scroll synchronization, desktop-style code
highlighting, rich image picking, or a real screen-reader/IME acceptance run.

The original workspace always links Skia and defines an editor presentation
module coupled to that path. Without changing native APIs, this proof compiles
the canonical, unmodified core through a path module and projects the native
editor module declarations into Cargo's output directory, omitting only its
Skia presentation and toolbar. The projected entry preserves the original
source/command/history body; a guard rejects unexpected module declarations.
This is a **private integration seam**, not a dependency on the published
crates.io API. If the native layout later exposes a portable Cargo feature or
crate, switch this adapter's build glue to that public dependency instead of
maintaining the projection.