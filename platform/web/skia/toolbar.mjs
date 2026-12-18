/** Shared toolbar for the Skia browser editor. The host owns document and view state. */
const formats = {
  heading: ['二级标题', 'heading'],
  bold: ['加粗', 'bold', 'Control+B'],
  italic: ['斜体', 'italic', 'Control+I'],
  link: ['插入链接', 'link'],
  quote: ['引用', 'quote'],
  bullet: ['无序列表', 'bullet'],
  ordered: ['有序列表', 'ordered'],
  code: ['行内代码', 'code'],
};
const views = {
  source: ['仅源码', 'source'],
  preview: ['预览', 'preview'],
  visual: ['可视化', 'visual'],
  split: ['双栏', 'split'],
};
const history = { undo: ['撤销', 'undo', 'Control+Z'], redo: ['重做', 'redo', 'Control+Y'] };

export const DEFAULT_TOOLBAR = Object.freeze([
  'undo', 'redo', 'heading', 'bold', 'italic', 'link', 'quote', 'bullet', 'ordered', 'code',
  'source', 'visual', 'split', 'readOnly',
]);
const icons = {
  heading: 'M3 4v12M11 4v12M3 10h8m3-4c1-2 4-2 4 0s-4 4-4 6h4',
  bold: 'M6 3.5v13h5.5a3.3 3.3 0 0 0 0-6.6H6m5 0a3.2 3.2 0 1 0 0-6.4H6',
  italic: 'M9 3.5h6M5 16.5h6m1-13-4 13',
  link: 'M8 12l4-4m-5 1-3 3a2.8 2.8 0 0 0 4 4l3-3m2-2 3-3a2.8 2.8 0 0 0-4-4L9 7',
  quote: 'M3.5 6.5h5V11a4 4 0 0 1-3 4M11.5 6.5h5V11a4 4 0 0 1-3 4',
  bullet: 'M4 5h.1m-.1 5h.1m-.1 5h.1M8 5h8m-8 5h8m-8 5h8',
  ordered: 'M3 4h1v4m-1 0h2m-2 4c0-2 3-2 3 0s-3 2-3 4h3m3-11h7m-7 5h7m-7 5h7',
  code: 'm7 6-4 4 4 4m6-8 4 4-4 4m-2-10-2 12',
  source: 'M3 4h14v12H3zm4 4-2 2 2 2m6-4 2 2-2 2m-2-5-2 6',
  preview: 'M3 4h14v12H3zm3 4h8m-8 3h5',
  visual: 'M3 4h14v12H3zm4 4h6m-7 4h2m3 0h3m-4-4v7',
  split: 'M3 4h14v12H3zm7 0v12',
  readOnly: 'M4.5 9H15.5V16H4.5zm3 0V6a2.5 2.5 0 0 1 5 0v3m-2.5 3v1.5',
  unlocked: 'M4.5 9H15.5V16H4.5zm3 0V6a2.5 2.5 0 0 1 5 0m-2.5 6v1.5',
  undo: 'm8 5-4 4 4 4m-4-4h7a4 4 0 0 1 4 4v1',
  redo: 'm12 5 4 4-4 4m4-4H9a4 4 0 0 0-4 4v1',
};

function builtin(id) {
  for (const [family, map] of [['format', formats], ['view', views], ['history', history]]) {
    if (!Object.hasOwn(map, id)) continue;
    const [label, icon, shortcut] = map[id];
    return { id, family, label, icon, shortcut };
  }
  if (id === 'readOnly') return { id, family: 'lock', label: '只读', icon: 'unlocked' };
  throw new TypeError(`Unknown toolbar command: ${id}`);
}

function normalize(items) {
  if (!Array.isArray(items)) throw new TypeError('Toolbar items must be an ordered array.');
  const seen = new Set();
  return items.map(input => {
    let item;
    if (typeof input === 'string') item = builtin(input);
    else {
      const {id, label, text, icon, tooltip, shortcut} = input ?? {};
      if (typeof id !== 'string' || !id.trim() || typeof label !== 'string' || !label.trim()
          || Object.hasOwn(formats, id) || Object.hasOwn(views, id) || Object.hasOwn(history, id) || id === 'readOnly') {
        throw new TypeError('A custom toolbar item needs a unique, non-reserved ID and a readable label.');
      }
      if (icon !== undefined && !(typeof icon === 'function' || Object.hasOwn(icons, icon))) {
        throw new TypeError('A custom toolbar icon must be a known icon or an SVG factory.');
      }
      item = { id, family: 'custom', label, text, icon, tooltip, shortcut };
    }
    if (seen.has(item.id)) throw new TypeError(`Duplicate toolbar item: ${item.id}`);
    seen.add(item.id);
    return item;
  });
}

function glyph(doc, icon) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = typeof icon === 'function' ? icon(doc) : doc.createElementNS(ns, 'svg');
  if (svg?.namespaceURI !== ns || svg.localName !== 'svg') throw new TypeError('Toolbar icon did not return SVG.');
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('focusable', 'false');
  if (typeof icon !== 'function') {
    svg.setAttribute('viewBox', '0 0 20 20');
    const path = doc.createElementNS(ns, 'path');
    path.setAttribute('d', icons[icon]);
    path.setAttribute('fill', 'none');
    path.setAttribute('stroke', 'currentColor');
    path.setAttribute('stroke-width', '1.45');
    path.setAttribute('stroke-linecap', 'round');
    path.setAttribute('stroke-linejoin', 'round');
    svg.append(path);
  }
  return svg;
}

/**
 * Mount an ordered array of built-in IDs and custom item definitions.
 * A custom item is {id, label, text?, tooltip?, shortcut?, icon?}; an icon can
 * be a known icon name or a trusted host SVG factory. setState({custom: new
 * Map([[id, {enabled, pressed}]])}) controls dynamic custom item state. []
 * removes all controls, focus stops, and toolbar semantics. The host handles
 * {type, id, value?}; never run unrelated handlers or change the source here.
 */
export function mountToolbar(root, {items = DEFAULT_TOOLBAR, label = 'Markdown 编辑工具', onAction} = {}) {
  root.classList.add('jade-web-toolbar');
  const doc = root.ownerDocument;
  const controller = new AbortController();
  let entries = [], active;
  let state = {ready: true, mode: 'split', readOnly: false, canUndo: false, canRedo: false, formats: null, custom: new Map()};
  const eligible = () => entries.filter(({node}) => !node.disabled);
  const tabstops = () => {
    const enabled = eligible();
    if (!enabled.some(({item}) => item.id === active)) active = enabled[0]?.item.id;
    for (const {item,node} of entries) node.tabIndex = item.id === active && !node.disabled ? 0 : -1;
  };
  const refresh = () => {
    const originalFocus = doc.activeElement;
    for (const {item,node} of entries) {
      const {family,id} = item;
      const editable = state.ready && !state.readOnly && state.mode !== 'preview';
      const custom = state.custom.get(id);
      node.disabled = family === 'format' ? !editable || (state.formats !== null && !state.formats.includes(id))
        : family === 'history' ? !editable || !(id === 'undo' ? state.canUndo : state.canRedo)
        : family === 'custom' ? custom?.enabled === false
        : !state.ready;
      const pressed = family === 'view' ? state.mode === id : family === 'lock' ? state.readOnly : custom?.pressed;
      if (pressed === undefined) node.removeAttribute('aria-pressed');
      else node.setAttribute('aria-pressed', String(pressed));
      if (family === 'lock' && node.dataset.locked !== String(state.readOnly)) {
        node.dataset.locked = String(state.readOnly);
        node.replaceChildren(glyph(doc, state.readOnly ? 'readOnly' : 'unlocked'));
      }
    }
    tabstops();
    if (entries.some(({node}) => node === originalFocus && node.disabled)) {
      entries.find(({item}) => item.id === active)?.node.focus();
    }
  };
  const setItems = (next) => {
    const definitions = normalize(next);
    const group = doc.createDocumentFragment();
    let viewGroup;
    entries = definitions.map(item => {
      const node = doc.createElement('button');
      node.type = 'button';
      node.dataset.action = item.id;
      node.setAttribute('aria-label', item.label);
      node.title = item.tooltip ?? item.label;
      if (item.tooltip && item.tooltip !== item.label) node.setAttribute('aria-description', item.tooltip);
      if (item.shortcut) node.setAttribute('aria-keyshortcuts', item.shortcut);
      if (item.icon) node.append(glyph(doc, item.icon));
      if (item.text || !item.icon) {
        const span = doc.createElement('span');
        span.textContent = item.text || item.label;
        node.append(span);
      }
      if (item.family === 'view') {
        if (!viewGroup) {
          viewGroup = doc.createElement('div');
          viewGroup.className = 'jade-web-views';
          viewGroup.setAttribute('role', 'group');
          viewGroup.setAttribute('aria-label', '视图');
          group.append(viewGroup);
        }
        viewGroup.append(node);
      } else {
        viewGroup = undefined;
        group.append(node);
      }
      return {item,node};
    });
    root.replaceChildren(group);
    root.hidden = entries.length === 0;
    if (root.hidden) {
      root.removeAttribute('role');
      root.removeAttribute('aria-label');
    } else {
      root.setAttribute('role', 'toolbar');
      root.setAttribute('aria-label', label);
    }
    refresh();
  };
  const target = (event) => entries.find(({node}) => node === event.target?.closest?.('button'));
  const listen = (name, fn) => root.addEventListener(name, fn, {signal: controller.signal});
  listen('click', event => {
    const hit = target(event);
    if (!hit || hit.node.disabled) return;
    const {family,id} = hit.item;
    const value = family === 'lock' ? !state.readOnly : undefined;
    onAction?.({type: family, id, value});
  });
  listen('mousedown', event => {
    const family = target(event)?.item.family;
    // Mouse formatting applies to the source selection; keyboard navigation
    // keeps its toolbar focus and therefore stays predictable.
    if (event.button === 0 && (family === 'format' || family === 'history')) event.preventDefault();
  });
  listen('focusin', event => {
    const hit = target(event);
    if (hit && !hit.node.disabled) {
      active = hit.item.id;
      tabstops();
    }
  });
  listen('keydown', event => {
    const hit = target(event);
    if (!hit || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const enabled = eligible();
    const current = enabled.indexOf(hit);
    if (current < 0) return;
    const right = doc.defaultView.getComputedStyle(root).direction === 'rtl' ? -1 : 1;
    let index;
    switch (event.key) {
      case 'ArrowRight': index = (current + right + enabled.length) % enabled.length; break;
      case 'ArrowLeft': index = (current - right + enabled.length) % enabled.length; break;
      case 'Home': index = 0; break;
      case 'End': index = enabled.length - 1; break;
      default: return;
    }
    event.preventDefault();
    enabled[index].node.focus();
  });
  setItems(items);
  return {
    setItems,
    setState(update) { state = {...state, ...update}; refresh(); },
    dispose() {
      controller.abort();
      setItems([]);
    },
  };
}
