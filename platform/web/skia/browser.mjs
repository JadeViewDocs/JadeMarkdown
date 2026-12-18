import initializeSkia from './pkg/jade_skia_web.mjs';

const encoder = new TextEncoder(), decoder = new TextDecoder();
const MAX_AREA = 8 * 1024 * 1024;

function pixelBounds(rect, scale) {
  // Fit whole output pixels inside the clipped scrollport. The CSS box may
  // start on a fractional position even at DPR 1 (grid, gutters or zoom).
  const left = Math.ceil(rect.left * scale - 1e-6);
  const top = Math.ceil(rect.top * scale - 1e-6);
  return { left: left / scale - rect.left, top: top / scale - rect.top,
    width: Math.floor(rect.right * scale + 1e-6) - left,
    height: Math.floor(rect.bottom * scale + 1e-6) - top };
}

// Reuse the Skia demo font's already-loaded bytes. This does not register an
// OS font or add another request. The range is the demo subset's cmap plus
// VS16, so the browser can keep using its ordinary monospace/system fallbacks.
export async function installDemoEmojiFont(bytes, document = globalThis.document) {
  const font = new FontFace('Jade Demo Emoji', bytes, {
    unicodeRange:'U+200D,U+FE0F,U+1F389,U+1F44D,U+1F4A1,U+1F4BB,U+1F600,U+1F603-1F604,U+1F60A,U+1F642,U+1F680,U+1F9D1',
  });
  await font.load();
  document.fonts.add(font);
}

/**
 * Browser interaction shell for one real JadeMarkdown Skia canvas.
 * Host supplies byte-backed fonts: browser-installed fonts are inaccessible to
 * SkParagraph without browser permission, and this module never requests it.
 */
export async function createSkiaView({ viewport, canvas, spacer, fonts, onOutline, onLayout, onError }) {
  const module = await initializeSkia();
  for (const [role, source] of Object.entries(fonts)) {
    const bytes = source instanceof Uint8Array ? source : new Uint8Array(source);
    const input = module._jade_input(bytes.byteLength);
    if (!input) throw new Error('Font data exceeds the preview limit');
    module.HEAPU8.set(bytes, input);
    if (!module._jade_font({ latin: 0, chinese: 1, emoji: 2 }[role])) throw new Error(`Could not load ${role} font`);
  }
  const ctx = canvas.getContext('2d', { alpha: false });
  if (!ctx) throw new Error('2D canvas is not available');
  const win = viewport.ownerDocument.defaultView;
  const originalCanvasStyle = canvas.getAttribute('style');
  const slot = canvas.ownerDocument.createElement('div');
  Object.assign(slot.style, { position:'sticky', top:'0', width:'100%', height:'100%', background:'#fff' });
  canvas.replaceWith(slot);
  slot.append(canvas);
  Object.assign(canvas.style, { position:'absolute', display:'block' });
  let fill, frame = 0, needLayout = true, width = 0, height = 0, source = null;
  let outline = [], disposed = false, layoutHeight = 0, serial = 0;
  const queue = () => {
    if (!disposed && !frame) frame = win.requestAnimationFrame(() => {
      frame = 0;
      try { paint(); } catch (error) { onError?.(error); }
    });
  };
  const resize = new ResizeObserver(queue);
  resize.observe(viewport);
  viewport.addEventListener('scroll', queue, { passive: true });
  // Ancestor scrolling or browser zoom can move the compositor origin while
  // leaving the viewport's CSS dimensions unchanged.
  const ancestorScroll = ({target}) => {
    if (target !== viewport && target.contains?.(viewport)) queue();
  };
  win.addEventListener('scroll', ancestorScroll, { capture:true, passive:true });
  win.addEventListener('resize', queue, { passive:true });
  const paint = () => {
    const w = viewport.clientWidth, h = viewport.clientHeight;
    if (!w || !h || source === null) return;
    const layoutChanged = needLayout || w !== width || h !== height;
    if (needLayout || w !== width) {
      layoutHeight = module._jade_layout(w);
      if (!layoutHeight) throw new Error('Skia could not lay out the preview');
      const ptr = module._jade_outline(), len = module._jade_outline_len();
      outline = JSON.parse(decoder.decode(module.HEAPU8.subarray(ptr, ptr + len)));
      needLayout = false;
      onOutline?.({ headings: outline, serial });
    }
    width = w; height = h;
    spacer.style.height = `${Math.max(0, layoutHeight - h)}px`;
    if (layoutChanged) onLayout?.({ serial, width, height });
    const scale = win.devicePixelRatio || 1;
    const { left, top, width: pw, height: ph } = pixelBounds(slot.getBoundingClientRect(), scale);
    if (pw <= 0 || ph <= 0) return;
    if (pw * ph > MAX_AREA) throw new Error('Preview viewport exceeds the high-DPI pixel limit');
    Object.assign(canvas.style, { left:`${left}px`, top:`${top}px`,
      width:`${pw / scale}px`, height:`${ph / scale}px` });
    if (canvas.width !== pw || canvas.height !== ph) {
      canvas.width = pw; canvas.height = ph;
      fill = new ImageData(pw, ph);
    }
    const alignedY = Math.round(viewport.scrollTop * scale) / scale;
    const ptr = module._jade_paint(pw, ph, alignedY, scale);
    if (!ptr) throw new Error('Skia could not draw the visible viewport');
    fill ??= new ImageData(pw, ph);
    fill.data.set(module.HEAPU8.subarray(ptr, ptr + fill.data.length));
    ctx.putImageData(fill, 0, 0);
  };
  return {
    setMarkdown(text, { allowHtml = true } = {}) {
      if (disposed) return;
      const bytes = encoder.encode(text);
      const ptr = module._jade_input(bytes.byteLength);
      if (!ptr) throw new Error('Markdown is too large for this preview');
      module.HEAPU8.set(bytes, ptr);
      if (!module._jade_set_document(bytes.byteLength, Number(allowHtml))) throw new Error('Invalid UTF-8');
      source = text; serial += 1;
      needLayout = true;
      queue();
      return serial;
    },
    getSourceAnchor(y) {
      if (disposed || needLayout || !Number.isFinite(y)) return null;
      const ptr = module._jade_source_anchor(y);
      if (!ptr) return null;
      const anchor = new DataView(module.HEAPU8.buffer, ptr, 8);
      return { byte: anchor.getUint32(0, true), inset: anchor.getFloat32(4, true), serial };
    },
    getScrollOffset(anchor) {
      if (disposed || needLayout || !anchor || anchor.serial !== serial) return null;
      const y = module._jade_scroll_offset(anchor.byte, anchor.inset);
      return y >= 0 ? y : null;
    },
    getHeadingOffset(block, revision) {
      if (revision !== serial || needLayout) return null;
      return outline.find(entry => entry.block === block)?.y ?? null;
    },
    dispose() {
      disposed = true;
      resize.disconnect();
      viewport.removeEventListener('scroll', queue);
      win.removeEventListener('scroll', ancestorScroll, true);
      win.removeEventListener('resize', queue);
      slot.replaceWith(canvas);
      if (originalCanvasStyle === null) canvas.removeAttribute('style');
      else canvas.setAttribute('style', originalCanvasStyle);
      if (frame) win.cancelAnimationFrame(frame);
    },
  };
}
