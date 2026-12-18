// Browser text controls send input, not a second document/history. The Rust
// Skia instance owns both Source and Visual transactions and their selection.
import {editObjectProperties} from './object-properties.mjs';

const normalize = (raw) => raw.replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n');
const selection = (input) => input.selectionDirection === 'backward'
  ? {anchor:input.selectionEnd, focus:input.selectionStart}
  : {anchor:input.selectionStart, focus:input.selectionEnd};

export function bindSkiaEditor({renderer, source, viewport, canvas, mode = 'split', onUpdate, onError}) {
  const doc = source.ownerDocument, win = doc.defaultView, live = new AbortController();
  const layer = doc.createElement('div'), paint = doc.createElement('div'), proxy = doc.createElement('textarea');
  layer.className = 'jade-visual-layer';
  paint.className = 'jade-visual-paint';
  paint.setAttribute('aria-hidden', 'true');
  proxy.className = 'jade-visual-input';
  proxy.setAttribute('aria-label', '可视化编辑输入');
  proxy.setAttribute('aria-describedby', 'status');
  proxy.setAttribute('autocomplete', 'off');
  proxy.spellcheck = false;
  proxy.wrap = 'off';
  proxy.hidden = true;
  layer.append(paint, proxy);
  canvas.parentElement.append(layer);
  let state, raw = '', text = '', composition = null, sourceComposing = false;
  let drag = null, paintFrame = 0, autoFrame = 0, sourceRestore = false;
  let hoverPoint = null, cursorFrame = 0, revealCaret = false, objectDialog = null;
  const pane = () => mode === 'visual' ? 'visual' : mode === 'preview' ? 'preview' : 'source';
  const pointerPane = () => mode === 'visual' ? 'visual' : 'preview';
  const reading = () => mode !== 'visual' || state?.readOnly === true;
  const listen = (target, event, fn) => target.addEventListener(event, fn, {signal:live.signal});
  const queueCursor = () => { if (!cursorFrame) cursorFrame = win.requestAnimationFrame(updateCursor); };
  const schedule = () => {
    if (!paintFrame) paintFrame = win.requestAnimationFrame(draw);
    queueCursor();
  };
  const tell = (message) => onError?.(message);
  const restore = (at = state?.selection) => {
    sourceRestore = true;
    if (source.value !== text) source.value = text;
    if (at) {
      const [a, b] = at;
      source.setSelectionRange(Math.min(a, b), Math.max(a, b), a > b ? 'backward' : 'forward');
    }
    sourceRestore = false;
  };
  function action(op, fields = {}, target = pane()) {
    try {
      const next = renderer.editorAction({op, pane:target, epoch:state?.epoch, ...fields});
      if (next.error) {
        if (op === 'apply-object') return next;
        if (op === 'source' || op === 'source-type') restore();
        tell(next.error);
        return null;
      }
      if (typeof next.raw === 'string') {
        raw = next.raw; text = normalize(raw);
        restore(next.selection);
      }
      if (op !== 'geometry') {
        state = target === pane() || !state ? {...state,...next} : {...state,epoch:next.epoch};
        source.readOnly = state.readOnly || mode === 'preview';
        if (!composition) proxy.readOnly = !state.canType;
        onUpdate?.({...state, raw, text, mode, documentChanged:next.changed === true || op === 'state'});
      }
      return next;
    } catch (error) {
      if (op === 'source' || op === 'source-type') restore();
      tell(String(error));
      return null;
    }
  }
  const showReaderSelection = () => action('read-surface',{active:mode !== 'source' && reading()},pointerPane());
  function draw() {
    paintFrame = 0;
    if (reading()) { if (paint.firstChild) paint.replaceChildren(); return; }
    const frame = renderer.editorFrame(), target = mode === 'visual' ? 'visual' : 'preview';
    if (!frame) { paint.replaceChildren(); return; }
    const geometry = action('geometry', {top:frame.y, bottom:frame.y + frame.height}, target)?.geometry;
    if (!geometry) { paint.replaceChildren(); return; }
    const parent = layer.parentElement.getBoundingClientRect();
    Object.assign(layer.style, {left:(frame.x - parent.left) + 'px', top:(frame.top - parent.top) + 'px',
      width:frame.width + 'px', height:frame.height + 'px'});
    const nodes = geometry.selection.map(([x0, y0, x1, y1]) => {
      const box = doc.createElement('span');
      Object.assign(box.style, {left:x0 + 'px', top:(y0 - frame.y) + 'px',
        width:Math.max(1, x1 - x0) + 'px', height:Math.max(1, y1 - y0) + 'px'});
      return box;
    });
    if (geometry.caret) {
      const [x0,y0,,y1] = geometry.caret, y = y0 - frame.y, h = Math.max(12, y1 - y0);
      if (revealCaret) {
        revealCaret = false;
        const old = viewport.scrollTop;
        if (y < 0) viewport.scrollTop += y - 6;
        else if (y + h > frame.height) viewport.scrollTop += y + h - frame.height + 6;
        if (viewport.scrollTop !== old) schedule();
      }
      // Keep the real focused textarea near the measured caret for IME. Do not
      // replace its value or move DOM focus while the browser owns composition.
      Object.assign(proxy.style, {left:Math.max(0, Math.min(frame.width - 2, x0)) + 'px',
        top:Math.max(0, Math.min(frame.height - h, y)) + 'px', height:h + 'px', lineHeight:h + 'px'});
      if (doc.activeElement === proxy && !composition && !nodes.length && y + h > 0 && y < frame.height) {
        const caret = doc.createElement('i');
        Object.assign(caret.style, {left:x0 + 'px', top:y + 'px', height:h + 'px'});
        nodes.push(caret);
      }
    }
    paint.replaceChildren(...nodes);
  }
  const sourceChange = () => {
    if (!sourceRestore && !sourceComposing && !source.readOnly && mode !== 'visual' && source.value !== text)
      action('source',{text:source.value,...selection(source)},'source');
  };
  const sourceSelect = () => {
    if (!sourceRestore && !sourceComposing && mode !== 'visual' && source.value === text
        && pane() === 'source') {
      const {anchor,focus} = selection(source);
      if (state?.selection?.[0] !== anchor || state?.selection?.[1] !== focus)
        action('select-source',{anchor,focus},'source');
    }
  };
  listen(source,'select',sourceSelect);
  listen(source,'keyup',sourceSelect);
  listen(source,'compositionstart',() => {sourceComposing = true;});
  listen(source,'compositionend',() => {
    if (!sourceComposing) return;
    sourceComposing = false;
    win.setTimeout(sourceChange, 0);
  });
  listen(source,'input',event => { if (!event.isComposing) sourceChange(); });

  function format(command) {
    if (composition || sourceComposing || !state?.formats?.includes(command)) return false;
    const request = pane() === 'source' ? selection(source) : {};
    const result = action('format',{...request,command});
    schedule();
    return result?.changed === true || result?.handled === true;
  }
  function history(redo) {
    if (composition || sourceComposing) return false;
    const result = action(redo ? 'redo' : 'undo');
    schedule();
    return result?.changed === true;
  }
  function shortcuts(event) {
    if (event.isComposing || composition || sourceComposing || !(event.ctrlKey || event.metaKey) || event.altKey)
      return false;
    switch (event.key.toLowerCase()) {
      case 'z': event.preventDefault(); history(event.shiftKey); return true;
      case 'y': event.preventDefault(); history(true); return true;
      case 'b': event.preventDefault(); format('bold'); return true;
      case 'i': event.preventDefault(); format('italic'); return true;
      default: return false;
    }
  }
  listen(source,'keydown',shortcuts);
  listen(source,'beforeinput',event => {
    if (event.isComposing || sourceComposing) return;
    if (event.inputType === 'historyUndo' || event.inputType === 'historyRedo') {
      event.preventDefault();
      history(event.inputType === 'historyRedo');
    } else if (event.cancelable && event.inputType === 'insertText'
        && typeof event.data === 'string' && event.data && !source.readOnly && source.value === text) {
      event.preventDefault();
      action('source-type',{text:event.data,at:win.performance.now(),...selection(source)},'source');
    } else sourceSelect();
  });
  listen(source,'blur',() => { if (state && !sourceComposing && pane() === 'source') action('finish-typing',{},'source'); });

  function clearComposition() {
    composition = null;
    proxy.value = '';
    proxy.classList.remove('composing');
  }
  function finishComposition(tracked) {
    if (composition !== tracked) return;
    const commit = tracked.value;
    clearComposition();
    if (tracked.epoch === state?.epoch && commit && mode === 'visual' && state.canType) {
      if (action('ime',{text:commit})?.changed) revealCaret = true;
      schedule();
    }
  }
  listen(proxy, 'compositionstart', () => {
    if (mode !== 'visual' || !state?.canType) return;
    action('finish-typing');
    composition = {epoch:state.epoch, ended:false, value:''};
    proxy.classList.add('composing');
    schedule();
  });
  listen(proxy, 'compositionend', event => {
    const tracked = composition;
    if (!tracked) { proxy.value = ''; return; }
    tracked.ended = true; tracked.value = event.data ?? '';
    win.setTimeout(() => finishComposition(tracked), 0);
  });
  listen(proxy, 'beforeinput', event => {
    if (event.isComposing || composition) return;
    const type = event.inputType;
    if (event.cancelable && (type === 'historyUndo' || type === 'historyRedo')) {
      event.preventDefault(); history(type === 'historyRedo');
    } else if (event.cancelable && /^(delete(?:Content|Word)(?:Backward|Forward))$/.test(type)) {
      event.preventDefault();
      if (state?.canType && action('delete',{forward:type.endsWith('Forward'),word:type.includes('Word')})?.changed)
        revealCaret = true;
      schedule();
    } else if (event.cancelable && /^(insertParagraph|insertLineBreak)$/.test(type)) {
      event.preventDefault();
      if (state?.canType && action('enter')?.changed) revealCaret = true;
      schedule();
    }
  });
  listen(proxy, 'input', event => {
    if (event.isComposing) return;
    if (composition) {
      if (composition.ended) finishComposition(composition);
      return;
    }
    const value = proxy.value;
    proxy.value = '';
    if (mode === 'visual' && state?.canType && value) {
      const op = event.inputType === 'insertText' ? 'type' : 'insert';
      if (action(op,{text:value,at:win.performance.now()})?.changed) revealCaret = true;
      schedule();
    }
  });
  function visualKeys(event) {
    if (event.isComposing || composition || mode !== 'visual' || reading() || event.altKey) return;
    if (shortcuts(event)) return;
    const modifier = event.ctrlKey || event.metaKey;
    if (!modifier && (event.key === 'ContextMenu' || event.key === 'F10' && event.shiftKey)
        && showObjectProperties({caret:true})) {
      event.preventDefault();
    } else if (modifier && !event.shiftKey && event.key.toLowerCase() === 'a') {
      event.preventDefault();
      action('select-all');
      focusRendered();
    } else if (event.key === 'Tab' && !modifier && state?.canType) {
      if (state.table && action('tab-table',{backward:event.shiftKey})?.handled) {
        event.preventDefault(); revealCaret = true;
      } else if (state.code && !event.shiftKey) {
        event.preventDefault(); revealCaret = action('insert',{text:'\t'})?.changed === true;
      }
      schedule();
    } else if (['ArrowLeft','ArrowRight','ArrowUp','ArrowDown','Home','End'].includes(event.key)) {
      const edge = event.key === 'Home' || event.key === 'End';
      const vertical = event.key === 'ArrowUp' || event.key === 'ArrowDown';
      if (modifier && vertical) return;
      event.preventDefault();
      const kind = edge ? (modifier ? 'document' : 'line') : vertical ? 'vertical' : 'horizontal';
      const forward = ['ArrowRight','ArrowDown','End'].includes(event.key);
      if (action('navigate',{kind,forward,extend:event.shiftKey,word:modifier && !edge})?.handled) {
        revealCaret = true;
        if (doc.activeElement === viewport) focusRendered();
      }
      schedule();
    } else if (event.key === 'Backspace' || event.key === 'Delete') {
      event.preventDefault();
      if (state?.canType && action('delete',{forward:event.key === 'Delete',word:modifier})?.changed)
        revealCaret = true;
      schedule();
    } else if (event.key === 'Enter' && !modifier) {
      event.preventDefault();
      if (state?.canType && action('enter',{soft:event.shiftKey})?.changed) revealCaret = true;
      schedule();
    }
  }
  listen(proxy,'keydown',visualKeys);
  listen(viewport,'keydown',event => {
    if (event.target !== viewport || event.isComposing) return;
    if (!reading() && mode === 'visual') { visualKeys(event); return; }
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'a') {
      event.preventDefault();
      action('select-all',{},pointerPane());
    } else if (event.key === 'Escape') {
      stopDrag();
      action('clear-selection',{},pointerPane());
    }
  });
  listen(proxy,'focus',schedule);
  listen(proxy,'blur',() => {
    if (composition && !composition.ended) clearComposition();
    if (mode === 'visual' && !reading()) action('finish-typing');
    schedule();
  });
  listen(viewport,'copy',event => {
    if (composition) return;
    const copied = action('copy',{},pointerPane())?.copy;
    if (typeof copied === 'string' && copied && event.clipboardData) {
      event.clipboardData.setData('text/plain',copied);
      event.preventDefault();
    }
  });
  listen(viewport,'cut',event => {
    if (composition || reading() || !event.clipboardData) return;
    event.preventDefault();
    const copy = action('prepare-cut')?.copy;
    if (typeof copy !== 'string' || !copy) return;
    try { event.clipboardData.setData('text/plain',copy); }
    catch { return; }
    if (action('commit-cut')?.changed) revealCaret = true;
    schedule();
  });
  listen(viewport,'paste',event => {
    if (composition || reading() || !state?.canType || !event.clipboardData) return;
    if (!Array.from(event.clipboardData.types).includes('text/plain')) return;
    event.preventDefault();
    const inserted = event.clipboardData.getData('text/plain');
    if (action('paste',{text:inserted})?.changed) revealCaret = true;
    schedule();
  });
  function focusRendered() {
    proxy.hidden = mode !== 'visual' || !state?.canType;
    if (proxy.hidden) viewport.focus({preventScroll:true});
    else proxy.focus({preventScroll:true});
    schedule();
  }
  function showObjectProperties(fields) {
    if (objectDialog || reading() || composition) return false;
    const target = action('property',fields,'visual')?.object;
    if (!target) return false;
    stopDrag();
    objectDialog = editObjectProperties({document:doc, object:target,
      onApply(values) {
        if (reading()) return {ok:false,error:'当前视图不可编辑。'};
        const next = action('apply-object',{values},'visual');
        if (next?.error) return {ok:false,error:next.error};
        if (!next?.handled) return false;
        schedule();
        return true;
      },
      onClose() {
        objectDialog = null;
        if (live.signal.aborted || reading()) return;
        action('dismiss-object',{},'visual');
        focusRendered();
      },
    });
    return true;
  }
  listen(viewport,'contextmenu',event => {
    if (event.target !== canvas || !pointInsideViewport(event)) return;
    const frame = renderer.editorFrame();
    if (!frame) return;
    if (showObjectProperties({x:event.clientX - frame.x,y:frame.y + event.clientY - frame.top}))
      event.preventDefault();
  });

  function changeCursor(name) {
    // Only the painted surface owns a CSS cursor. The scroll container and
    // its browser/native scrollbar keep their original cursor.
    const cursor = name === 'text' ? 'text' : '';
    if (canvas.style.cursor !== cursor) canvas.style.cursor = cursor;
  }
  function updateCursor() {
    cursorFrame = 0;
    const point = hoverPoint;
    if (!point || mode === 'source' || !pointInsideViewport(point)
        || doc.elementFromPoint(point.clientX,point.clientY) !== canvas) {
      changeCursor('default');
      return;
    }
    // An unlocked Visual canvas is a single editable surface. Its cursor
    // follows the view, not individual glyphs, including its blank margins.
    if (mode === 'visual' && !reading()) {
      changeCursor('text');
      return;
    }
    const frame = renderer.editorFrame();
    if (!frame) { changeCursor('default'); return; }
    try {
      const result = renderer.editorAction({op:'cursor',pane:pointerPane(),
        x:point.clientX - frame.x, y:frame.y + point.clientY - frame.top});
      changeCursor(result.cursor);
    } catch {
      changeCursor('default');
    }
  }
  function rememberPointer(event) {
    if (event.pointerType === 'touch') return;
    hoverPoint = {clientX:event.clientX,clientY:event.clientY};
    if (pointInsideViewport(hoverPoint) || canvas.style.cursor === 'text') queueCursor();
  }
  listen(doc,'pointermove',rememberPointer);
  listen(viewport,'pointerenter',rememberPointer);
  listen(viewport,'wheel',rememberPointer);
  listen(canvas,'pointerleave',() => changeCursor('default'));
  listen(viewport,'pointerleave',() => changeCursor('default'));
  listen(doc.documentElement,'pointerleave',() => { hoverPoint = null; changeCursor('default'); });
  listen(win,'blur',() => { hoverPoint = null; changeCursor('default'); });

  function pointInsideViewport(event) {
    const box = viewport.getBoundingClientRect();
    const x = box.left + viewport.clientLeft, y = box.top + viewport.clientTop;
    return event.clientX >= x && event.clientX < x + viewport.clientWidth
      && event.clientY >= y && event.clientY < y + viewport.clientHeight;
  }
  function hit(event, extend = false, pendingScroll = false) {
    const frame = renderer.editorFrame({pendingScroll});
    if (!frame) return null;
    return action('hit',{x:Math.min(frame.width,Math.max(0,event.clientX - frame.x)),
      y:frame.y + Math.min(frame.height,Math.max(0,event.clientY - frame.top)),extend},pointerPane());
  }
  function queueAutoDrag() {
    if (!autoFrame && drag && drag.pointerType !== 'touch')
      autoFrame = win.requestAnimationFrame(autoDrag);
  }
  function autoDrag() {
    autoFrame = 0;
    if (!drag) return;
    const rect = viewport.getBoundingClientRect(), top = rect.top + viewport.clientTop;
    const height = viewport.clientHeight, band = Math.min(35,height / 5);
    const down = (drag.clientY - top - height + band) / band;
    const up = (top + band - drag.clientY) / band;
    const strength = Math.max(0,Math.min(1,Math.max(up,down)));
    if (!(strength > 0)) return;
    const previous = viewport.scrollTop;
    viewport.scrollTop += (up > down ? -1 : 1) * (2 + strength * 25);
    if (viewport.scrollTop !== previous) queueAutoDrag();
    else hit(drag,true,true);
  }
  function stopDrag() {
    const pointer = drag?.pointer;
    drag = null;
    if (autoFrame) { win.cancelAnimationFrame(autoFrame); autoFrame = 0; }
    if (pointer !== undefined && viewport.hasPointerCapture(pointer)) viewport.releasePointerCapture(pointer);
  }
  listen(viewport,'pointerdown', event => {
    const isReader = reading();
    if (event.button !== 0 || !pointInsideViewport(event) || (!isReader && event.target !== canvas)) return;
    if (composition) clearComposition();
    const wasBlocked = state?.blocked;
    const result = hit(event,event.shiftKey);
    if (!result) return;
    event.preventDefault();
    stopDrag();
    drag = {pointer:event.pointerId, clientX:event.clientX, clientY:event.clientY, pointerType:event.pointerType, reader:isReader};
    viewport.setPointerCapture(event.pointerId);
    if (!isReader && result.blocked) tell('这里暂不支持可视化输入。可切到源码修改。');
    else if (!isReader && wasBlocked && result.canType) tell('可视化编辑就绪。');
    focusRendered();
    queueAutoDrag();
  });
  listen(viewport,'pointermove',event => {
    if (drag?.pointer !== event.pointerId) return;
    drag.clientX = event.clientX;
    drag.clientY = event.clientY;
    hit(drag,true,true);
    schedule();
    queueAutoDrag();
  });
  listen(viewport,'pointerup',event => {
    if (drag?.pointer === event.pointerId) {
      // A simple click stays collapsed; re-hit only a moved drag.
      if (event.clientX !== drag.clientX || event.clientY !== drag.clientY) hit(event,true,true);
      stopDrag();
    }
  });
  for (const name of ['pointercancel','lostpointercapture'])
    listen(viewport,name,event => { if (drag?.pointer === event.pointerId) stopDrag(); });
  listen(viewport,'dblclick',event => {
    // Pointer capture can retarget the generated dblclick to the viewport.
    if (reading() || !pointInsideViewport(event) || composition
        || doc.elementFromPoint(event.clientX,event.clientY) !== canvas) return;
    const frame = renderer.editorFrame();
    if (!frame) return;
    if (action('select-word',{x:event.clientX - frame.x,y:frame.y + event.clientY - frame.top})?.handled) {
      event.preventDefault();
      focusRendered();
    }
  });
  listen(viewport,'scroll',() => {
    if (drag) hit(drag,true,true);
    schedule();
  });
  source.disabled = false;
  action('state');
  showReaderSelection();
  return {
    format, undo:() => history(false), redo:() => history(true),
    redraw:schedule,
    setMode(next) {
      if (!['source','preview','visual','split'].includes(next) || next === mode) return;
      objectDialog?.close();
      if (pane() === 'source') {
        if (sourceComposing) { sourceComposing = false; restore(); }
        sourceSelect();
      }
      if (composition) clearComposition();
      if (pane() === 'source' || !reading()) action('finish-typing');
      stopDrag();
      revealCaret = false;
      mode = next;
      if (mode === 'visual') {
        action('open-visual');
        focusRendered();
      } else {
        proxy.hidden = true;
        const next = action('state');
        if (mode === 'source' || mode === 'split') source.focus({preventScroll:true});
        else viewport.focus({preventScroll:true});
        if (!next) return;
      }
      showReaderSelection();
      schedule();
    },
    setReadOnly(value) {
      objectDialog?.close();
      if (composition) clearComposition();
      stopDrag();
      if (sourceComposing) { sourceComposing = false; restore(); }
      action('lock',{value},mode === 'preview' ? 'source' : pane());
      if (mode === 'preview') action('state');
      showReaderSelection();
      if (mode === 'visual') focusRendered();
      schedule();
    },
    getSource:() => raw,
    getState:() => ({...state,text,mode}),
    dispose() {
      stopDrag();
      live.abort();
      objectDialog?.close();
      if (paintFrame) win.cancelAnimationFrame(paintFrame);
      if (cursorFrame) win.cancelAnimationFrame(cursorFrame);
      changeCursor('default');
      layer.remove();
    },
  };
}
