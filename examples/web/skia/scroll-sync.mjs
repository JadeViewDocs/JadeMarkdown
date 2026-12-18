// The browser owns both scroll positions. The panes correspond through source
// bytes and measured lines, not through the percentage scrolled in each view.
const GUIDE = 12;
const EPSILON = 0.75;
const CHECKPOINT = 1024;

function leadingIndex(text, index) {
  if (index > 0 && index < text.length && /[\uDC00-\uDFFF]/.test(text[index])
      && /[\uD800-\uDBFF]/.test(text[index - 1])) return index - 1;
  return index;
}

function pointWidth(point) { return point <= 0x7f ? 1 : point <= 0x7ff ? 2 : point <= 0xffff ? 3 : 4; }

function sourceOffsets(text, raw) {
  // Sparse UTF-16/UTF-8 checkpoints over the same source. Textarea normalizes
  // CRLF to one unit; the bridge preserves the original UTF-8 bytes and BOM.
  const bom = raw.startsWith('\uFEFF');
  const first = {index:0, byte:bom ? 3 : 0, rawIndex:bom ? 1 : 0};
  const points = [first];
  function step({index,byte,rawIndex}) {
    if (raw[rawIndex] === '\r' && raw[rawIndex + 1] === '\n')
      return {index:index + 1, byte:byte + 2, rawIndex:rawIndex + 2};
    const point = raw.codePointAt(rawIndex), size = point > 0xffff ? 2 : 1;
    return {index:index + size, byte:byte + pointWidth(point), rawIndex:rawIndex + size};
  }
  for (let cursor = first; cursor.index < text.length; ) {
    cursor = step(cursor);
    if (cursor.index - points.at(-1).index >= CHECKPOINT) points.push(cursor);
  }
  function locate(key, target) {
    let lo = 0, hi = points.length;
    while (lo + 1 < hi) {
      const mid = (lo + hi) >>> 1;
      if (points[mid][key] <= target) lo = mid;
      else hi = mid;
    }
    return points[lo];
  }
  return {
    byteAt(target) {
      target = leadingIndex(text, target);
      let cursor = locate('index', target);
      while (cursor.index < target) cursor = step(cursor);
      return cursor.byte;
    },
    indexAt(target) {
      let cursor = locate('byte', target);
      while (cursor.byte < target && cursor.index < text.length) {
        const next = step(cursor);
        if (next.byte > target) break;
        cursor = next;
      }
      return cursor.index;
    },
  };
}

const mirrorProperties = [
  'fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'fontStretch', 'fontVariant',
  'fontKerning', 'fontFeatureSettings', 'fontVariationSettings', 'letterSpacing', 'wordSpacing',
  'lineHeight', 'direction', 'unicodeBidi', 'textIndent', 'textAlign', 'textTransform',
  'whiteSpace', 'wordBreak', 'overflowWrap', 'tabSize',
  'paddingTop', 'paddingRight', 'paddingBottom', 'paddingLeft',
];

function textareaGeometry(source) {
  const doc = source.ownerDocument, view = doc.defaultView;
  const mirror = doc.createElement('div'), node = doc.createTextNode('');
  mirror.setAttribute('aria-hidden', 'true');
  Object.assign(mirror.style, {position:'fixed', top:'0', left:'0',
    visibility:'hidden', pointerEvents:'none', boxSizing:'border-box',
    margin:'0', border:'0', contain:'layout style'});
  mirror.append(node);
  const range = doc.createRange();
  let text = null, rawText = null, offsets, previousWidth = 0, styles = '', lineHeight = 0, firstTop = 0, topPadding = 0;

  function rawTop(at) {
    const start = leadingIndex(text, at);
    range.setStart(node, start);
    range.setEnd(node, start + (text.codePointAt(start) > 0xffff ? 2 : 1));
    return range.getBoundingClientRect().top;
  }
  const rowTop = (at) => rawTop(at) - firstTop + topPadding;
  return {
    prepare(value, raw) {
      if (!mirror.isConnected) doc.body.append(mirror);
      const computed = view.getComputedStyle(source);
      const properties = mirrorProperties.map(key => computed[key]);
      const next = properties.join('\n');
      const width = source.clientWidth;
      if (text !== value || rawText !== raw) {
        text = value; rawText = raw;
        // A zero-width final character gives an empty trailing line geometry.
        node.data = `${text}\u200b`;
        offsets = sourceOffsets(text, raw);
        previousWidth = 0;
      }
      if (styles !== next || previousWidth !== width) {
        mirrorProperties.forEach((key, index) => { mirror.style[key] = properties[index]; });
        mirror.style.width = `${width}px`;
        lineHeight = parseFloat(computed.lineHeight) || parseFloat(computed.fontSize) * 1.2 || 20;
        topPadding = parseFloat(computed.paddingTop) || 0;
        firstTop = rawTop(0);
        previousWidth = width;
        styles = next;
      }
    },
    anchorAt(y) {
      // Search for the first character in the browser's measured soft-wrapped row.
      let lo = 0, hi = text.length;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if (rowTop(mid) + lineHeight <= y + 0.01) lo = mid + 1;
        else hi = mid;
      }
      const index = leadingIndex(text, lo);
      return {byte:offsets.byteAt(index), inset:Math.min(lineHeight - 0.5, Math.max(0, y - rowTop(index)))};
    },
    offsetFor({byte, inset}) {
      return rowTop(offsets.indexAt(byte)) + Math.min(lineHeight - 0.5, Math.max(0, inset));
    },
    dispose() { mirror.remove(); },
  };
}

/** Coordinate the native textarea and an actual JadeMarkdown canvas viewport. */
export function createSplitScrollSync({ source, viewport, renderer }) {
  const view = source.ownerDocument.defaultView;
  const geometry = textareaGeometry(source);
  const live = new AbortController();
  const panes = { source, preview:viewport }, reflected = {source:null, preview:null};
  let text = '', rawText = '', serial = 0, layout = null, leader = 'source', last = null;
  let dimensions = '', dirty = false, frame = 0, queued = null;
  const size = () => `${source.clientWidth}:${source.clientHeight}:${viewport.clientWidth}:${viewport.clientHeight}`;
  const max = (element) => Math.max(0, element.scrollHeight - element.clientHeight);
  const ready = () => layout?.serial === serial && layout?.width === viewport.clientWidth
    && layout?.height === viewport.clientHeight && source.clientWidth > 0
    && source.clientHeight > 0 && viewport.clientWidth > 0 && viewport.clientHeight > 0;

  function write(pane, y) {
    if (y === null || !Number.isFinite(y)) return;
    const element = panes[pane], before = element.scrollTop;
    const target = Math.max(0, Math.min(max(element), y));
    if (Math.abs(target - before) <= EPSILON) return;
    element.scrollTop = target;
    if (Math.abs(element.scrollTop - before) > EPSILON) reflected[pane] = element.scrollTop;
  }

  function sample(pane) {
    const element = panes[pane], y = element.scrollTop, end = max(element);
    if (y <= EPSILON) return {edge:'top', serial};
    if (end > 0 && y >= end - EPSILON) return {edge:'bottom', serial};
    if (pane === 'preview') return renderer.getSourceAnchor(y + GUIDE);
    geometry.prepare(text, rawText);
    return {...geometry.anchorAt(y + GUIDE), serial};
  }

  function resolve(pane, point) {
    if (point.edge === 'top') return 0;
    if (point.edge === 'bottom') return max(panes[pane]);
    if (pane === 'preview') {
      const y = renderer.getScrollOffset(point);
      return y === null ? null : y - GUIDE;
    }
    geometry.prepare(text, rawText);
    return geometry.offsetFor(point) - GUIDE;
  }

  function schedule(pane = null) {
    if (pane) queued = pane;
    if (frame) return;
    frame = view.requestAnimationFrame(() => {
      frame = 0;
      if (!ready()) return;
      if (dirty) {
        // Do not interpret uncommitted IME text using an older renderer layout.
        if (source.value !== text) return;
        dirty = false;
      }
      const currentSize = size(), fromInput = queued;
      queued = null;
      const resized = currentSize !== dimensions;
      dimensions = currentSize;
      if (!fromInput && resized && last?.serial === serial) {
        for (const pane of Object.keys(panes)) write(pane, resolve(pane, last));
        return;
      }
      const from = fromInput ?? leader;
      const point = sample(from);
      if (!point || point.serial !== serial) return;
      last = point;
      const to = from === 'source' ? 'preview' : 'source';
      write(to, resolve(to, point));
    });
  }

  for (const [key, element] of Object.entries(panes)) {
    const {signal} = live;
    // Pointer/wheel/keyboard changes can take the lead immediately; a reflected
    // scroll at the assigned location never sends a second update back.
    for (const name of ['pointerdown', 'wheel', 'touchstart', 'keydown']) {
      element.addEventListener(name, () => { leader = key; }, {signal, passive:true});
    }
    element.addEventListener('scroll', () => {
      const expected = reflected[key];
      reflected[key] = null;
      if (expected !== null && Math.abs(element.scrollTop - expected) <= EPSILON) return;
      if (size() !== dimensions) { schedule(); return; }
      leader = key;
      schedule(key);
    }, {signal, passive:true});
  }
  source.addEventListener('input', () => { dirty = true; leader = 'source'; }, {signal:live.signal});
  const resize = new ResizeObserver(() => schedule());
  resize.observe(source);
  return {
    setDocument(value, revision, raw = value) {
      text = value; rawText = raw; serial = revision; dirty = false; last = null; queued = null;
    },
    onLayout(info) { layout = info; schedule(); },
    dispose() {
      live.abort();
      resize.disconnect();
      if (frame) view.cancelAnimationFrame(frame);
      geometry.dispose();
    },
  };
}
