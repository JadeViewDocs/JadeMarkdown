# JadeMarkdown Skia Web preview

An optional browser adapter that calls the **actual JadeMarkdown library** for
Markdown parse, layout, font fallback and painting. The rendered pane is a
canvas. Its RGBA pixels come from `Layout::paint`, not HTML or a browser
Markdown library. It is independent of the separate DOM preview.

The browser owns text controls, IME, clipboard events, selection gestures,
scroll and Canvas display. The Skia module uses the same Rust Editor,
VisualDocument, hit resolution and structural input planner as the Windows
adapter. There is one exact Markdown source and undo/redo history across views.
The separate DOM preview is not loaded by this example.
The demo has three views: Source, Visual, and Split. The Split right pane
is always read-only. The independent lock turns Visual into the standalone
read-only view and also protects Source, without changing the current mode.
Hosts can still opt in to the legacy Preview toolbar item.
The rendered read-only pane keeps an independent, document-wide selection.
Focus that pane, then use Ctrl+A (Cmd+A on macOS) and Copy. Mouse drags can
start in page margins and scroll at the viewport edges; Skia highlights only
the measured visible text. Copy uses rendered plain text, not Markdown syntax.
The unlocked Visual canvas uses the system I-beam across the editing surface,
including page margins. Hit testing still protects ambiguous source regions.
Read-only Visual and Split preview retain the measured text cursor; scrollbars
and toolbar controls keep their native cursors.
Only the visible raster viewport is allocated, even for a taller document.
The Rust layout is reused when scrolling, and recalculated on edits or width
changes. The example's outline buttons turn renderer anchor offsets into host
scrolls.

In split view, either pane can lead scrolling. The browser pairs measured
textarea wraps with Skia text and table geometry through shared Markdown byte
positions, not scrollbar percentages. Resizing restores the current source
anchor without moving the selection or focus.

The canvas display box and raster are aligned to whole physical pixels.
This avoids browser resampling, including when a pane starts at a fractional
CSS position. The source textarea uses the browser's system font fallback,
including system emoji. The default preview uses a small demo subset. The opt-in
Emscripten build below draws supported Emoji with the browser instead.

## Build (Linux or WSL)

- Rust stable with `wasm32-unknown-emscripten`.
- [Emscripten 5.0.5](https://github.com/rust-skia/rust-skia/blob/0.159.0/README.md#for-webassembly)
  activated, with `EMSDK` set and `emcc` on PATH.
- Node.js and npm only for local demo assembly/browser smoke.
- Font bytes provided by the host. For this demo, place DejaVuSans.ttf,
  DroidSansFallbackFull.ttf and NotoEmojiDemoSubset.ttf in a font directory.
  Include the matching .LICENSE files. The first two can be copied from
  the Ubuntu packages `fonts-dejavu-core` and `fonts-droid-fallback` with their
  `/usr/share/doc/<package>/copyright` notices. The small Emoji font is a
  privately assembled [OFL Noto Color Emoji](https://github.com/googlefonts/noto-emoji)
  subset, not a full Emoji font. You can reproduce it with fonttools:

```sh
pyftsubset NotoColorEmoji.ttf \
  --unicodes=U+1F600,U+1F603,U+1F604,U+1F60A,U+1F680,U+1F642,U+1F44D,U+1F4A1,U+1F389,U+1F9D1,U+1F4BB,U+200D,U+FE0F \
  --output-file=NotoEmojiDemoSubset.ttf
```

```sh
rustup target add wasm32-unknown-emscripten
cd platform/web
npm ci
npm run build
cd skia
export JADE_REAL_EMCC="$(command -v emcc)"
export CARGO_TARGET_WASM32_UNKNOWN_EMSCRIPTEN_LINKER="$PWD/compat-link.sh"
cargo build --release --locked --target wasm32-unknown-emscripten
node assemble.mjs target/wasm32-unknown-emscripten/release /path/to/local/fonts
node serve.mjs
```

The demo is at <http://127.0.0.1:41740/play/>. Run `node smoke.mjs` with
Chromium/Edge installed; optionally set `CHROMIUM_EXECUTABLE` and `SCREENSHOT`.
Run `node pixel-smoke.mjs` to verify browser-composited pixels and actual emoji
font use, at three widths and display scales 100%, 125%, 150% and 200%.
`node visual-smoke.mjs /path/to/dist` tests real Canvas hit and text input,
plain paragraph Enter, shared mode history, lock and Chromium IME commit.
`node parity-smoke.mjs /path/to/dist` covers rendered link labels, inline code,
quotes, lists, fenced code, table cells and list continuation at two DPRs.
`node parity-keys-smoke.mjs /path/to/dist` tests caret movement, selection,
undo grouping, clipboard and lossless fenced-code input.
`node parity-objects-smoke.mjs /path/to/dist` verifies actual pointer opening,
cancellation, validation, apply and undo for supported rendered objects.
`node reading-smoke.mjs /path/to/dist` exercises read-only select-all, visible
selection pixels across screens, margin/scroll drags, pane isolation, and the
browser copy payload without accessing the system clipboard.
`node cursor-smoke.mjs /path/to/dist` checks the real browser cursor style over
text, whitespace, code, table cells and the scrollbar, and after view/layout
changes without moving the pointer.
`node scroll-smoke.mjs` exercises a native wheel and scrollbar in split view,
including text wraps, tall table rows and resizing at 100% and 150%. To keep
an existing demo unchanged, pass an alternate output directory to
`assemble.mjs` after the font directory, and then give that output directory
to the serve and smoke scripts. Set `PORT` to serve it separately.

The crate uses [the pinned 0.159.0 CPU prebuilt](https://github.com/rust-skia/skia-binaries/releases/tag/0.159.0).
Cargo downloads it automatically; for an offline build, set `SKIA_BINARIES_URL`
to the corresponding `file://` archive. No npm workflows or publication are
configured here.

The proof was built on Windows with Rust 1.97.1 and Emscripten 5.0.5, using
`compat-link.cmd` as the Cargo target linker and `JADE_REAL_EMCC` set to
`emcc.bat`. The small target linker wrapper keeps the Skia archive's
Emscripten longjmp ABI, preserving the SDK's actual Wasm exception tag
referenced by Rust std. The adapter uses `panic=abort`; it does not turn
off unresolved-symbol errors. Audit or remove this compatibility bridge
when changing toolchains or rebuilding the Skia archive.

## Bounds

- Canvas rendering needs font bytes; installed CSS/system fonts are not
  directly available to Skia's Web font manager. Browsers do not need to
  grant local-font access. The demo supports one supplied face per font role.
- SkParagraph still needs its shaping, bidi and Unicode segmentation data.
  This uses the actual SkShaper/SkUnicode/ICU shipped in the pinned build.
  No separate application word-break or spellchecking dictionaries are bundled.
- Visual supports directly editing parser-proved text in paragraphs, headings,
  list items, quotes, inline link labels and code, closed fenced bodies, and
  explicit plain table cells. The same typed Enter/Backspace planner protects
  Markdown markers, code fences and adjacent blocks. Tab visits proved table
  cells without creating rows. A right-click on a supported object opens its
  properties or HTML source as inert text; applying a change uses the same
  checked, undoable Rust operation. It does not execute HTML or navigate links.
- Rich or ambiguous table cells, unknown HTML/reference structures, structural
  table row/column controls, link navigation and whole-document screen-reader
  traversal are not provided by this browser adapter. Source remains available
  for exact Markdown changes. Moving an edit to Source is not Visual editing.
  Source uses the accessible browser textarea. The Visual input proxy is not a
  full document accessibility sample. GPU and virtualized layout are out of scope.

### Browser system Emoji (opt-in Emscripten development build)

Add `--features web-system-emoji` to the existing standalone Web Skia Cargo build.
The feature only affects Emscripten; native builds keep their current font path.
Browser Canvas measures complete Emoji graphemes and rasterizes them into
transparent tiles. Skia reserves matching inline slots and composites those tiles
into the same document frame. No OS font files, permission, or new font asset
are needed. The original small demo subset remains the fallback if measurement
is unavailable. Cover heading, paragraph, fenced code, clipping/wrapping and DPR
with `node system-emoji-smoke.mjs <assembled-distribution>`.