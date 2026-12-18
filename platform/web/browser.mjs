import initialize, { BrowserEditor } from './pkg/jade_markdown_web.js';

export async function createEditor(markdown = '', { allowHtml = true } = {}) {
  await initialize();
  return new BrowserEditor(markdown, allowHtml);
}

/** Build nodes from trusted Rust data, never parse the source as HTML. */
export function renderPreview(host, snapshot, { imageUrl } = {}) {
  const doc = host.ownerDocument;
  const make = (tag, text) => {
    const node = doc.createElement(tag);
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const root = doc.createDocumentFragment();
  let lists = [];
  const styles = ['strong', 'em', 'code', 'u', 'del', 'mark', 'sub', 'sup'];
  const safeLink = (raw) => {
    if (!raw) return null;
    try {
      const url = new URL(raw, doc.baseURI);
      return ['https:', 'http:', 'mailto:'].includes(url.protocol) ? raw.trim() : null;
    } catch { return null; }
  };
  const content = (node, runs) => {
    for (const { text, style, href } of runs) {
      let child = doc.createTextNode(text);
      for (const [bit, tag] of styles.entries()) if (style & (1 << bit)) {
        const span = make(tag);
        span.append(child);
        child = span;
      }
      const target = safeLink(href);
      if (target) {
        const a = make('a');
        a.href = target;
        a.rel = 'noopener noreferrer';
        if (!target.startsWith('#')) a.target = '_blank';
        a.append(child);
        child = a;
      }
      node.append(child);
    }
  };
  const listItem = (block) => {
    const depth = Math.min(block.depth, 32);
    const tag = block.ordinal === null ? 'ul' : 'ol';
    while (lists.length && lists.at(-1).depth > depth) lists.pop();
    if (lists.at(-1)?.depth === depth && lists.at(-1)?.list.localName !== tag) lists.pop();
    if (lists.at(-1)?.depth !== depth) {
      const list = make(tag);
      if (tag === 'ol' && block.ordinal !== 1) list.start = block.ordinal;
      (lists.at(-1)?.last ?? root).append(list);
      lists.push({ depth, list, last: null });
    }
    const item = make('li');
    if (block.checked !== null) {
      item.classList.add('jade-task');
      const check = make('input');
      check.type = 'checkbox';
      check.checked = block.checked;
      check.disabled = true;
      check.setAttribute('aria-label', 'Task status');
      item.append(check, ' ');
    }
    content(item, block.runs);
    const current = lists.at(-1);
    current.list.append(item);
    current.last = item;
    return item;
  };
  for (const [i, block] of snapshot.blocks.entries()) {
    let node;
    if (block.kind === 'text' && block.list && !block.level && !block.quotes) {
      listItem(block).dataset.block = String(i);
      continue;
    }
    lists = [];
    if (block.kind === 'text') {
      node = make(block.level >= 1 && block.level <= 6 ? `h${block.level}` : 'p');
      node.style.textAlign = block.align;
      node.style.whiteSpace = 'pre-line';
      content(node, block.runs);
      for (let q = 0; q < Math.min(block.quotes, 16); q++) {
        const wrapper = make('blockquote');
        wrapper.append(node);
        node = wrapper;
      }
    } else if (block.kind === 'code') {
      node = make('pre');
      node.append(make('code', block.text));
    } else if (block.kind === 'rule') {
      node = make('hr');
    } else if (block.kind === 'table') {
      node = make('table');
      for (const row of block.rows) {
        const tr = node.insertRow();
        for (const cell of row) {
          const td = make(cell.head ? 'th' : 'td');
          if (cell.head) td.scope = 'col';
          td.style.textAlign = cell.align;
          content(td, cell.runs);
          tr.append(td);
        }
      }
    } else if (block.kind === 'image') {
      // No surprise network requests from untrusted pasted Markdown. Opt-in
      // resolver is invoked by the host; output is again protocol-checked.
      const resolved = imageUrl?.(block.dest);
      const url = resolved && safeLink(resolved);
      if (url && /^https?:$/.test(new URL(url, doc.baseURI).protocol)) {
        node = make('img'); node.src = url; node.alt = block.alt;
        node.loading = 'lazy'; node.referrerPolicy = 'no-referrer';
        if (block.width > 0) node.width = Math.min(2048, block.width);
        if (block.height > 0) node.height = Math.min(2048, block.height);
      } else {
        node = make('span', block.alt ? `[图片：${block.alt}]` : '[图片]');
      }
    } else continue;
    node.dataset.block = String(i);
    root.append(node);
  }
  host.replaceChildren(root);
}

/** Mount a textarea and DOM preview. Host owns toolbar, outline and scroll. */
export async function mountEditor({ source, preview, markdown, allowHtml = true, imageUrl, onUpdate, onError }) {
  const editor = await createEditor(markdown, { allowHtml });
  const abort = new AbortController();
  const listen = (name, fn) => source.addEventListener(name, fn, { signal: abort.signal });
  let state, snapshot, composing = false, frame = 0, suspended = false;
  const selection = () => [source.selectionStart, source.selectionEnd, source.selectionDirection === 'backward'];
  const report = (error) => onError?.(error);
  const paint = () => {
    frame = 0;
    state = JSON.parse(editor.state());
    if (preview) {
      snapshot = JSON.parse(editor.preview());
      renderPreview(preview, snapshot, { imageUrl });
    }
    onUpdate?.({ state, outline: snapshot?.outline ?? [] });
    return state;
  };
  const restore = () => {
    state = JSON.parse(editor.state());
    if (source.value !== state.source) source.value = state.source;
    source.setSelectionRange(state.selectionStart, state.selectionEnd, state.selectionDirection);
  };
  const edit = () => {
    if (source.readOnly || composing || suspended) return;
    try {
      if (editor.applyInput(state.revision, source.value, ...selection())) {
        // Advance revision immediately, but render at most once per frame.
        state = JSON.parse(editor.state());
        if (!frame) frame = requestAnimationFrame(paint);
      }
    } catch (error) { restore(); report(error); }
  };
  listen('compositionstart', () => { composing = true; });
  listen('compositionend', () => { composing = false; edit(); });
  listen('input', edit);
  const transact = (operation) => {
    if (source.readOnly || composing || suspended) return false;
    try {
      const changed = operation();
      if (changed) {
        if (frame) cancelAnimationFrame(frame);
        restore();
        paint();
      }
      return changed;
    } catch (error) { report(error); return false; }
  };
  const api = {
    format: (name) => transact(() => editor.format(name, ...selection())),
    undo: () => transact(() => editor.undo()),
    redo: () => transact(() => editor.redo()),
    getSource: () => editor.sourceText(),
    getState: () => JSON.parse(editor.state()),
    getOutline: () => snapshot?.outline ?? [],
    getPreviewTarget(block, revision) {
      if (revision !== state.revision || revision !== snapshot?.revision || !snapshot.outline.some(x => x.block === block)) return null;
      // The renderer returns a DOM target. The caller owns actual scrolling.
      return preview.querySelector(`[data-block="${Number(block)}"]`);
    },
    dispose() {
      if (suspended) return;
      suspended = true;
      if (frame) cancelAnimationFrame(frame);
      abort.abort();
      editor.free();
    },
  };
  listen('beforeinput', (event) => {
    if (composing) return;
    if (event.inputType === 'historyUndo') { event.preventDefault(); api.undo(); }
    if (event.inputType === 'historyRedo') { event.preventDefault(); api.redo(); }
  });
  listen('keydown', (event) => {
    if (event.isComposing || !(event.ctrlKey || event.metaKey) || event.altKey) return;
    const key = event.key.toLowerCase();
    if (key === 'b' || key === 'i') {
      event.preventDefault();
      api.format(key === 'b' ? 'bold' : 'italic');
    } else if (key === 'z' || key === 'y') {
      event.preventDefault();
      if (key === 'y' || event.shiftKey) api.redo(); else api.undo();
    }
  });
  restore();
  paint();
  return api;
}
