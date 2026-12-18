// Browser-only form. The host supplies a revision-bound object and validates
// every submitted value through the shared editor before applying it.
const captions = {
  html: '编辑 HTML 对象',
  link: '编辑链接属性',
  image: '编辑图片属性',
  fence: '编辑代码块语言',
};

export function editObjectProperties({document, object, onApply, onClose}) {
  const kind = object.kind;
  if (!Object.hasOwn(captions, kind)) throw new TypeError('Unsupported editor object');
  const dialog = document.createElement('dialog');
  dialog.className = 'jade-object-properties';
  const make = (tag, text) => {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const heading = make('h2', captions[kind]);
  dialog.setAttribute('aria-label', captions[kind]);
  const form = make('form');
  const fields = {};
  function field(name, caption, original = '', {multiline = false, readonly = false} = {}) {
    const label = make('label');
    const control = make(multiline ? 'textarea' : 'input');
    control.name = name;
    control.spellcheck = false;
    control.autocomplete = 'off';
    if (multiline) control.rows = 12;
    else control.type = 'text';
    control.readOnly = readonly;
    control.value = original ?? '';
    label.append(make('span', caption), control);
    form.append(label);
    fields[name] = {control, original, initial: control.value};
    return control;
  }
  let primary;
  if (kind === 'html') {
    primary = field('html', 'HTML（纯文本）', object.html, {multiline: true});
  } else if (kind === 'fence') {
    primary = field('language', '语言（可留空）', object.language);
  } else {
    const label = field('label', kind === 'image' ? '替代文字' : '链接文字', object.label,
      {readonly: object.canEditLabel !== true});
    const destination = field('destination', kind === 'image' ? '图片地址' : '链接地址', object.destination);
    field('title', '可选标题', object.title ?? null);
    primary = label.readOnly ? destination : label;
  }
  const error = make('p');
  error.className = 'jade-object-properties-error';
  error.setAttribute('role', 'alert');
  const buttons = make('div');
  buttons.className = 'jade-object-properties-actions';
  const cancel = make('button', '取消');
  cancel.type = 'button';
  const submit = make('button', '应用');
  submit.type = 'submit';
  buttons.append(cancel, submit);
  form.append(error, buttons);
  dialog.append(heading, form);
  const previousFocus = document.activeElement;
  let busy = false, applied = false;
  const close = () => { if (!busy && dialog.open) dialog.close(); };
  cancel.addEventListener('click', close);
  dialog.addEventListener('cancel', event => { if (busy) event.preventDefault(); });
  dialog.addEventListener('close', () => {
    dialog.remove();
    if (previousFocus?.isConnected && document.activeElement === document.body)
      previousFocus.focus({preventScroll: true});
    onClose?.({applied});
  }, {once: true});
  form.addEventListener('submit', async event => {
    event.preventDefault();
    if (busy || !dialog.open) return;
    const values = {};
    for (const [name, {control, original, initial}] of Object.entries(fields)) {
      if (control.readOnly) continue;
      const value = control.value;
      values[name] = value === initial ? original : name === 'title' && value === '' ? null : value;
    }
    error.textContent = '';
    busy = submit.disabled = cancel.disabled = true;
    try {
      const result = await onApply(values);
      if (result === false || typeof result === 'string' || result?.ok === false) {
        error.textContent = (typeof result === 'string' ? result : result?.error) || '修改未应用，请检查内容后重试。';
        return;
      }
      applied = true;
      dialog.close();
    } catch (cause) {
      error.textContent = cause instanceof Error ? cause.message : String(cause);
    } finally {
      busy = submit.disabled = cancel.disabled = false;
    }
  });
  document.body.append(dialog);
  try {
    dialog.showModal();
  } catch (error) {
    dialog.remove();
    throw error;
  }
  primary.focus({preventScroll: true});
  return {close};
}
