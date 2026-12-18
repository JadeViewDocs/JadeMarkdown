import initializeSkia from './pkg/jade_skia_web.mjs';

const encoder = new TextEncoder(), decoder = new TextDecoder();
const MAX_AREA = 8 * 1024 * 1024;

/**
 * Browser interaction shell for one real JadeMarkdown Skia canvas.
 * Host supplies byte-backed fonts: browser-installed fonts are inaccessible to
 * SkParagraph without browser permission, and this module never requests it.
 */
export async function createSkiaView({ viewport, canvas, spacer, fonts, onOutline, onError }) {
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
  let fill, frame = 0, needLayout = true, width = 0, height = 0, source = null;
  let outline = [], disposed = false, layoutHeight = 0, serial = 0;
  const queue = () => {
    if (!disposed && !frame) frame = requestAnimationFrame(() => {
      frame = 0;
      try { paint(); } catch (error) { onError?.(error); }
    });
  };
  const resize = new ResizeObserver(queue);
  resize.observe(viewport);
  viewport.addEventListener('scroll', queue, { passive: true });
  const paint = () => {
    const w = viewport.clientWidth, h = viewport.clientHeight;
    if (!w || !h || source === null) return;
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
    const scale = Math.max(1, Math.min(3, devicePixelRatio || 1, Math.sqrt(MAX_AREA / (w * h))));
    const pw = Math.floor(w * scale), ph = Math.floor(h * scale);
    if (canvas.width !== pw || canvas.height !== ph) {
      canvas.width = pw; canvas.height = ph;
      fill = new ImageData(pw, ph);
    }
    const ptr = module._jade_paint(pw, ph, viewport.scrollTop, scale);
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
    },
    getHeadingOffset(block, revision) {
      if (revision !== serial || needLayout) return null;
      return outline.find(entry => entry.block === block)?.y ?? null;
    },
    dispose() {
      disposed = true;
      resize.disconnect();
      viewport.removeEventListener('scroll', queue);
      if (frame) cancelAnimationFrame(frame);
    },
  };
}